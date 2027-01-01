//! Optional PCI vendor/device name lookup via system `pci.ids`.
//!
//! No hard dependency: if `pci.ids` is not installed on the system, lookups
//! return `None` and callers fall back to built-in tables or hex IDs.

use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::sync::OnceLock;

const PCI_IDS_PATHS: &[&str] = &[
    "/usr/share/hwdata/pci.ids",
    "/usr/share/misc/pci.ids",
    "/usr/share/pci.ids",
];

/// GPU PCI vendor IDs we index from `pci.ids` to keep memory usage small.
const GPU_VENDORS: &[u16] = &[
    0x1002, // AMD / ATI
    0x8086, // Intel
    0x10de, // NVIDIA
    0x1a03, // ASPEED
    0x1234, // QEMU/Bochs
    0x1af4, // VirtIO
    0x15ad, // VMware
];

static DB: OnceLock<HashMap<(u16, u16), String>> = OnceLock::new();

fn load_system_db() -> HashMap<(u16, u16), String> {
    for p in PCI_IDS_PATHS {
        if let Ok(text) = fs::read_to_string(Path::new(p)) {
            return parse_pci_ids(&text, GPU_VENDORS);
        }
    }
    HashMap::new()
}

/// Looks up a PCI device name from the system `pci.ids` database (cached).
pub(crate) fn lookup(vendor_id: u16, device_id: u16) -> Option<&'static str> {
    DB.get_or_init(load_system_db)
        .get(&(vendor_id, device_id))
        .map(String::as_str)
}

/// Parses `pci.ids` text for the given vendor IDs (or all vendors if `vendors` is empty).
pub(crate) fn parse_pci_ids(text: &str, vendors: &[u16]) -> HashMap<(u16, u16), String> {
    let mut map = HashMap::new();
    let mut cur_vendor: Option<u16> = None;
    let mut keep_vendor = false;

    for line in text.lines() {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        // Class section starts with "C " -> end of vendor/device section.
        if line.starts_with("C ") {
            break;
        }
        if let Some(rest) = line.strip_prefix("\t\t") {
            // Subdevice line — ignore.
            let _ = rest;
            continue;
        }
        if let Some(rest) = line.strip_prefix('\t') {
            if !keep_vendor {
                continue;
            }
            if let Some(v) = cur_vendor {
                if rest.len() >= 6 {
                    if let Ok(dev) = u16::from_str_radix(&rest[..4], 16) {
                        let name = rest[4..].trim();
                        if !name.is_empty() {
                            map.insert((v, dev), name.to_string());
                        }
                    }
                }
            }
        } else if line.len() >= 6 {
            if let Ok(v) = u16::from_str_radix(&line[..4], 16) {
                cur_vendor = Some(v);
                keep_vendor = vendors.is_empty() || vendors.contains(&v);
            } else {
                cur_vendor = None;
                keep_vendor = false;
            }
        }
    }
    map
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "# pci.ids sample
1002  Advanced Micro Devices, Inc. [AMD/ATI]
\t744c  Navi 31 [Radeon RX 7900 XT/7900 XTX/7900 GRE/7900M]
\t\t1002 0e3a  Reference Board
8086  Intel Corporation
\te20b  Battlemage G21 [Arc B580]
10de  NVIDIA Corporation
\t2684  AD102 [GeForce RTX 4090]
C 03  Display controller
\t00  VGA compatible controller
";

    #[test]
    fn parses_vendor_and_device_names() {
        let db = parse_pci_ids(SAMPLE, GPU_VENDORS);
        assert_eq!(
            db.get(&(0x8086, 0xe20b)).map(String::as_str),
            Some("Battlemage G21 [Arc B580]")
        );
        assert_eq!(
            db.get(&(0x1002, 0x744c)).map(String::as_str),
            Some("Navi 31 [Radeon RX 7900 XT/7900 XTX/7900 GRE/7900M]")
        );
        assert_eq!(
            db.get(&(0x10de, 0x2684)).map(String::as_str),
            Some("AD102 [GeForce RTX 4090]")
        );
        assert_eq!(db.len(), 3);
    }
}
