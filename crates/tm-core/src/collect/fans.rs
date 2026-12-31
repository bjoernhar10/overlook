//! Lüfter aus hwmon (fan*_input).

use std::collections::HashMap;

use super::{all_hwmon, file_name, list_dir, read_trimmed, read_u64, SysRoot};
use crate::model::FanStats;

pub fn read(root: &SysRoot) -> Vec<FanStats> {
    let mut raw = Vec::new();
    let mut name_count: HashMap<String, usize> = HashMap::new();
    for h in all_hwmon(root) {
        let dir = file_name(&h);
        let chip = read_trimmed(h.join("name")).unwrap_or_else(|| dir.clone());
        let mut fans = Vec::new();
        for f in list_dir(&h) {
            let fname = file_name(&f);
            let Some(n) = fname
                .strip_prefix("fan")
                .and_then(|s| s.strip_suffix("_input"))
            else {
                continue;
            };
            if n.is_empty() || !n.chars().all(|c| c.is_ascii_digit()) {
                continue;
            }
            let rpm = read_u64(&f).map(|v| v.min(u32::MAX as u64) as u32);
            let label = read_trimmed(h.join(format!("fan{n}_label")))
                .unwrap_or_else(|| format!("{chip} fan{n}"));
            fans.push((n.to_string(), label, rpm));
        }
        if !fans.is_empty() {
            *name_count.entry(chip.clone()).or_default() += 1;
            raw.push((chip, dir, fans));
        }
    }

    let mut out = Vec::new();
    for (chip, dir, fans) in raw {
        // Gleichnamige Chips über den hwmon-Index unterscheiden.
        let key = if name_count.get(&chip).copied().unwrap_or(0) > 1 {
            format!("{chip}-{dir}")
        } else {
            chip
        };
        for (n, label, rpm) in fans {
            out.push(FanStats {
                id: format!("fan:{key}/fan{n}"),
                label,
                rpm,
            });
        }
    }
    out.sort_by(|a, b| a.id.cmp(&b.id));
    out
}
