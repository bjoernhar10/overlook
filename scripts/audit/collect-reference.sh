#!/usr/bin/env bash
# collect-reference.sh - collect Overlook snapshots next to raw kernel data.
#
# Read-only. Runs without root; --sudo additionally reads other users' DRM
# fdinfo and /proc/<pid>/io (needs passwordless or interactive sudo).
# Output is anonymised by default (IPs, MACs, hostname, user names, command
# lines). Use --no-anonymize only for private inspection.
#
# Usage:
#   scripts/audit/collect-reference.sh [options] [OUTDIR]
# Options:
#   --sudo            also collect privileged data via sudo -n / sudo
#   --no-anonymize    keep raw identifying data
#   --cli PATH        overlook-cli binary (default: overlook-cli in PATH,
#                     then ./target/release/tm-cli relative to the repo)
#   --interval SEC    seconds between the two raw samples (default 2)
#   -h, --help        show this help
#
# Run it while the workload of interest is active, e.g. the local AI on the GPU.

set -u

USE_SUDO=0
ANON=1
CLI=""
INTERVAL=2
OUT=""

usage() { sed -n '2,19p' "$0" | sed 's/^# \{0,1\}//'; }

while [ $# -gt 0 ]; do
  case "$1" in
    --sudo) USE_SUDO=1 ;;
    --no-anonymize) ANON=0 ;;
    --cli) CLI="${2:-}"; shift ;;
    --interval) INTERVAL="${2:-2}"; shift ;;
    -h|--help) usage; exit 0 ;;
    -*) echo "unknown option: $1" >&2; usage >&2; exit 2 ;;
    *) OUT="$1" ;;
  esac
  shift
done

SCRIPT_DIR=$(cd "$(dirname "$0")" && pwd)
REPO_DIR=$(cd "$SCRIPT_DIR/../.." && pwd)
if [ -z "$CLI" ]; then
  if command -v overlook-cli >/dev/null 2>&1; then CLI=overlook-cli
  elif [ -x "$REPO_DIR/target/release/tm-cli" ]; then CLI="$REPO_DIR/target/release/tm-cli"
  fi
fi
[ -n "$OUT" ] || OUT="./overlook-audit-$(date +%Y%m%d-%H%M%S)"
mkdir -p "$OUT" || exit 1
OUT=$(cd "$OUT" && pwd)
RAW="$OUT/raw"
mkdir -p "$RAW"

SUDO=""
if [ "$USE_SUDO" = 1 ]; then
  if sudo -n true 2>/dev/null; then SUDO="sudo -n"
  elif sudo -v; then SUDO="sudo"
  else echo "warning: sudo unavailable, continuing without it" >&2
  fi
fi

have() { command -v "$1" >/dev/null 2>&1; }

