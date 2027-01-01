#!/usr/bin/env python3
"""Put Overlook values next to values computed from raw kernel counters.

Usage: compare.py OUTDIR   (prints the comparison to stdout)
"""
import json
import os
import re
import sys

out = sys.argv[1]
raw = os.path.join(out, "raw")


def rd(path):
    try:
        with open(path, encoding="utf-8", errors="replace") as f:
            return f.read()
    except OSError:
        return ""


def load_json(path):
    try:
        with open(path, encoding="utf-8") as f:
            return json.load(f)
    except Exception:
        return None


def t_of(sample):
    try:
        return float(rd(os.path.join(raw, sample, "time_epoch")).strip())
    except ValueError:
        return None


def fmt(v, nd=1):
    if v is None:
        return "n/a"
    if isinstance(v, float):
        return f"{v:.{nd}f}"
    return str(v)


rows = []


def row(metric, overlook, ref, note=""):
    rows.append((metric, fmt(overlook), fmt(ref), note))


s1, s2 = load_json(os.path.join(out, "overlook-1.json")), load_json(os.path.join(out, "overlook-2.json"))
snap = s2 or s1
t1, t2 = t_of("a2"), t_of("b2")
dt = (t2 - t1) if (t1 and t2 and t2 > t1) else None

print("Overlook metrics audit - comparison")
print(f"reference window: {fmt(dt, 3)} s (raw/a2 before overlook-2 to raw/b2 after it)")
if s1 and s2:
    print(f"time between overlook-1 and overlook-2: {(s2["ts_ms"] - s1["ts_ms"]) / 1000:.3f} s")
print("Note: the raw window and the Overlook windows are close but not identical; compare orders of magnitude and trends.")
print()

if snap is None:
    print("No overlook snapshot could be read (see overlook-*.json.err).")

# ------------------------------------------------------------------ CPU
def parse_stat(txt):
    total, cores = None, {}
    for line in txt.splitlines():
        p = line.split()
        if not p or not p[0].startswith("cpu"):
            continue
        vals = [int(x) for x in p[1:9]]  # user..steal, guest excluded (already in user)
        idle = vals[3] + (vals[4] if len(vals) > 4 else 0)
        rec = (idle, sum(vals))
        if p[0] == "cpu":
            total = rec
        else:
            cores[p[0]] = rec
    return total, cores


if dt:
    a, ac = parse_stat(rd(os.path.join(raw, "a2", "proc_stat")))
    b, bc = parse_stat(rd(os.path.join(raw, "b2", "proc_stat")))
    if a and b and b[1] > a[1]:
        ref = 100.0 * (1 - (b[0] - a[0]) / (b[1] - a[1]))
        row("CPU total %", snap and snap["cpu"]["total_pct"], ref, "/proc/stat delta, idle+iowait")
    diffs = []
    for k in sorted(ac, key=lambda x: int(x[3:])):
        if k in bc and bc[k][1] > ac[k][1]:
            diffs.append(100.0 * (1 - (bc[k][0] - ac[k][0]) / (bc[k][1] - ac[k][1])))
    if snap and diffs:
        pc = snap["cpu"]["per_core_pct"]
        row("CPU per-thread % (mean)", sum(pc) / len(pc) if pc else None,
            sum(diffs) / len(diffs), f"{len(pc)} vs {len(diffs)} threads")

freqs = [int(l.split()[1]) for l in rd(os.path.join(raw, "cpu_scaling_cur_freq_khz")).splitlines() if len(l.split()) == 2]
if freqs:
    row("CPU freq MHz", snap and snap["cpu"]["freq_mhz"], sum(freqs) / len(freqs) / 1000, "mean scaling_cur_freq")

# hwmon temps
def hwmon(sample):
    res = []
    for line in rd(os.path.join(raw, sample, "hwmon")).splitlines():
        m = re.match(r"(\S+) (\S+) (\S+) \[(.*?)\] (\S+)", line)
        if m:
            res.append(m.groups())
    return res


h2 = hwmon("b2")
for h, chip, base, label, val in h2:
    if chip in ("k10temp", "zenpower", "coretemp") and base.startswith("temp"):
        if label in ("Tctl", "Tdie", "") or label.startswith("Package"):
            row(f"CPU temp C ({chip} {label or base})", snap and snap["cpu"]["temp_c"], int(val) / 1000)

