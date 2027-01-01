//! Persistent user settings stored in `$XDG_CONFIG_HOME/overlook/settings.toml`.
//!
//! Uses a small, dependency-free TOML subset so the crate builds cleanly with
//! `--frozen` and needs no GSettings schema installation.

use std::path::PathBuf;
use std::time::Duration;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ThemeKind {
    #[default]
    Mocha,
    Gray,
    Latte,
    /// Follow the system light/dark preference.
    System,
}

impl ThemeKind {
    pub const ALL: [ThemeKind; 4] = [
        ThemeKind::Mocha,
        ThemeKind::Gray,
        ThemeKind::Latte,
        ThemeKind::System,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            ThemeKind::Mocha => "mocha",
            ThemeKind::Gray => "gray",
            ThemeKind::Latte => "latte",
            ThemeKind::System => "system",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            ThemeKind::Mocha => "Catppuccin Mocha",
            ThemeKind::Gray => "Gray",
            ThemeKind::Latte => "Catppuccin Latte",
            ThemeKind::System => "Follow system",
        }
    }

    pub fn from_str(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "mocha" | "catppuccin" | "catppuccin-mocha" => Some(ThemeKind::Mocha),
            "gray" | "grey" => Some(ThemeKind::Gray),
            "latte" | "catppuccin-latte" | "light" => Some(ThemeKind::Latte),
            "system" | "auto" | "follow-system" => Some(ThemeKind::System),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GraphWindow {
    #[default]
    Min1,
    Min5,
    Min15,
}

impl GraphWindow {
    pub const ALL: [GraphWindow; 3] = [GraphWindow::Min1, GraphWindow::Min5, GraphWindow::Min15];

    pub fn seconds(self) -> u64 {
        match self {
            GraphWindow::Min1 => 60,
            GraphWindow::Min5 => 300,
            GraphWindow::Min15 => 900,
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            GraphWindow::Min1 => "1m",
            GraphWindow::Min5 => "5m",
            GraphWindow::Min15 => "15m",
        }
    }

    pub fn long_label(self) -> &'static str {
        match self {
            GraphWindow::Min1 => "1 minute",
            GraphWindow::Min5 => "5 minutes",
            GraphWindow::Min15 => "15 minutes",
        }
    }

    pub fn axis_labels(self) -> (&'static str, &'static str) {
        match self {
            GraphWindow::Min1 => ("60 s ago", "30 s ago"),
            GraphWindow::Min5 => ("5 m ago", "2.5 m ago"),
            GraphWindow::Min15 => ("15 m ago", "7.5 m ago"),
        }
    }

    pub fn as_str(self) -> &'static str {
        self.short_label()
    }

    pub fn from_str(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "1m" | "60" | "1" => Some(GraphWindow::Min1),
            "5m" | "300" | "5" => Some(GraphWindow::Min5),
            "15m" | "900" | "15" => Some(GraphWindow::Min15),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum UpdateInterval {
    Ms500,
    #[default]
    Sec1,
    Sec2,
    Sec5,
}

impl UpdateInterval {
    pub const ALL: [UpdateInterval; 4] = [
        UpdateInterval::Ms500,
        UpdateInterval::Sec1,
        UpdateInterval::Sec2,
        UpdateInterval::Sec5,
    ];

    pub fn millis(self) -> u64 {
        match self {
            UpdateInterval::Ms500 => 500,
            UpdateInterval::Sec1 => 1000,
            UpdateInterval::Sec2 => 2000,
            UpdateInterval::Sec5 => 5000,
        }
    }

    pub fn duration(self) -> Duration {
        Duration::from_millis(self.millis())
    }

    pub fn label(self) -> &'static str {
        match self {
            UpdateInterval::Ms500 => "0.5 s",
            UpdateInterval::Sec1 => "1 s",
            UpdateInterval::Sec2 => "2 s",
            UpdateInterval::Sec5 => "5 s",
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            UpdateInterval::Ms500 => "500ms",
            UpdateInterval::Sec1 => "1s",
            UpdateInterval::Sec2 => "2s",
            UpdateInterval::Sec5 => "5s",
        }
    }

    pub fn from_str(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "500ms" | "0.5s" | "500" => Some(UpdateInterval::Ms500),
            "1s" | "1000ms" | "1000" => Some(UpdateInterval::Sec1),
            "2s" | "2000ms" | "2000" => Some(UpdateInterval::Sec2),
            "5s" | "5000ms" | "5000" => Some(UpdateInterval::Sec5),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum NetUnit {
    #[default]
    Bits,
    Bytes,
}

impl NetUnit {
    pub const ALL: [NetUnit; 2] = [NetUnit::Bits, NetUnit::Bytes];

    pub fn label(self) -> &'static str {
        match self {
            NetUnit::Bits => "Bits (Mbit/s)",
            NetUnit::Bytes => "Bytes (MB/s)",
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            NetUnit::Bits => "bits",
            NetUnit::Bytes => "bytes",
        }
    }

    pub fn from_str(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "bits" | "bit" => Some(NetUnit::Bits),
            "bytes" | "byte" => Some(NetUnit::Bytes),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MemUnit {
    #[default]
    Iec,
    Si,
}

impl MemUnit {
    pub const ALL: [MemUnit; 2] = [MemUnit::Iec, MemUnit::Si];

    pub fn label(self) -> &'static str {
        match self {
            MemUnit::Iec => "Binary (IEC: MiB, GiB)",
            MemUnit::Si => "Decimal (SI: MB, GB)",
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            MemUnit::Iec => "iec",
            MemUnit::Si => "si",
        }
    }

    pub fn from_str(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "iec" | "binary" => Some(MemUnit::Iec),
            "si" | "decimal" => Some(MemUnit::Si),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProcColumns {
    pub pid: bool,
    pub user: bool,
    pub cpu: bool,
    pub mem: bool,
    pub swap: bool,
    pub disk: bool,
    pub gpu: bool,
    pub gpu_mem: bool,
}

impl Default for ProcColumns {
    fn default() -> Self {
        Self {
            pid: true,
            user: false,
            cpu: true,
            mem: true,
            swap: true,
            disk: true,
            gpu: true,
            gpu_mem: true,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    pub theme: ThemeKind,
    pub update_interval: UpdateInterval,
    pub graph_window: GraphWindow,
    pub net_unit: NetUnit,
    pub mem_unit: MemUnit,
    pub proc_columns: ProcColumns,
    /// Last size of the mini view window.
    pub mini_size: (i32, i32),
    /// Process table column order (column keys, left to right).
    pub proc_column_order: Vec<String>,
    /// Process table column widths by column key.
    pub proc_column_widths: Vec<(String, i32)>,
    /// Process table sort column key and direction.
    pub proc_sort: (String, bool),
    /// Subtle heat coloring of CPU/memory cells in the process table.
    pub highlight_usage: bool,
    /// Show sparklines in the Performance sidebar.
    pub sidebar_sparklines: bool,
    /// Last explicitly chosen dark theme, used by "Follow system".
    pub last_dark_theme: ThemeKind,
}

/// Default process column order.
pub const DEFAULT_COLUMN_ORDER: [&str; 9] = [
    "name", "pid", "user", "cpu", "mem", "swap", "disk", "gpu", "gpu_mem",
];

pub fn default_column_order() -> Vec<String> {
    DEFAULT_COLUMN_ORDER.iter().map(|s| s.to_string()).collect()
}

/// Normalizes a stored column order: keeps known keys once, Name first, and
/// appends any missing columns in default order.
pub fn normalize_column_order(order: &[String]) -> Vec<String> {
    let mut out = vec!["name".to_string()];
    for key in order {
        let key = key.trim().to_ascii_lowercase();
        if key != "name" && DEFAULT_COLUMN_ORDER.contains(&key.as_str()) && !out.contains(&key) {
            out.push(key);
        }
    }
    for key in DEFAULT_COLUMN_ORDER {
        if !out.iter().any(|k| k == key) {
            out.push(key.to_string());
        }
    }
    out
}

pub const MINI_DEFAULT_SIZE: (i32, i32) = (320, 380);

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: ThemeKind::default(),
            update_interval: UpdateInterval::default(),
            graph_window: GraphWindow::default(),
            net_unit: NetUnit::default(),
            mem_unit: MemUnit::default(),
            proc_columns: ProcColumns::default(),
            mini_size: MINI_DEFAULT_SIZE,
            proc_column_order: default_column_order(),
            proc_column_widths: Vec::new(),
            proc_sort: ("mem".to_string(), true),
            highlight_usage: true,
            sidebar_sparklines: true,
            last_dark_theme: ThemeKind::Mocha,
        }
    }
}

impl Settings {
    pub fn config_path() -> Option<PathBuf> {
        if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME") {
            if !xdg.trim().is_empty() {
                return Some(PathBuf::from(xdg).join("overlook").join("settings.toml"));
            }
        }
        std::env::var("HOME")
            .ok()
            .filter(|h| !h.trim().is_empty())
            .map(|h| {
                PathBuf::from(h)
                    .join(".config")
                    .join("overlook")
                    .join("settings.toml")
            })
    }

    pub fn load() -> Self {
        let mut settings = Self::config_path()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .map(|raw| Self::from_toml(&raw))
            .unwrap_or_default();
        if let Ok(env_theme) = std::env::var("TM_THEME") {
            if let Some(t) = ThemeKind::from_str(&env_theme) {
                settings.theme = t;
            }
        }
        settings
    }

    pub fn save(&self) {
        let Some(path) = Self::config_path() else {
            return;
        };
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::write(path, self.to_toml());
    }

    pub fn to_toml(&self) -> String {
        let c = self.proc_columns;
        format!(
            "theme = \"{}\"\nupdate_interval = \"{}\"\ngraph_window = \"{}\"\nnet_unit = \"{}\"\nmem_unit = \"{}\"\n\n[process_columns]\npid = {}\nuser = {}\ncpu = {}\nmem = {}\nswap = {}\ndisk = {}\ngpu = {}\ngpu_mem = {}\n\n[mini_view]\nwidth = {}\nheight = {}\n\n[process_table]\norder = \"{}\"\nsort = \"{}\"\nsort_desc = {}\nwidths = \"{}\"\n\n[appearance]\nhighlight_usage = {}\nsidebar_sparklines = {}\nlast_dark_theme = \"{}\"\n",
            self.theme.as_str(),
            self.update_interval.as_str(),
            self.graph_window.as_str(),
            self.net_unit.as_str(),
            self.mem_unit.as_str(),
            c.pid,
            c.user,
            c.cpu,
            c.mem,
            c.swap,
            c.disk,
            c.gpu,
            c.gpu_mem,
            self.mini_size.0,
            self.mini_size.1,
            normalize_column_order(&self.proc_column_order).join(","),
            self.proc_sort.0,
            self.proc_sort.1,
            self.proc_column_widths
                .iter()
                .map(|(k, w)| format!("{k}:{w}"))
                .collect::<Vec<_>>()
                .join(","),
            self.highlight_usage,
            self.sidebar_sparklines,
            self.last_dark_theme.as_str(),
        )
    }

    pub fn from_toml(raw: &str) -> Self {
        let mut out = Self::default();
        let mut section = String::new();
        for line in raw.lines() {
            let line = line.split('#').next().unwrap_or("").trim();
            if line.is_empty() {
                continue;
            }
            if let Some(rest) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
                section = rest.trim().to_ascii_lowercase();
                continue;
            }
            let Some((k, v)) = line.split_once('=') else {
                continue;
            };
            let key = k.trim();
            let val = v.trim().trim_matches('"');
            if section.is_empty() {
                match key {
                    "theme" => {
                        if let Some(t) = ThemeKind::from_str(val) {
                            out.theme = t;
                        }
                    }
                    "update_interval" => {
                        if let Some(i) = UpdateInterval::from_str(val) {
                            out.update_interval = i;
                        }
                    }
                    "graph_window" => {
                        if let Some(w) = GraphWindow::from_str(val) {
                            out.graph_window = w;
                        }
                    }
                    "net_unit" => {
                        if let Some(u) = NetUnit::from_str(val) {
                            out.net_unit = u;
                        }
                    }
                    "mem_unit" => {
                        if let Some(u) = MemUnit::from_str(val) {
                            out.mem_unit = u;
                        }
                    }
                    _ => {}
                }
            } else if section == "process_table" {
                match key {
                    "order" => {
                        let order: Vec<String> =
                            val.split(',').map(|s| s.trim().to_string()).collect();
                        out.proc_column_order = normalize_column_order(&order);
                    }
                    "sort" => {
                        if DEFAULT_COLUMN_ORDER.contains(&val) {
                            out.proc_sort.0 = val.to_string();
                        }
                    }
                    "sort_desc" => {
                        if let Ok(b) = val.parse::<bool>() {
                            out.proc_sort.1 = b;
                        }
                    }
                    "widths" => {
                        out.proc_column_widths = val
                            .split(',')
                            .filter_map(|part| {
                                let (k, w) = part.split_once(':')?;
                                let k = k.trim().to_ascii_lowercase();
                                let w = w.trim().parse::<i32>().ok()?;
                                DEFAULT_COLUMN_ORDER
                                    .contains(&k.as_str())
                                    .then_some((k, w.clamp(40, 1200)))
                            })
                            .collect();
                    }
                    _ => {}
                }
            } else if section == "appearance" {
                if let Ok(b) = val.parse::<bool>() {
                    match key {
                        "highlight_usage" => out.highlight_usage = b,
                        "sidebar_sparklines" => out.sidebar_sparklines = b,
                        "last_dark_theme" => {
                            if let Some(t) = ThemeKind::from_str(val) {
                                if matches!(t, ThemeKind::Mocha | ThemeKind::Gray) {
                                    out.last_dark_theme = t;
                                }
                            }
                        }
                        _ => {}
                    }
                }
            } else if section == "mini_view" {
                if let Ok(n) = val.parse::<i32>() {
                    let n = n.clamp(200, 4000);
                    match key {
                        "width" => out.mini_size.0 = n,
                        "height" => out.mini_size.1 = n,
                        _ => {}
                    }
                }
            } else if section == "process_columns" {
                let parsed = match val {
                    "true" => Some(true),
                    "false" => Some(false),
                    _ => None,
                };
                if let Some(b) = parsed {
                    match key {
                        "pid" => out.proc_columns.pid = b,
                        "user" => out.proc_columns.user = b,
                        "cpu" => out.proc_columns.cpu = b,
                        "mem" => out.proc_columns.mem = b,
                        "swap" => out.proc_columns.swap = b,
                        "disk" => out.proc_columns.disk = b,
                        "gpu" => out.proc_columns.gpu = b,
                        "gpu_mem" => out.proc_columns.gpu_mem = b,
                        _ => {}
                    }
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_toml_roundtrip_preserves_all_fields_and_columns() {
        let orig = Settings {
            theme: ThemeKind::Gray,
            update_interval: UpdateInterval::Ms500,
            graph_window: GraphWindow::Min15,
            net_unit: NetUnit::Bytes,
            mem_unit: MemUnit::Si,
            mini_size: (300, 420),
            proc_columns: ProcColumns {
                pid: false,
                user: true,
                cpu: true,
                mem: true,
                swap: false,
                disk: true,
                gpu: false,
                gpu_mem: true,
            },
            ..Settings::default()
        };
        let toml = orig.to_toml();
        let parsed = Settings::from_toml(&toml);
        assert_eq!(parsed, orig);
    }

    #[test]
    fn settings_from_partial_or_invalid_toml_falls_back_to_defaults() {
        let parsed = Settings::from_toml(
            "# comment\ntheme = \"unknown\"\n[process_columns]\nuser = true\npid = invalid\n",
        );
        assert_eq!(parsed.theme, ThemeKind::Mocha);
        assert!(parsed.proc_columns.user);
        assert!(parsed.proc_columns.pid);
    }

    #[test]
    fn process_column_choices_persist_through_toml_and_reset_to_defaults() {
        let mut settings = Settings::default();
        assert_eq!(settings.proc_columns, ProcColumns::default());
        assert!(
            !settings.proc_columns.user,
            "User column is hidden by default"
        );
        settings.proc_columns = ProcColumns {
            pid: false,
            user: true,
            cpu: false,
            mem: true,
            swap: false,
            disk: false,
            gpu: true,
            gpu_mem: false,
        };
        let loaded = Settings::from_toml(&settings.to_toml());
        assert_eq!(loaded.proc_columns, settings.proc_columns);

        // Reset to default restores the default column set.
        settings.proc_columns = ProcColumns::default();
        let reset = Settings::from_toml(&settings.to_toml());
        assert_eq!(reset.proc_columns, ProcColumns::default());
        assert!(reset.proc_columns.pid && reset.proc_columns.mem);
    }

    #[test]
    fn mini_view_size_roundtrips_and_rejects_invalid_values() {
        let settings = Settings {
            mini_size: (280, 360),
            ..Settings::default()
        };
        assert_eq!(
            Settings::from_toml(&settings.to_toml()).mini_size,
            (280, 360)
        );
        let parsed = Settings::from_toml("[mini_view]\nwidth = wide\nheight = 10\n");
        assert_eq!(parsed.mini_size, (MINI_DEFAULT_SIZE.0, 200));
        assert_eq!(Settings::default().mini_size, MINI_DEFAULT_SIZE);
    }

    #[test]
    fn process_table_order_widths_and_sort_persist() {
        let settings = Settings {
            proc_column_order: ["name", "cpu", "mem", "pid"]
                .iter()
                .map(|s| s.to_string())
                .collect(),
            proc_column_widths: vec![("name".into(), 320), ("cpu".into(), 80)],
            proc_sort: ("cpu".into(), false),
            ..Settings::default()
        };
        let loaded = Settings::from_toml(&settings.to_toml());
        assert_eq!(
            loaded.proc_column_order,
            ["name", "cpu", "mem", "pid", "user", "swap", "disk", "gpu", "gpu_mem"]
        );
        assert_eq!(loaded.proc_column_widths, settings.proc_column_widths);
        assert_eq!(loaded.proc_sort, ("cpu".to_string(), false));
    }

    #[test]
    fn column_order_normalization_drops_unknown_and_duplicates() {
        let order: Vec<String> = ["gpu", "bogus", "gpu", "name", "pid"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(
            normalize_column_order(&order),
            ["name", "gpu", "pid", "user", "cpu", "mem", "swap", "disk", "gpu_mem"]
        );
        let parsed = Settings::from_toml(
            "[process_table]\norder = \"pid,name\"\nsort = nope\nwidths = \"cpu:abc,mem:10\"\n",
        );
        assert_eq!(parsed.proc_column_order[0], "name");
        assert_eq!(parsed.proc_column_order[1], "pid");
        assert_eq!(parsed.proc_sort, ("mem".to_string(), true));
        assert_eq!(parsed.proc_column_widths, vec![("mem".to_string(), 40)]);
    }
}
