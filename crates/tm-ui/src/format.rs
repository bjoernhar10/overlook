//! Formatierung von Messwerten für die Oberfläche (deutsche Schreibweise).

/// Platzhalter für Werte, die Hardware oder Treiber nicht liefern.
pub const NA: &str = "n/v";

const KIB: f64 = 1024.0;

/// Zahl mit `decimals` Nachkommastellen und Dezimalkomma.
pub fn decimal(value: f64, decimals: usize) -> String {
    format!("{value:.decimals$}").replace('.', ",")
}

/// Prozentwert mit einer Nachkommastelle, z. B. `14,3 %`.
pub fn percent(value: f32) -> String {
    format!("{} %", decimal(f64::from(value), 1))
}

pub fn opt_percent(value: Option<f32>) -> String {
    value.map_or_else(|| NA.to_owned(), percent)
}

/// Byte-Menge in B/KiB/MiB/GiB/TiB.
pub fn bytes(value: u64) -> String {
    let units = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut idx = 0;
    let mut scaled = value as f64;
    while scaled >= KIB && idx < units.len() - 1 {
        scaled /= KIB;
        idx += 1;
    }
    if idx == 0 {
        format!("{value} B")
    } else {
        let decimals = if scaled >= 100.0 { 0 } else { 1 };
        format!("{} {}", decimal(scaled, decimals), units[idx])
    }
}

pub fn opt_bytes(value: Option<u64>) -> String {
    value.map_or_else(|| NA.to_owned(), bytes)
}

/// Datenrate in Byte pro Sekunde.
pub fn rate(value: u64) -> String {
    format!("{}/s", bytes(value))
}

/// Kompakte Rate für Achsenbeschriftungen.
pub fn rate_axis(value: f64) -> String {
    if value <= 0.0 {
        return "0".to_owned();
    }
    bytes(value.round() as u64)
}

/// Takt in MHz, ab 1000 MHz in GHz.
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
    r.map_or_else(|| NA.to_owned(), |r| format!("{r} U/min"))
}

pub fn opt_pid(pid: Option<i32>) -> String {
    pid.map_or_else(|| "–".to_owned(), |p| p.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bytes_scale_with_binary_units() {
        assert_eq!(bytes(0), "0 B");
        assert_eq!(bytes(1023), "1023 B");
        assert_eq!(bytes(1024), "1,0 KiB");
        assert_eq!(bytes(1536), "1,5 KiB");
        assert_eq!(bytes(1300234240), "1,2 GiB");
        assert_eq!(bytes(200 * 1024 * 1024), "200 MiB");
        assert_eq!(bytes(3 * 1024u64.pow(4)), "3,0 TiB");
    }

    #[test]
    fn rates_and_options() {
        assert_eq!(rate(4521984), "4,3 MiB/s");
        assert_eq!(opt_bytes(None), "n/v");
        assert_eq!(opt_percent(None), "n/v");
        assert_eq!(percent(14.28125), "14,3 %");
    }

    #[test]
    fn frequency_temperature_power() {
        assert_eq!(freq(Some(4250)), "4,25 GHz");
        assert_eq!(freq(Some(800)), "800 MHz");
        assert_eq!(freq(None), "n/v");
        assert_eq!(temp(Some(52.5)), "52,5 °C");
        assert_eq!(temp(None), "n/v");
        assert_eq!(power(Some(36.8)), "36,8 W");
        assert_eq!(rpm(Some(0)), "0 U/min");
        assert_eq!(rpm(None), "n/v");
    }
}
