# Overlook metrics audit (January 2027)

Scope: phase 1, analysis only. No metric code was changed.
Code base: `origin/main` at 62a17de (v0.1.0 plus the release-workflow fix).
Backend files: `crates/tm-core/src/collect/*.rs`, `crates/tm-core/src/api.rs`, `crates/tm-cli/src/main.rs`.
UI files (`crates/tm-ui`) were only read.

Reported problem: the reporter (Arch Linux, Ryzen 7 5700X, 32 GB RAM, Intel Arc B580 with the
`xe` driver, NVMe + 4 SATA SSDs, enp4s0 + tailscale0) says the values are wrong
"across the board". Example: GPU utilisation shows 0 % while a local AI runs on the B580.

Status of verification: the code was reviewed against kernel documentation and driver
sources. Nothing was measured on the reporter's PC yet, because this box is a VM without a GPU.
`scripts/audit/collect-reference.sh` exists to collect that evidence. Findings marked
"verify" need that run.

Confidence: **high** = clear from code plus kernel semantics, **medium** = likely, depends
on hardware/permissions, **low** = cosmetic or only a definition difference.

## 1. Summary of the main bugs

| # | Metric | Bug | Confidence |
|---|--------|-----|-----------|
| 1 | GPU utilisation (xe, device and per process) | Only `drm-engine-*` (nanoseconds) is parsed. `xe` does not export `drm-engine-*`; it exports `drm-cycles-<class>` and `drm-total-cycles-<class>`. So every xe client has an empty engine map, the delta is 0 and the result is `Some(0)` = "0 %", never `None`. This explains the 0 % while the AI runs. | high |
| 2 | GPU utilisation, other users' processes | `/proc/<pid>/fdinfo` of processes of other users is not readable without root (ptrace read check). Verified on this box: `/proc/1/fdinfo` is denied for uid 1000. An AI running as a service user (e.g. ollama) is invisible, and so are its clients. Device utilisation derived from fdinfo is then too low. | high |
| 3 | GPU utilisation, engine coverage | Even with cycles, the code takes the **maximum** over engines of one client and sums clients. For a device value the right aggregate is per engine class (sum over clients, divided by class capacity), then the busiest class. Taking max per client is acceptable per process, but classes with capacity > 1 (ccs, vcs, vecs) must be divided by capacity. | medium |
| 4 | GPU VRAM total (xe) | The probed sysfs paths (`mem_info_vram_total`, `tile0/vram0/total_bytes`, `lmem_total_bytes`) do not exist for xe. Total stays `None`. | high (paths), verify on device |
| 5 | GPU VRAM used (xe) | Falls back to the sum of `drm-resident-vram0` over readable clients. Misses other users' clients, kernel/driver allocations and counts shared buffers once per client. Underestimates or double counts. | medium |
| 6 | Per-process disk I/O | `/proc/<pid>/io` is only readable for own processes. For others `read_io` returns `None`, and the output is `disk_bps = 0` instead of "unavailable". Most processes show 0. | high |
| 7 | Per-process CPU % scale | `cpu_pct` is the share of **all** logical CPUs (100 % = all 16 threads of the 5700X). `top`/`htop` default to 100 % = one thread, so a busy single-threaded process shows ~6 % in Overlook but ~100 % in top. Not wrong, but looks wrong. Windows Task Manager / Mission Center use the all-CPU scale. Needs a decision and a label. | medium (definition) |
| 8 | Per-process memory | `mem_bytes` is `VmRSS` (includes shared pages). Summing RSS over an app group counts shared pages repeatedly. Reference tools differ (see section 4). | low–medium |
| 9 | First tick | The first snapshot has all rates at 0 (documented). The UI shows it for about 1 s after start. CLI discards it. | low |
| 10 | GPU power (xe/Battlemage) | Power comes from the `energy*_input` delta. The driver accumulates the counter itself, so wraparound is handled by the kernel; `checked_sub` only drops a sample if the counter goes backwards. If the PMT telemetry read fails the driver returns 0, which would show 0 W. | low, verify |