# ---------------------------------------------------------------- raw sample
# sample_raw <dir> [sudo]: dump kernel counters into <dir>.
sample_raw() {
  local d="$1" s="${2:-}"
  mkdir -p "$d"
  date +%s.%N > "$d/time_epoch"
  cat /proc/stat > "$d/proc_stat" 2>/dev/null
  cat /proc/meminfo > "$d/proc_meminfo" 2>/dev/null
  cat /proc/diskstats > "$d/proc_diskstats" 2>/dev/null
  cat /proc/loadavg > "$d/proc_loadavg" 2>/dev/null

  : > "$d/net_statistics"
  for n in /sys/class/net/*; do
    [ -d "$n" ] || continue
    local ifc; ifc=$(basename "$n")
    for f in rx_bytes tx_bytes rx_packets tx_packets; do
      [ -r "$n/statistics/$f" ] && echo "$ifc $f $(cat "$n/statistics/$f")" >> "$d/net_statistics"
    done
  done

  : > "$d/hwmon"
  for h in /sys/class/hwmon/hwmon*; do
    [ -d "$h" ] || continue
    local chip; chip=$(cat "$h/name" 2>/dev/null || echo unknown)
    for f in "$h"/*_input "$h"/device/*_input; do
      [ -f "$f" ] || continue
      local base label
      base=$(basename "$f" _input)
      label=$(cat "$h/${base}_label" 2>/dev/null || cat "$h/device/${base}_label" 2>/dev/null || echo "")
      echo "$(basename "$h") $chip $base [$label] $(cat "$f" 2>/dev/null)" >> "$d/hwmon"
    done
  done

  : > "$d/drm_sysfs"
  for c in /sys/class/drm/card*; do
    [ -d "$c/device" ] || continue
    case "$(basename "$c")" in card*[!0-9]*) continue ;; esac
    local dev="$c/device"
    echo "== $(basename "$c") driver=$(basename "$(readlink "$dev/driver" 2>/dev/null)" 2>/dev/null) pci=$(basename "$(readlink -f "$dev")")" >> "$d/drm_sysfs"
    # Only known-safe, side-effect-free attributes; never read whole trees.
    ( cd "$dev" 2>/dev/null && find . -maxdepth 6 \( -path '*/hwmon/*' -o -path './tile*' -o -path './gt*' -o -path './power/*' \) \
        -type f \( -name 'act_freq' -o -name 'cur_freq' -o -name 'idle_residency_ms' -o -name 'idle_status' \
        -o -name 'rc6_residency_ms' -o -name 'rps_act_freq_mhz' -o -name '*_input' -o -name '*_label' \) 2>/dev/null | sort | while read -r f; do
          echo "  $f = $(cat "$f" 2>/dev/null | tr '\n' ' ')"
        done ) >> "$d/drm_sysfs"
    for f in vendor device gpu_busy_percent mem_info_vram_used mem_info_vram_total mem_info_vis_vram_used \
             mem_info_gtt_used gt_act_freq_mhz gt_cur_freq_mhz power_dpm_force_performance_level; do
      [ -f "$dev/$f" ] && echo "  ./$f = $(cat "$dev/$f" 2>/dev/null)" >> "$d/drm_sysfs"
    done
    ( cd "$dev" 2>/dev/null && ls -1 . 2>/dev/null | tr '\n' ' ' | sed 's/^/  entries: /; s/$/\n/' ) >> "$d/drm_sysfs"
  done

  : > "$d/pmu_devices"
  ls -d /sys/bus/event_source/devices/* 2>/dev/null | while read -r p; do
    echo "$(basename "$p")"; ls "$p/events" 2>/dev/null | sed 's/^/  /'
  done >> "$d/pmu_devices"

  # DRM clients: only drm-* lines of every readable fdinfo.
  : > "$d/drm_fdinfo"
  local rd=cat
  [ -n "$s" ] && rd="$s cat"
  for p in /proc/[0-9]*; do
    local pid=${p#/proc/}
    local lst
    if [ -n "$s" ]; then lst=$($s ls "$p/fdinfo" 2>/dev/null); else lst=$(ls "$p/fdinfo" 2>/dev/null); fi
    [ -n "$lst" ] || continue
    local uid; uid=$(stat -c %u "$p" 2>/dev/null)
    local comm; comm=$(cat "$p/comm" 2>/dev/null)
    for fd in $lst; do
      local txt
      txt=$($rd "$p/fdinfo/$fd" 2>/dev/null | grep '^drm-' )
      [ -n "$txt" ] || continue
      { echo "## pid=$pid uid=$uid comm=$comm fd=$fd"; echo "$txt"; } >> "$d/drm_fdinfo"
    done
  done

  # Per-process counters (stat, io) for later comparison.
  : > "$d/proc_pids"
  for p in /proc/[0-9]*; do
    local pid=${p#/proc/}
    local st io
    st=$(cat "$p/stat" 2>/dev/null) || continue
    if [ -n "$s" ]; then io=$($s cat "$p/io" 2>/dev/null | awk '/^(read_bytes|write_bytes):/{sub(":","",$1); printf "%s=%s ",$1,$2}');
    else io=$(cat "$p/io" 2>/dev/null | awk '/^(read_bytes|write_bytes):/{sub(":","",$1); printf "%s=%s ",$1,$2}'); fi
    local rss; rss=$(awk '/^VmRSS:/{print $2}' "$p/status" 2>/dev/null)
    local uid; uid=$(awk '/^Uid:/{print $2}' "$p/status" 2>/dev/null)
    printf '%s\tuid=%s\trss_kb=%s\t%s\t%s\n' "$pid" "$uid" "$rss" "$io" "$st" >> "$d/proc_pids"
  done
}

run_cli() { # run_cli <outfile>
  if [ -n "$CLI" ]; then
    "$CLI" > "$1" 2> "$1.err" || echo "overlook-cli failed" >> "$1.err"
  else
    echo "overlook-cli not found" > "$1.err"
  fi
}

# ---------------------------------------------------------------- system info
{
  echo "date: $(date -Is)"
  echo "uname: $(uname -srmo)"
  echo "kernel: $(uname -r)"
  echo "hostname: $(hostname 2>/dev/null)"
  echo "user: $(id -un) uid=$(id -u)"
  echo "cli: ${CLI:-none}"
  [ -n "$CLI" ] && echo "cli_version: $($CLI --version 2>/dev/null || echo n/a)"
  echo "sudo_collection: $([ -n "$SUDO" ] && echo yes || echo no)"
  echo "anonymized: $ANON"
  echo "perf_event_paranoid: $(cat /proc/sys/kernel/perf_event_paranoid 2>/dev/null)"
  echo "--- lspci VGA/Display/3D ---"
  lspci -nnk 2>/dev/null | grep -A3 -iE 'vga|3d|display'
  echo "--- cpu ---"
  grep -m1 'model name' /proc/cpuinfo
  echo "cpus: $(nproc)"
  echo "--- block devices ---"
  lsblk -d -o NAME,MODEL,SIZE,ROTA,TRAN 2>/dev/null
} > "$RAW/system_info.txt" 2>&1

for c in /sys/devices/system/cpu/cpu[0-9]*; do
  f="$c/cpufreq/scaling_cur_freq"
  [ -r "$f" ] && echo "$(basename "$c") $(cat "$f")"
done > "$RAW/cpu_scaling_cur_freq_khz" 2>/dev/null

# ---------------------------------------------------------------- timed part
# Each overlook-cli run takes two internal samples about 1 s apart and prints
# the second one, so its rates describe roughly the last second of the run.
# Raw counters are therefore taken right before and right after each CLI run:
#   a1 -> overlook-1 -> b1 -> pause -> a2 -> overlook-2 -> b2
# compare.py uses a2..b2 (and a1..b1) as the reference window.
echo "collecting (pause ${INTERVAL}s) ..." >&2

TOOLS="$RAW/tools"
mkdir -p "$TOOLS"
(
  have sensors && sensors -j > "$TOOLS/sensors.json" 2>&1
  have free && free -b > "$TOOLS/free.txt" 2>&1
  have ip && ip -s -j link > "$TOOLS/ip_link_1.json" 2>&1
  have iostat && iostat -dxk 1 3 > "$TOOLS/iostat.txt" 2>&1
  have top && top -b -n 2 -d 1 -w 200 > "$TOOLS/top.txt" 2>&1
  have ip && ip -s -j link > "$TOOLS/ip_link_2.json" 2>&1
  if have intel_gpu_top; then timeout 8 intel_gpu_top -J -s 1000 -o "$TOOLS/intel_gpu_top.json" >/dev/null 2>&1 || echo "intel_gpu_top failed (needs root/CAP_PERFMON?)" > "$TOOLS/intel_gpu_top.err"; fi
  if have qmassa; then timeout 6 qmassa > "$TOOLS/qmassa.txt" 2>&1; fi
  if have nvtop; then timeout 6 nvtop -s > "$TOOLS/nvtop.txt" 2>&1; fi
) &
TOOLS_PID=$!

sample_raw "$RAW/a1" ""
run_cli "$OUT/overlook-1.json"
sample_raw "$RAW/b1" ""
sleep "$INTERVAL"
sample_raw "$RAW/a2" ""
run_cli "$OUT/overlook-2.json"
sample_raw "$RAW/b2" ""

if [ -n "$SUDO" ]; then
  sample_raw "$RAW/t3_sudo" "$SUDO"
fi
wait "$TOOLS_PID" 2>/dev/null

# ---------------------------------------------------------------- compare
if have python3; then
  python3 "$SCRIPT_DIR/compare.py" "$OUT" > "$OUT/compare.txt" 2>&1 || echo "compare failed" >> "$OUT/compare.txt"
else
  echo "python3 not available, compare.txt skipped" > "$OUT/compare.txt"
fi

# ---------------------------------------------------------------- anonymise
if [ "$ANON" = 1 ] && have python3; then
  python3 "$SCRIPT_DIR/anonymize.py" "$OUT" || echo "anonymize failed" >&2
elif [ "$ANON" = 1 ]; then
  echo "python3 missing: output NOT anonymised, do not share it" >&2
fi

# tarball for easy sharing
tar -C "$(dirname "$OUT")" -czf "$OUT.tar.gz" "$(basename "$OUT")" 2>/dev/null
echo "done: $OUT (archive: $OUT.tar.gz)" >&2
