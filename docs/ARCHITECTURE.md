# Overlook Backend Architecture

This document describes the architecture of Overlook's Rust backend (`tm-core`,
`tm-cli`, and `tm-helper`).

## Crate Boundaries

- **`tm-core`**: Pure library exposing the public API in `src/api.rs` and data
  models in `src/model.rs`. Synchronous / thread-based (no async runtime
  required by callers; `zbus` uses `async-io` internally).
- **`tm-cli`**: Command-line frontend for `tm-core`. Used for scripting,
  JSON snapshots, benchmarking (`bench`), and as the Flatpak host-side
  gatherer (`gather --stream`).
- **`tm-helper`**: Minimal standalone binary invoked via `pkexec` under
  polkit. Accepts only fixed subcommands (`kill`, `renice`, `read-procs`)
  with strict validation and refuses PID ≤ 1 and kernel threads.

## Data Flow

```
/proc & /sys (or synthetic SysRoot)
  ├── CpuCollector      -> CpuStats (total & per-core %, freq, hwmon/k10temp)
  ├── mem::read         -> MemStats (RAM & swap)
  ├── DiskCollector     -> Vec<DiskStats> (diskstats deltas, hwmon/nvme temp)
  ├── NetCollector      -> Vec<NetStats> (sysfs rx/tx deltas, IPv4, WireGuard/Tailscale)
  ├── fans::read        -> Vec<FanStats> (hwmon fan*_input)
  ├── GpuCollector      -> Vec<GpuStats> + device_busy + nvml_procs
  │     ├── runtime PM check (/sys/bus/pci/devices/<pci>/power/runtime_status)
  │     ├── amdgpu      (gpu_busy_percent, VRAM/GTT, pp_dpm_sclk/mclk, hwmon)
  │     ├── Intel xe/i915 (idle_residency_ms / rc6, lmem / tile VRAM / xe ioctl, clocks, hwmon energy)
  │     ├── NVIDIA      (runtime dlopen libnvidia-ml.so.1 via libloading; nvidia-smi fallback)
  │     └── Nouveau     (hwmon + generic DRM fdinfo)
  └── ProcCollector     -> (Vec<ProcInfo>, HashMap<pdev, GpuTotals>)
        ├── Reusable String / Vec<u8> / PathBuf buffers (read_to_buf)
        ├── (pid, starttime) metadata cache (cmdline, cgroup app_id, session boundary)
        ├── Staggered / change-triggered PSS cache (/proc/<pid>/smaps_rollup)
        └── DrmTracker  (fast /proc/<pid>/fd /dev/dri/* filter -> fdinfo parsing)
              └── Deduplicated by (drm-driver, drm-pdev, drm-client-id)
```

All collectors take a `SysRoot { proc, sys }` so unit and integration tests run
against deterministic, anonymised fixture trees without touching the host.

## GPU Telemetry & Runtime PM Safety

1. **Runtime-suspend protection**: Before reading any sysfs, hwmon, idle
   residency, DRM ioctl, or NVML API for a card, `GpuCollector` reads
   `/sys/bus/pci/devices/<pci>/power/runtime_status`. If present and not
   `"active"`, the GPU is returned with `suspended: true` and all telemetry
   fields `None`. NVML is never loaded or queried when all NVIDIA cards are
   suspended.
2. **Engine classes**: Driver engine names are normalised into
   `EngineClass::{Render, Compute, Copy, Video, VideoEnhance, Other(String)}`.
   `drm-engine-*` (ns, amdgpu/i915/nouveau) and `drm-cycles-*` /
   `drm-total-cycles-*` (xe) are both divided by `drm-engine-capacity-*`.
   Device-wide `util_pct` is never derived as `0` from empty client data.
3. **Device naming**: Stable IDs use normalised lowercase PCI addresses
   (`gpu:0000:03:00.0`). Human-readable names check built-in GPU tables and
   optional system `pci.ids` (cached once via `OnceLock`).
4. **Non-blocking reads**: `amdgpu` `pcie_bw` is never read because it blocks
   for ~1 s in the kernel.

## Low Self-Overhead & Bounded Memory

- **Buffer reuse**: `ProcCollector` and `DrmTracker` reuse `String`,
  `Vec<u8>`, and `PathBuf` across all processes on each tick; `parse_stat`
  iterates `split_whitespace()` without intermediate `Vec` allocations.
- **Metadata caching**: Static per-process fields (`cmdline`, `own_app_id`,
  `session_boundary`) are cached by `(pid, starttime)`. Dead PIDs are evicted
  on every tick by swapping into `next_meta`, so cache size is strictly
  bounded by live process count.
- **PSS caching**: `/proc/<pid>/smaps_rollup` walks the kernel VMA tree and
  is the single most expensive `/proc` file on Linux. Overlook caches PSS per
  `(pid, starttime)`, refreshing immediately when `VmRSS` changes by > 2% or
  > 1 MiB, and periodically every 5 ticks staggered by `pid % 5`.
- **DRI fd pre-filter**: `DrmTracker` inspects `/proc/<pid>/fd` symlinks
  first and only opens `fdinfo/<fd>` for descriptors pointing under
  `/dev/dri/`. Headless hosts with no GPUs skip DRM scanning altogether.
- **On-demand details**: Expensive per-process data (open files, sockets,
  exe/cwd, thread count, start time) lives in `proc_details.rs` and is only
  queried on demand via `procs::details(pid)` and `procs::sockets(pid)`.
- **Bounded app cache**: `apps::resolve()` caches `.desktop` lookups in a
  map capped at 1024 entries.

## Sampling, History & Flatpak Host Gatherer

- **`Sampler` (`src/api.rs`)**: Background thread maintaining a time-based
  15-minute `HistoryRing` (`HistoryWindow::{M1, M5, M15}`) and runtime
  `set_interval(Duration)` clamped to `250 ms..=10 s`.
- **Flatpak mode (`src/flatpak.rs`)**: When `is_flatpak()` detects
  `FLATPAK_ID` or `/.flatpak-info`, `Sampler` resolves `app-path` from
  `/.flatpak-info` and spawns:
  `flatpak-spawn --host <app-path>/bin/overlook-cli gather --stream --interval-ms <ms>`.
  Snapshots stream over stdout as newline-delimited JSON (NDJSON), while
  `interval <ms>` updates are forwarded over stdin. Dropping the receiver kills
  and reaps the child cleanly. If host spawning is unavailable, `Sampler`
  falls back to a local `Collector`.

## Privileged Actions & Security Model

- `tm-helper` is installed at `/usr/lib/overlook/tm-helper` (fixed path in
  release builds; `TM_HELPER_PATH` override only in debug/test builds) with
  no setuid bit.
- Polkit actions in `packaging/polkit/io.github.bjoernhar10.overlook.policy`:
  - `io.github.bjoernhar10.overlook.kill` (SIGTERM/SIGKILL, `auth_admin`)
  - `io.github.bjoernhar10.overlook.renice` (`nice` -20..=19, `auth_admin`)
  - `io.github.bjoernhar10.overlook.read-procs` (long-lived read-only
    snapshot helper for other users' `io` and DRM `fdinfo`, `auth_admin_keep`)
- Systemd system/user unit management goes directly through D-Bus
  (`org.freedesktop.systemd1`), where systemd itself enforces polkit.
