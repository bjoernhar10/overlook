//! Performance devices derived from a Snapshot for the sidebar and detail view.

use tm_core::{DiskKind, EngineClass, GpuVendor, NetKind, Snapshot};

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
    pub help: Option<String>,
    pub value: String,
    pub spark: Vec<Option<f64>>,
    pub spark_scale: Scale,
    pub color: Rgb,
}

#[derive(Clone)]
pub struct Graph {
    pub title: String,
    pub tooltip: Option<String>,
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

/// Per-engine GPU utilization row bound from `GpuStats.engines`.
#[derive(Clone, Debug, PartialEq)]
pub struct EngineRow {
    pub label: String,
    pub pct: f32,
}

#[derive(Clone)]
pub struct Detail {
    pub title: String,
    pub subtitle: String,
    /// Prominent live metric shown in the detail header.
    pub headline: String,
    pub main: Graph,
    pub secondary: Vec<Graph>,
    /// Per-thread mini graphs (CPU only).
    pub cores: Vec<Vec<Option<f64>>>,
    /// Per-engine utilization breakdown (GPU only, when reported).
    pub engines: Vec<EngineRow>,
    pub facts: Vec<Fact>,
}

fn pct_label(v: f64) -> String {
    format!("{}%", format::decimal(v, 0))
}

fn disk_rate_label(v: f64) -> String {
    format::disk_rate_axis(v)
}

fn net_rate_label(v: f64) -> String {
    format::net_rate_axis(v)
}

fn bytes_label(v: f64) -> String {
    format::bytes_axis(v)
}

fn rpm_label(v: f64) -> String {
    format!("{} RPM", format::decimal(v, 0))
}

fn series(label: &str, color: Rgb, values: Vec<Option<f64>>, fill: bool) -> graph::Series {
    graph::Series {
        label: label.to_owned(),
        color,
        values,
        fill,
    }
}

fn opt_f32(v: Option<f32>) -> Option<f64> {
    v.filter(|x| x.is_finite()).map(f64::from)
}

fn disk_kind(k: DiskKind) -> &'static str {
    match k {
        DiskKind::Nvme => "NVMe",
        DiskKind::Sata => "SATA",
        DiskKind::Usb => "USB",
        DiskKind::Other => "Disk",
    }
}

