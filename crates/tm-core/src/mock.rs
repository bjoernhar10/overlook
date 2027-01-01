//! Deterministische Beispieldaten für die Entwicklung ohne echte Hardwareabfragen.

use crate::model::*;

const KIB: u64 = 1024;
const MIB: u64 = 1024 * KIB;
const GIB: u64 = 1024 * MIB;

/// Baut einen festen Beispiel-Snapshot für einen Beispiel-PC (Ryzen 7 5700X, 32 GB, Arc B580).
pub fn mock_snapshot() -> Snapshot {
    let per_core_pct: Vec<f32> = vec![
        18.0, 12.5, 24.0, 8.0, 31.5, 6.5, 14.0, 9.0, 22.0, 11.0, 7.5, 16.0, 5.0, 13.5, 20.0, 10.0,
    ];
    let total_pct = per_core_pct.iter().sum::<f32>() / per_core_pct.len() as f32;

    Snapshot {
        ts_ms: 1_798_750_000_000,
        cpu: CpuStats {
            id: "cpu".into(),
            model: "AMD Ryzen 7 5700X 8-Core Processor".into(),
            total_pct: Some(total_pct),
            per_core_pct: per_core_pct.into_iter().map(Some).collect(),
            freq_mhz: Some(4250),
            temp_c: Some(52.5),
            cores: 8,
            threads: 16,
        },
        mem: MemStats {
            id: "mem".into(),
            used_bytes: GIB * 197 / 10,
            total_bytes: GIB * 313 / 10,
            available_bytes: GIB * 313 / 10 - GIB * 197 / 10,
            swap_used_bytes: 640 * MIB,
            swap_total_bytes: 8 * GIB,
        },
        disks: vec![
            disk("nvme0n1", "Intenso SSD", DiskKind::Nvme, 2_000_398_934_016).with(
                4 * MIB + 320 * KIB,
                850 * KIB,
                6.0,
                Some(41.0),
            ),
            disk("sda", "CT500MX500SSD1", DiskKind::Sata, 500_107_862_016).with(
                120 * KIB,
                48 * KIB,
                1.5,
                Some(32.0),
            ),
            disk(
                "sdb",
                "MTFDDAK1T0TBN-1AR1ZABYY",
                DiskKind::Sata,
                1_000_204_886_016,
            )
            .with(960 * KIB, 0, 2.0, Some(34.0)),
            disk(
                "sdc",
                "INTEL SSDSC2KW512G8",
                DiskKind::Sata,
                512_110_190_592,
            )
            .with(0, 64 * KIB, 0.5, Some(31.0)),
            disk("sdd", "Samsung SSD 840", DiskKind::Sata, 250_059_350_016).with(0, 0, 0.0, None),
        ],
        nets: vec![
            NetStats {
                id: "net:enp4s0".into(),
                iface: "enp4s0".into(),
                kind: NetKind::Wired,
                rx_bps: Some(2 * MIB + 180 * KIB),
                tx_bps: Some(145 * KIB),
                ipv4: Some("192.0.2.10".into()),
            },
            NetStats {
                id: "net:tailscale0".into(),
                iface: "tailscale0".into(),
                kind: NetKind::Tailscale,
                rx_bps: Some(36 * KIB),
                tx_bps: Some(18 * KIB),
                ipv4: Some("198.51.100.7".into()),
            },
        ],
        gpus: vec![GpuStats {
            id: "gpu:0000:03:00.0".into(),
            name: "Battlemage G21 (Arc B580)".into(),
            vendor: GpuVendor::Intel,
            driver: Some("xe".into()),
            util_pct: Some(1.0),
            vram_used_bytes: Some(GIB * 103 / 10),
            vram_total_bytes: Some(12 * GIB),
            clock_mhz: Some(1200),
            power_w: Some(36.8),
            temp_c: Some(59.0),
            enc_pct: None,
            dec_pct: None,
            engines: None,
            mem_clock_mhz: None,
            gtt_used_bytes: None,
            gtt_total_bytes: None,
            fan_rpm: None,
            fan_pct: None,
            suspended: false,
        }],
        fans: vec![FanStats {
            id: "fan:hwmon2/fan1".into(),
            label: "GPU Fan".into(),
            rpm: Some(0),
        }],
        processes: mock_processes(),
    }
}

impl DiskStats {
    fn with(mut self, read_bps: u64, write_bps: u64, busy_pct: f32, temp_c: Option<f32>) -> Self {
        self.read_bps = Some(read_bps);
        self.write_bps = Some(write_bps);
        self.busy_pct = Some(busy_pct);
        self.temp_c = temp_c;
        self
    }
}

