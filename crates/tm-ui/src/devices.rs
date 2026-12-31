//! Geräte der Leistungsansicht: aus einem Snapshot abgeleitete Beschreibung
//! für Seitenleiste und Detailansicht.

use tm_core::{DiskKind, GpuVendor, NetKind, Snapshot};

use crate::format::{self, NA};
use crate::graph::{self, Rgb, Scale};
use crate::history::HistoryStore;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceKind {
    Cpu,
    Mem,
    Disk,
    Net,
    Gpu,
    Fan,
}

#[derive(Clone, Debug)]
pub struct Device {
    pub id: String,
    #[allow(dead_code)]
    pub kind: DeviceKind,
    pub title: String,
    pub subtitle: String,
    pub value: String,
    pub spark: Vec<Option<f64>>,
    pub spark_scale: Scale,
    pub color: Rgb,
}

#[derive(Clone)]
pub struct Graph {
    pub title: String,
    pub legend: Vec<(String, Rgb)>,
    pub series: Vec<graph::Series>,
    pub scale: Scale,
    pub y_label: fn(f64) -> String,
}

#[derive(Clone, Debug)]
pub struct Fact {
    pub label: String,
    pub value: String,
}

#[derive(Clone)]
pub struct Detail {
    pub title: String,
    pub subtitle: String,
    pub main: Graph,
    pub secondary: Vec<Graph>,
    /// Kleine Graphen je logischem Thread (nur CPU).
    pub cores: Vec<Vec<Option<f64>>>,
    pub facts: Vec<Fact>,
}

fn pct_label(v: f64) -> String {
    format!("{} %", format::decimal(v, 0))
}

fn series(label: &str, color: Rgb, values: Vec<Option<f64>>, fill: bool) -> graph::Series {
    graph::Series {
        label: label.to_owned(),
        color,
        values,
        fill,
    }
}

fn f(v: f32) -> Option<f64> {
    Some(f64::from(v))
}

fn disk_kind(k: DiskKind) -> &'static str {
    match k {
        DiskKind::Nvme => "NVMe",
        DiskKind::Sata => "SATA",
        DiskKind::Usb => "USB",
        DiskKind::Other => "Laufwerk",
    }
}

fn net_kind(k: NetKind) -> &'static str {
    match k {
        NetKind::Wired => "Ethernet",
        NetKind::Wifi => "WLAN",
        NetKind::Tailscale => "Tailscale",
        NetKind::Vpn => "VPN",
        NetKind::Other => "Netzwerk",
    }
}

fn vendor(v: GpuVendor) -> &'static str {
    match v {
        GpuVendor::Amd => "AMD",
        GpuVendor::Intel => "Intel",
        GpuVendor::Nvidia => "NVIDIA",
        GpuVendor::Other => "GPU",
    }
}

fn short_cpu(model: &str) -> String {
    model
        .replace(" Processor", "")
        .replace(" 8-Core", "")
        .replace("(R)", "")
        .trim()
        .to_owned()
}

/// Schreibt alle Messwerte eines Snapshots in den Verlauf.
pub fn record(h: &mut HistoryStore, s: &Snapshot) {
    h.push(&s.cpu.id, "total", f(s.cpu.total_pct));
    for (i, c) in s.cpu.per_core_pct.iter().enumerate() {
        h.push(&s.cpu.id, &format!("core{i}"), f(*c));
    }
    let mem_pct = if s.mem.total_bytes > 0 {
        Some(s.mem.used_bytes as f64 / s.mem.total_bytes as f64 * 100.0)
    } else {
        None
    };
    h.push(&s.mem.id, "used", mem_pct);
    let swap_pct = if s.mem.swap_total_bytes > 0 {
        Some(s.mem.swap_used_bytes as f64 / s.mem.swap_total_bytes as f64 * 100.0)
    } else {
        None
    };
    h.push(&s.mem.id, "swap", swap_pct);
    for d in &s.disks {
        h.push(&d.id, "busy", f(d.busy_pct));
        h.push(&d.id, "read", Some(d.read_bps as f64));
        h.push(&d.id, "write", Some(d.write_bps as f64));
    }
    for n in &s.nets {
        h.push(&n.id, "rx", Some(n.rx_bps as f64));
        h.push(&n.id, "tx", Some(n.tx_bps as f64));
    }
    for g in &s.gpus {
        h.push(&g.id, "util", g.util_pct.map(f64::from));
        h.push(&g.id, "enc", g.enc_pct.map(f64::from));
        h.push(&g.id, "dec", g.dec_pct.map(f64::from));
        let vram = match (g.vram_used_bytes, g.vram_total_bytes) {
            (Some(u), Some(t)) if t > 0 => Some(u as f64 / t as f64 * 100.0),
            _ => None,
        };
        h.push(&g.id, "vram", vram);
        h.push(&g.id, "vram_used", g.vram_used_bytes.map(|u| u as f64));
    }
    for fan in &s.fans {
        h.push(&fan.id, "rpm", fan.rpm.map(f64::from));
    }
}