Everything else checked (CPU total/per thread, RAM, swap, disk throughput and busy %,
network bytes/s, intervals, sector size, fan listing) follows the kernel semantics. See the table.

## 2. Metric table

| Metric | What Overlook does now (file:line) | Correct source / semantics | Suspected bug | Proposed fix | Reference tool |
|---|---|---|---|---|---|
| CPU total % | Delta of `/proc/stat` `cpu` line; fields 1–8 summed (user, nice, system, idle, iowait, irq, softirq, steal); idle = idle + iowait (`cpu.rs:19-37`, `cpu.rs:94-99`) | Same. guest/guest_nice are already included in user/nice, and they are correctly excluded by `take(8)`. iowait counted as idle, as `top` does. | no | none | `top` (`%Cpu(s)` idle), `/proc/stat` deltas |
| CPU per thread % | Same formula per `cpuN` line, matched by index (`cpu.rs:100-110`) | Same | no | none | `top -1`, `htop` |
| CPU clock | Mean of `scaling_cur_freq` (kHz) over `cpuN`, divided by 1000; fallback mean of `cpu MHz` (`cpu.rs:211-240`) | kHz to MHz is correct. With `amd-pstate` `scaling_cur_freq` is the average frequency since the last read, which is fine. Note: the directory filter is `starts_with("cpu")`, which also matches `cpufreq`/`cpuidle`, but those have no `cpufreq/scaling_cur_freq`, so no effect. | no | optional: use `cpuinfo_avg_freq` if present | `grep MHz /proc/cpuinfo`, `cpupower frequency-info` |
| CPU temperature | hwmon `k10temp`/`zenpower`, label `Tctl` then `Tdie`; Intel `coretemp` `Package id` (`cpu.rs:263-296`) | k10temp on Ryzen 7 5700X: Tctl has no offset, Tctl = Tdie | no | none | `sensors` |
| CPU cores / threads | Physical cores from `physical id` + `core id` pairs, fallback sysfs topology; threads = number of `cpuN` lines (`cpu.rs:115-132`, `160-208`) | Correct for one socket | no | none | `lscpu` |
| RAM used | `MemTotal - MemAvailable`, fallback `MemFree + Buffers + Cached` (`mem.rs:25-36`) | Matches Mission Center and htop's "used" (total − available) | no | none | `free -b` (column `available`; note `free`'s `used` column is total − free − buff/cache and differs) |
| Swap | `SwapTotal - SwapFree` (`mem.rs:31-39`) | Correct; includes zram swap if configured | no | none | `free -b`, `/proc/swaps` |
| Disk throughput | `/proc/diskstats` sectors read/written × 512 / measured elapsed seconds (`disk.rs:14`, `98-108`) | diskstats sectors are always 512-byte units, independent of logical block size. `/sys/block/<dev>/size` is also in 512-byte sectors, used for capacity (`disk.rs:125`). | no | none | `iostat -dxk` (kB/s) |
| Disk busy % | Δ`io_ticks` (field 10 of the stats, index 12 in diskstats) / (elapsed × 1000) (`disk.rs:37`, `104-108`) | Same as `iostat` `%util`. On NVMe `%util` can be misleading because of parallelism, but it is the standard definition. | no | none | `iostat -dxk` `%util` |
| Disk selection | Whole disks only: nvme (`nvme0n1`, not partitions, not `nvme0c0n1`), mmcblk, sd/hd/vd/xvd without digits; must exist in `/sys/block` (`disk.rs:53-70`, `93`) | Partitions excluded; `nvme0c0n1` hidden multipath heads excluded because `0c0` is not all digits. `loop`, `zram`, `dm-*` excluded. | no | none | `lsblk` |
| Disk temperature | hwmon of the device, `nvme`/`drivetemp`, prefers label `Composite` (`disk.rs:163-196`) | Correct | no | none | `sensors` |
| Network throughput | Δ`statistics/rx_bytes`/`tx_bytes` / measured elapsed seconds, result in **bytes/s** (`net.rs:40-55`); `lo` excluded | Correct. Field names `rx_bps`/`tx_bps` say "bps" but the model doc says bytes per second. | no (naming only) | none; UI shows `MiB/s`, see UI list | `ip -s link` deltas, `sar -n DEV` |
| Network interfaces | tailscale0 classified by name prefix (`net.rs:76`) | Correct | no | none | `ip link` |
| Fans | All hwmon `fan*_input`, label or `chip fanN` (`fans.rs:8-54`) | Correct. 0 RPM is reported as `Some(0)` (fan stopped), unreadable as `None`. | no | none | `sensors` |
| Sampling interval | `Instant` at each `sample()`; deltas divided by real elapsed time, minimum 1 ms (`mod.rs:100`, `190-192`; `disk.rs:101`, `net.rs:46`, `procs.rs:205-208`) | Correct, monotonic clock | no | none | – |
| Sampler timing | Background thread sleeps `interval - elapsed` (`api.rs:51-70`) | Correct; slow sampling lengthens the interval, which the deltas account for | no | none | – |
| First tick | Rates 0 on the first sample (`mod.rs:97-98`) | Expected | low | UI could hide the first snapshot or show "–" | – |
| Process CPU % | Δ(`utime + stime`) / Δ(sum of all CPU ticks) × 100 (`procs.rs:112-123`, `320-326`); PID reuse detected via `starttime` (`procs.rs:305-308`) | 100 % = all logical CPUs. Thread times are included in `utime`/`stime` of the thread group leader, so multithreaded processes are counted fully. | maybe (scale vs top/htop) | Keep scale, document it; optionally offer both scales in UI | `top` (Irix mode off = same scale), `pidstat` |
| Process memory | `VmRSS`, fallback sum of `RssAnon + RssFile + RssShmem` (`procs.rs:75-76`, `334`) | RSS includes shared pages | maybe | Consider USS (`RssAnon + RssShmem`? no: USS from `smaps_rollup`) or show both; at least label the column | `htop` RES (= RSS), `smem` (PSS/USS) |
| Process swap | `VmSwap` (`procs.rs:77`) | Correct | no | none | `/proc/<pid>/status` |
| Process disk I/O | Δ(`read_bytes + write_bytes`) / elapsed (`procs.rs:84-98`, `327-333`) | `read_bytes`/`write_bytes` are actual storage I/O (right choice vs `rchar`/`wchar`). File is mode 0400 and ptrace-protected: other users' processes are unreadable → shown as 0. | yes | Make `disk_bps` optional (`Option<u64>`) or add a flag; show "n/a" for unreadable; with helper/root read all | `pidstat -d`, `iotop` (root) |
| Process GPU % | DRM fdinfo, see GPU section (`drm.rs`) | see below | yes | see below | `nvtop`, `intel_gpu_top` |
| Process GPU memory | `drm-resident-vram*` else `drm-total-vram*` else `drm-memory-vram` (`drm.rs:67-77`) | xe exports `drm-resident-vram0` in KiB; parser handles KiB/MiB/GiB | maybe | Prefer resident; dedupe shared buffers is not possible from fdinfo | `nvtop` |
| App grouping | UI sums members (`tm-ui/src/apps.rs:27-46`) | Sum of RSS double counts shared pages; sum of per-process GPU % is fine on the all-GPU scale if clients are not shared between processes | maybe | UI topic | – |
| GPU utilisation (device) | Intel: no sysfs utilisation read; fallback = sum over readable DRM clients from fdinfo, matched by `drm-pdev` (`gpu.rs:173-238`, `mod.rs:107-120`, `drm.rs:110-192`) | xe: fdinfo has cycles, not ns. Also device-wide idle residency exists. | **yes** | see section 3 | `intel_gpu_top`, `nvtop`, idle residency |
| GPU utilisation (AMD) | `gpu_busy_percent` (`gpu.rs:152`) | Correct, device-wide | no | optional per-engine from fdinfo | `nvtop`, sysfs |
| GPU utilisation (NVIDIA) | `nvidia-smi` (`gpu.rs:137-146`) | Correct | no | none | `nvidia-smi` |
| GPU VRAM used/total (xe) | sysfs probes that do not exist; used falls back to fdinfo sum (`gpu.rs:181-193`, `mod.rs:117-119`) | Total/used are available via `DRM_IOCTL` query `DRM_XE_DEVICE_QUERY_MEM_REGIONS` (total_size, used), not via sysfs (verify). | yes | see section 3 | `nvtop`, `xe` debugfs (root) |
| GPU VRAM (AMD) | `mem_info_vram_used` / `mem_info_vram_total` (`gpu.rs:153-154`) | Correct | no | none | sysfs |
| GPU clock (xe) | `device/tile*/gt*/freq0/act_freq`, max over GTs (`gpu.rs:197-222`) | Path matches the kernel (`xe_gt_sysfs.c`: gt under tile; `xe_gt_freq.c`: `freq0/act_freq`, MHz) | no | none | sysfs, `intel_gpu_top` |
| GPU clock (AMD) | hwmon `freq1_input` in Hz / 1e6 (`gpu.rs:165`) | Correct | no | none | `sensors` |
| GPU temperature (xe) | hwmon label `pkg`, else first temp (`gpu.rs:225-228`) | xe hwmon labels: `pkg`, `vram`, `mctrl`, `pcie`; millidegree C. `pkg` is right. If `pkg` is missing on a kernel without it, first temp may be `vram`. | no | optionally prefer `pkg`, then `vram` | `sensors` |
| GPU power (xe) | `power1_average`/`power1_input`, else Δ`energy*_input` (µJ) / Δt, prefers label `card` (`gpu.rs:229-237`, `241-278`) | xe exposes `energy1_input` (card) and `energy2_input` (pkg) in µJ, no instantaneous power. Label `card` is correct. Driver accumulates the 32-bit counter, so the sysfs value is monotonic. | low | handle a constant 0 energy as unavailable | `sensors` (power via energy not shown), `intel_gpu_top` |
| GPU video engines | `enc_pct`/`dec_pct` never set for AMD/Intel (`gpu.rs:111-124`) | xe fdinfo has `vcs` (decode) and `vecs` (enhance/encode) cycles | yes (missing feature) | fill from fdinfo cycles or PMU | `intel_gpu_top` |