fn net_kind(k: NetKind) -> &'static str {
    match k {
        NetKind::Wired => "Ethernet",
        NetKind::Wifi => "Wi-Fi",
        NetKind::Tailscale => "Tailscale",
        NetKind::Vpn => "VPN",
        NetKind::Other => "Network",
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

fn engine_class_label(c: &EngineClass) -> String {
    match c {
        EngineClass::Render => "Render".into(),
        EngineClass::Compute => "Compute".into(),
        EngineClass::Copy => "Copy".into(),
        EngineClass::Video => "Video".into(),
        EngineClass::VideoEnhance => "Video enhance".into(),
        EngineClass::Other(s) => s.clone(),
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

fn combine_opt_sum(a: &[Option<f64>], b: &[Option<f64>]) -> Vec<Option<f64>> {
    a.iter()
        .zip(b.iter())
        .map(|(x, y)| match (x, y) {
            (Some(x), Some(y)) => Some(x + y),
            (Some(x), None) | (None, Some(x)) => Some(*x),
            (None, None) => None,
        })
        .collect()
}

fn opt_sum_u64(a: Option<u64>, b: Option<u64>) -> Option<u64> {
    match (a, b) {
        (Some(x), Some(y)) => Some(x.saturating_add(y)),
        (Some(x), None) | (None, Some(x)) => Some(x),
        (None, None) => None,
    }
}

fn opt_disk_rate(v: Option<u64>) -> String {
    v.map_or_else(|| NA.to_owned(), format::disk_rate)
}

fn opt_net_rate(v: Option<u64>) -> String {
    v.map_or_else(|| NA.to_owned(), format::net_rate)
}

/// Records all snapshot metrics into the 60-second history store.
/// `None` values are pushed as `None` so graphs skip missing samples cleanly.
pub fn record(h: &mut HistoryStore, s: &Snapshot) {
    h.push(&s.cpu.id, "total", opt_f32(s.cpu.total_pct));
    for (i, c) in s.cpu.per_core_pct.iter().enumerate() {
        h.push(&s.cpu.id, &format!("core{i}"), opt_f32(*c));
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
        h.push(&d.id, "busy", opt_f32(d.busy_pct));
        h.push(&d.id, "read", d.read_bps.map(|v| v as f64));
        h.push(&d.id, "write", d.write_bps.map(|v| v as f64));
    }
    for n in &s.nets {
        // Network rates are stored in bits/s (backend reports bytes/s).
        h.push(&n.id, "rx", n.rx_bps.map(|v| v.saturating_mul(8) as f64));
        h.push(&n.id, "tx", n.tx_bps.map(|v| v.saturating_mul(8) as f64));
    }
    for g in &s.gpus {
        h.push(&g.id, "util", opt_f32(g.util_pct));
        h.push(&g.id, "enc", opt_f32(g.enc_pct));
        h.push(&g.id, "dec", opt_f32(g.dec_pct));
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

/// Devices in sidebar order.
pub fn devices(s: &Snapshot, h: &HistoryStore) -> Vec<Device> {
    let mut out = Vec::new();
    out.push(Device {
        id: s.cpu.id.clone(),

        help: None,
        kind: DeviceKind::Cpu,
        title: "CPU".into(),
        subtitle: short_cpu(&s.cpu.model),
        value: format::opt_percent_whole(s.cpu.total_pct),
        spark: h.values(&s.cpu.id, "total"),
        spark_scale: Scale::Fixed(100.0),
        color: graph::BLUE,
    });
    let mem_pct = if s.mem.total_bytes > 0 {
        Some((s.mem.used_bytes as f64 / s.mem.total_bytes as f64 * 100.0) as f32)
    } else {
        None
    };
    out.push(Device {
        id: s.mem.id.clone(),

        help: None,
        kind: DeviceKind::Mem,
        title: "Memory".into(),
        subtitle: if s.mem.total_bytes > 0 {
            format!(
                "{} of {}",
                format::bytes(s.mem.used_bytes),
                format::bytes(s.mem.total_bytes)
            )
        } else {
            NA.into()
        },
        value: format::opt_percent_whole(mem_pct),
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
            title: format!("Disk {}", d.name),
            subtitle: d.model.clone(),
            help: None,
            value: format::opt_percent_whole(d.busy_pct),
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
        let rx = h.values(&n.id, "rx");
        let tx = h.values(&n.id, "tx");
        let total = opt_sum_u64(n.rx_bps, n.tx_bps);
        out.push(Device {
            id: n.id.clone(),
            kind: DeviceKind::Net,
            title: n.iface.clone(),
            subtitle: net_kind(n.kind).to_owned(),
            help: Some(format!(
                "Receive {} · Send {}",
                opt_net_rate(n.rx_bps),
                opt_net_rate(n.tx_bps)
            )),
            value: opt_net_rate(total),
            spark: combine_opt_sum(&rx, &tx),
            spark_scale: Scale::Auto { floor: 100_000.0 },
            color,
        });
    }
    for g in &s.gpus {
        out.push(Device {
            id: g.id.clone(),
            kind: DeviceKind::Gpu,
            title: "GPU".into(),
            subtitle: g.name.clone(),
            help: None,
            value: format::opt_percent_whole(g.util_pct),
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
            subtitle: "Fan".into(),
            help: None,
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

/// Detail view for a selected device; `None` if the device disappeared.
pub fn detail(s: &Snapshot, h: &HistoryStore, id: &str) -> Option<Detail> {
    if s.cpu.id == id {
        let cores = (0..s.cpu.per_core_pct.len())
            .map(|i| h.values(id, &format!("core{i}")))
            .collect();
        let util = format::opt_percent_detail(s.cpu.total_pct);
        return Some(Detail {
            title: "CPU".into(),
            subtitle: s.cpu.model.clone(),
            headline: util.clone(),
            main: Graph {
                title: "Utilization".into(),
                tooltip: None,
                legend: vec![],
                series: vec![series("Total", graph::BLUE, h.values(id, "total"), true)],
                scale: Scale::Fixed(100.0),
                y_label: pct_label,
            },
            secondary: vec![],
            cores,
            engines: vec![],
            facts: vec![
                fact("Utilization", util),
                fact("Clock", format::freq(s.cpu.freq_mhz)),
                fact("Temperature", format::temp(s.cpu.temp_c)),
                fact("Cores", s.cpu.cores.to_string()),
                fact("Threads", s.cpu.threads.to_string()),
            ],
        });
    }
    if s.mem.id == id {
        let mem_pct = if s.mem.total_bytes > 0 {
            Some((s.mem.used_bytes as f64 / s.mem.total_bytes as f64 * 100.0) as f32)
        } else {
            None
        };
        let swap_text = if s.mem.swap_total_bytes > 0 {
            format!(
                "{} of {}",
                format::bytes(s.mem.swap_used_bytes),
                format::bytes(s.mem.swap_total_bytes)
            )
        } else {
            NA.to_owned()
        };
        return Some(Detail {
            title: "Memory".into(),
            subtitle: if s.mem.total_bytes > 0 {
                format!("{} installed", format::bytes(s.mem.total_bytes))
            } else {
                NA.into()
            },
            headline: format::opt_percent_detail(mem_pct),
            main: Graph {
                title: "Usage".into(),
                tooltip: None,
                legend: vec![],
                series: vec![series("Used", graph::MAUVE, h.values(id, "used"), true)],
                scale: Scale::Fixed(100.0),
                y_label: pct_label,
            },
            secondary: vec![Graph {
                title: "Swap".into(),
                tooltip: None,
                legend: vec![],
                series: vec![series("Swap", graph::PINK, h.values(id, "swap"), true)],
                scale: Scale::Fixed(100.0),
                y_label: pct_label,
            }],
            cores: vec![],
            engines: vec![],
            facts: vec![
                fact("Used", format::bytes(s.mem.used_bytes)),
                fact("Available", format::bytes(s.mem.available_bytes)),
                fact("Total", format::bytes(s.mem.total_bytes)),
                fact("Usage", format::opt_percent_detail(mem_pct)),
                fact("Swap", swap_text),
            ],
        });
    }
    if let Some(d) = s.disks.iter().find(|d| d.id == id) {
        let color = if d.kind == DiskKind::Nvme {
            graph::PEACH
        } else {
            graph::YELLOW
        };
        let active = format::opt_percent_detail(d.busy_pct);
        return Some(Detail {
            title: format!("Disk {}", d.name),
            subtitle: format!("{} · {}", disk_kind(d.kind), d.model),
            headline: active.clone(),
            main: Graph {
                title: "Active time".into(),
                tooltip: None,
                legend: vec![],
                series: vec![series("Active", color, h.values(id, "busy"), true)],
                scale: Scale::Fixed(100.0),
                y_label: pct_label,
            },
            secondary: vec![Graph {
                title: "Throughput".into(),
                tooltip: None,
                legend: vec![("Read".into(), color), ("Write".into(), graph::LAVENDER)],
                series: vec![
                    series("Read", color, h.values(id, "read"), true),
                    series("Write", graph::LAVENDER, h.values(id, "write"), false),
                ],
                scale: Scale::Auto { floor: 1_000_000.0 },
                y_label: disk_rate_label,
            }],
            cores: vec![],
            engines: vec![],
            facts: vec![
                fact("Read", opt_disk_rate(d.read_bps)),
                fact("Write", opt_disk_rate(d.write_bps)),
                fact("Active time", active),
                fact("Temperature", format::temp(d.temp_c)),
                fact("Capacity", format::opt_bytes(d.capacity_bytes)),
                fact("Type", disk_kind(d.kind).into()),
            ],
        });
    }
    if let Some(n) = s.nets.iter().find(|n| n.id == id) {
        let color = if n.kind == NetKind::Tailscale {
            graph::SAPPHIRE
        } else {
            graph::TEAL
        };
        let total = opt_sum_u64(n.rx_bps, n.tx_bps);
        return Some(Detail {
            title: n.iface.clone(),
            subtitle: net_kind(n.kind).into(),
            headline: opt_net_rate(total),
            main: Graph {
                title: "Throughput".into(),
                tooltip: None,
                legend: vec![("Receive".into(), color), ("Send".into(), graph::PINK)],
                series: vec![
                    series("Receive", color, h.values(id, "rx"), true),
                    series("Send", graph::PINK, h.values(id, "tx"), false),
                ],
                scale: Scale::Auto { floor: 100_000.0 },
                y_label: net_rate_label,
            },
            secondary: vec![],
            cores: vec![],
            engines: vec![],
            facts: vec![
                fact("Receive", opt_net_rate(n.rx_bps)),
                fact("Send", opt_net_rate(n.tx_bps)),
                fact("IPv4", n.ipv4.clone().unwrap_or_else(|| NA.into())),
                fact("Type", net_kind(n.kind).into()),
            ],
        });
    }
    if let Some(g) = s.gpus.iter().find(|g| g.id == id) {
        let vram = match (g.vram_used_bytes, g.vram_total_bytes) {
            (Some(u), Some(t)) => format!("{} of {}", format::bytes(u), format::bytes(t)),
            (Some(u), None) => format!("{} / {NA}", format::bytes(u)),
            (None, _) => NA.into(),
        };
        let vram_graph = if g.vram_total_bytes.is_some() {
            Graph {
                title: "VRAM".into(),
                tooltip: None,
                legend: vec![],
                series: vec![series("VRAM", graph::MAUVE, h.values(id, "vram"), true)],
                scale: Scale::Fixed(100.0),
                y_label: pct_label,
            }
        } else {
            Graph {
                title: "VRAM (used)".into(),
                tooltip: None,
                legend: vec![],
                series: vec![series(
                    "VRAM",
                    graph::MAUVE,
                    h.values(id, "vram_used"),
                    true,
                )],
                scale: Scale::AutoBinary {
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
        let util = format::opt_percent_detail(g.util_pct);
        let engines = g
            .engines
            .as_ref()
            .map(|list| {
                list.iter()
                    .map(|e| EngineRow {
                        label: engine_class_label(&e.class),
                        pct: e.util_pct,
                    })
                    .collect()
            })
            .unwrap_or_default();
        return Some(Detail {
            title: "GPU".into(),
            subtitle: g.name.clone(),
            headline: util.clone(),
            main: Graph {
                title: "Utilization".into(),
                tooltip: Some("Utilization of the busiest GPU engine".into()),
                legend: vec![],
                series: vec![series("GPU", graph::GREEN, h.values(id, "util"), true)],
                scale: Scale::Fixed(100.0),
                y_label: pct_label,
            },
            secondary: vec![
                Graph {
                    title: "Video".into(),
                    tooltip: None,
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
            engines,
            facts: vec![
                fact("Utilization", util),
                fact("VRAM", vram),
                fact("Clock", format::freq(g.clock_mhz)),
                fact("Power", format::power(g.power_w)),
                fact("Temperature", format::temp(g.temp_c)),
                fact("Video encode", format::opt_percent_detail(g.enc_pct)),
                fact("Video decode", format::opt_percent_detail(g.dec_pct)),
                fact("Driver", driver),
            ],
        });
    }
    if let Some(fan) = s.fans.iter().find(|f| f.id == id) {
        let speed = format::rpm(fan.rpm);
        return Some(Detail {
            title: fan.label.clone(),
            subtitle: "Fan".into(),
            headline: speed.clone(),
            main: Graph {
                title: "Speed".into(),
                tooltip: None,
                legend: vec![],
                series: vec![series("Speed", graph::LAVENDER, h.values(id, "rpm"), true)],
                scale: Scale::Auto { floor: 2000.0 },
                y_label: rpm_label,
            },
            secondary: vec![],
            cores: vec![],
            engines: vec![],
            facts: vec![fact("Speed", speed)],
        });
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use tm_core::{mock_snapshot, EngineUtil};

    #[test]
    fn memory_zero_total_renders_na_in_sidebar_and_detail() {
        let mut s = mock_snapshot();
        s.mem.total_bytes = 0;
        s.mem.used_bytes = 0;
        s.mem.swap_total_bytes = 0;
        s.mem.swap_used_bytes = 0;
        let mut h = HistoryStore::default();
        record(&mut h, &s);
        let list = devices(&s, &h);
        let mem = list.iter().find(|d| d.id == "mem").unwrap();
        assert_eq!(mem.value, "N/A");
        assert_eq!(mem.subtitle, "N/A");
        let det = detail(&s, &h, "mem").unwrap();
        assert_eq!(det.headline, "N/A");
        let swap_fact = det.facts.iter().find(|f| f.label == "Swap").unwrap();
        assert_eq!(swap_fact.value, "N/A");
    }

    #[test]
    fn none_rates_never_render_as_zero_and_leave_graph_gaps() {
        let mut s = mock_snapshot();
        s.cpu.total_pct = None;
        s.cpu.per_core_pct = vec![None, Some(25.0)];
        s.disks[0].busy_pct = None;
        s.disks[0].read_bps = None;
        s.disks[0].write_bps = None;
        s.nets[0].rx_bps = None;
        s.nets[0].tx_bps = None;

        let mut h = HistoryStore::default();
        record(&mut h, &s);
        assert_eq!(h.values("cpu", "total"), vec![None]);
        assert_eq!(h.values("cpu", "core0"), vec![None]);
        assert_eq!(h.values(&s.disks[0].id, "read"), vec![None]);
        assert_eq!(h.values(&s.nets[0].id, "rx"), vec![None]);

        let list = devices(&s, &h);
        assert_eq!(list.iter().find(|d| d.id == "cpu").unwrap().value, "N/A");
        assert_eq!(
            list.iter().find(|d| d.id == s.disks[0].id).unwrap().value,
            "N/A"
        );
        let net = list.iter().find(|d| d.id == s.nets[0].id).unwrap();
        assert_eq!(net.value, "N/A");
        assert_eq!(net.spark, vec![None]);

        let d_det = detail(&s, &h, &s.disks[0].id).unwrap();
        assert_eq!(d_det.headline, "N/A");
        assert_eq!(
            d_det
                .facts
                .iter()
                .find(|f| f.label == "Read")
                .unwrap()
                .value,
            "N/A"
        );
    }

    #[test]
    fn network_history_and_display_use_bits_per_second() {
        let mut s = mock_snapshot();
        s.nets[0].rx_bps = Some(125_000); // 1.0 Mbit/s
        s.nets[0].tx_bps = Some(250_000); // 2.0 Mbit/s
        let mut h = HistoryStore::default();
        record(&mut h, &s);
        assert_eq!(h.values(&s.nets[0].id, "rx"), vec![Some(1_000_000.0)]);
        assert_eq!(h.values(&s.nets[0].id, "tx"), vec![Some(2_000_000.0)]);
        let list = devices(&s, &h);
        let net = list.iter().find(|d| d.id == s.nets[0].id).unwrap();
        assert_eq!(net.value, "3.0 Mbit/s");
        assert_eq!(net.subtitle, "Ethernet");
        let det = detail(&s, &h, &s.nets[0].id).unwrap();
        assert_eq!(det.facts[0].value, "1.0 Mbit/s");
        assert_eq!(det.facts[1].value, "2.0 Mbit/s");
        assert_eq!(
            net.help.as_deref(),
            Some("Receive 1.0 Mbit/s · Send 2.0 Mbit/s")
        );
    }

    #[test]
    fn gpu_engines_and_none_vs_zero_are_bound() {
        let mut s = mock_snapshot();
        s.gpus[0].util_pct = None;
        s.gpus[0].engines = Some(vec![
            EngineUtil {
                class: EngineClass::Render,
                util_pct: 42.5,
            },
            EngineUtil {
                class: EngineClass::VideoEnhance,
                util_pct: 12.0,
            },
        ]);
        let mut h = HistoryStore::default();
        record(&mut h, &s);
        let det = detail(&s, &h, &s.gpus[0].id).unwrap();
        assert_eq!(det.headline, "N/A");
        assert_eq!(det.engines.len(), 2);
        assert_eq!(det.engines[0].label, "Render");
        assert_eq!(det.engines[1].label, "Video enhance");

        s.gpus[0].util_pct = Some(0.0);
        record(&mut h, &s);
        let list = devices(&s, &h);
        let gpu = list.iter().find(|d| d.kind == DeviceKind::Gpu).unwrap();
        assert_eq!(gpu.value, "0%");
        assert_eq!(detail(&s, &h, &s.gpus[0].id).unwrap().headline, "0.0%");
    }

    #[test]
    fn sidebar_uses_whole_percentages_and_detail_uses_one_decimal() {
        let mut s = mock_snapshot();
        s.cpu.total_pct = Some(14.6);
        let mut h = HistoryStore::default();
        record(&mut h, &s);
        let list = devices(&s, &h);
        let cpu = list.iter().find(|d| d.id == "cpu").unwrap();
        assert_eq!(cpu.value, "15%");
        let det = detail(&s, &h, "cpu").unwrap();
        assert_eq!(det.headline, "14.6%");
    }
}
