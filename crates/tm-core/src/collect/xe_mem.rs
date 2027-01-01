//! VRAM total and used of an xe device via `DRM_IOCTL_XE_DEVICE_QUERY`
//! (`DRM_XE_DEVICE_QUERY_MEM_REGIONS`). Read-only query.

use std::fs::{File, OpenOptions};
use std::os::fd::AsRawFd;

use super::{file_name, link_name, list_dir};

// struct drm_xe_device_query { u64 extensions; u32 query; u32 size; u64 data; }
#[repr(C)]
#[derive(Default)]
struct DeviceQuery {
    extensions: u64,
    query: u32,
    size: u32,
    data: u64,
}

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct MemRegion {
    mem_class: u16,
    instance: u16,
    min_page_size: u32,
    total_size: u64,
    used: u64,
    cpu_visible_size: u64,
    cpu_visible_used: u64,
    reserved: [u64; 6],
}

const DRM_IOCTL_XE_DEVICE_QUERY: libc::c_ulong = 0xC018_6440;
const DRM_XE_DEVICE_QUERY_MEM_REGIONS: u32 = 1;
const MEM_CLASS_VRAM: u16 = 1;

fn ioctl_query(file: &File, q: &mut DeviceQuery) -> bool {
    // SAFETY: q is a valid, correctly sized drm_xe_device_query.
    let r = unsafe {
        libc::ioctl(
            file.as_raw_fd(),
            DRM_IOCTL_XE_DEVICE_QUERY,
            q as *mut DeviceQuery,
        )
    };
    r == 0
}

fn open_node(path: &std::path::Path) -> Option<File> {
    OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .or_else(|_| OpenOptions::new().read(true).open(path))
        .ok()
}

/// Returns (used, total) VRAM bytes for the xe device with this PCI address.
pub(crate) fn query_vram(pci: &str) -> Option<(u64, u64)> {
    let pci = pci.to_ascii_lowercase();
    for node in list_dir("/sys/class/drm") {
        let name = file_name(&node);
        if !(name.starts_with("renderD") || name.starts_with("card")) || name.contains('-') {
            continue;
        }
        let dev = node.join("device");
        let addr = std::fs::canonicalize(&dev)
            .ok()
            .map(|p| file_name(&p).to_ascii_lowercase());
        if addr.as_deref() != Some(pci.as_str()) {
            continue;
        }
        if link_name(dev.join("driver")).as_deref() != Some("xe") {
            continue;
        }
        let Some(file) = open_node(&std::path::Path::new("/dev/dri").join(&name)) else {
            continue;
        };
        if let Some(v) = query_file(&file) {
            return Some(v);
        }
    }
    None
}

fn query_file(file: &File) -> Option<(u64, u64)> {
    let mut q = DeviceQuery {
        query: DRM_XE_DEVICE_QUERY_MEM_REGIONS,
        ..Default::default()
    };
    if !ioctl_query(file, &mut q) || q.size < 8 {
        return None;
    }
    let mut buf = vec![0u8; q.size as usize];
    q.data = buf.as_mut_ptr() as u64;
    if !ioctl_query(file, &mut q) {
        return None;
    }
    let n = u32::from_ne_bytes(buf[0..4].try_into().ok()?) as usize;
    let region_size = std::mem::size_of::<MemRegion>();
    let mut used = 0u64;
    let mut total = 0u64;
    let mut found = false;
    for i in 0..n {
        let off = 8 + i * region_size;
        if off + region_size > buf.len() {
            break;
        }
        // SAFETY: the slice is large enough and MemRegion is plain data.
        let r: MemRegion =
            unsafe { std::ptr::read_unaligned(buf[off..].as_ptr() as *const MemRegion) };
        if r.mem_class == MEM_CLASS_VRAM {
            used += r.used;
            total += r.total_size;
            found = true;
        }
    }
    (found && total > 0).then_some((used, total))
}