## 3. GPU strategy for xe (and i915, amdgpu)

### What the code does

- `drm.rs:59-66` stores only keys starting with `drm-engine-`, skipping `drm-engine-capacity-`.
- `drm.rs:135-141` computes the busy time as the maximum delta over those engines.
- `xe` fdinfo (kernel doc *Xe DRM client usage stats*) contains `drm-cycles-rcs`, `drm-cycles-bcs`,
  `drm-cycles-vcs`, `drm-cycles-vecs`, `drm-cycles-ccs` and the matching `drm-total-cycles-*`,
  plus `drm-engine-capacity-*` for classes with more than one instance. There is no `drm-engine-*`.
  Local AI inference runs mostly on **ccs** (compute), which is not a render engine.
- Result: `engines` is empty for every xe client, `busy_ns = 0`, and `gpu_pct = Some(0.0)`.
  The device fallback in `mod.rs:114-116` then sets `util_pct = Some(0)`.
- If no DRM client is readable at all, there is no totals entry and the value stays `None` ("n/v").
  A desktop session always has clients (compositor), so 0 % is the usual outcome.

### Recommended combination

1. **Device-wide utilisation without root: GT idle residency.**
   `xe` exposes `/sys/class/drm/cardN/device/tile0/gtM/gtidle/idle_residency_ms`
   (kernel `xe_gt_idle.c`: directory `gtidle` under the GT, GT under the tile; mode 0444).
   Busy % = 100 × (1 − Δidle_ms / Δwall_ms), clamped to 0–100, per GT; the device value is the
   maximum over GTs. This covers all engines (render, compute, copy, video) and all users,
   including services running as other users. Caveats: reading it takes a runtime PM reference
   (wakes the GPU from runtime suspend; acceptable while the UI is open, but it can keep a
   laptop dGPU awake); the hardware counter is 32-bit and the driver extends it only if read
   often enough, which a 1 s sampler does. Battlemage has a render/compute GT and a media GT;
   verify the GT layout on the B580 with the reference script.
   - i915: `rc6_residency_ms` (per GT, under `gt/gtN/` or at card level on older kernels), same formula.
   - amdgpu: keep `gpu_busy_percent`.
