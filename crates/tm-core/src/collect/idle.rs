//! Device-wide GPU busy percentage from idle residency counters.
//!
//! - xe: `device/tile*/gt*/gtidle/idle_residency_ms`
//! - i915: `rc6_residency_ms` (card level or under `gt/gt*`)
//!
//! busy = 1 - delta_idle / delta_wall_time. The device value is the maximum
//! over all GTs, because any busy GT means the GPU is busy.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Instant;

use super::{file_name, list_dir, read_u64};

/// Finds idle residency files of one DRM card.
pub(crate) fn residency_files(card: &Path, dev: &Path, driver: Option<&str>) -> Vec<PathBuf> {
    let mut out = Vec::new();
    match driver {
        Some("xe") => {
            for base in [dev, card] {
                for tile in list_dir(base) {
                    if !file_name(&tile).starts_with("tile") {
                        continue;
                    }
                    for gt in list_dir(&tile) {
                        if file_name(&gt).starts_with("gt") {
                            let f = gt.join("gtidle/idle_residency_ms");
                            if f.is_file() && !out.contains(&f) {
                                out.push(f);
                            }
                        }
                    }
                }
                for gt in list_dir(base.join("gt")) {
                    let f = gt.join("gtidle/idle_residency_ms");
                    if f.is_file() && !out.contains(&f) {
                        out.push(f);
                    }
                }
            }
        }
        Some("i915") => {
            let mut candidates = vec![
                card.join("power/rc6_residency_ms"),
                dev.join("power/rc6_residency_ms"),
            ];
            for base in [card, dev] {
                for gt in list_dir(base.join("gt")) {
                    candidates.push(gt.join("rc6_residency_ms"));
                }
            }
            for f in candidates {
                if f.is_file() && !out.contains(&f) {
                    out.push(f);
                }
            }
        }
        _ => {}
    }
    out
}

#[derive(Default)]
pub(crate) struct IdleTracker {
    prev: HashMap<PathBuf, (u64, Instant)>,
}

impl IdleTracker {
    /// Busy percentage (0-100), maximum over all residency files. `None` on the
    /// first sample or if nothing is readable.
    pub fn sample(&mut self, files: &[PathBuf], now: Instant) -> Option<f32> {
        let mut best: Option<f64> = None;
        for f in files {
            let Some(idle) = read_u64(f) else { continue };
            let prev = self.prev.insert(f.clone(), (idle, now));
            let Some((pidle, ptime)) = prev else { continue };
            let dt_ms = now.saturating_duration_since(ptime).as_secs_f64() * 1000.0;
            if dt_ms < 1.0 {
                continue;
            }
            let didle = idle.saturating_sub(pidle) as f64;
            let busy = (1.0 - didle / dt_ms).clamp(0.0, 1.0) * 100.0;
            best = Some(best.map_or(busy, |b: f64| b.max(busy)));
        }
        best.map(|b| b as f32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn busy_from_idle_delta() {
        let dir = std::env::temp_dir().join(format!("overlook-idle-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("idle_residency_ms");
        std::fs::write(&f, "1000\n").unwrap();
        let mut t = IdleTracker::default();
        let t0 = Instant::now();
        assert_eq!(t.sample(std::slice::from_ref(&f), t0), None);
        // 250 ms idle during 1000 ms => 75 % busy.
        std::fs::write(&f, "1250\n").unwrap();
        let b = t
            .sample(std::slice::from_ref(&f), t0 + Duration::from_millis(1000))
            .unwrap();
        assert!((b - 75.0).abs() < 0.01, "{b}");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
