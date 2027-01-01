# Overlook

A clean task manager for Linux (Arch Linux, KDE Plasma) with performance views for CPU, RAM, disks, network, GPUs and fans, plus management of processes and systemd services. The user interface is built with GTK4.

## Layout

| Crate | Purpose | Owner |
| --- | --- | --- |
| `crates/tm-core` | Models, data collection, process and service actions (backend) | Paul |
| `crates/tm-cli` | Command-line output of measurements as JSON (backend) | Paul |
| `crates/tm-helper` | Privileged actions via pkexec/polkit (backend) | Paul |
| `crates/tm-ui` | GTK4 user interface | Lukas |

The public interface between backend and UI is in `crates/tm-core/src/api.rs`. `Sampler::start` keeps a time-based 15-minute ring buffer of device-level samples (`M1`, `M5`, `M15`) and supports runtime-adjustable intervals (`250 ms` to `10 s`). Values that the hardware or driver does not provide are `None`.

The backend provides real measurements, process and systemd data, and performs actions. With `--mock`, `overlook-cli` prints sample data.

## Measurements

- Rates (CPU utilisation, bytes per second, disk busy time) refer to the previous sample. On the first sample they are `None`, not 0.
- Process CPU % is the share of the whole CPU: 100 % means all logical threads of the CPU are busy (Windows Task Manager style). A single fully busy thread on a 16-thread CPU shows 6.25 %. `top` and `htop` instead use 100 % per thread by default.
- Process memory is the proportional set size (PSS) from `/proc/<pid>/smaps_rollup` when readable, otherwise the resident set size (RSS). PSS splits shared pages between the processes that share them, so summing it over an app group does not count shared pages twice.
- Process disk I/O and per-process GPU data of other users' processes cannot be read by a normal user. They are `None` unless privileged reads are enabled (see below).
- Network rates are bytes per second.
- GPU utilisation: for Intel `xe` and `i915` the device-wide value comes from idle residency (`gtidle/idle_residency_ms`, `rc6_residency_ms`); per engine class values come from DRM fdinfo (`drm-cycles-*` for `xe`, `drm-engine-*` for others). The device total is the maximum across engine classes. AMD uses `gpu_busy_percent`.
- GPU VRAM of `xe` devices is read with the `DRM_XE_DEVICE_QUERY_MEM_REGIONS` ioctl on the DRM device node.

### Privileged reads (opt-in)

`tm_core::procs::enable_privileged_reads()` starts `pkexec /usr/lib/overlook/tm-helper read-procs`. polkit asks once for the administrator password (action `io.github.bjoernhar10.overlook.read-procs`). The helper is read-only, accepts no paths or other arguments, and reports `/proc/<pid>/io` and the DRM fdinfo of all processes. It exits when the backend closes its stdin. `disable_privileged_reads()` stops it. Without this, unreadable values stay `None`.

## Workflow

- Backend: branch `feat/core`
- UI: branch `feat/ui`
- Everyone works only in their own crates. Changes go to `main` only through a pull request after mutual review.

## Build and installation

On Arch Linux the build needs:

```sh
sudo pacman -S --needed base-devel rust cargo gtk4 libadwaita polkit systemd-libs
```

Release build in the repository root:

```sh
cargo build --release --locked --workspace
```

The backend can also be built without the user interface:

```sh
cargo build --release --locked -p tm-core -p tm-cli -p tm-helper
```

Manual installation of the backend:

```sh
sudo install -Dm755 target/release/tm-cli /usr/bin/overlook-cli
sudo install -Dm755 target/release/tm-helper /usr/lib/overlook/tm-helper
sudo install -Dm644 packaging/polkit/io.github.bjoernhar10.overlook.policy \
  /usr/share/polkit-1/actions/io.github.bjoernhar10.overlook.policy
sudo install -Dm644 packaging/linux/io.github.bjoernhar10.Overlook.desktop \
  /usr/share/applications/io.github.bjoernhar10.Overlook.desktop
```

The helper must be installed at `/usr/lib/overlook/tm-helper` and owned by root.
It is started through `pkexec`; the polkit policy refers to exactly this path
through `org.freedesktop.policykit.exec.path`. The helper itself does not need a
setuid bit. Only debug and test builds honour the environment variable
`TM_HELPER_PATH`; release builds always use the fixed path.

With the user interface included, `target/release/tm-ui` is additionally installed as `/usr/bin/overlook`.

Build and install the Arch package:

```sh
cd packaging/arch
makepkg -si
```

The PKGBUILD downloads the repository at tag `v$pkgver` and needs the user interface `crates/tm-ui`.

## Development

```sh
cargo run -p tm-cli -- --mock
cargo run -p tm-cli -- --services system
cargo run -p tm-cli -- --services user
cargo run -p tm-cli -- proc $
cargo run -p tm-cli -- autostart
cargo run -p tm-cli -- history --window 5m

cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

The fixture `crates/tm-core/fixtures/snapshot.json` can be regenerated with:

```sh
cargo run -q -p tm-cli -- --mock > crates/tm-core/fixtures/snapshot.json
```

The fixture `crates/tm-core/fixtures/units.json` contains the sample units from the system and user scopes from `mock_units`, one after the other as a JSON list.

## License

GPL-3.0-or-later, see `LICENSE`.