# ------------------------------------------------------------------ memory
mi = {}
for line in rd(os.path.join(raw, "b2", "proc_meminfo")).splitlines():
    k, _, v = line.partition(":")
    try:
        mi[k.strip()] = int(v.split()[0]) * 1024
    except (IndexError, ValueError):
        pass
if snap and mi:
    m = snap["mem"]
    row("RAM total MiB", m["total_bytes"] / 2**20, mi.get("MemTotal", 0) / 2**20)
    row("RAM used MiB", m["used_bytes"] / 2**20, (mi.get("MemTotal", 0) - mi.get("MemAvailable", 0)) / 2**20, "Total - Available")
    row("RAM available MiB", m["available_bytes"] / 2**20, mi.get("MemAvailable", 0) / 2**20)
    row("Swap used MiB", m["swap_used_bytes"] / 2**20, (mi.get("SwapTotal", 0) - mi.get("SwapFree", 0)) / 2**20)
    ft = rd(os.path.join(raw, "tools", "free.txt")).splitlines()
    for l in ft:
        if l.startswith("Mem:"):
            p = l.split()
            row("RAM used MiB (free 'used')", m["used_bytes"] / 2**20, int(p[2]) / 2**20, "free: used = total - free - buffers - cache")

# ------------------------------------------------------------------ disks
def diskstats(sample):
    res = {}
    for line in rd(os.path.join(raw, sample, "proc_diskstats")).splitlines():
        p = line.split()
        if len(p) >= 13:
            res[p[2]] = (int(p[5]), int(p[9]), int(p[12]))
    return res


if snap and dt:
    d1, d2 = diskstats("a2"), diskstats("b2")
    for d in snap["disks"]:
        n = d["name"]
        if n in d1 and n in d2:
            r = (d2[n][0] - d1[n][0]) * 512 / dt / 2**20
            w = (d2[n][1] - d1[n][1]) * 512 / dt / 2**20
            busy = (d2[n][2] - d1[n][2]) / (dt * 1000) * 100
            row(f"Disk {n} read MiB/s", d["read_bps"] / 2**20, r)
            row(f"Disk {n} write MiB/s", d["write_bps"] / 2**20, w)
            row(f"Disk {n} busy %", d["busy_pct"], min(busy, 100.0), "io_ticks delta / interval")
    extra = sorted(set(d2) - {d["name"] for d in snap["disks"]})
    print("diskstats devices not shown by Overlook:", ", ".join(extra) or "none")

# ------------------------------------------------------------------ net
def netstat(sample):
    res = {}
    for line in rd(os.path.join(raw, sample, "net_statistics")).splitlines():
        p = line.split()
        if len(p) == 3:
            res.setdefault(p[0], {})[p[1]] = int(p[2])
    return res


if snap and dt:
    n1, n2 = netstat("a2"), netstat("b2")
    for n in snap["nets"]:
        i = n["iface"]
        if i in n1 and i in n2:
            rx = (n2[i].get("rx_bytes", 0) - n1[i].get("rx_bytes", 0)) / dt
            tx = (n2[i].get("tx_bytes", 0) - n1[i].get("tx_bytes", 0)) / dt
            row(f"Net {i} rx KiB/s", n["rx_bps"] / 1024, rx / 1024, "bytes/s")
            row(f"Net {i} tx KiB/s", n["tx_bps"] / 1024, tx / 1024, "bytes/s")

# ------------------------------------------------------------------ fans
if snap:
    fans = {(h, base): (chip, label, val) for h, chip, base, label, val in h2 if base.startswith("fan")}
    for f in snap["fans"]:
        row(f"Fan {f['id']} ({f['label']}) rpm", f["rpm"], None, "see raw hwmon listing below")
    for (h, base), (chip, label, val) in sorted(fans.items()):
        rows.append((f"  hwmon {h} {chip} {base} [{label}]", "", val, "raw rpm"))

# ------------------------------------------------------------------ GPU
def drm_sysfs(sample):
    return rd(os.path.join(raw, sample, "drm_sysfs"))


def idle_map(sample):
    res = {}
    card = None
    for line in drm_sysfs(sample).splitlines():
        if line.startswith("== "):
            card = line[3:].split()[0]
        m = re.match(r"\s+(\S*idle_residency_ms|\S*rc6_residency_ms) = (\d+)", line)
        if m and card:
            res[(card, m.group(1))] = int(m.group(2))
    return res