2. **Per-process utilisation: fdinfo cycles.**
   For each client and class: busy = Δ`drm-cycles-<class>` / (Δ`drm-total-cycles-<class>` × capacity).
   Per process: the maximum over classes (the busiest engine class), clamped to 0–100.
   Per class device sums (for encode/decode graphs): sum over deduplicated clients.
   Keep `drm-engine-*` (ns) for i915/amdgpu, divided by capacity where present, and by the
   measured wall interval.
   Handle non-monotonic values as the spec requires (keep the previous larger value).
   Include `drm-pdev` in the dedup key, because `drm-client-id` is only guaranteed unique per device.
3. **Fallback order for device utilisation:** idle residency (xe/i915) → `gpu_busy_percent` (amdgpu)
   → fdinfo sum over clients → `None`. Never report 0 when the data source is missing.
4. **PMU (`/sys/bus/event_source/devices/xe_*`, engine-active-ticks / engine-total-ticks, since
   kernel 6.15)** gives per-engine device counters, but `perf_event_open` is restricted by
   `perf_event_paranoid` (this box: 2) and usually needs root or `CAP_PERFMON`. Use only as an
   optional root path, not as the default.
5. **VRAM.** Total and used: `DRM_XE_DEVICE_QUERY_MEM_REGIONS` via ioctl on `/dev/dri/renderD*`
   (returns `total_size` and `used` per region). The sysfs paths probed today do not exist in
   current xe (`xe_tile_sysfs.c` only adds `tileN`, `xe_vram_config.c` only memory frequency for
   PVC/Crescent Island). Opening the render node needs `render`/`video` group membership; if it
   fails, fall back to the fdinfo sum and show total as unknown. Verify on the reporter's PC which
   nodes are accessible. Used from fdinfo: sum of `drm-resident-vram0` over deduplicated clients.