fn disk(name: &str, model: &str, kind: DiskKind, capacity: u64) -> DiskStats {
    DiskStats {
        id: format!("disk:{name}"),
        name: name.into(),
        model: model.into(),
        kind,
        read_bps: Some(0),
        write_bps: Some(0),
        busy_pct: Some(0.0),
        temp_c: None,
        capacity_bytes: Some(capacity),
    }
}

struct P {
    pid: i32,
    ppid: i32,
    name: &'static str,
    cmdline: &'static str,
    user: &'static str,
    app: Option<&'static str>,
    cpu: f32,
    mem_mib: u64,
}

fn proc(p: P) -> ProcInfo {
    ProcInfo {
        pid: p.pid,
        ppid: p.ppid,
        name: p.name.into(),
        cmdline: p.cmdline.into(),
        user: Some(p.user.into()),
        app_id: p.app.map(str::to_owned),
        cpu_pct: Some(p.cpu),
        mem_bytes: p.mem_mib * MIB,
        swap_bytes: 0,
        disk_bps: Some(0),
        gpu_pct: None,
        gpu_mem_bytes: None,
    }
}

fn mock_processes() -> Vec<ProcInfo> {
    let mut v = vec![
        proc(P { pid: 1, ppid: 0, name: "systemd", cmdline: "/usr/lib/systemd/systemd --switched-root --system --deserialize=52", user: "root", app: None, cpu: 0.1, mem_mib: 18 }),
        proc(P { pid: 612, ppid: 1, name: "NetworkManager", cmdline: "/usr/bin/NetworkManager --no-daemon", user: "root", app: None, cpu: 0.1, mem_mib: 24 }),
        proc(P { pid: 648, ppid: 1, name: "tailscaled", cmdline: "/usr/bin/tailscaled --state=/var/lib/tailscale/tailscaled.state --socket=/run/tailscale/tailscaled.sock", user: "root", app: None, cpu: 0.3, mem_mib: 46 }),
        proc(P { pid: 702, ppid: 1, name: "upowerd", cmdline: "/usr/lib/upowerd", user: "root", app: None, cpu: 0.0, mem_mib: 9 }),
        proc(P { pid: 534, ppid: 1, name: "avahi-daemon", cmdline: "avahi-daemon: running [host.local]", user: "avahi", app: None, cpu: 0.0, mem_mib: 5 }),
        proc(P { pid: 715, ppid: 1, name: "polkitd", cmdline: "/usr/lib/polkit-1/polkitd --no-debug", user: "polkitd", app: None, cpu: 0.0, mem_mib: 21 }),
        proc(P { pid: 1204, ppid: 1, name: "systemd", cmdline: "/usr/lib/systemd/systemd --user", user: "user", app: None, cpu: 0.1, mem_mib: 16 }),
        proc(P { pid: 2310, ppid: 1204, name: "Helium Browser", cmdline: "/usr/bin/helium", user: "user", app: Some("helium"), cpu: 2.4, mem_mib: 1240 }),
        proc(P { pid: 2368, ppid: 2310, name: "Helium Browser", cmdline: "/opt/helium/helium --type=renderer --renderer-client-id=7", user: "user", app: Some("helium"), cpu: 1.8, mem_mib: 732 }),
        proc(P { pid: 2480, ppid: 1204, name: "Mission Center", cmdline: "/usr/bin/missioncenter", user: "user", app: Some("io.missioncenter.MissionCenter"), cpu: 0.9, mem_mib: 118 }),
        proc(P { pid: 3102, ppid: 1204, name: "Lunar Client", cmdline: "/home/user/.lunarclient/jre/bin/java -Xmx4096M -jar /home/user/.lunarclient/offline/multiver/lunar.jar", user: "user", app: Some("lunarclient"), cpu: 5.6, mem_mib: 3480 }),
        proc(P { pid: 2640, ppid: 1204, name: "Discord", cmdline: "/usr/bin/Discord", user: "user", app: Some("discord"), cpu: 1.2, mem_mib: 486 }),
        proc(P { pid: 2780, ppid: 1204, name: "Steam", cmdline: "/home/user/.local/share/Steam/ubuntu12_32/steam", user: "user", app: Some("steam"), cpu: 0.8, mem_mib: 392 }),
        proc(P { pid: 2890, ppid: 1204, name: "Konsole", cmdline: "/usr/bin/konsole", user: "user", app: Some("org.kde.konsole"), cpu: 0.2, mem_mib: 96 }),
        proc(P { pid: 2897, ppid: 2890, name: "bash", cmdline: "bash", user: "user", app: Some("org.kde.konsole"), cpu: 0.0, mem_mib: 6 }),
        proc(P { pid: 2950, ppid: 1204, name: "Dolphin", cmdline: "/usr/bin/dolphin", user: "user", app: Some("org.kde.dolphin"), cpu: 0.1, mem_mib: 132 }),
    ];

    for p in &mut v {
        let (swap, disk, gpu, vram): (u64, u64, Option<f32>, Option<u64>) = match p.pid {
            2310 => (64, 320, Some(0.3), Some(820)),
            2368 => (128, 0, Some(0.2), Some(310)),
            2480 => (0, 0, Some(0.1), Some(64)),
            3102 => (0, 2100, Some(0.3), Some(6200)),
            2640 => (96, 12, Some(0.1), Some(280)),
            2780 => (180, 1800, None, Some(160)),
            2890 => (0, 0, None, Some(32)),
            2950 => (0, 84, None, Some(40)),
            _ => (0, 0, None, None),
        };
        p.swap_bytes = swap * MIB;
        p.disk_bps = Some(disk * KIB);
        p.gpu_pct = gpu;
        p.gpu_mem_bytes = vram.map(|m| m * MIB);
    }
    v
}

