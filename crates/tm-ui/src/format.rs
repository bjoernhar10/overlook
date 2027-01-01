//! Metric formatting for the UI (English locale, configurable IEC/SI and bit/byte units).

use crate::settings::{MemUnit, NetUnit};

/// Placeholder for values that hardware or drivers do not report.
pub const NA: &str = "N/A";

const KIB: f64 = 1024.0;
const KILO: f64 = 1000.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct UnitPrefs {
    pub mem: MemUnit,
    pub net: NetUnit,
}

/// Number formatted with `decimals` fractional digits and an English decimal point.
pub fn decimal(value: f64, decimals: usize) -> String {
    let v = if value.is_finite() { value } else { 0.0 };
    format!("{v:.decimals$}")
}

/// Whole percentage for lists, tables, and sidebar cards (e.g. `15%`).
pub fn percent_whole(value: f32) -> String {
    let v = if value.is_finite() {
        f64::from(value).max(0.0)
    } else {
        0.0
    };
    format!("{}%", decimal(v.round(), 0))
}

pub fn opt_percent_whole(value: Option<f32>) -> String {
    value.map_or_else(|| NA.to_owned(), percent_whole)
}

/// Detailed percentage with one decimal place for detail views and key figures (e.g. `14.5%`).
pub fn percent_detail(value: f32) -> String {
    let v = if value.is_finite() {
        f64::from(value).max(0.0)
    } else {
        0.0
    };
    format!("{}%", decimal(v, 1))
}

pub fn opt_percent_detail(value: Option<f32>) -> String {
    value.map_or_else(|| NA.to_owned(), percent_detail)
}

/// Memory, VRAM, and capacity sizes in IEC (KiB/MiB/GiB) or SI (KB/MB/GB).
pub fn bytes_with(value: u64, unit: MemUnit) -> String {
    let (base, units) = match unit {
        MemUnit::Iec => (KIB, ["B", "KiB", "MiB", "GiB", "TiB"]),
        MemUnit::Si => (KILO, ["B", "KB", "MB", "GB", "TB"]),
    };
    let mut idx = 0;
    let mut scaled = value as f64;
    while scaled >= base && idx < units.len() - 1 {
        scaled /= base;
        idx += 1;
    }
    if idx == 0 {
        format!("{value} B")
    } else {
        let decimals = if scaled >= 100.0 { 0 } else { 1 };
        format!("{} {}", decimal(scaled, decimals), units[idx])
    }
}

/// Default IEC byte formatter.
#[cfg(test)]
pub fn bytes(value: u64) -> String {
    bytes_with(value, MemUnit::Iec)
}

pub fn opt_bytes_with(value: Option<u64>, unit: MemUnit) -> String {
    value.map_or_else(|| NA.to_owned(), |v| bytes_with(v, unit))
}

#[allow(dead_code)]
pub fn opt_bytes(value: Option<u64>) -> String {
    opt_bytes_with(value, MemUnit::Iec)
}

/// Compact IEC byte label for graph Y-axes (e.g. `0 B`, `4.0 GiB`).
pub fn bytes_axis(value: f64) -> String {
    if !value.is_finite() || value <= 0.0 {
        return "0 B".to_owned();
    }
    bytes_with(value.round() as u64, MemUnit::Iec)
}

pub fn bytes_axis_si(value: f64) -> String {
    if !value.is_finite() || value <= 0.0 {
        return "0 B".to_owned();
    }
    trim_axis(bytes_with(value.round() as u64, MemUnit::Si))
}

/// Disk throughput in decimal units (B/s, KB/s, MB/s, GB/s, TB/s).
pub fn disk_rate(bytes_per_sec: u64) -> String {
    let units = ["B/s", "KB/s", "MB/s", "GB/s", "TB/s"];
    let mut idx = 0;
    let mut scaled = bytes_per_sec as f64;
    while scaled >= KILO && idx < units.len() - 1 {
        scaled /= KILO;
        idx += 1;
    }
    if idx == 0 {
        format!("{bytes_per_sec} B/s")
    } else {
        let decimals = if scaled >= 100.0 { 0 } else { 1 };
        format!("{} {}", decimal(scaled, decimals), units[idx])
    }
}

/// Compact decimal disk throughput label for graph Y-axes.
pub fn disk_rate_axis(bytes_per_sec: f64) -> String {
    if !bytes_per_sec.is_finite() || bytes_per_sec <= 0.0 {
        return "0 B/s".to_owned();
    }
    trim_axis(disk_rate(bytes_per_sec.round() as u64))
}

/// Network throughput in decimal bits/s (bit/s..Gbit/s) or bytes/s (B/s..GB/s).
/// Accepts raw bytes/s from tm-core.
pub fn net_rate_with(bytes_per_sec: u64, unit: NetUnit) -> String {
    match unit {
        NetUnit::Bits => net_bits_per_sec(bytes_per_sec.saturating_mul(8) as f64),
        NetUnit::Bytes => disk_rate(bytes_per_sec),
    }
}

/// Default network throughput in bits/s.
#[allow(dead_code)]
pub fn net_rate(bytes_per_sec: u64) -> String {
    net_rate_with(bytes_per_sec, NetUnit::Bits)
}

/// Formats a value already in bits/s (used by network graph axes and helpers).
pub fn net_bits_per_sec(bits_per_sec: f64) -> String {
    if !bits_per_sec.is_finite() || bits_per_sec <= 0.0 {
        return "0 bit/s".to_owned();
    }
    let units = ["bit/s", "Kbit/s", "Mbit/s", "Gbit/s", "Tbit/s"];
    let mut idx = 0;
    let mut scaled = bits_per_sec;
    while scaled >= KILO && idx < units.len() - 1 {
        scaled /= KILO;
        idx += 1;
    }
    if idx == 0 {
        format!("{} bit/s", scaled.round() as u64)
    } else {
        let decimals = if scaled >= 100.0 { 0 } else { 1 };
        format!("{} {}", decimal(scaled, decimals), units[idx])
    }
}