### Permissions

- `/proc/<pid>/fdinfo` and `/proc/<pid>/io` of other users need ptrace read access; a normal user
  cannot read them. Verified on this box for pid 1.
- Therefore per-process GPU and disk I/O of other users (system services, other sessions) are
  unavailable without privileges. Options: show "n/a" instead of 0; or use the existing privileged
  helper (`tm-helper`) to read them, if the user wants that.
- Device-wide values from sysfs (idle residency, hwmon, amdgpu busy) are world-readable.

## 4. Reference tools: what they show

- `top`/`htop` process CPU %: default 100 % = one logical CPU (can exceed 100 %). `top` with Irix
  mode off uses the all-CPU scale, like Overlook.
- `htop` RES and `top` RES are RSS, like Overlook. `smem` shows PSS/USS. Mission Center's memory
  column on Linux: to be checked on the reporter's PC.
- `free` column `used` = total − free − buffers − cache; compare with `available` instead.
- `iostat -dxk`: kB/s and `%util`, same definitions as Overlook.
- Network: Overlook and UI use bytes/s. Mission Center shows bits/s. Different unit, not a bug,
  but a possible source of "wrong" impression (factor 8).

## 5. UI findings for Lukas (read-only review of `crates/tm-ui`)

Cross-checked with Lukas's `/workspace/overlook-ui-audit.md`. Items he already lists are
marked with his number and not repeated as new findings.

