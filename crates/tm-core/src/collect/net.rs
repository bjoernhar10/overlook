//! Netzwerkschnittstellen: Durchsatz aus sys/class/net, Typ und IPv4-Adresse.

use std::collections::HashMap;
use std::time::Instant;

use super::{debug_log, elapsed_secs, file_name, list_dir, read_u64, SysRoot};
use crate::model::{NetKind, NetStats};

#[derive(Debug, Clone, Copy)]
struct Counters {
    rx: u64,
    tx: u64,
}

pub struct NetCollector {
    root: SysRoot,
    prev: Option<(Instant, HashMap<String, Counters>)>,
}

impl NetCollector {
    pub fn new(root: SysRoot) -> Self {
        Self { root, prev: None }
    }

    pub fn sample(&mut self, now: Instant) -> Vec<NetStats> {
        let base = self.root.sys.join("class/net");
        let addrs = if self.root.is_system() {
            ipv4_addresses()
        } else {
            HashMap::new()
        };
        let mut current = HashMap::new();
        let mut out = Vec::new();
        for dir in list_dir(&base) {
            let iface = file_name(&dir);
            if iface == "lo" || iface.is_empty() {
                continue;
            }
            let c = Counters {
                rx: read_u64(dir.join("statistics/rx_bytes")).unwrap_or(0),
                tx: read_u64(dir.join("statistics/tx_bytes")).unwrap_or(0),
            };
            let (rx_bps, tx_bps) = match &self.prev {
                Some((t0, prev)) => match prev.get(&iface) {
                    Some(p) => {
                        let dt = elapsed_secs(*t0, now);
                        (
                            Some((c.rx.saturating_sub(p.rx) as f64 / dt).round() as u64),
                            Some((c.tx.saturating_sub(p.tx) as f64 / dt).round() as u64),
                        )
                    }
                    None => (None, None),
                },
                None => (None, None),
            };
            current.insert(iface.clone(), c);
            out.push(NetStats {
                id: format!("net:{iface}"),
                kind: net_kind(&dir, &iface),
                ipv4: addrs.get(&iface).cloned(),
                iface,
                rx_bps,
                tx_bps,
            });
        }
        if out.is_empty() && !base.is_dir() {
            debug_log("net: sys/class/net not readable");
        }
        self.prev = Some((now, current));
        out.sort_by(|a, b| a.iface.cmp(&b.iface));
        out
    }
}

pub(crate) fn net_kind(dir: &std::path::Path, iface: &str) -> NetKind {
    if iface.starts_with("tailscale") {
        NetKind::Tailscale
    } else if iface.starts_with("wg") || iface.starts_with("tun") {
        NetKind::Vpn
    } else if iface.starts_with("wlan")
        || iface.starts_with("wlp")
        || dir.join("wireless").is_dir()
        || dir.join("phy80211").exists()
    {
        NetKind::Wifi
    } else if iface.starts_with("en") || iface.starts_with("eth") {
        NetKind::Wired
    } else {
        NetKind::Other
    }
}

/// IPv4-Adressen je Schnittstelle über getifaddrs. Bei Fehlern leer.
fn ipv4_addresses() -> HashMap<String, String> {
    use std::ffi::CStr;
    use std::net::Ipv4Addr;

    let mut map = HashMap::new();
    let mut ifap: *mut libc::ifaddrs = std::ptr::null_mut();
    // SAFETY: getifaddrs schreibt bei Erfolg eine verkettete Liste nach ifap,
    // die mit freeifaddrs freigegeben wird.
    if unsafe { libc::getifaddrs(&mut ifap) } != 0 {
        debug_log("net: getifaddrs failed");
        return map;
    }
    let mut cur = ifap;
    while !cur.is_null() {
        // SAFETY: cur stammt aus der von getifaddrs gelieferten Liste.
        let ifa = unsafe { &*cur };
        if !ifa.ifa_addr.is_null() && !ifa.ifa_name.is_null() {
            // SAFETY: ifa_addr zeigt auf sockaddr, Familie steht am Anfang.
            let family = unsafe { (*ifa.ifa_addr).sa_family } as i32;
            if family == libc::AF_INET {
                // SAFETY: bei AF_INET ist die Adresse ein sockaddr_in.
                let sin = unsafe { &*(ifa.ifa_addr as *const libc::sockaddr_in) };
                let ip = Ipv4Addr::from(u32::from_be(sin.sin_addr.s_addr));
                // SAFETY: ifa_name ist ein gültiger C-String.
                let name = unsafe { CStr::from_ptr(ifa.ifa_name) }
                    .to_string_lossy()
                    .into_owned();
                map.entry(name).or_insert_with(|| ip.to_string());
            }
        }
        cur = ifa.ifa_next;
    }
    // SAFETY: ifap wurde von getifaddrs alloziert.
    unsafe { libc::freeifaddrs(ifap) };
    map
}
