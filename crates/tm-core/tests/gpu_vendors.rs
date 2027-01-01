//! Fixture-based tests for multi-vendor GPU support: amdgpu, i915, xe
//! (multi-tile/multi-GT), nouveau, and multi-GPU setups.

use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::thread::sleep;
use std::time::Duration;

use tm_core::collect::{Collector, SysRoot};
use tm_core::{EngineClass, GpuVendor};

fn tmp_root(tag: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("overlook-gpu-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&p);
    fs::create_dir_all(p.join("proc")).unwrap();
    fs::write(p.join("proc/stat"), "cpu  100 0 50 850 0 0 0 0 0 0\n").unwrap();
    fs::write(
        p.join("proc/meminfo"),
        "MemTotal:       16384000 kB\nMemAvailable:   12000000 kB\n",
    )
    .unwrap();
    p
}

fn add_proc(root: &Path, pid: i32, name: &str, fdinfo: &str) -> PathBuf {
    let pdir = root.join("proc").join(pid.to_string());
    let fdir = pdir.join("fdinfo");
    fs::create_dir_all(&fdir).unwrap();
    fs::write(
        pdir.join("stat"),
        format!("{pid} ({name}) R 1 {pid} {pid} 0 -1 4194304 0 0 0 0 10 5 0 0 20 0 1 0 100 0 100"),
    )
    .unwrap();
    fs::write(
        pdir.join("status"),
        format!("Name:\t{name}\nUid:\t1000\t1000\t1000\t1000\nVmRSS:\t65536 kB\n"),
    )
    .unwrap();
    let fpath = fdir.join("10");
    fs::write(&fpath, fdinfo).unwrap();
    fpath
}

fn add_drm_card(
    root: &Path,
    card_name: &str,
    pci_addr: &str,
    vendor_hex: &str,
    device_hex: &str,
    driver: &str,
) -> (PathBuf, PathBuf) {
    let pci_dev = root.join("sys/devices/pci0000:00").join(pci_addr);
    let driver_dir = root.join("sys/bus/pci/drivers").join(driver);
    let card_dir = root.join("sys/class/drm").join(card_name);
    fs::create_dir_all(&pci_dev).unwrap();
    fs::create_dir_all(&driver_dir).unwrap();
    fs::create_dir_all(&card_dir).unwrap();
    fs::write(pci_dev.join("vendor"), format!("{vendor_hex}\n")).unwrap();
    fs::write(pci_dev.join("device"), format!("{device_hex}\n")).unwrap();
    symlink(&driver_dir, pci_dev.join("driver")).unwrap();
    symlink(&pci_dev, card_dir.join("device")).unwrap();
    (card_dir, pci_dev)
}

fn read_fixture(rel: &str) -> String {
    let p = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/gpu")
        .join(rel);
    fs::read_to_string(p).unwrap()
}

#[test]
fn amdgpu_full_metrics_and_all_engines() {
    let root = tmp_root("amdgpu");
    let (_, dev) = add_drm_card(&root, "card0", "0000:03:00.0", "0x1002", "0x7590", "amdgpu");

    fs::write(dev.join("gpu_busy_percent"), "64\n").unwrap();
    fs::write(dev.join("mem_info_vram_used"), "4294967296\n").unwrap();
    fs::write(dev.join("mem_info_vram_total"), "17179869184\n").unwrap();
    fs::write(dev.join("mem_info_gtt_used"), "536870912\n").unwrap();
    fs::write(dev.join("mem_info_gtt_total"), "16106127360\n").unwrap();
    fs::write(
        dev.join("pp_dpm_sclk"),
        "0: 500Mhz\n1: 2150Mhz *\n2: 2600Mhz\n",
    )
    .unwrap();
    fs::write(dev.join("pp_dpm_mclk"), "0: 96Mhz\n1: 1250Mhz *\n").unwrap();

    let hw = dev.join("hwmon/hwmon1");
    fs::create_dir_all(&hw).unwrap();
    fs::write(hw.join("temp1_label"), "edge\n").unwrap();
    fs::write(hw.join("temp1_input"), "62500\n").unwrap();
    fs::write(hw.join("power1_average"), "145500000\n").unwrap();
    fs::write(hw.join("fan1_input"), "1650\n").unwrap();
    fs::write(hw.join("pwm1"), "128\n").unwrap();

    let fd1 = read_fixture("amdgpu/fdinfo.txt");
    let fd_path = add_proc(&root, 4001, "renderer", &fd1);

    let mut c = Collector::with_root(SysRoot::from_root(&root));
    let s1 = c.sample();
    assert_eq!(s1.gpus.len(), 1);
    let g1 = &s1.gpus[0];
    assert_eq!(g1.vendor, GpuVendor::Amd);
    assert_eq!(g1.driver.as_deref(), Some("amdgpu"));
    assert_eq!(g1.util_pct, Some(64.0));
    assert_eq!(g1.vram_used_bytes, Some(4294967296));
    assert_eq!(g1.vram_total_bytes, Some(17179869184));
    assert_eq!(g1.gtt_used_bytes, Some(536870912));
    assert_eq!(g1.gtt_total_bytes, Some(16106127360));
    assert_eq!(g1.clock_mhz, Some(2150));
    assert_eq!(g1.mem_clock_mhz, Some(1250));
    assert_eq!(g1.temp_c, Some(62.5));
    assert!((g1.power_w.unwrap() - 145.5).abs() < 0.01);
    assert_eq!(g1.fan_rpm, Some(1650));
    assert!(g1.fan_pct.is_some_and(|p| (p - 50.196).abs() < 0.5));

    sleep(Duration::from_millis(60));
    let fd2 = fd1
        .replace(
            "drm-engine-gfx:\t100000000 ns",
            "drm-engine-gfx:\t130000000 ns",
        )
        .replace(
            "drm-engine-compute:\t200000000 ns",
            "drm-engine-compute:\t215000000 ns",
        )
        .replace(
            "drm-engine-dma:\t50000000 ns",
            "drm-engine-dma:\t55000000 ns",
        )
        .replace(
            "drm-engine-enc_1:\t30000000 ns",
            "drm-engine-enc_1:\t42000000 ns",
        )
        .replace(
            "drm-engine-jpeg:\t40000000 ns",
            "drm-engine-jpeg:\t52000000 ns",
        );
    fs::write(&fd_path, fd2).unwrap();

    let s2 = c.sample();
    let g2 = &s2.gpus[0];
    let engines = g2
        .engines
        .as_ref()
        .expect("amdgpu engines must be populated");
    assert!(engines
        .iter()
        .any(|e| e.class == EngineClass::Render && e.util_pct > 0.0));
    assert!(engines
        .iter()
        .any(|e| e.class == EngineClass::Compute && e.util_pct > 0.0));
    assert!(engines
        .iter()
        .any(|e| e.class == EngineClass::Copy && e.util_pct > 0.0));
    assert!(engines
        .iter()
        .any(|e| e.class == EngineClass::Video && e.util_pct > 0.0));
    assert!(engines
        .iter()
        .any(|e| e.class == EngineClass::VideoEnhance && e.util_pct > 0.0));
    assert!(g2.enc_pct.is_some_and(|v| v > 0.0));
    assert!(g2.dec_pct.is_some_and(|v| v > 0.0));

    let proc = s2.processes.iter().find(|p| p.pid == 4001).unwrap();
    assert_eq!(proc.gpu_mem_bytes, Some(524288 * 1024));
    assert!(proc.gpu_pct.is_some_and(|v| v > 0.0));

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn i915_rc6_lmem_hwmon_and_engines() {
    let root = tmp_root("i915");
    let (card, dev) = add_drm_card(&root, "card0", "0000:00:02.0", "0x8086", "0x56a0", "i915");

    fs::create_dir_all(card.join("power")).unwrap();
    fs::write(card.join("power/rc6_residency_ms"), "5000\n").unwrap();
    fs::write(dev.join("lmem_total_bytes"), "8589934592\n").unwrap();
    fs::write(dev.join("lmem_used_bytes"), "1073741824\n").unwrap();
    fs::write(card.join("gt_act_freq_mhz"), "1450\n").unwrap();

    let hw = dev.join("hwmon/hwmon2");
    fs::create_dir_all(&hw).unwrap();
    fs::write(hw.join("energy1_label"), "card\n").unwrap();
    fs::write(hw.join("energy1_input"), "10000000\n").unwrap();
    fs::write(hw.join("temp1_label"), "pkg\n").unwrap();
    fs::write(hw.join("temp1_input"), "54000\n").unwrap();

    let fd1 = read_fixture("i915/fdinfo.txt");
    let fd_path = add_proc(&root, 4002, "vaapi-worker", &fd1);

    let mut c = Collector::with_root(SysRoot::from_root(&root));
    let s1 = c.sample();
    assert_eq!(s1.gpus[0].util_pct, None);
    assert_eq!(s1.gpus[0].vram_total_bytes, Some(8589934592));
    assert_eq!(s1.gpus[0].vram_used_bytes, Some(1073741824));
    assert_eq!(s1.gpus[0].clock_mhz, Some(1450));
    assert_eq!(s1.gpus[0].temp_c, Some(54.0));

    sleep(Duration::from_millis(60));
    // rc6 unchanged -> ~100% busy; energy +3_000_000 uJ over ~0.06s -> ~50W
    fs::write(hw.join("energy1_input"), "13000000\n").unwrap();
    let fd2 = fd1
        .replace(
            "drm-engine-render:\t100000000 ns",
            "drm-engine-render:\t120000000 ns",
        )
        .replace(
            "drm-engine-video:\t80000000 ns",
            "drm-engine-video:\t105000000 ns",
        )
        .replace(
            "drm-engine-compute:\t90000000 ns",
            "drm-engine-compute:\t110000000 ns",
        );
    fs::write(&fd_path, fd2).unwrap();

    let s2 = c.sample();
    let g2 = &s2.gpus[0];
    assert!(g2.util_pct.is_some_and(|u| u > 50.0));
    assert!(g2.power_w.is_some_and(|w| w > 5.0));
    let engines = g2.engines.as_ref().expect("i915 engines must be populated");
    assert!(engines
        .iter()
        .any(|e| e.class == EngineClass::Render && e.util_pct > 0.0));
    assert!(engines
        .iter()
        .any(|e| e.class == EngineClass::Video && e.util_pct > 0.0));
    assert!(engines
        .iter()
        .any(|e| e.class == EngineClass::Compute && e.util_pct > 0.0));

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn xe_multi_tile_per_gt_max_and_energy_power() {
    let root = tmp_root("xe-multitile");
    let (_, dev) = add_drm_card(&root, "card0", "0000:03:00.0", "0x8086", "0xe20b", "xe");

    // Two tiles, three GTs
    for (tile, gt, idle_ms, freq) in [
        ("tile0", "gt0", "1000", "900"),
        ("tile0", "gt1", "1000", "2400"),
        ("tile1", "gt0", "1000", "1500"),
    ] {
        let g = dev.join(tile).join(gt);
        fs::create_dir_all(g.join("gtidle")).unwrap();
        fs::create_dir_all(g.join("freq0")).unwrap();
        fs::write(g.join("gtidle/idle_residency_ms"), format!("{idle_ms}\n")).unwrap();
        fs::write(g.join("freq0/act_freq"), format!("{freq}\n")).unwrap();
    }
    fs::create_dir_all(dev.join("tile0/vram0")).unwrap();
    fs::create_dir_all(dev.join("tile1/vram0")).unwrap();
    fs::write(dev.join("tile0/vram0/total_bytes"), "6442450944\n").unwrap();
    fs::write(dev.join("tile0/vram0/used_bytes"), "2147483648\n").unwrap();
    fs::write(dev.join("tile1/vram0/total_bytes"), "6442450944\n").unwrap();
    fs::write(dev.join("tile1/vram0/used_bytes"), "1073741824\n").unwrap();

    let hw = dev.join("hwmon/hwmon3");
    fs::create_dir_all(&hw).unwrap();
    fs::write(hw.join("energy1_label"), "card\n").unwrap();
    fs::write(hw.join("energy1_input"), "50000000\n").unwrap();

    let fd1 = read_fixture("xe_multitile/fdinfo.txt");
    let fd_path = add_proc(&root, 4003, "llm-server", &fd1);

    let mut c = Collector::with_root(SysRoot::from_root(&root));
    let s1 = c.sample();
    assert_eq!(s1.gpus[0].clock_mhz, Some(2400));
    assert_eq!(s1.gpus[0].vram_total_bytes, Some(12884901888));
    assert_eq!(s1.gpus[0].vram_used_bytes, Some(3221225472));

    sleep(Duration::from_millis(60));
    // tile0/gt0 completely idle (+60ms), tile0/gt1 completely busy (+0ms), tile1/gt0 idle (+60ms)
    fs::write(dev.join("tile0/gt0/gtidle/idle_residency_ms"), "1060\n").unwrap();
    fs::write(dev.join("tile1/gt0/gtidle/idle_residency_ms"), "1060\n").unwrap();
    fs::write(hw.join("energy1_input"), "56000000\n").unwrap();

    // ccs: +2000 cycles out of +1000 total_cycles, capacity 4 => 50%
    let fd2 = fd1
        .replace("drm-cycles-ccs:\t200", "drm-cycles-ccs:\t2200")
        .replace(":\t1000\n", ":\t2000\n");
    fs::write(&fd_path, fd2).unwrap();

    let s2 = c.sample();
    let g2 = &s2.gpus[0];
    assert!(
        g2.util_pct.is_some_and(|u| u > 80.0),
        "expected max across GTs > 80%, got {:?}",
        g2.util_pct
    );
    assert!(g2.power_w.is_some_and(|w| w > 10.0));
    let engines = g2.engines.as_ref().unwrap();
    let ccs = engines
        .iter()
        .find(|e| e.class == EngineClass::Compute)
        .unwrap();
    assert!((ccs.util_pct - 50.0).abs() < 1.0, "got {}", ccs.util_pct);

    let proc = s2.processes.iter().find(|p| p.pid == 4003).unwrap();
    assert_eq!(proc.gpu_mem_bytes, Some((262144 + 131072) * 1024));

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn nouveau_hwmon_and_generic_fdinfo() {
    let root = tmp_root("nouveau");
    let (_, dev) = add_drm_card(
        &root,
        "card0",
        "0000:0a:00.0",
        "0x10de",
        "0x2684",
        "nouveau",
    );

    let hw = dev.join("hwmon/hwmon4");
    fs::create_dir_all(&hw).unwrap();
    fs::write(hw.join("temp1_input"), "48000\n").unwrap();
    fs::write(hw.join("power1_input"), "25000000\n").unwrap();
    fs::write(hw.join("fan1_input"), "1100\n").unwrap();

    let fd1 = read_fixture("nouveau/fdinfo.txt");
    let fd_path = add_proc(&root, 4004, "glxgears", &fd1);

    let mut c = Collector::with_root(SysRoot::from_root(&root));
    let s1 = c.sample();
    assert_eq!(s1.gpus[0].vendor, GpuVendor::Nvidia);
    assert_eq!(s1.gpus[0].driver.as_deref(), Some("nouveau"));
    assert_eq!(s1.gpus[0].temp_c, Some(48.0));
    assert_eq!(s1.gpus[0].power_w, Some(25.0));
    assert_eq!(s1.gpus[0].fan_rpm, Some(1100));

    sleep(Duration::from_millis(60));
    let fd2 = fd1.replace(
        "drm-engine-render:\t100000000 ns",
        "drm-engine-render:\t130000000 ns",
    );
    fs::write(&fd_path, fd2).unwrap();

    let s2 = c.sample();
    let g2 = &s2.gpus[0];
    assert!(g2.util_pct.is_some_and(|u| u > 0.0));
    assert_eq!(g2.vram_used_bytes, Some(65536 * 1024));

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn multi_gpu_stable_pci_ids_sorted() {
    let root = tmp_root("multigpu");
    add_drm_card(
        &root,
        "card2",
        "0000:0A:00.0",
        "0x10de",
        "0x2704",
        "nouveau",
    );
    add_drm_card(&root, "card0", "0000:03:00.0", "0x1002", "0x744c", "amdgpu");
    add_drm_card(&root, "card1", "0000:00:02.0", "0x8086", "0xe20b", "xe");

    let mut c = Collector::with_root(SysRoot::from_root(&root));
    let s = c.sample();
    let ids: Vec<&str> = s.gpus.iter().map(|g| g.id.as_str()).collect();
    assert_eq!(
        ids,
        ["gpu:0000:00:02.0", "gpu:0000:03:00.0", "gpu:0000:0a:00.0"]
    );
    assert_eq!(s.gpus[0].vendor, GpuVendor::Intel);
    assert_eq!(s.gpus[1].vendor, GpuVendor::Amd);
    assert_eq!(s.gpus[2].vendor, GpuVendor::Nvidia);

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn runtime_suspended_gpu_is_skipped_and_never_populated() {
    let root = tmp_root("runtime-suspend");

    // Card 0: runtime-suspended amdgpu dGPU (has sysfs metrics that must NOT be read)
    let (_, dev0) = add_drm_card(&root, "card0", "0000:03:00.0", "0x1002", "0x7590", "amdgpu");
    fs::write(dev0.join("gpu_busy_percent"), "88\n").unwrap();
    fs::write(dev0.join("mem_info_vram_used"), "1073741824\n").unwrap();
    fs::write(dev0.join("mem_info_vram_total"), "17179869184\n").unwrap();
    let hw0 = dev0.join("hwmon/hwmon1");
    fs::create_dir_all(&hw0).unwrap();
    fs::write(hw0.join("temp1_input"), "55000\n").unwrap();
    fs::write(hw0.join("power1_average"), "45000000\n").unwrap();
    let pci_pm0 = root.join("sys/bus/pci/devices/0000:03:00.0/power");
    fs::create_dir_all(&pci_pm0).unwrap();
    fs::write(pci_pm0.join("runtime_status"), "suspended\n").unwrap();

    // Card 1: active Intel iGPU
    let (_, dev1) = add_drm_card(&root, "card1", "0000:00:02.0", "0x8086", "0x56a0", "i915");
    fs::write(dev1.join("lmem_total_bytes"), "4294967296\n").unwrap();
    let pci_pm1 = root.join("sys/bus/pci/devices/0000:00:02.0/power");
    fs::create_dir_all(&pci_pm1).unwrap();
    fs::write(pci_pm1.join("runtime_status"), "active\n").unwrap();

    let mut c = Collector::with_root(SysRoot::from_root(&root));
    let s = c.sample();
    assert_eq!(s.gpus.len(), 2);

    let igpu = s.gpus.iter().find(|g| g.id == "gpu:0000:00:02.0").unwrap();
    assert!(!igpu.suspended);
    assert_eq!(igpu.vram_total_bytes, Some(4294967296));

    let dgpu = s.gpus.iter().find(|g| g.id == "gpu:0000:03:00.0").unwrap();
    assert!(dgpu.suspended);
    assert_eq!(dgpu.util_pct, None);
    assert_eq!(dgpu.vram_used_bytes, None);
    assert_eq!(dgpu.vram_total_bytes, None);
    assert_eq!(dgpu.clock_mhz, None);
    assert_eq!(dgpu.temp_c, None);
    assert_eq!(dgpu.power_w, None);
    assert_eq!(dgpu.engines, None);

    let _ = fs::remove_dir_all(&root);
}
