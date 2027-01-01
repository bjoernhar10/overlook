use std::fs;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

use tm_core::{Collector, DiskKind, GpuVendor, NetKind, SysRoot};

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/sysroot")
        .join(name)
}

/// Kopiert einen Fixture-Baum in ein temporäres Verzeichnis, damit Zähler
/// für Delta-Tests verändert werden können.
fn copy_fixture(name: &str, tag: &str) -> PathBuf {
    let dst = std::env::temp_dir().join(format!("tm-core-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dst);
    copy_dir(&fixture(name), &dst);
    dst
}

fn copy_dir(src: &Path, dst: &Path) {
    fs::create_dir_all(dst).unwrap();
    for entry in fs::read_dir(src).unwrap().flatten() {
        let from = entry.path();
        let to = dst.join(entry.file_name());
        let meta = fs::symlink_metadata(&from).unwrap();
        if meta.file_type().is_symlink() {
            std::os::unix::fs::symlink(fs::read_link(&from).unwrap(), &to).unwrap();
        } else if meta.is_dir() {
            copy_dir(&from, &to);
        } else {
            fs::copy(&from, &to).unwrap();
        }
    }
}

fn write(root: &Path, rel: &str, content: &str) {
    fs::write(root.join(rel), content).unwrap();
}

fn pause() {
    thread::sleep(Duration::from_millis(50));
}

#[test]
fn cpu_static_values_and_deltas() {
    let root = copy_fixture("basic", "cpu");
    let mut c = Collector::with_root(SysRoot::from_root(&root));

    let first = c.sample().cpu;
    assert_eq!(first.id, "cpu");
    assert_eq!(first.model, "AMD Ryzen 7 5700X 8-Core Processor");
    assert_eq!(first.total_pct, None);
    assert_eq!(first.per_core_pct, vec![None; 4]);
    assert_eq!(first.threads, 4);
    assert_eq!(first.cores, 4);
    // Mittel aus 3000, 3100, 3200, 3300 MHz
    assert_eq!(first.freq_mhz, Some(3150));
    assert_eq!(first.temp_c, Some(52.5));

    // Gesamt: +1500 Ticks, davon +500 idle/iowait -> 66,67 %
    write(
        &root,
        "proc/stat",
        "cpu  1500 0 1000 8400 600 0 0 0 0 0\n\
         cpu0 1000 0 750 4200 250 0 0 0 0 0\n\
         cpu1 500 0 250 4400 250 0 0 0 0 0\n\
         cpu2 0 0 0 0 0 0 0 0 0 0\n\
         cpu3 0 0 0 0 0 0 0 0 0 0\n",
    );
    let second = c.sample().cpu;
    assert!(
        (second.total_pct.unwrap() - 66.6667).abs() < 0.01,
        "{:?}",
        second.total_pct
    );
    // cpu0: +1200 total, +200 idle -> 83,33 %; cpu1: +400 total, +400 idle -> 0 %
    assert!((second.per_core_pct[0].unwrap() - 83.3333).abs() < 0.01);
    assert_eq!(second.per_core_pct[1], Some(0.0));
    assert_eq!(second.per_core_pct[2], Some(0.0));

    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn cpu_temperature_falls_back_to_coretemp() {
    let root = copy_fixture("basic", "coretemp");
    write(&root, "sys/class/hwmon/hwmon0/name", "coretemp");
    write(&root, "sys/class/hwmon/hwmon0/temp1_label", "Package id 0");
    let cpu = Collector::with_root(SysRoot::from_root(&root)).sample().cpu;
    assert_eq!(cpu.temp_c, Some(52.5));
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn memory_from_meminfo() {
    let m = Collector::with_root(SysRoot::from_root(fixture("basic")))
        .sample()
        .mem;
    assert_eq!(m.id, "mem");
    assert_eq!(m.total_bytes, 32_768_000 * 1024);
    assert_eq!(m.available_bytes, 12_000_000 * 1024);
    assert_eq!(m.used_bytes, (32_768_000 - 12_000_000) * 1024);
    assert_eq!(m.swap_total_bytes, 8_388_608 * 1024);
    assert_eq!(m.swap_used_bytes, (8_388_608 - 7_340_032) * 1024);
}

#[test]
fn disks_listing_kinds_and_deltas() {
    let root = copy_fixture("basic", "disk");
    let mut c = Collector::with_root(SysRoot::from_root(&root));
    let first = c.sample().disks;
    let names: Vec<&str> = first.iter().map(|d| d.name.as_str()).collect();
    assert_eq!(names, ["nvme0n1", "sda", "sdb", "vda"]);
    assert!(first
        .iter()
        .all(|d| d.read_bps.is_none() && d.write_bps.is_none() && d.busy_pct.is_none()));

    let nvme = &first[0];
    assert_eq!(nvme.id, "disk:nvme0n1");
    assert_eq!(nvme.model, "Intenso SSD");
    assert_eq!(nvme.kind, DiskKind::Nvme);
    assert_eq!(nvme.capacity_bytes, Some(3_907_029_168 * 512));
    assert_eq!(nvme.temp_c, Some(41.85));
    assert_eq!(first[1].kind, DiskKind::Sata);
    assert_eq!(first[1].model, "CT500MX500SSD1");
    assert_eq!(first[1].temp_c, Some(32.0));
    assert_eq!(first[2].kind, DiskKind::Usb);
    assert_eq!(first[2].temp_c, None);
    assert_eq!(first[3].kind, DiskKind::Other);
    assert_eq!(first[3].model, "vda");

    pause();
    // nvme: +2048 Sektoren gelesen = 1 MiB, +1024 geschrieben = 512 KiB
    write(
        &root,
        "proc/diskstats",
        " 259       0 nvme0n1 100 0 4048 10 50 0 2024 5 0 100 15 0 0 0 0 0 0\n\
           8       0 sda 10 0 400 1 20 0 200 1 0 50 2 0 0 0 0 0 0\n",
    );
    let second = c.sample().disks;
    let nvme = second.iter().find(|d| d.name == "nvme0n1").unwrap();
    assert!(nvme.read_bps.unwrap() > 0);
    assert!((nvme.read_bps.unwrap() as f64 / nvme.write_bps.unwrap() as f64 - 2.0).abs() < 0.01);
    let sda = second.iter().find(|d| d.name == "sda").unwrap();
    assert_eq!(sda.read_bps, Some(0));
    assert_eq!(sda.busy_pct, Some(0.0));

    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn network_interfaces_kinds_and_deltas() {
    let root = copy_fixture("basic", "net");
    let mut c = Collector::with_root(SysRoot::from_root(&root));
    let first = c.sample().nets;
    let names: Vec<&str> = first.iter().map(|n| n.iface.as_str()).collect();
    assert_eq!(names, ["docker0", "enp4s0", "tailscale0", "wg0", "wlan0"]);
    let kind = |n: &str| first.iter().find(|x| x.iface == n).unwrap().kind;
    assert_eq!(kind("enp4s0"), NetKind::Wired);
    assert_eq!(kind("tailscale0"), NetKind::Tailscale);
    assert_eq!(kind("wg0"), NetKind::Vpn);
    assert_eq!(kind("wlan0"), NetKind::Wifi);
    assert_eq!(kind("docker0"), NetKind::Other);
    assert!(first
        .iter()
        .all(|n| n.rx_bps.is_none() && n.tx_bps.is_none()));
    // Kein echtes System: keine Adressen über getifaddrs.
    assert!(first.iter().all(|n| n.ipv4.is_none()));
    assert_eq!(first[1].id, "net:enp4s0");

    pause();
    write(&root, "sys/class/net/enp4s0/statistics/rx_bytes", "200000");
    write(&root, "sys/class/net/enp4s0/statistics/tx_bytes", "75000");
    let second = c.sample().nets;
    let en = second.iter().find(|n| n.iface == "enp4s0").unwrap();
    assert!(en.rx_bps.unwrap() > 0 && en.tx_bps.unwrap() > 0);
    assert!((en.rx_bps.unwrap() as f64 / en.tx_bps.unwrap() as f64 - 4.0).abs() < 0.05);

    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn gpus_amd_intel_nvidia() {
    let root = copy_fixture("basic", "gpu");
    let mut c = Collector::with_root(SysRoot::from_root(&root));
    let first = c.sample().gpus;
    assert_eq!(first.len(), 3, "{first:#?}");

    let intel = first.iter().find(|g| g.vendor == GpuVendor::Intel).unwrap();
    assert_eq!(intel.id, "gpu:0000:03:00.0");
    assert_eq!(intel.name, "Battlemage G21 (Arc B580)");
    assert_eq!(intel.driver.as_deref(), Some("xe"));
    assert_eq!(intel.clock_mhz, Some(1200));
    assert_eq!(intel.temp_c, Some(59.0));
    // xe stellt keine VRAM-Größe und keine Auslastung in sysfs bereit.
    assert_eq!(intel.vram_total_bytes, None);
    assert_eq!(intel.vram_used_bytes, None);
    assert_eq!(intel.util_pct, None);
    // Erste Messung: noch kein Energie-Delta.
    assert_eq!(intel.power_w, None);
    assert_eq!(intel.enc_pct, None);
    assert_eq!(intel.dec_pct, None);

    let amd = first.iter().find(|g| g.vendor == GpuVendor::Amd).unwrap();
    assert_eq!(amd.id, "gpu:0000:0a:00.0");
    assert_eq!(amd.driver.as_deref(), Some("amdgpu"));
    assert_eq!(amd.util_pct, Some(37.0));
    assert_eq!(amd.vram_used_bytes, Some(1_073_741_824));
    assert_eq!(amd.vram_total_bytes, Some(25_769_803_776));
    assert_eq!(amd.temp_c, Some(61.0));
    assert_eq!(amd.power_w, Some(120.0));
    assert_eq!(amd.clock_mhz, Some(2100));

    let nvidia = first
        .iter()
        .find(|g| g.vendor == GpuVendor::Nvidia)
        .unwrap();
    assert_eq!(nvidia.name, "AD102 (GeForce RTX 4090)");
    assert_eq!(nvidia.driver.as_deref(), Some("nvidia"));
    assert_eq!(nvidia.util_pct, None);
    assert_eq!(nvidia.power_w, None);

    pause();
    // +10 J in mindestens 50 ms -> höchstens 200 W, sicher größer 0.
    write(
        &root,
        "sys/devices/pci/0000:03:00.0/hwmon/hwmon4/energy1_input",
        "1010000000",
    );
    let second = c.sample().gpus;
    let intel = second
        .iter()
        .find(|g| g.vendor == GpuVendor::Intel)
        .unwrap();
    let power = intel.power_w.expect("Leistung aus Energie-Delta");
    assert!(power > 0.0 && power <= 200.0, "{power}");

    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn fans_with_labels_and_duplicate_chips() {
    let fans = Collector::with_root(SysRoot::from_root(fixture("basic")))
        .sample()
        .fans;
    let ids: Vec<&str> = fans.iter().map(|f| f.id.as_str()).collect();
    assert_eq!(
        ids,
        [
            "fan:nct6798-hwmon5/fan1",
            "fan:nct6798-hwmon5/fan2",
            "fan:nct6798-hwmon6/fan1",
            "fan:xe/fan1"
        ]
    );
    assert_eq!(fans[0].label, "CPU Fan");
    assert_eq!(fans[0].rpm, Some(850));
    assert_eq!(fans[1].label, "nct6798 fan2");
    assert_eq!(fans[3].rpm, Some(0));
}

#[test]
fn missing_files_yield_empty_or_none() {
    let mut c = Collector::with_root(SysRoot::from_root(fixture("empty")));
    let s = c.sample();
    assert_eq!(s.cpu.total_pct, None);
    assert!(s.cpu.per_core_pct.is_empty());
    assert_eq!(s.cpu.freq_mhz, None);
    assert_eq!(s.cpu.temp_c, None);
    assert_eq!(s.cpu.threads, 0);
    assert_eq!(s.mem.total_bytes, 0);
    assert!(s.disks.is_empty());
    assert!(s.nets.is_empty());
    assert!(s.gpus.is_empty());
    assert!(s.fans.is_empty());

    // Teilweise fehlende Werte: Gerät vorhanden, aber ohne Temperatur.
    let root = copy_fixture("basic", "partial");
    fs::remove_file(root.join("sys/devices/pci/nvme/nvme0/hwmon/hwmon1/temp1_input")).unwrap();
    fs::remove_file(root.join("sys/devices/pci/nvme/nvme0/hwmon/hwmon1/temp2_input")).unwrap();
    fs::remove_dir_all(root.join("sys/class/hwmon/hwmon0")).unwrap();
    fs::remove_file(root.join("sys/class/net/wg0/statistics/rx_bytes")).unwrap();
    let s = Collector::with_root(SysRoot::from_root(&root)).sample();
    assert_eq!(s.cpu.temp_c, None);
    assert_eq!(s.disks[0].temp_c, None);
    assert!(s.nets.iter().any(|n| n.iface == "wg0"));
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn smoke_real_system_does_not_panic() {
    let mut c = Collector::new();
    let first = c.sample();
    assert_eq!(first.cpu.total_pct, None);
    pause();
    let second = c.sample();
    assert!(second.cpu.total_pct.is_some_and(f32::is_finite));
    assert!(second.mem.total_bytes >= second.mem.available_bytes);
    for d in &second.disks {
        assert!(d
            .busy_pct
            .is_none_or(|b| b.is_finite() && (0.0..=100.0).contains(&b)));
    }
    let _ = second.to_json_pretty().unwrap();
}

#[test]
fn xe_gpu_cycles_and_idle_residency_wired_into_snapshot() {
    use std::os::unix::fs::symlink;
    use tm_core::EngineClass;

    let root = std::env::temp_dir().join(format!("overlook-xe-e2e-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);

    // Minimal sysroot with an Intel Arc B580 (xe driver) at PCI 0000:03:00.0
    let pci_dev = root.join("sys/devices/pci0000:00/0000:03:00.0");
    let driver_dir = root.join("sys/bus/pci/drivers/xe");
    let gtidle = pci_dev.join("tile0/gt0/gtidle");
    let drm_card = root.join("sys/class/drm/card0");
    let proc_dir = root.join("proc/5001/fdinfo");

    fs::create_dir_all(&gtidle).unwrap();
    fs::create_dir_all(&driver_dir).unwrap();
    fs::create_dir_all(&drm_card).unwrap();
    fs::create_dir_all(&proc_dir).unwrap();

    fs::write(pci_dev.join("vendor"), "0x8086\n").unwrap();
    fs::write(pci_dev.join("device"), "0xe20b\n").unwrap();
    symlink(&driver_dir, pci_dev.join("driver")).unwrap();
    symlink(&pci_dev, drm_card.join("device")).unwrap();
    fs::write(gtidle.join("idle_residency_ms"), "1000\n").unwrap();

    // Minimal /proc/stat and /proc/meminfo plus AI worker process with xe fdinfo
    fs::write(root.join("proc/stat"), "cpu  100 0 50 850 0 0 0 0 0 0\n").unwrap();
    fs::write(
        root.join("proc/meminfo"),
        "MemTotal:       16384000 kB\nMemAvailable:   12000000 kB\n",
    )
    .unwrap();
    fs::write(
        root.join("proc/5001/stat"),
        "5001 (ai-worker) R 1 5001 5001 0 -1 4194304 0 0 0 0 10 5 0 0 20 0 1 0 100 0 100",
    )
    .unwrap();
    fs::write(
        root.join("proc/5001/status"),
        "Name:\tai-worker\nUid:\t1000\t1000\t1000\t1000\nVmRSS:\t102400 kB\n",
    )
    .unwrap();
    fs::write(
        proc_dir.join("10"),
        "\
drm-driver:\txe
drm-client-id:\t7
drm-pdev:\t0000:03:00.0
drm-cycles-ccs:\t1000
drm-total-cycles-ccs:\t10000
drm-engine-capacity-ccs:\t2
drm-cycles-vcs:\t500
drm-total-cycles-vcs:\t10000
",
    )
    .unwrap();

    let mut collector = Collector::with_root(SysRoot::from_root(&root));
    let first = collector.sample();
    assert_eq!(first.gpus.len(), 1);
    assert_eq!(first.gpus[0].driver.as_deref(), Some("xe"));
    // First tick must not report a fake 0% util_pct.
    assert_eq!(first.gpus[0].util_pct, None);

    // Advance time and update counters:
    // idle_residency_ms unchanged (1000 -> 1000) over >= 50ms -> ~100% device busy.
    // ccs: +1200 cycles out of +1000 total_cycles across capacity 2 -> 60% compute.
    // vcs: +300 cycles out of +1000 total_cycles (capacity 1) -> 30% video decode.
    std::thread::sleep(std::time::Duration::from_millis(60));
    fs::write(
        proc_dir.join("10"),
        "\
drm-driver:\txe
drm-client-id:\t7
drm-pdev:\t0000:03:00.0
drm-cycles-ccs:\t2200
drm-total-cycles-ccs:\t11000
drm-engine-capacity-ccs:\t2
drm-cycles-vcs:\t800
drm-total-cycles-vcs:\t11000
",
    )
    .unwrap();

    let second = collector.sample();
    let gpu = &second.gpus[0];
    let util = gpu.util_pct.expect("xe GPU util_pct must be populated");
    assert!(util > 50.0, "expected high xe GPU busy, got {util}");

    let engines = gpu
        .engines
        .as_ref()
        .expect("xe GPU engine breakdown must be populated");
    let compute = engines
        .iter()
        .find(|e| e.class == EngineClass::Compute)
        .expect("Compute engine must be present");
    assert!(
        (compute.util_pct - 60.0).abs() < 1.0,
        "expected Compute ~60% (divided by capacity 2), got {}",
        compute.util_pct
    );
    let video = engines
        .iter()
        .find(|e| e.class == EngineClass::Video)
        .expect("Video engine must be present");
    assert!(
        (video.util_pct - 30.0).abs() < 1.0,
        "expected Video ~30%, got {}",
        video.util_pct
    );
    assert!(gpu.dec_pct.is_some_and(|d| (d - 30.0).abs() < 1.0));

    let _ = fs::remove_dir_all(&root);
}
