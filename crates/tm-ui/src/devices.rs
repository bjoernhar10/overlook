//! Performance devices derived from a Snapshot for the sidebar and detail view.

use tm_core::{DiskKind, EngineClass, GpuVendor, HistorySample, NetKind, Snapshot};

use crate::format::{self, UnitPrefs, NA};
use crate::graph::{self, Rgb, Scale};
use crate::history::{self, HistoryStore};
use crate::settings::{GraphWindow, MemUnit, NetUnit, ThemeKind, UpdateInterval};
use crate::theme;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceKind {
    Cpu,
    Mem,
    Disk,
    Net,
    Gpu,
    Fan,
}

#[derive(Clone, Copy, Debug)]
pub struct ViewOpts {
    pub theme: ThemeKind,
    pub window: GraphWindow,
    pub interval: UpdateInterval,
    pub units: UnitPrefs,
    pub sparklines: bool,
}

impl Default for ViewOpts {
    fn default() -> Self {
        Self {
            theme: ThemeKind::Mocha,
            window: GraphWindow::Min1,
            interval: UpdateInterval::Sec1,
            units: UnitPrefs::default(),
            sparklines: true,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Device {
    pub id: String,
    pub kind: DeviceKind,
    pub title: String,
    pub subtitle: String,
    pub help: Option<String>,
    pub value: String,
    pub spark: Vec<Option<f64>>,
    pub spark_scale: Scale,
    pub spark_capacity: usize,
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
    pub capacity: usize,
    pub x_labels: (&'static str, &'static str),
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
    /// Engine history in the selected window (same time base as the main graph).
    pub values: Vec<Option<f64>>,
    pub capacity: usize,
    pub color: Rgb,
}

#[derive(Clone)]
pub struct Detail {
    pub kind: DeviceKind,
    pub title: String,
    pub subtitle: String,
    /// Prominent live metric shown in the detail header.
    pub headline: String,
    pub main: Graph,
    pub secondary: Vec<Graph>,
    /// Per-thread mini graphs (CPU only).
    pub cores: Vec<Vec<Option<f64>>>,
    pub core_capacity: usize,
    pub core_color: Rgb,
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

fn net_rate_label(unit: NetUnit) -> fn(f64) -> String {
    match unit {
        NetUnit::Bits => format::net_rate_axis_bits,
        NetUnit::Bytes => format::net_rate_axis_bytes,
    }
}

fn bytes_label(unit: MemUnit) -> fn(f64) -> String {
    match unit {
        MemUnit::Iec => format::bytes_axis,
        MemUnit::Si => format::bytes_axis_si,
    }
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

fn opt_net_rate(v: Option<u64>, unit: NetUnit) -> String {
    v.map_or_else(|| NA.to_owned(), |b| format::net_rate_with(b, unit))
}

/// Records all snapshot metrics into the 15-minute history store.
/// Network rates are stored in raw bytes/s so switching bit/byte units works live.
#[cfg(test)]
pub fn record(h: &mut HistoryStore, s: &Snapshot) {
    record_sample(h, &HistorySample::from(s));
}

/// Rebuilds the device history from backend samples.
pub fn load_history(h: &mut HistoryStore, samples: &[HistorySample]) {
    h.load(samples, record_sample);
}

/// Records one backend history sample.
pub fn record_sample(h: &mut HistoryStore, s: &HistorySample) {
    let ts = s.ts_ms;
    h.push_at(&s.cpu.id, "total", ts, opt_f32(s.cpu.total_pct));
    for (i, c) in s.cpu.per_core_pct.iter().enumerate() {
        h.push_at(&s.cpu.id, &format!("core{i}"), ts, opt_f32(*c));
    }
    let mem_pct = if s.mem.total_bytes > 0 {
        Some(s.mem.used_bytes as f64 / s.mem.total_bytes as f64 * 100.0)
    } else {
        None
    };
    h.push_at(&s.mem.id, "used", ts, mem_pct);
    let swap_pct = if s.mem.swap_total_bytes > 0 {
        Some(s.mem.swap_used_bytes as f64 / s.mem.swap_total_bytes as f64 * 100.0)
    } else {
        None
    };
    h.push_at(&s.mem.id, "swap", ts, swap_pct);
    for d in &s.disks {
        h.push_at(&d.id, "busy", ts, opt_f32(d.busy_pct));
        h.push_at(&d.id, "read", ts, d.read_bps.map(|v| v as f64));
        h.push_at(&d.id, "write", ts, d.write_bps.map(|v| v as f64));
    }
    for n in &s.nets {
        h.push_at(&n.id, "rx", ts, n.rx_bps.map(|v| v as f64));
        h.push_at(&n.id, "tx", ts, n.tx_bps.map(|v| v as f64));
    }
    for g in &s.gpus {
        // A runtime-suspended GPU has no telemetry; record gaps, not values.
        if g.suspended {
            for m in ["util", "enc", "dec", "vram", "vram_used"] {
                h.push_at(&g.id, m, ts, None);
            }
            continue;
        }
        h.push_at(&g.id, "util", ts, opt_f32(g.util_pct));
        h.push_at(&g.id, "enc", ts, opt_f32(g.enc_pct));
        h.push_at(&g.id, "dec", ts, opt_f32(g.dec_pct));
        let vram = match (g.vram_used_bytes, g.vram_total_bytes) {
            (Some(u), Some(t)) if t > 0 => Some(u as f64 / t as f64 * 100.0),
            _ => None,
        };
        h.push_at(&g.id, "vram", ts, vram);
        h.push_at(&g.id, "vram_used", ts, g.vram_used_bytes.map(|u| u as f64));
        if let Some(list) = &g.engines {
            for (i, e) in list.iter().enumerate() {
                h.push_at(&g.id, &format!("engine{i}"), ts, opt_f32(Some(e.util_pct)));
            }
        }
    }
    for fan in &s.fans {
        h.push_at(&fan.id, "rpm", ts, fan.rpm.map(f64::from));
    }
}

/// Devices in sidebar order.
pub fn devices(s: &Snapshot, h: &HistoryStore, opts: ViewOpts) -> Vec<Device> {
    let mut out = Vec::new();
    let spark_slots = history::window_capacity(GraphWindow::Min1, opts.interval);
    let spark_of = |id: &str, metric: &str| h.values_window(id, metric, GraphWindow::Min1);
    let net_floor = match opts.units.net {
        NetUnit::Bits => 12_500.0, // 100 Kbit/s
        NetUnit::Bytes => 10_000.0,
    };

    out.push(Device {
        id: s.cpu.id.clone(),
        help: None,
        kind: DeviceKind::Cpu,
        title: "CPU".into(),
        subtitle: short_cpu(&s.cpu.model),
        value: format::opt_percent_whole(s.cpu.total_pct),
        spark: spark_of(&s.cpu.id, "total"),
        spark_scale: Scale::Fixed(100.0),
        spark_capacity: spark_slots,
        color: theme::device_accent(opts.theme, DeviceKind::Cpu),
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
                format::bytes_with(s.mem.used_bytes, opts.units.mem),
                format::bytes_with(s.mem.total_bytes, opts.units.mem)
            )
        } else {
            NA.into()
        },
        value: format::opt_percent_whole(mem_pct),
        spark: spark_of(&s.mem.id, "used"),
        spark_scale: Scale::Fixed(100.0),
        spark_capacity: spark_slots,
        color: theme::device_accent(opts.theme, DeviceKind::Mem),
    });

    for d in &s.disks {
        out.push(Device {
            id: d.id.clone(),
            kind: DeviceKind::Disk,
            title: format!("Disk {}", d.name),
            subtitle: d.model.clone(),
            help: Some(format!("{} · {}", disk_kind(d.kind), d.model)),
            value: format::opt_percent_whole(d.busy_pct),
            spark: spark_of(&d.id, "busy"),
            spark_scale: Scale::Fixed(100.0),
            spark_capacity: spark_slots,
            color: theme::device_accent(opts.theme, DeviceKind::Disk),
        });
    }

    for n in &s.nets {
        let rx = spark_of(&n.id, "rx");
        let tx = spark_of(&n.id, "tx");
        let total = opt_sum_u64(n.rx_bps, n.tx_bps);
        out.push(Device {
            id: n.id.clone(),
            kind: DeviceKind::Net,
            title: n.iface.clone(),
            subtitle: net_kind(n.kind).to_owned(),
            help: Some(format!(
                "Receive {} · Send {}",
                opt_net_rate(n.rx_bps, opts.units.net),
                opt_net_rate(n.tx_bps, opts.units.net)
            )),
            value: opt_net_rate(total, opts.units.net),
            spark: combine_opt_sum(&rx, &tx),
            spark_scale: Scale::Auto { floor: net_floor },
            spark_capacity: spark_slots,
            color: theme::device_accent(opts.theme, DeviceKind::Net),
        });
    }

    for g in &s.gpus {
        out.push(Device {
            id: g.id.clone(),
            kind: DeviceKind::Gpu,
            title: "GPU".into(),
            subtitle: g.name.clone(),
            help: None,
            value: if g.suspended {
                "Suspended".into()
            } else {
                format::opt_percent_whole(g.util_pct)
            },
            spark: spark_of(&g.id, "util"),
            spark_scale: Scale::Fixed(100.0),
            spark_capacity: spark_slots,
            color: theme::device_accent(opts.theme, DeviceKind::Gpu),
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
            spark: spark_of(&fan.id, "rpm"),
            spark_scale: Scale::Auto { floor: 2000.0 },
            spark_capacity: spark_slots,
            color: theme::device_accent(opts.theme, DeviceKind::Fan),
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
pub fn detail(s: &Snapshot, h: &HistoryStore, id: &str, opts: ViewOpts) -> Option<Detail> {
    let pal = theme::palette(opts.theme);
    let slots = history::window_capacity(opts.window, opts.interval);
    let win_of = |metric: &str| h.values_window(id, metric, opts.window);
    let x_labels = opts.window.axis_labels();
    let net_floor = match opts.units.net {
        NetUnit::Bits => 12_500.0,
        NetUnit::Bytes => 10_000.0,
    };

    if s.cpu.id == id {
        let accent = theme::device_accent(opts.theme, DeviceKind::Cpu);
        let cores = (0..s.cpu.per_core_pct.len())
            .map(|i| win_of(&format!("core{i}")))
            .collect();
        let util = format::opt_percent_detail(s.cpu.total_pct);
        return Some(Detail {
            kind: DeviceKind::Cpu,
            title: "CPU".into(),
            subtitle: s.cpu.model.clone(),
            headline: util.clone(),
            main: Graph {
                title: "Utilization".into(),
                tooltip: None,
                legend: vec![],
                series: vec![series("Total", accent, win_of("total"), true)],
                scale: Scale::Fixed(100.0),
                y_label: pct_label,
                capacity: slots,
                x_labels,
            },
            secondary: vec![],
            cores,
            core_capacity: slots,
            core_color: accent,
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
        let accent = theme::device_accent(opts.theme, DeviceKind::Mem);
        let mem_pct = if s.mem.total_bytes > 0 {
            Some((s.mem.used_bytes as f64 / s.mem.total_bytes as f64 * 100.0) as f32)
        } else {
            None
        };
        let swap_text = if s.mem.swap_total_bytes > 0 {
            format!(
                "{} of {}",
                format::bytes_with(s.mem.swap_used_bytes, opts.units.mem),
                format::bytes_with(s.mem.swap_total_bytes, opts.units.mem)
            )
        } else {
            "Not configured".to_owned()
        };
        return Some(Detail {
            kind: DeviceKind::Mem,
            title: "Memory".into(),
            subtitle: if s.mem.total_bytes > 0 {
                format!(
                    "{} installed",
                    format::bytes_with(s.mem.total_bytes, opts.units.mem)
                )
            } else {
                NA.into()
            },
            headline: format::opt_percent_detail(mem_pct),
            main: Graph {
                title: "Usage".into(),
                tooltip: None,
                legend: vec![],
                series: vec![series("Used", accent, win_of("used"), true)],
                scale: Scale::Fixed(100.0),
                y_label: pct_label,
                capacity: slots,
                x_labels,
            },
            secondary: vec![Graph {
                title: "Swap".into(),
                tooltip: None,
                legend: vec![],
                series: vec![series("Swap", pal.net_alt_rgb, win_of("swap"), true)],
                scale: Scale::Fixed(100.0),
                y_label: pct_label,
                capacity: slots,
                x_labels,
            }],
            cores: vec![],
            core_capacity: slots,
            core_color: pal.cpu_rgb,
            engines: vec![],
            facts: vec![
                fact("Used", format::bytes_with(s.mem.used_bytes, opts.units.mem)),
                fact(
                    "Available",
                    format::bytes_with(s.mem.available_bytes, opts.units.mem),
                ),
                fact(
                    "Total",
                    format::bytes_with(s.mem.total_bytes, opts.units.mem),
                ),
                fact("Usage", format::opt_percent_detail(mem_pct)),
                fact("Swap", swap_text),
            ],
        });
    }
    if let Some(d) = s.disks.iter().find(|d| d.id == id) {
        let accent = theme::device_accent(opts.theme, DeviceKind::Disk);
        let active = format::opt_percent_detail(d.busy_pct);
        return Some(Detail {
            kind: DeviceKind::Disk,
            title: format!("Disk {}", d.name),
            subtitle: format!("{} · {}", disk_kind(d.kind), d.model),
            headline: active.clone(),
            main: Graph {
                title: "Active time".into(),
                tooltip: None,
                legend: vec![],
                series: vec![series("Active", accent, win_of("busy"), true)],
                scale: Scale::Fixed(100.0),
                y_label: pct_label,
                capacity: slots,
                x_labels,
            },
            secondary: vec![Graph {
                title: "Throughput".into(),
                tooltip: None,
                legend: vec![("Read".into(), accent), ("Write".into(), pal.disk_alt_rgb)],
                series: vec![
                    series("Read", accent, win_of("read"), true),
                    series("Write", pal.disk_alt_rgb, win_of("write"), false),
                ],
                scale: Scale::Auto { floor: 1_000_000.0 },
                y_label: disk_rate_label,
                capacity: slots,
                x_labels,
            }],
            cores: vec![],
            core_capacity: slots,
            core_color: pal.cpu_rgb,
            engines: vec![],
            facts: vec![
                fact("Read", opt_disk_rate(d.read_bps)),
                fact("Write", opt_disk_rate(d.write_bps)),
                fact("Active time", active),
                fact("Temperature", format::temp(d.temp_c)),
                fact(
                    "Capacity",
                    format::opt_bytes_with(d.capacity_bytes, opts.units.mem),
                ),
                fact("Type", disk_kind(d.kind).into()),
            ],
        });
    }
    if let Some(n) = s.nets.iter().find(|n| n.id == id) {
        let accent = theme::device_accent(opts.theme, DeviceKind::Net);
        let total = opt_sum_u64(n.rx_bps, n.tx_bps);
        return Some(Detail {
            kind: DeviceKind::Net,
            title: n.iface.clone(),
            subtitle: net_kind(n.kind).into(),
            headline: opt_net_rate(total, opts.units.net),
            main: Graph {
                title: "Throughput".into(),
                tooltip: None,
                legend: vec![("Receive".into(), accent), ("Send".into(), pal.net_alt_rgb)],
                series: vec![
                    series("Receive", accent, win_of("rx"), true),
                    series("Send", pal.net_alt_rgb, win_of("tx"), false),
                ],
                scale: Scale::Auto { floor: net_floor },
                y_label: net_rate_label(opts.units.net),
                capacity: slots,
                x_labels,
            },
            secondary: vec![],
            cores: vec![],
            core_capacity: slots,
            core_color: pal.cpu_rgb,
            engines: vec![],
            facts: vec![
                fact("Receive", opt_net_rate(n.rx_bps, opts.units.net)),
                fact("Send", opt_net_rate(n.tx_bps, opts.units.net)),
                fact("IPv4", n.ipv4.clone().unwrap_or_else(|| NA.into())),
                fact("Type", net_kind(n.kind).into()),
            ],
        });
    }
    if let Some(g) = s.gpus.iter().find(|g| g.id == id) {
        let accent = theme::device_accent(opts.theme, DeviceKind::Gpu);
        let vram = match (g.vram_used_bytes, g.vram_total_bytes) {
            (Some(u), Some(t)) => format!(
                "{} of {}",
                format::bytes_with(u, opts.units.mem),
                format::bytes_with(t, opts.units.mem)
            ),
            (Some(u), None) => format!("{} / {NA}", format::bytes_with(u, opts.units.mem)),
            (None, _) => NA.into(),
        };
        let vram_graph = if g.vram_total_bytes.is_some() {
            Graph {
                title: "VRAM".into(),
                tooltip: None,
                legend: vec![],
                series: vec![series("VRAM", pal.mem_rgb, win_of("vram"), true)],
                scale: Scale::Fixed(100.0),
                y_label: pct_label,
                capacity: slots,
                x_labels,
            }
        } else {
            Graph {
                title: "VRAM (used)".into(),
                tooltip: None,
                legend: vec![],
                series: vec![series("VRAM", pal.mem_rgb, win_of("vram_used"), true)],
                scale: Scale::AutoBinary {
                    floor: 1024.0 * 1024.0 * 1024.0,
                },
                y_label: bytes_label(opts.units.mem),
                capacity: slots,
                x_labels,
            }
        };
        let shared = match (g.gtt_used_bytes, g.gtt_total_bytes) {
            (Some(u), Some(t)) => format!(
                "{} of {}",
                format::bytes_with(u, opts.units.mem),
                format::bytes_with(t, opts.units.mem)
            ),
            (Some(u), None) => format::bytes_with(u, opts.units.mem),
            (None, _) => NA.into(),
        };
        let gpu_fan = match (g.fan_rpm, g.fan_pct.filter(|v| v.is_finite())) {
            (Some(r), Some(p)) => format!("{r} RPM · {} %", p.round() as i64),
            (Some(r), None) => format!("{r} RPM"),
            (None, Some(p)) => format!("{} %", p.round() as i64),
            (None, None) => NA.into(),
        };
        let util = if g.suspended {
            "Suspended".to_owned()
        } else {
            format::opt_percent_detail(g.util_pct)
        };
        let driver = g
            .driver
            .clone()
            .map(|d| format!("{} · {}", vendor(g.vendor), d))
            .unwrap_or_else(|| vendor(g.vendor).into());
        let engines = g
            .engines
            .as_ref()
            .map(|list| {
                list.iter()
                    .enumerate()
                    .map(|(i, e)| EngineRow {
                        label: engine_class_label(&e.class),
                        pct: e.util_pct,
                        values: win_of(&format!("engine{i}")),
                        capacity: slots,
                        color: accent,
                    })
                    .collect()
            })
            .unwrap_or_default();
        return Some(Detail {
            kind: DeviceKind::Gpu,
            title: "GPU".into(),
            subtitle: g.name.clone(),
            headline: util.clone(),
            main: Graph {
                title: "Utilization".into(),
                tooltip: Some("Utilization of the busiest GPU engine".into()),
                legend: vec![],
                series: vec![series("GPU", accent, win_of("util"), true)],
                scale: Scale::Fixed(100.0),
                y_label: pct_label,
                capacity: slots,
                x_labels,
            },
            secondary: vec![
                Graph {
                    title: "Video".into(),
                    tooltip: None,
                    legend: vec![
                        ("Encode".into(), accent),
                        ("Decode".into(), pal.gpu_alt_rgb),
                    ],
                    series: vec![
                        series("Encode", accent, win_of("enc"), false),
                        series("Decode", pal.gpu_alt_rgb, win_of("dec"), false),
                    ],
                    scale: Scale::Fixed(100.0),
                    y_label: pct_label,
                    capacity: slots,
                    x_labels,
                },
                vram_graph,
            ],
            cores: vec![],
            core_capacity: slots,
            core_color: pal.cpu_rgb,
            engines,
            facts: {
                let mut f = vec![
                    fact("Utilization", util),
                    fact("VRAM", vram),
                    fact("Clock", format::freq(g.clock_mhz)),
                    fact("Memory clock", format::freq(g.mem_clock_mhz)),
                    fact("Shared memory", shared),
                    fact("Fan", gpu_fan),
                    fact("Power", format::power(g.power_w)),
                    fact("Temperature", format::temp(g.temp_c)),
                    fact("Video encode", format::opt_percent_detail(g.enc_pct)),
                    fact("Video decode", format::opt_percent_detail(g.dec_pct)),
                    fact("Driver", driver),
                ];
                // Optional values the driver never reports are hidden instead of "N/A" (A10).
                if g.enc_pct.is_none() {
                    f.retain(|x| x.label != "Video encode");
                }
                if g.dec_pct.is_none() {
                    f.retain(|x| x.label != "Video decode");
                }
                if g.mem_clock_mhz.is_none() {
                    f.retain(|x| x.label != "Memory clock");
                }
                if g.gtt_used_bytes.is_none() && g.gtt_total_bytes.is_none() {
                    f.retain(|x| x.label != "Shared memory");
                }
                if g.fan_rpm.is_none() && g.fan_pct.is_none() {
                    f.retain(|x| x.label != "Fan");
                }
                f
            },
        });
    }
    if let Some(fan) = s.fans.iter().find(|f| f.id == id) {
        let accent = theme::device_accent(opts.theme, DeviceKind::Fan);
        let speed = format::rpm(fan.rpm);
        return Some(Detail {
            kind: DeviceKind::Fan,
            title: fan.label.clone(),
            subtitle: "Fan".into(),
            headline: speed.clone(),
            main: Graph {
                title: "Speed".into(),
                tooltip: None,
                legend: vec![],
                series: vec![series("Speed", accent, win_of("rpm"), true)],
                scale: Scale::Auto { floor: 2000.0 },
                y_label: rpm_label,
                capacity: slots,
                x_labels,
            },
            secondary: vec![],
            cores: vec![],
            core_capacity: slots,
            core_color: pal.cpu_rgb,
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
        let opts = ViewOpts::default();
        let list = devices(&s, &h, opts);
        let mem = list.iter().find(|d| d.id == "mem").unwrap();
        assert_eq!(mem.value, "N/A");
        assert_eq!(mem.subtitle, "N/A");
        let det = detail(&s, &h, "mem", opts).unwrap();
        assert_eq!(det.headline, "N/A");
        let swap_fact = det.facts.iter().find(|f| f.label == "Swap").unwrap();
        assert_eq!(swap_fact.value, "Not configured");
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

        let opts = ViewOpts::default();
        let list = devices(&s, &h, opts);
        assert_eq!(list.iter().find(|d| d.id == "cpu").unwrap().value, "N/A");
        assert_eq!(
            list.iter().find(|d| d.id == s.disks[0].id).unwrap().value,
            "N/A"
        );
        let net = list.iter().find(|d| d.id == s.nets[0].id).unwrap();
        assert_eq!(net.value, "N/A");
        assert_eq!(net.spark, vec![None]);

        let d_det = detail(&s, &h, &s.disks[0].id, opts).unwrap();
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
    fn network_history_stores_bytes_and_renders_bits_or_bytes_per_prefs() {
        let mut s = mock_snapshot();
        s.nets[0].rx_bps = Some(125_000); // 1.0 Mbit/s or 125 KB/s
        s.nets[0].tx_bps = Some(250_000); // 2.0 Mbit/s or 250 KB/s
        let mut h = HistoryStore::default();
        record(&mut h, &s);
        assert_eq!(h.values(&s.nets[0].id, "rx"), vec![Some(125_000.0)]);
        assert_eq!(h.values(&s.nets[0].id, "tx"), vec![Some(250_000.0)]);

        let bits = ViewOpts::default();
        let net = devices(&s, &h, bits)
            .into_iter()
            .find(|d| d.id == s.nets[0].id)
            .unwrap();
        assert_eq!(net.value, "3.0 Mbit/s");
        assert_eq!(net.subtitle, "Ethernet");
        assert_eq!(
            net.help.as_deref(),
            Some("Receive 1.0 Mbit/s · Send 2.0 Mbit/s")
        );

        let bytes = ViewOpts {
            units: UnitPrefs {
                mem: MemUnit::Iec,
                net: NetUnit::Bytes,
            },
            ..Default::default()
        };
        let det = detail(&s, &h, &s.nets[0].id, bytes).unwrap();
        assert_eq!(det.headline, "375 KB/s");
        assert_eq!(det.facts[0].value, "125 KB/s");
        assert_eq!(det.facts[1].value, "250 KB/s");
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
        let opts = ViewOpts::default();
        let det = detail(&s, &h, &s.gpus[0].id, opts).unwrap();
        assert_eq!(det.headline, "N/A");
        assert_eq!(det.engines.len(), 2);
        assert_eq!(det.engines[0].label, "Render");
        assert_eq!(det.engines[1].label, "Video enhance");

        s.gpus[0].util_pct = Some(0.0);
        record(&mut h, &s);
        let list = devices(&s, &h, opts);
        let gpu = list.iter().find(|d| d.kind == DeviceKind::Gpu).unwrap();
        assert_eq!(gpu.value, "0%");
        assert_eq!(
            detail(&s, &h, &s.gpus[0].id, opts).unwrap().headline,
            "0.0%"
        );
    }

    #[test]
    fn sidebar_uses_whole_percentages_and_detail_uses_one_decimal() {
        let mut s = mock_snapshot();
        s.cpu.total_pct = Some(14.6);
        let mut h = HistoryStore::default();
        record(&mut h, &s);
        let opts = ViewOpts::default();
        let list = devices(&s, &h, opts);
        let cpu = list.iter().find(|d| d.id == "cpu").unwrap();
        assert_eq!(cpu.value, "15%");
        let det = detail(&s, &h, "cpu", opts).unwrap();
        assert_eq!(det.headline, "14.6%");
    }
}
