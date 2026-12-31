//! Datenmodell der Messwerte, Prozesse und Dienste.
//!
//! `None` bedeutet, dass ein Wert nicht verfügbar ist (z. B. vom Treiber nicht
//! geliefert). Ein gemessener Wert von 0 bleibt `Some(0)`. Raten sind Byte pro Sekunde.
//! Geräte-IDs bleiben über Snapshots hinweg gleich, damit die UI ihren Verlauf
//! Geräte zuordnen kann.

use serde::{Deserialize, Serialize};

/// Ein vollständiger Messstand des Systems.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Snapshot {
    /// Zeitstempel in Millisekunden seit Unix-Epoch (UTC).
    pub ts_ms: u64,
    pub cpu: CpuStats,
    pub mem: MemStats,
    pub disks: Vec<DiskStats>,
    pub nets: Vec<NetStats>,
    pub gpus: Vec<GpuStats>,
    pub fans: Vec<FanStats>,
    pub processes: Vec<ProcInfo>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CpuStats {
    /// `cpu`
    pub id: String,
    pub model: String,
    /// Gesamtauslastung in Prozent (0–100).
    pub total_pct: f32,
    /// Auslastung je logischem Thread in Prozent (0–100).
    pub per_core_pct: Vec<f32>,
    pub freq_mhz: Option<u32>,
    pub temp_c: Option<f32>,
    /// Physische Kerne.
    pub cores: u16,
    pub threads: u16,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MemStats {
    /// `mem`
    pub id: String,
    pub used_bytes: u64,
    pub total_bytes: u64,
    pub available_bytes: u64,
    pub swap_used_bytes: u64,
    pub swap_total_bytes: u64,
}

#[derive(Debug, Clone, Copy, Eq, Hash, Serialize, Deserialize, PartialEq)]
pub enum DiskKind {
    Nvme,
    Sata,
    Usb,
    Other,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DiskStats {
    /// z. B. `disk:nvme0n1`, `disk:sda`
    pub id: String,
    /// Kernelname, z. B. `nvme0n1`
    pub name: String,
    pub model: String,
    pub kind: DiskKind,
    pub read_bps: u64,
    pub write_bps: u64,
    pub busy_pct: f32,
    pub temp_c: Option<f32>,
    pub capacity_bytes: Option<u64>,
}

#[derive(Debug, Clone, Copy, Eq, Hash, Serialize, Deserialize, PartialEq)]
pub enum NetKind {
    Wired,
    Wifi,
    Tailscale,
    Vpn,
    Other,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct NetStats {
    /// z. B. `net:enp4s0`, `net:tailscale0`
    pub id: String,
    pub iface: String,
    pub kind: NetKind,
    pub rx_bps: u64,
    pub tx_bps: u64,
    pub ipv4: Option<String>,
}

#[derive(Debug, Clone, Copy, Eq, Hash, Serialize, Deserialize, PartialEq)]
pub enum GpuVendor {
    Amd,
    Intel,
    Nvidia,
    Other,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct GpuStats {
    /// PCI-Adresse, z. B. `gpu:0000:03:00.0`
    pub id: String,
    pub name: String,
    pub vendor: GpuVendor,
    pub driver: Option<String>,
    pub util_pct: Option<f32>,
    pub vram_used_bytes: Option<u64>,
    pub vram_total_bytes: Option<u64>,
    pub clock_mhz: Option<u32>,
    pub power_w: Option<f32>,
    pub temp_c: Option<f32>,
    pub enc_pct: Option<f32>,
    pub dec_pct: Option<f32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FanStats {
    /// z. B. `fan:hwmon2/fan1`
    pub id: String,
    pub label: String,
    pub rpm: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ProcInfo {
    pub pid: i32,
    pub ppid: i32,
    pub name: String,
    pub cmdline: String,
    pub user: Option<String>,
    /// Gruppierung als Anwendung, ermittelt aus Cgroups (`app-*.scope`), Flatpak
    /// oder `.desktop`-Dateien. Systemprozesse haben meist `None`.
    /// Die Liste ist flach; den Prozessbaum baut die UI über `ppid`.
    pub app_id: Option<String>,
    /// Anteil an der gesamten CPU-Kapazität in Prozent (0–100).
    pub cpu_pct: f32,
    pub mem_bytes: u64,
    pub swap_bytes: u64,
    /// Lesen und Schreiben zusammen, in Byte pro Sekunde.
    pub disk_bps: u64,
    pub gpu_pct: Option<f32>,
    pub gpu_mem_bytes: Option<u64>,
}

#[derive(Debug, Clone, Copy, Eq, Hash, Serialize, Deserialize, PartialEq)]
pub enum ServiceScope {
    System,
    User,
}

#[derive(Debug, Clone, Copy, Eq, Hash, Serialize, Deserialize, PartialEq)]
pub enum ServiceFilter {
    Running,
    Failed,
    Stopped,
    Disabled,
}

/// Typ einer systemd-Unit, abgeleitet aus der Endung des Namens.
#[derive(Debug, Clone, Copy, Default, Eq, Hash, Serialize, Deserialize, PartialEq)]
pub enum UnitKind {
    #[default]
    Service,
    Socket,
    Timer,
    Other,
}

impl UnitKind {
    /// Bestimmt den Typ anhand der Endung des Unit-Namens.
    pub fn from_name(name: &str) -> Self {
        if name.ends_with(".service") {
            Self::Service
        } else if name.ends_with(".socket") {
            Self::Socket
        } else if name.ends_with(".timer") {
            Self::Timer
        } else {
            Self::Other
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ServiceInfo {
    pub name: String,
    pub description: String,
    /// systemd `ActiveState`, z. B. `active`, `inactive`, `failed`.
    pub active_state: String,
    /// systemd `SubState`, z. B. `running`, `dead`.
    pub sub_state: String,
    /// systemd `UnitFileState`, z. B. `enabled`, `disabled`, `static`.
    pub unit_file_state: String,
    pub pid: Option<i32>,
    pub mem_bytes: Option<u64>,
    /// Typ der Unit; fehlt das Feld in älteren JSON-Daten, gilt Service.
    #[serde(default)]
    pub kind: UnitKind,
}

impl ServiceInfo {
    /// Prüft einen Filter. Die Filter können sich überschneiden: Ein deaktivierter
    /// Dienst kann gleichzeitig gestoppt sein oder manuell gestartet laufen.
    ///
    /// - `Running`: `sub_state == "running"`
    /// - `Failed`: `active_state == "failed"`
    /// - `Stopped`: `active_state == "inactive"`
    /// - `Disabled`: `unit_file_state == "disabled"`
    pub fn matches(&self, filter: ServiceFilter) -> bool {
        match filter {
            ServiceFilter::Running => self.sub_state == "running",
            ServiceFilter::Failed => self.active_state == "failed",
            ServiceFilter::Stopped => self.active_state == "inactive",
            ServiceFilter::Disabled => self.unit_file_state == "disabled",
        }
    }
}

impl Snapshot {
    /// Serialisiert den Snapshot als eingerücktes JSON.
    pub fn to_json_pretty(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string_pretty(self)
    }

    /// Liest einen Snapshot aus JSON, zum Beispiel die Fixture für UI-Tests.
    pub fn from_json(json: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(json)
    }
}