/// Compact network throughput label for graph Y-axes (input is in bytes/s).
pub fn net_rate_axis_bits(bytes_per_sec: f64) -> String {
    if !bytes_per_sec.is_finite() || bytes_per_sec <= 0.0 {
        return "0 bit/s".to_owned();
    }
    trim_axis(net_bits_per_sec(bytes_per_sec * 8.0))
}

pub fn net_rate_axis_bytes(bytes_per_sec: f64) -> String {
    disk_rate_axis(bytes_per_sec)
}

fn trim_axis(label: String) -> String {
    label.replacen(".0 ", " ", 1)
}

/// Clock speed in MHz, switching to GHz at 1000 MHz.
pub fn freq(mhz: Option<u32>) -> String {
    match mhz {
        None => NA.to_owned(),
        Some(m) if m >= 1000 => format!("{} GHz", decimal(f64::from(m) / 1000.0, 2)),
        Some(m) => format!("{m} MHz"),
    }
}

pub fn temp(c: Option<f32>) -> String {
    c.map_or_else(
        || NA.to_owned(),
        |c| format!("{} °C", decimal(f64::from(c), 1)),
    )
}

pub fn power(w: Option<f32>) -> String {
    w.map_or_else(
        || NA.to_owned(),
        |w| format!("{} W", decimal(f64::from(w), 1)),
    )
}

pub fn rpm(r: Option<u32>) -> String {
    r.map_or_else(|| NA.to_owned(), |r| format!("{r} RPM"))
}

pub fn opt_pid(pid: Option<i32>) -> String {
    pid.map_or_else(|| "–".to_owned(), |p| p.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bytes_scale_with_iec_and_si_units() {
        assert_eq!(bytes(0), "0 B");
        assert_eq!(bytes(1023), "1023 B");
        assert_eq!(bytes(1024), "1.0 KiB");
        assert_eq!(bytes(1536), "1.5 KiB");
        assert_eq!(bytes(1_300_234_240), "1.2 GiB");
        assert_eq!(bytes(200 * 1024 * 1024), "200 MiB");
        assert_eq!(bytes(3 * 1024u64.pow(4)), "3.0 TiB");
        assert_eq!(bytes_axis(0.0), "0 B");
        assert_eq!(bytes_axis(4.0 * 1024.0 * 1024.0 * 1024.0), "4.0 GiB");

        assert_eq!(bytes_with(1_000, MemUnit::Si), "1.0 KB");
        assert_eq!(bytes_with(1_500_000, MemUnit::Si), "1.5 MB");
        assert_eq!(bytes_with(4_000_000_000, MemUnit::Si), "4.0 GB");
    }

    #[test]
    fn disk_rates_use_decimal_units_and_keep_per_second_on_axis() {
        assert_eq!(disk_rate(0), "0 B/s");
        assert_eq!(disk_rate(999), "999 B/s");
        assert_eq!(disk_rate(1_000), "1.0 KB/s");
        assert_eq!(disk_rate(1_500_000), "1.5 MB/s");
        assert_eq!(disk_rate(250_000_000), "250 MB/s");
        assert_eq!(disk_rate(2_500_000_000), "2.5 GB/s");
        assert_eq!(disk_rate_axis(0.0), "0 B/s");
        assert_eq!(disk_rate_axis(1_500_000.0), "1.5 MB/s");
    }

    #[test]
    fn network_rates_support_both_bits_and_bytes_modes() {
        assert_eq!(net_rate(0), "0 bit/s");
        assert_eq!(net_rate(125), "1.0 Kbit/s");
        assert_eq!(net_rate(125_000), "1.0 Mbit/s");
        assert_eq!(net_rate(12_500_000), "100 Mbit/s");
        assert_eq!(net_rate(125_000_000), "1.0 Gbit/s");
        assert_eq!(net_rate_axis_bits(0.0), "0 bit/s");
        assert_eq!(net_rate_axis_bits(1_250_000.0), "10 Mbit/s");

        assert_eq!(net_rate_with(125_000, NetUnit::Bytes), "125 KB/s");
        assert_eq!(net_rate_with(1_500_000, NetUnit::Bytes), "1.5 MB/s");
        assert_eq!(net_rate_axis_bytes(1_500_000.0), "1.5 MB/s");
    }

    #[test]
    fn percentages_follow_whole_vs_detail_precision() {
        assert_eq!(percent_whole(14.6), "15%");
        assert_eq!(percent_whole(0.0), "0%");
        assert_eq!(percent_whole(f32::NAN), "0%");
        assert_eq!(opt_percent_whole(None), "N/A");
        assert_eq!(opt_percent_whole(Some(0.0)), "0%");

        assert_eq!(percent_detail(14.28125), "14.3%");
        assert_eq!(percent_detail(0.0), "0.0%");
        assert_eq!(opt_percent_detail(None), "N/A");
        assert_eq!(opt_percent_detail(Some(0.0)), "0.0%");
    }

    #[test]
    fn frequency_temperature_power_and_rpm() {
        assert_eq!(freq(Some(4250)), "4.25 GHz");
        assert_eq!(freq(Some(800)), "800 MHz");
        assert_eq!(freq(None), "N/A");
        assert_eq!(temp(Some(52.5)), "52.5 °C");
        assert_eq!(temp(None), "N/A");
        assert_eq!(power(Some(36.8)), "36.8 W");
        assert_eq!(rpm(Some(0)), "0 RPM");
        assert_eq!(rpm(None), "N/A");
        assert_eq!(opt_bytes(None), "N/A");
    }
}
