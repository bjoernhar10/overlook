//! Arbeitsspeicher und Swap aus /proc/meminfo.

use std::fs;

use super::{debug_log, SysRoot};
use crate::model::MemStats;

pub fn read(root: &SysRoot) -> MemStats {
    let text = match fs::read_to_string(root.proc.join("meminfo")) {
        Ok(t) => t,
        Err(e) => {
            debug_log(&format!("mem: /proc/meminfo not readable: {e}"));
            String::new()
        }
    };
    let kb = |key: &str| -> Option<u64> {
        text.lines().find_map(|l| {
            let (k, v) = l.split_once(':')?;
            if k.trim() != key {
                return None;
            }
            v.split_whitespace().next()?.parse::<u64>().ok()
        })
    };
    let total = kb("MemTotal").unwrap_or(0) * 1024;
    let available = kb("MemAvailable")
        .or_else(|| Some(kb("MemFree")? + kb("Buffers").unwrap_or(0) + kb("Cached").unwrap_or(0)))
        .map(|v| v * 1024)
        .unwrap_or(0)
        .min(total);
    let swap_total = kb("SwapTotal").unwrap_or(0) * 1024;
    let swap_free = kb("SwapFree").unwrap_or(0) * 1024;

    MemStats {
        id: "mem".into(),
        used_bytes: total.saturating_sub(available),
        total_bytes: total,
        available_bytes: available,
        swap_used_bytes: swap_total.saturating_sub(swap_free),
        swap_total_bytes: swap_total,
    }
}