/// Geräte in Sidebar-Reihenfolge.
pub fn devices(s: &Snapshot, h: &HistoryStore) -> Vec<Device> {
    let mut out = Vec::new();
    out.push(Device {
        id: s.cpu.id.clone(),
        kind: DeviceKind::Cpu,
        title: "CPU".into(),
        subtitle: short_cpu(&s.cpu.model),
        value: format::percent(s.cpu.total_pct),
        spark: h.values(&s.cpu.id, "total"),
        spark_scale: Scale::Fixed(100.0),
        color: graph::BLUE,
    });
    let mem_pct = if s.mem.total_bytes > 0 {
        s.mem.used_bytes as f64 / s.mem.total_bytes as f64 * 100.0
    } else {
        0.0
    };
    out.push(Device {
        id: s.mem.id.clone(),
        kind: DeviceKind::Mem,
        title: "Arbeitsspeicher".into(),
        subtitle: format!(
            "{} von {}",
            format::bytes(s.mem.used_bytes),
            format::bytes(s.mem.total_bytes)
        ),
        value: format::percent(mem_pct as f32),
        spark: h.values(&s.mem.id, "used"),
        spark_scale: Scale::Fixed(100.0),
        color: graph::MAUVE,
    });
    for d in &s.disks {
        let color = if d.kind == DiskKind::Nvme {
            graph::PEACH
        } else {
            graph::YELLOW
        };
        out.push(Device {
            id: d.id.clone(),
            kind: DeviceKind::Disk,
            title: format!("Datenträger {}", d.name),
            subtitle: format!("{} · {}", disk_kind(d.kind), d.model),
            value: format::percent(d.busy_pct),
            spark: h.values(&d.id, "busy"),
            spark_scale: Scale::Fixed(100.0),
            color,
        });
    }
    for n in &s.nets {
        let color = if n.kind == NetKind::Tailscale {
            graph::SAPPHIRE
        } else {
            graph::TEAL
        };
        out.push(Device {
            id: n.id.clone(),
            kind: DeviceKind::Net,
            title: n.iface.clone(),
            subtitle: format!(
                "{} · ↓ {} ↑ {}",
                net_kind(n.kind),
                format::rate(n.rx_bps),
                format::rate(n.tx_bps)
            ),
            value: format::rate(n.rx_bps + n.tx_bps),
            spark: h
                .values(&n.id, "rx")
                .iter()
                .zip(h.values(&n.id, "tx"))
                .map(|(a, b)| Some(a.unwrap_or(0.0) + b.unwrap_or(0.0)))
                .collect(),
            spark_scale: Scale::Auto {
                floor: 64.0 * 1024.0,
            },
            color,
        });
    }
    for g in &s.gpus {
        out.push(Device {
            id: g.id.clone(),
            kind: DeviceKind::Gpu,
            title: "GPU".into(),
            subtitle: g.name.clone(),
            value: format::opt_percent(g.util_pct),
            spark: h.values(&g.id, "util"),
            spark_scale: Scale::Fixed(100.0),
            color: graph::GREEN,
        });
    }
    for fan in &s.fans {
        out.push(Device {
            id: fan.id.clone(),
            kind: DeviceKind::Fan,
            title: fan.label.clone(),
            subtitle: "Lüfter".into(),
            value: format::rpm(fan.rpm),
            spark: h.values(&fan.id, "rpm"),
            spark_scale: Scale::Auto { floor: 2000.0 },
            color: graph::LAVENDER,
        });
    }
    out
}

fn fact(label: &str, value: String) -> Fact {
    Fact {
        label: label.to_owned(),
        value,
    }
}

fn rate_label(v: f64) -> String {
    format::rate_axis(v)
}

fn bytes_label(v: f64) -> String {
    format::rate_axis(v)
}