if snap:
    i1, i2 = idle_map("a2"), idle_map("b2")
    gpus = snap["gpus"]
    for g in gpus:
        row(f"GPU {g['name']} util %", g["util_pct"], None, f"driver={g.get('driver')}")
        row(f"GPU {g['name']} VRAM used MiB", None if g["vram_used_bytes"] is None else g["vram_used_bytes"] / 2**20, None)
        row(f"GPU {g['name']} VRAM total MiB", None if g["vram_total_bytes"] is None else g["vram_total_bytes"] / 2**20, None)
        row(f"GPU {g['name']} clock MHz", g["clock_mhz"], None)
        row(f"GPU {g['name']} power W", g["power_w"], None)
        row(f"GPU {g['name']} temp C", g["temp_c"], None)
    if dt:
        for k in sorted(i2):
            if k in i1:
                busy = 100.0 * (1 - (i2[k] - i1[k]) / (dt * 1000))
                rows.append((f"  GT idle-residency busy % {k[0]} {k[1]}", "", fmt(max(0.0, min(100.0, busy))),
                             "1 - idle_delta / wall_delta (device-wide, all engines)"))
    for h, chip, base, label, val in h2:
        if chip in ("xe", "i915", "amdgpu"):
            unit = {"temp": "mC", "power": "uW", "energy": "uJ", "freq": "Hz", "fan": "rpm", "in": "mV"}.get(re.sub(r"\d", "", base), "")
            rows.append((f"  GPU hwmon {chip} {base} [{label}]", "", f"{val} {unit}", "raw"))
    for line in drm_sysfs("b2").splitlines():
        if re.search(r"act_freq|gpu_busy_percent|mem_info_vram", line):
            rows.append(("  GPU sysfs" + line.rstrip(), "", "", "raw"))

# ------------------------------------------------------------------ DRM fdinfo
def fdinfo(sample):
    clients = {}
    cur = None
    for line in rd(os.path.join(raw, sample, "drm_fdinfo")).splitlines():
        if line.startswith("## "):
            cur = dict(re.findall(r"(\w+)=(\S*)", line))
            cur["kv"] = {}
        elif cur is not None and ":" in line:
            k, v = line.split(":", 1)
            cur["kv"][k.strip()] = v.strip()
    # rebuild properly
    clients = []
    cur = None
    for line in rd(os.path.join(raw, sample, "drm_fdinfo")).splitlines():
        if line.startswith("## "):
            cur = dict(re.findall(r"(\w+)=(\S*)", line))
            cur["kv"] = {}
            clients.append(cur)
        elif cur is not None and ":" in line:
            k, v = line.split(":", 1)
            cur["kv"][k.strip()] = v.strip()
    return clients


def client_table(sample):
    seen = {}
    for c in fdinfo(sample):
        kv = c["kv"]
        key = (kv.get("drm-driver"), kv.get("drm-pdev"), kv.get("drm-client-id"))
        seen.setdefault(key, c)
    return seen


print()
for s in ("b2", "t3_sudo"):
    if not os.path.isdir(os.path.join(raw, s)):
        continue
    cl = client_table(s)
    drivers = {}
    for (drv, pdev, cid), c in cl.items():
        drivers[drv] = drivers.get(drv, 0) + 1
    keys = set()
    for c in cl.values():
        keys.update(k for k in c["kv"] if k.startswith(("drm-engine-", "drm-cycles-")))
    print(f"DRM clients readable in raw/{s}: {len(cl)} unique {drivers or ''}")
    print("  engine/cycle keys present:", ", ".join(sorted(keys)) or "none")
    owners = {}
    for c in cl.values():
        owners[c.get("uid")] = owners.get(c.get("uid"), 0) + 1
    print("  clients per uid:", owners or "none")

