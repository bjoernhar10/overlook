# Overlook

A clean, low-overhead open-source task manager for Linux with performance views for CPU, memory, disks, network, multi-vendor GPUs and fans, plus management of processes, autostart entries, and systemd services. Built in Rust with a GTK4 / libadwaita user interface.

## Features

- **Performance monitoring**: CPU (total & per-thread, frequency, temperature), memory & swap, per-disk throughput & busy %, per-interface network rates (including WireGuard/Tailscale), multi-GPU telemetry, and hwmon fans.
- **Multi-vendor GPU support**: AMD (`amdgpu`), NVIDIA (dynamic runtime NVML with `nvidia-smi` fallback), Nouveau, and Intel (`xe` & `i915`) with per-engine utilisation (`Render`, `Compute`, `Copy`, `Video`, `VideoEnhance`) and runtime-suspend protection (never wakes a sleeping dGPU).
- **Processes & apps**: process tree, cgroup-based app grouping (Flatpak, Snap, GNOME/KDE/Plasma scopes, systemd template services), PSS memory accounting, per-process disk I/O and GPU usage/VRAM, detailed process inspection (cmdline, exe, cwd, open files, TCP/UDP sockets), SIGTERM/SIGKILL, and priority (`nice`) changes via polkit.
- **Systemd services & autostart**: system and user units (services, sockets, timers) over D-Bus with start/stop/restart/enable/disable, plus XDG & systemd user autostart management.
- **Time-based history & adjustable intervals**: 1 / 5 / 15 minute ring buffer with runtime-adjustable sampling interval (`250 ms` to `10 s`).
- **Flatpak-ready**: automatic sandbox detection (`is_flatpak()`) with a host-side NDJSON gatherer (`flatpak-spawn --host overlook-cli gather --stream`).
- **Low self-overhead**: buffer reuse, `(pid, starttime)` metadata caching, staggered/change-triggered PSS reads, and `/dev/dri/` fd pre-filtering.

## GPU Support Matrix

| Vendor / Driver | Device Busy | Per-Engine Utilisation | VRAM / GTT | Clocks / Power / Temp / Fan | Per-Process GPU & VRAM | Runtime PM Safe | Verification Status |
| --- | --- | --- | --- | --- | --- | --- | --- |
| **Intel `xe`** (Arc Battlemage / multi-tile) | `gtidle/idle_residency_ms` (per-GT max) | DRM fdinfo `drm-cycles-*` / `drm-total-cycles-*` (capacity-adjusted) | `DRM_XE_DEVICE_QUERY_MEM_REGIONS` ioctl + `tile*/vram*` | `freq0/act_freq`, hwmon energy delta / temp / fan | DRM fdinfo (own procs; others via opt-in helper) | Yes (`runtime_status`) | Fixture-tested (live Arc B580 check pending) |
| **Intel `i915`** (integrated & Alchemist) | `rc6_residency_ms` (per-GT max) | DRM fdinfo `drm-engine-*` (ns) | `lmem_total_bytes` / `lmem_used_bytes` | `gt_act_freq_mhz` / `rps_act_freq_mhz`, hwmon energy / temp / fan | DRM fdinfo | Yes (`runtime_status`) | Fixture-tested |
| **AMD `amdgpu`** | `gpu_busy_percent` | DRM fdinfo `gfx`, `compute`, `dma`, `dec`, `enc`, `enc_1`, `jpeg` (ns) | `mem_info_vram_*` & `mem_info_gtt_*` | `pp_dpm_sclk` / `pp_dpm_mclk`, hwmon power / temp / fan | DRM fdinfo (`drm-memory-vram`) | Yes (`runtime_status`) | Fixture-tested |
| **NVIDIA (proprietary)** | NVML `nvmlDeviceGetUtilizationRates` (`nvidia-smi` fallback) | NVML graphics, encoder, decoder | NVML `nvmlDeviceGetMemoryInfo` | NVML graphics/mem clocks, power, temp, fan % & RPM | NVML `GetProcessUtilization` + running compute/graphics procs | Yes (skips NVML if suspended) | Unit-tested (no build-time CUDA dep; live GPU check pending) |
| **NVIDIA `nouveau`** | DRM fdinfo | DRM fdinfo (generic) | DRM fdinfo (`drm-memory-vram`) | hwmon temp / power / fan | DRM fdinfo | Yes (`runtime_status`) | Fixture-tested |