/// Beispieldienste für den angegebenen Bereich.
pub fn mock_services(scope: ServiceScope) -> Vec<ServiceInfo> {
    fn running(name: &str, description: &str, pid: i32, mem_mib: u64) -> ServiceInfo {
        ServiceInfo {
            name: name.into(),
            description: description.into(),
            active_state: "active".into(),
            sub_state: "running".into(),
            unit_file_state: "enabled".into(),
            pid: Some(pid),
            mem_bytes: Some(mem_mib * MIB),
            kind: UnitKind::from_name(name),
        }
    }
    fn idle(name: &str, description: &str, active: &str, file_state: &str) -> ServiceInfo {
        ServiceInfo {
            name: name.into(),
            description: description.into(),
            active_state: active.into(),
            sub_state: if active == "failed" { "failed" } else { "dead" }.into(),
            unit_file_state: file_state.into(),
            pid: None,
            mem_bytes: None,
            kind: UnitKind::from_name(name),
        }
    }

    match scope {
        ServiceScope::System => vec![
            running("NetworkManager.service", "Network Manager", 612, 24),
            running("avahi-daemon.service", "Avahi mDNS/DNS-SD Stack", 534, 5),
            running("polkit.service", "Authorization Manager", 715, 21),
            running("tailscaled.service", "Tailscale node agent", 648, 46),
            running("upower.service", "Daemon for power management", 702, 9),
            idle(
                "smartd.service",
                "Self Monitoring and Reporting Technology",
                "failed",
                "enabled",
            ),
            idle(
                "bluetooth.service",
                "Bluetooth service",
                "inactive",
                "disabled",
            ),
        ],
        ServiceScope::User => vec![
            running("pipewire.service", "PipeWire Multimedia Service", 1230, 14),
            running(
                "plasma-kwin_wayland.service",
                "KDE KWin Wayland Compositor",
                1260,
                310,
            ),
            idle(
                "syncthing.service",
                "Syncthing - Open Source Continuous File Synchronization",
                "inactive",
                "disabled",
            ),
        ],
    }
}

/// Beispieldienste sowie Sockets und Timer, sortiert nach Name.
pub fn mock_units(scope: ServiceScope) -> Vec<ServiceInfo> {
    fn unit(
        name: &str,
        description: &str,
        active: &str,
        sub: &str,
        file_state: &str,
    ) -> ServiceInfo {
        ServiceInfo {
            name: name.into(),
            description: description.into(),
            active_state: active.into(),
            sub_state: sub.into(),
            unit_file_state: file_state.into(),
            pid: None,
            mem_bytes: None,
            kind: UnitKind::from_name(name),
        }
    }

    let mut units = mock_services(scope);
    match scope {
        ServiceScope::System => units.extend([
            unit(
                "cups.socket",
                "CUPS Scheduler",
                "active",
                "listening",
                "enabled",
            ),
            unit(
                "dbus.socket",
                "D-Bus System Message Bus Socket",
                "active",
                "listening",
                "static",
            ),
            unit(
                "fstrim.timer",
                "Discard unused filesystem blocks once a week",
                "active",
                "waiting",
                "enabled",
            ),
            unit(
                "logrotate.timer",
                "Daily rotation of log files",
                "inactive",
                "dead",
                "disabled",
            ),
        ]),
        ServiceScope::User => units.extend([
            unit(
                "pipewire.socket",
                "PipeWire Multimedia System Sockets",
                "active",
                "listening",
                "enabled",
            ),
            unit(
                "backup.timer",
                "Daily backup",
                "active",
                "waiting",
                "enabled",
            ),
        ]),
    }
    units.sort_by(|a, b| a.name.cmp(&b.name));
    units
}