if dt:
    a, b = client_table("a2"), client_table("b2")
    per_class = {}
    for key, cb in b.items():
        ca = a.get(key)
        if not ca:
            continue
        for k, v in cb["kv"].items():
            m = re.match(r"drm-cycles-(\w+)", k)
            if m:
                cls = m.group(1)
                tot = cb["kv"].get(f"drm-total-cycles-{cls}")
                tota = ca["kv"].get(f"drm-total-cycles-{cls}")
                if tot and tota and k in ca["kv"]:
                    dc = int(v) - int(ca["kv"][k])
                    dtot = int(tot) - int(tota)
                    cap = int(cb["kv"].get(f"drm-engine-capacity-{cls}", "1"))
                    if dtot > 0:
                        per_class.setdefault(cls, [0.0, cap])
                        per_class[cls][0] += dc / dtot / max(cap, 1) * 100
    if per_class:
        print("  xe fdinfo busy % per engine class (sum over readable clients, / capacity):")
        for cls, (pct, cap) in sorted(per_class.items()):
            print(f"    {cls}: {pct:.1f} % (capacity {cap})")
        print(f"    busiest class: {max(v[0] for v in per_class.values()):.1f} %")

# ------------------------------------------------------------------ processes
if snap and dt:
    def pids(sample):
        res = {}
        for line in rd(os.path.join(raw, sample, "proc_pids")).splitlines():
            parts = line.split("\t")
            if len(parts) < 5:
                continue
            pid = parts[0]
            st = parts[4]
            rp = st.rfind(")")
            f = st[rp + 2:].split()
            try:
                ticks = int(f[11]) + int(f[12])
                start = f[19]
            except (IndexError, ValueError):
                continue
            io = dict(x.split("=") for x in parts[3].split() if "=" in x)
            res[pid] = (ticks, start, io)
        return res

    p1, p2 = pids("a2"), pids("b2")
    a, _ = parse_stat(rd(os.path.join(raw, "a2", "proc_stat")))
    b, _ = parse_stat(rd(os.path.join(raw, "b2", "proc_stat")))
    total_d = (b[1] - a[1]) if a and b else 0
    ncpu = os.cpu_count() or 1
    procs = sorted(snap["processes"], key=lambda p: -p["cpu_pct"])[:10]
    print()
    print("Top processes by Overlook cpu_pct (cpu_pct is share of all CPUs: 100 % = all threads)")
    print(f"  {'pid':>7} {'name':<20} {'ov_cpu%':>8} {'ref_cpu%':>9} {'ref*ncpu':>9} {'ov_mem MiB':>10} {'rss MiB':>8} {'ov_disk KiB/s':>13} {'ref io KiB/s':>12} {'gpu%':>6}")
    ov2 = {str(p["pid"]): p for p in (s2 or snap)["processes"]}
    for p in procs:
        pid = str(p["pid"])
        ref = refn = io_ref = None
        if pid in p1 and pid in p2 and p1[pid][1] == p2[pid][1] and total_d > 0:
            ref = 100.0 * (p2[pid][0] - p1[pid][0]) / total_d
            refn = ref * ncpu
            ia, ib = p1[pid][2], p2[pid][2]
            if ia and ib:
                io_ref = ((int(ib.get("read_bytes", 0)) - int(ia.get("read_bytes", 0))) +
                          (int(ib.get("write_bytes", 0)) - int(ia.get("write_bytes", 0)))) / dt / 1024
        rss = None
        for line in rd(os.path.join(raw, "b2", "proc_pids")).splitlines():
            if line.startswith(pid + "\t"):
                m = re.search(r"rss_kb=(\d+)", line)
                rss = int(m.group(1)) / 1024 if m else None
                break
        print(f"  {pid:>7} {p['name'][:20]:<20} {p['cpu_pct']:>8.1f} {fmt(ref):>9} {fmt(refn):>9} "
              f"{p['mem_bytes'] / 2**20:>10.1f} {fmt(rss):>8} {p['disk_bps'] / 1024:>13.1f} {fmt(io_ref):>12} {fmt(p['gpu_pct']):>6}")
    print("  ref_cpu% = share of all CPUs (top in Irix-off mode); ref*ncpu = top/htop default scale (100 % = one thread)")

print()
print(f"{'metric':<48} {'overlook':>14} {'reference':>14}  note")
for m, o, r, n in rows:
    print(f"{m:<48} {o:>14} {r:>14}  {n}")

print()
print("--- GPU sysfs (raw/b2) ---")
print(drm_sysfs("b2").rstrip() or "(no DRM card found)")
print("--- PMU devices ---")
print(rd(os.path.join(raw, "pmu_devices")).rstrip())