| # | Finding | Where | Severity |
|---|---------|-------|----------|
| U1 | No wrong conversion in the backend-to-UI path: percentages are formatted as delivered, memory uses 1024-based units consistently. | `format.rs` | – |
| U2 | Network is displayed in bytes per second (`MiB/s`), Mission Center uses bits/s. | `devices.rs:218-221` | see Lukas #1 (he rates it high and changes it to bit/s) |
| U3 | Process CPU column uses the all-CPU scale (100 % = all threads). top/htop users expect 100 % = one thread. Lukas verified the UI does not scale it twice. Label or option needed; backend decision, see open question 1. | `apps.rs:211` | medium |
| U4 | Process disk I/O shows `0` for other users' processes where the backend cannot read `/proc/<pid>/io`. Needs backend support for "unavailable". | `apps.rs:218-221` | medium |
| U5 | App groups sum RSS of members, counting shared pages multiple times. Lukas checked that parents and children are not counted twice, which is a different point. | `apps.rs:27-46` | low |
| U6 | The first snapshot after start contains zero rates and is displayed for about 1 s. | `main.rs:296-303` | low |
| U7 | Rate axis labels omit `/s`. | `format.rs:49-54` | duplicate of Lukas #3 |
| U8 | GPU video encode/decode graphs are always empty for Intel/AMD because the backend never fills `enc_pct`/`dec_pct`. Backend task. | GPU detail | low |
| U9 | Disk throughput uses binary units; Lukas wants decimal units. | `format.rs` | see Lukas #2 |

### Backend requests from Lukas

1. Intel `xe` GPU utilisation: aggregate over all engine classes and optionally expose per-class
   utilisation (Render, Compute, Copy, Video, VideoEnhance). The UI has an optional engine
   breakdown slot. Note: `read_intel()` indeed never sets `util_pct`; the value comes from the
   fdinfo fallback in `mod.rs:107-120`, which yields `Some(0)` for xe (bug #1). Planned API
   addition: optional per-class fields, to be agreed with Lukas before phase 2.
2. Mock fan label `GPU-Lüfter` in `crates/tm-core/src/mock.rs:96` should become `GPU Fan` during
   the English translation.
3. D-Bus unreachable errors in `crates/tm-core/src/systemd.rs`: keep the text `D-Bus` in the
   English message, because the UI matches on it.

## 6. Reference script

`scripts/audit/collect-reference.sh [--sudo] [--no-anonymize] [--cli PATH] [--interval SEC] [OUTDIR]`

Runs without root, read-only. Collects two `overlook-cli` snapshots, raw kernel counters right
before and after each run (`raw/a1`, `raw/b1`, `raw/a2`, `raw/b2`), hwmon, DRM sysfs, DRM fdinfo
of readable clients, per-process counters, and optional tools if installed. Writes `compare.txt`
and a `.tar.gz`. Output is anonymised (IPs, MACs, hostname, user names, command lines).
`--sudo` adds one extra raw sample that reads other users' fdinfo and `io`.

Caveat: reading all `/proc/<pid>` entries for the raw sample costs some CPU, and `overlook-cli`
itself uses CPU, so the CPU reference over the short window is somewhat higher than the true
idle value. Compare trends and orders of magnitude, and run under load.

## 7. Open questions

1. Which scale should per-process CPU use: all CPUs (current, like Windows Task Manager) or one CPU (top/htop)?
2. Should the privileged helper be used to read other users' fdinfo and `io`?
3. Does the reporter's kernel expose `tile0/gt*/gtidle/idle_residency_ms` on the B580, and how many GTs are there? (Run the script.)
4. Is `/dev/dri/renderD*` accessible to the reporter's user for the VRAM query?
5. Which tool did the reporter compare against (Mission Center, htop, nvtop)? This decides whether the CPU scale and network unit are perceived as wrong.
6. Kernel version on the reporter's PC (PMU availability, hwmon temperature labels).
