//! Screenshot/test tweaks for mock data, applied in tm-ui only (tm-core is untouched).
//!
//! Only active when the mock sampler is used (`TM_MOCK=1`):
//! - `TM_MOCK_CPUS=N`: expand the per-core list to N logical CPUs (e.g. 64).
//! - `TM_MOCK_GPU_FACTS=1`: fill memory clock, shared memory (GTT) and fan values.
//! - `TM_MOCK_GPU_SUSPENDED=1`: mark GPUs as runtime-suspended.

use tm_core::{CpuStats, GpuStats, HistorySample, Snapshot};

fn flag(name: &str) -> bool {
    std::env::var(name).is_ok_and(|v| v == "1" || v.eq_ignore_ascii_case("true"))
}

fn active() -> bool {
    crate::actions::use_mock_sampler()
}

fn cpu_count() -> Option<usize> {
    std::env::var("TM_MOCK_CPUS")
        .ok()
        .and_then(|v| v.trim().parse::<usize>().ok())
        .filter(|n| *n > 0)
        .map(|n| n.min(512))
}

fn tweak_cpu(cpu: &mut CpuStats, ts_ms: u64) {
    let Some(n) = cpu_count() else {
        return;
    };
    let base: Vec<f32> = cpu.per_core_pct.iter().map(|v| v.unwrap_or(0.0)).collect();
    if base.is_empty() {
        return;
    }
    let t = (ts_ms / 1000) as f32;
    cpu.per_core_pct = (0..n)
        .map(|i| {
            let b = base[i % base.len()];
            let wobble = ((t * 0.37 + i as f32 * 1.7).sin() * 18.0) + (i % 7) as f32 * 4.0;
            Some((b + wobble - 12.0).clamp(0.0, 100.0))
        })
        .collect();
    cpu.threads = n as u16;
    cpu.cores = (n as u16 / 2).max(1);
}

fn tweak_gpu(g: &mut GpuStats) {
    if flag("TM_MOCK_GPU_FACTS") {
        g.mem_clock_mhz = Some(1249);
        g.gtt_used_bytes = Some(1536 * 1024 * 1024);
        g.gtt_total_bytes = Some(16 * 1024 * 1024 * 1024);
        g.fan_rpm = Some(1420);
        g.fan_pct = Some(38.0);
    }
    if flag("TM_MOCK_GPU_SUSPENDED") {
        g.suspended = true;
    }
    // The mock backend reports no per-engine data; synthesize a typical set so
    // the engine tile grid can be verified.
    if g.engines.is_none() {
        use tm_core::{EngineClass, EngineUtil};
        let u = g.util_pct.unwrap_or(0.0);
        let mk = |class: EngineClass, f: f32| EngineUtil {
            class,
            util_pct: (u * f).clamp(0.0, 100.0),
        };
        g.engines = Some(vec![
            mk(EngineClass::Render, 1.0),
            mk(EngineClass::Compute, 0.35),
            mk(EngineClass::Video, 0.6),
            mk(EngineClass::VideoEnhance, 0.15),
            mk(EngineClass::Copy, 0.1),
        ]);
    }
}

pub fn has_expanded_cpus() -> bool {
    active() && cpu_count().is_some_and(|n| n > 16)
}

pub fn apply_snapshot(s: &mut Snapshot) {
    if !active() {
        return;
    }
    tweak_cpu(&mut s.cpu, s.ts_ms);
    for g in &mut s.gpus {
        tweak_gpu(g);
    }
}

pub fn apply_history(samples: &mut [HistorySample]) {
    if !active() {
        return;
    }
    for s in samples {
        tweak_cpu(&mut s.cpu, s.ts_ms);
        for g in &mut s.gpus {
            tweak_gpu(g);
        }
    }
}