> **Note:** `amdgpu` `pcie_bw` is intentionally never read because the kernel blocks for ~1 s per read.

## Self-Overhead Benchmarks

Measured with `overlook-cli bench` (release build, after warmup):

| Workload | Mean ms/tick | CPU% @ 1 s | RSS (start → end) |
| --- | --- | --- | --- |
| Synthetic (500 procs, 16 fds each, 10 DRM, 600-tick ~10 min soak) | 15.53 ms | 1.56 % | 4740 → 4740 KiB (**0 KiB delta**) |
| Live Linux host (~285 procs, 30 ticks) | 16.99 ms | 1.67 % | 4444 KiB |

## Workspace Layout

| Crate | Purpose |
| --- | --- |
| `crates/tm-core` | Data models, collectors, process/service/autostart actions, Flatpak gatherer client |
| `crates/tm-cli` | CLI JSON output, `gather --stream` host gatherer, `bench` benchmark subcommand |
| `crates/tm-helper` | Minimal privileged helper invoked via `pkexec` / polkit (`kill`, `renice`, `read-procs`) |
| `crates/tm-ui` | GTK4 / libadwaita user interface |

See [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) for backend architecture details.

## Measurements & Conventions

- **First tick**: Rates (CPU %, bytes/s, disk busy %, GPU deltas) require two samples and are `None` on the first tick, never fake `0`.
- **Process CPU %**: Share of the whole CPU (`100 %` = all logical threads busy, Windows Task Manager style).
- **Process memory**: Proportional Set Size (PSS) from `/proc/<pid>/smaps_rollup` when readable, falling back to RSS.
- **Unreadable processes**: Disk I/O and DRM fdinfo of other users' processes stay `None` unless opt-in privileged reads are enabled via `tm_core::procs::enable_privileged_reads()` (polkit action `io.github.bjoernhar10.overlook.read-procs`).
- **Units in API**: Memory/VRAM in bytes, disk and network rates in bytes/s, temperatures in °C, power in W, clocks in MHz.

## Build & Installation

### Native packages

Pre-built `.deb` (Ubuntu 24.04+ / Debian trixie), `.rpm` (Fedora 41+), and Arch `.pkg.tar.zst` packages are built in CI.

On Arch Linux, build dependencies are:

```sh
sudo pacman -S --needed base-devel rust cargo gtk4 libadwaita polkit systemd-libs
```

Release build:

```sh
cargo build --release --locked --workspace
```

Backend-only build:

```sh
cargo build --release --locked -p tm-core -p tm-cli -p tm-helper
```

### Flatpak

See [packaging/flatpak/README.md](packaging/flatpak/README.md) for manifest details, `cargo-sources.json` generation, host gatherer architecture, and known sandbox limitations (e.g. polkit policies cannot be installed from inside Flatpak).

## CLI Examples

```sh
cargo run -p tm-cli -- --mock
cargo run -p tm-cli -- --procs
cargo run -p tm-cli -- proc $$
cargo run -p tm-cli -- autostart
cargo run -p tm-cli -- history --window 5m
cargo run -p tm-cli -- --services system
cargo run -p tm-cli -- gather --stream --interval-ms 1000 --count 3
cargo run --release -p tm-cli -- bench --procs 500 --ticks 50
```

## Future Roadmap (Backend)

- **Per-process network bandwidth**: Intentionally out of scope for now because accurate per-socket byte accounting on Linux requires eBPF (`sock_ops` / `kprobe`) or netlink/cgroup hooks with elevated privileges. Open TCP/UDP sockets per process are already available via `procs::sockets(pid)`.
- **Hardware-verified live measurements**: Live validation on Intel Arc B580 (`xe`), AMD RDNA3/4 (`amdgpu`), and NVIDIA NVML GPUs.
- **Additional sensors**: SMART disk health, battery/AC power status, and zram compression ratios.

## License

GPL-3.0-or-later, see `LICENSE`.