fn rpm_label(v: f64) -> String {
    format::decimal(v, 0)
}

/// Detailansicht für ein Gerät; `None`, wenn das Gerät verschwunden ist.
pub fn detail(s: &Snapshot, h: &HistoryStore, id: &str) -> Option<Detail> {
    if s.cpu.id == id {
        let cores = (0..s.cpu.per_core_pct.len())
            .map(|i| h.values(id, &format!("core{i}")))
            .collect();
        return Some(Detail {
            title: "CPU".into(),
            subtitle: s.cpu.model.clone(),
            main: Graph {
                title: "Auslastung".into(),
                legend: vec![],
                series: vec![series("Gesamt", graph::BLUE, h.values(id, "total"), true)],
                scale: Scale::Fixed(100.0),
                y_label: pct_label,
            },
            secondary: vec![],
            cores,
            facts: vec![
                fact("Auslastung", format::percent(s.cpu.total_pct)),
                fact("Takt", format::freq(s.cpu.freq_mhz)),
                fact("Temperatur", format::temp(s.cpu.temp_c)),
                fact("Kerne", s.cpu.cores.to_string()),
                fact("Threads", s.cpu.threads.to_string()),
            ],
        });
    }
    if s.mem.id == id {
        let pct = |used: u64, total: u64| {
            if total > 0 {
                format::percent((used as f64 / total as f64 * 100.0) as f32)
            } else {
                NA.to_owned()
            }
        };
        return Some(Detail {
            title: "Arbeitsspeicher".into(),
            subtitle: format!("{} installiert", format::bytes(s.mem.total_bytes)),
            main: Graph {
                title: "Belegung".into(),
                legend: vec![],
                series: vec![series("Belegt", graph::MAUVE, h.values(id, "used"), true)],
                scale: Scale::Fixed(100.0),
                y_label: pct_label,
            },
            secondary: vec![Graph {
                title: "Swap".into(),
                legend: vec![],
                series: vec![series("Swap", graph::PINK, h.values(id, "swap"), true)],
                scale: Scale::Fixed(100.0),
                y_label: pct_label,
            }],
            cores: vec![],
            facts: vec![
                fact("Belegt", format::bytes(s.mem.used_bytes)),
                fact("Verfügbar", format::bytes(s.mem.available_bytes)),
                fact("Gesamt", format::bytes(s.mem.total_bytes)),
                fact("Auslastung", pct(s.mem.used_bytes, s.mem.total_bytes)),
                fact(
                    "Swap",
                    format!(
                        "{} von {}",
                        format::bytes(s.mem.swap_used_bytes),
                        format::bytes(s.mem.swap_total_bytes)
                    ),
                ),
            ],
        });
    }
    if let Some(d) = s.disks.iter().find(|d| d.id == id) {
        let color = if d.kind == DiskKind::Nvme {
            graph::PEACH
        } else {
            graph::YELLOW
        };
        return Some(Detail {
            title: format!("Datenträger {}", d.name),
            subtitle: format!("{} · {}", disk_kind(d.kind), d.model),
            main: Graph {
                title: "Aktivzeit".into(),
                legend: vec![],
                series: vec![series("Aktiv", color, h.values(id, "busy"), true)],
                scale: Scale::Fixed(100.0),
                y_label: pct_label,
            },
            secondary: vec![Graph {
                title: "Übertragung".into(),
                legend: vec![
                    ("Lesen".into(), color),
                    ("Schreiben".into(), graph::LAVENDER),
                ],
                series: vec![
                    series("Lesen", color, h.values(id, "read"), true),
                    series("Schreiben", graph::LAVENDER, h.values(id, "write"), false),
                ],
                scale: Scale::Auto {
                    floor: 1024.0 * 1024.0,
                },
                y_label: rate_label,
            }],
            cores: vec![],
            facts: vec![
                fact("Lesen", format::rate(d.read_bps)),
                fact("Schreiben", format::rate(d.write_bps)),
                fact("Aktivzeit", format::percent(d.busy_pct)),
                fact("Temperatur", format::temp(d.temp_c)),
                fact("Kapazität", format::opt_bytes(d.capacity_bytes)),
                fact("Typ", disk_kind(d.kind).into()),
            ],
        });
    }
    if let Some(n) = s.nets.iter().find(|n| n.id == id) {
        let color = if n.kind == NetKind::Tailscale {
            graph::SAPPHIRE
        } else {
            graph::TEAL
        };
        return Some(Detail {
            title: n.iface.clone(),
            subtitle: net_kind(n.kind).into(),
            main: Graph {
                title: "Durchsatz".into(),
                legend: vec![("Empfangen".into(), color), ("Senden".into(), graph::PINK)],
                series: vec![
                    series("Empfangen", color, h.values(id, "rx"), true),
                    series("Senden", graph::PINK, h.values(id, "tx"), false),
                ],
                scale: Scale::Auto {
                    floor: 64.0 * 1024.0,
                },
                y_label: rate_label,
            },
            secondary: vec![],
            cores: vec![],
            facts: vec![
                fact("Empfangen", format::rate(n.rx_bps)),
                fact("Senden", format::rate(n.tx_bps)),
                fact("IPv4", n.ipv4.clone().unwrap_or_else(|| NA.into())),
                fact("Typ", net_kind(n.kind).into()),
            ],
        });
    }
    if let Some(g) = s.gpus.iter().find(|g| g.id == id) {
        // Ohne bekannten Gesamtspeicher (z. B. Arc B580) nur den belegten Teil zeigen.
        let vram = match (g.vram_used_bytes, g.vram_total_bytes) {
            (Some(u), Some(t)) => format!("{} von {}", format::bytes(u), format::bytes(t)),
            (Some(u), None) => format!("{} / {NA}", format::bytes(u)),
            (None, _) => NA.into(),
        };
        let vram_graph = if g.vram_total_bytes.is_some() {
            Graph {
                title: "VRAM".into(),
                legend: vec![],
                series: vec![series("VRAM", graph::MAUVE, h.values(id, "vram"), true)],
                scale: Scale::Fixed(100.0),
                y_label: pct_label,
            }
        } else {
            Graph {
                title: "VRAM (belegt)".into(),
                legend: vec![],
                series: vec![series(
                    "VRAM",
                    graph::MAUVE,
                    h.values(id, "vram_used"),
                    true,
                )],
                scale: Scale::Auto {
                    floor: 1024.0 * 1024.0 * 1024.0,
                },
                y_label: bytes_label,
            }
        };
        let driver = g
            .driver
            .clone()
            .map(|d| format!("{} · {}", vendor(g.vendor), d))
            .unwrap_or_else(|| vendor(g.vendor).into());
        return Some(Detail {
            title: "GPU".into(),
            subtitle: g.name.clone(),
            main: Graph {
                title: "Auslastung".into(),
                legend: vec![],
                series: vec![series("GPU", graph::GREEN, h.values(id, "util"), true)],
                scale: Scale::Fixed(100.0),
                y_label: pct_label,
            },
            secondary: vec![
                Graph {
                    title: "Video".into(),
                    legend: vec![
                        ("Encode".into(), graph::GREEN),
                        ("Decode".into(), graph::TEAL),
                    ],
                    series: vec![
                        series("Encode", graph::GREEN, h.values(id, "enc"), false),
                        series("Decode", graph::TEAL, h.values(id, "dec"), false),
                    ],
                    scale: Scale::Fixed(100.0),
                    y_label: pct_label,
                },
                vram_graph,
            ],
            cores: vec![],
            facts: vec![
                fact("Auslastung", format::opt_percent(g.util_pct)),
                fact("VRAM", vram),
                fact("Takt", format::freq(g.clock_mhz)),
                fact("Leistung", format::power(g.power_w)),
                fact("Temperatur", format::temp(g.temp_c)),
                fact("Video-Encode", format::opt_percent(g.enc_pct)),
                fact("Video-Decode", format::opt_percent(g.dec_pct)),
                fact("Treiber", driver),
            ],
        });
    }
    if let Some(fan) = s.fans.iter().find(|f| f.id == id) {
        return Some(Detail {
            title: fan.label.clone(),
            subtitle: "Lüfter".into(),
            main: Graph {
                title: "Drehzahl".into(),
                legend: vec![],
                series: vec![series(
                    "Drehzahl",
                    graph::LAVENDER,
                    h.values(id, "rpm"),
                    true,
                )],
                scale: Scale::Auto { floor: 2000.0 },
                y_label: rpm_label,
            },
            secondary: vec![],
            cores: vec![],
            facts: vec![fact("Drehzahl", format::rpm(fan.rpm))],
        });
    }
    None
}
