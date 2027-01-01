//! On-demand process details and per-process TCP/UDP socket lookup from `/proc`.

use std::collections::{HashMap, HashSet};
use std::ffi::CStr;
use std::fs;
use std::io::ErrorKind;
use std::net::{Ipv4Addr, Ipv6Addr};
use std::path::Path;

use crate::collect::SysRoot;
use crate::error::ActionError;
use crate::model::{ProcDetails, ProcSocket, SocketProto};

/// Reads detailed metadata for `pid` from the running system's `/proc`.
pub fn details(pid: i32) -> Result<ProcDetails, ActionError> {
    details_in(&SysRoot::system(), pid)
}

/// Reads detailed metadata for `pid` from a custom [SysRoot] (for tests).
pub fn details_in(root: &SysRoot, pid: i32) -> Result<ProcDetails, ActionError> {
    if pid <= 0 {
        return Err(ActionError::NotFound);
    }
    let dir = root.proc.join(pid.to_string());
    let stat_text = read_proc_file(&dir.join("stat"))?;
    let stat =
        parse_stat(&stat_text).ok_or_else(|| ActionError::Other("invalid /proc stat".into()))?;

    let status_text = fs::read_to_string(dir.join("status")).unwrap_or_default();
    let uid = parse_status_uid(&status_text).unwrap_or(0);
    let threads = parse_status_threads(&status_text).unwrap_or(stat.num_threads.max(1));
    let user = resolve_username(root, uid);

    let cmdline = read_cmdline(&dir.join("cmdline"));
    let exe = fs::read_link(dir.join("exe")).ok();
    let cwd = fs::read_link(dir.join("cwd")).ok();
    let open_fds = fs::read_dir(dir.join("fd")).ok().map(|rd| rd.count());

    let btime = read_btime(&root.proc.join("stat"));
    let clk_tck = clk_tck();
    let start_time_unix = btime.map(|bt| bt.saturating_add(stat.starttime_ticks / clk_tck));

    let cgroup = read_cgroup_v2(&dir.join("cgroup"));
    let unit = cgroup.as_deref().and_then(extract_systemd_unit);

    Ok(ProcDetails {
        pid,
        ppid: stat.ppid,
        name: stat.name,
        state: stat.state,
        cmdline,
        exe,
        cwd,
        uid,
        user,
        threads,
        open_fds,
        start_time_unix,
        nice: stat.nice,
        cgroup,
        unit,
    })
}

/// Lists TCP/UDP sockets owned by `pid` on the running system.
///
/// Returns `Ok(None)` when `/proc/<pid>/fd` is not readable (e.g. another user's process).
/// Returns `Err(ActionError::NotFound)` if the process does not exist.
pub fn sockets(pid: i32) -> Result<Option<Vec<ProcSocket>>, ActionError> {
    sockets_in(&SysRoot::system(), pid)
}

/// Lists TCP/UDP sockets owned by `pid` under a custom [SysRoot] (for tests).
pub fn sockets_in(root: &SysRoot, pid: i32) -> Result<Option<Vec<ProcSocket>>, ActionError> {
    if pid <= 0 {
        return Err(ActionError::NotFound);
    }
    let dir = root.proc.join(pid.to_string());
    if !dir.exists() {
        return Err(ActionError::NotFound);
    }
    let fd_dir = match fs::read_dir(dir.join("fd")) {
        Ok(rd) => rd,
        Err(e) if e.kind() == ErrorKind::PermissionDenied => return Ok(None),
        Err(e) if e.kind() == ErrorKind::NotFound => return Err(ActionError::NotFound),
        Err(_) => return Ok(None),
    };

    let mut inodes = HashSet::new();
    for entry in fd_dir.flatten() {
        if let Ok(target) = fs::read_link(entry.path()) {
            if let Some(inode) = parse_socket_inode(&target.to_string_lossy()) {
                inodes.insert(inode);
            }
        }
    }
    if inodes.is_empty() {
        return Ok(Some(Vec::new()));
    }

    // Prefer /proc/<pid>/net (matches the process's network namespace), fall back to /proc/net.
    let net_dir = if dir.join("net").is_dir() {
        dir.join("net")
    } else {
        root.proc.join("net")
    };

    let mut out = Vec::new();
    for (file, proto) in [
        ("tcp", SocketProto::Tcp),
        ("tcp6", SocketProto::Tcp6),
        ("udp", SocketProto::Udp),
        ("udp6", SocketProto::Udp6),
    ] {
        if let Ok(text) = fs::read_to_string(net_dir.join(file)) {
            parse_proc_net(&text, proto, &inodes, &mut out);
        }
    }
    out.sort_by(|a, b| {
        (a.proto as u8)
            .cmp(&(b.proto as u8))
            .then_with(|| a.local_addr.cmp(&b.local_addr))
            .then_with(|| a.remote_addr.cmp(&b.remote_addr))
            .then_with(|| a.inode.cmp(&b.inode))
    });
    Ok(Some(out))
}

fn read_proc_file(path: &Path) -> Result<String, ActionError> {
    fs::read_to_string(path).map_err(|e| match e.kind() {
        ErrorKind::NotFound => ActionError::NotFound,
        ErrorKind::PermissionDenied => ActionError::PermissionDenied,
        _ => ActionError::Other(e.to_string()),
    })
}

struct StatFields {
    name: String,
    state: String,
    ppid: i32,
    nice: i32,
    num_threads: u32,
    starttime_ticks: u64,
}

fn parse_stat(text: &str) -> Option<StatFields> {
    let open = text.find('(')?;
    let close = text.rfind(')')?;
    if close <= open {
        return None;
    }
    let name = text[open + 1..close].to_string();
    let rest: Vec<&str> = text[close + 1..].split_whitespace().collect();
    // rest[0] = state (field 3), rest[1] = ppid (field 4),
    // rest[16] = nice (field 19), rest[17] = num_threads (field 20),
    // rest[19] = starttime (field 22).
    let state = (*rest.first()?).to_string();
    let ppid = rest.get(1)?.parse::<i32>().ok()?;
    let nice = rest
        .get(16)
        .and_then(|s| s.parse::<i32>().ok())
        .unwrap_or(0);
    let num_threads = rest
        .get(17)
        .and_then(|s| s.parse::<u32>().ok())
        .unwrap_or(1);
    let starttime_ticks = rest
        .get(19)
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(0);
    Some(StatFields {
        name,
        state,
        ppid,
        nice,
        num_threads,
        starttime_ticks,
    })
}

fn parse_status_uid(text: &str) -> Option<u32> {
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("Uid:") {
            return rest.split_whitespace().next()?.parse::<u32>().ok();
        }
    }
    None
}

fn parse_status_threads(text: &str) -> Option<u32> {
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("Threads:") {
            return rest.trim().parse::<u32>().ok();
        }
    }
    None
}

fn read_cmdline(path: &Path) -> Vec<String> {
    let Ok(bytes) = fs::read(path) else {
        return Vec::new();
    };
    if bytes.is_empty() {
        return Vec::new();
    }
    let mut parts: Vec<String> = bytes
        .split(|&b| b == 0)
        .map(|s| String::from_utf8_lossy(s).into_owned())
        .collect();
    while parts.last().is_some_and(String::is_empty) {
        parts.pop();
    }
    parts
}

fn read_btime(proc_stat: &Path) -> Option<u64> {
    let text = fs::read_to_string(proc_stat).ok()?;
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("btime ") {
            return rest.trim().parse::<u64>().ok();
        }
    }
    None
}

fn clk_tck() -> u64 {
    // SAFETY: sysconf(_SC_CLK_TCK) is thread-safe and takes no pointers.
    let v = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
    if v > 0 {
        v as u64
    } else {
        100
    }
}

fn read_cgroup_v2(path: &Path) -> Option<String> {
    let text = fs::read_to_string(path).ok()?;
    for line in text.lines() {
        if let Some(cg) = line.strip_prefix("0::") {
            let trimmed = cg.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

fn extract_systemd_unit(cgroup: &str) -> Option<String> {
    cgroup
        .rsplit('/')
        .find(|seg| {
            seg.ends_with(".service")
                || seg.ends_with(".scope")
                || seg.ends_with(".socket")
                || seg.ends_with(".timer")
        })
        .map(ToString::to_string)
}

fn resolve_username(root: &SysRoot, uid: u32) -> Option<String> {
    if !root.is_system() {
        let etc_passwd = root
            .proc
            .parent()
            .unwrap_or_else(|| Path::new("/"))
            .join("etc/passwd");
        return lookup_passwd_file(&etc_passwd, uid);
    }
    if let Some(name) = getpwuid_name(uid) {
        return Some(name);
    }
    lookup_passwd_file(Path::new("/etc/passwd"), uid)
}

fn lookup_passwd_file(path: &Path, uid: u32) -> Option<String> {
    let text = fs::read_to_string(path).ok()?;
    let mut map: HashMap<u32, String> = HashMap::new();
    for line in text.lines() {
        let mut cols = line.split(':');
        let Some(name) = cols.next() else { continue };
        let _pw = cols.next();
        let Some(uid_str) = cols.next() else { continue };
        if let Ok(id) = uid_str.parse::<u32>() {
            map.entry(id).or_insert_with(|| name.to_string());
        }
    }
    map.remove(&uid)
}

fn getpwuid_name(uid: u32) -> Option<String> {
    let mut buf = vec![0u8; 4096];
    let mut pwd = std::mem::MaybeUninit::<libc::passwd>::uninit();
    let mut result: *mut libc::passwd = std::ptr::null_mut();
    // SAFETY: getpwuid_r writes into `pwd` and `buf`, returning 0 on success.
    let rc = unsafe {
        libc::getpwuid_r(
            uid,
            pwd.as_mut_ptr(),
            buf.as_mut_ptr().cast::<libc::c_char>(),
            buf.len(),
            &mut result,
        )
    };
    if rc != 0 || result.is_null() {
        return None;
    }
    // SAFETY: `result` is non-null and points to initialized `pwd` whose `pw_name` is NUL-terminated.
    let name_ptr = unsafe { (*result).pw_name };
    if name_ptr.is_null() {
        return None;
    }
    let cstr = unsafe { CStr::from_ptr(name_ptr) };
    Some(cstr.to_string_lossy().into_owned())
}

fn parse_socket_inode(target: &str) -> Option<u64> {
    target
        .strip_prefix("socket:[")
        .and_then(|s| s.strip_suffix(']'))
        .and_then(|s| s.parse::<u64>().ok())
}

fn parse_proc_net(
    text: &str,
    proto: SocketProto,
    inodes: &HashSet<u64>,
    out: &mut Vec<ProcSocket>,
) {
    let is_v6 = matches!(proto, SocketProto::Tcp6 | SocketProto::Udp6);
    for line in text.lines().skip(1) {
        let cols: Vec<&str> = line.split_whitespace().collect();
        // Columns: sl local_address rem_address st tx_queue:rx_queue tr:tm->when retrnsmt uid timeout inode ...
        if cols.len() < 10 {
            continue;
        }
        let Ok(inode) = cols[9].parse::<u64>() else {
            continue;
        };
        if !inodes.contains(&inode) {
            continue;
        }
        let Some(local_addr) = decode_addr_port(cols[1], is_v6) else {
            continue;
        };
        let Some(remote_addr) = decode_addr_port(cols[2], is_v6) else {
            continue;
        };
        let state = decode_state(cols[3]).to_string();
        out.push(ProcSocket {
            proto,
            local_addr,
            remote_addr,
            state,
            inode,
        });
    }
}

fn decode_addr_port(hex: &str, is_v6: bool) -> Option<String> {
    let (addr_hex, port_hex) = hex.split_once(':')?;
    let port = u16::from_str_radix(port_hex, 16).ok()?;
    if !is_v6 {
        if addr_hex.len() != 8 {
            return None;
        }
        let raw = u32::from_str_radix(addr_hex, 16).ok()?;
        let bytes = raw.to_le_bytes();
        let ip = Ipv4Addr::new(bytes[0], bytes[1], bytes[2], bytes[3]);
        Some(format!("{ip}:{port}"))
    } else {
        if addr_hex.len() != 32 {
            return None;
        }
        let mut bytes = [0u8; 16];
        for word_idx in 0..4 {
            let chunk = &addr_hex[word_idx * 8..(word_idx + 1) * 8];
            let word = u32::from_str_radix(chunk, 16).ok()?;
            let le = word.to_le_bytes();
            bytes[word_idx * 4..word_idx * 4 + 4].copy_from_slice(&le);
        }
        let ip = Ipv6Addr::from(bytes);
        Some(format!("[{ip}]:{port}"))
    }
}

fn decode_state(hex: &str) -> &'static str {
    match u8::from_str_radix(hex, 16).ok() {
        Some(0x01) => "ESTABLISHED",
        Some(0x02) => "SYN_SENT",
        Some(0x03) => "SYN_RECV",
        Some(0x04) => "FIN_WAIT1",
        Some(0x05) => "FIN_WAIT2",
        Some(0x06) => "TIME_WAIT",
        Some(0x07) => "CLOSE",
        Some(0x08) => "CLOSE_WAIT",
        Some(0x09) => "LAST_ACK",
        Some(0x0A) => "LISTEN",
        Some(0x0B) => "CLOSING",
        _ => "UNKNOWN",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;
    use std::path::PathBuf;

    fn temp_root(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "overlook-proc-details-{tag}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("proc/4242/fd")).unwrap();
        fs::create_dir_all(dir.join("proc/net")).unwrap();
        fs::create_dir_all(dir.join("sys")).unwrap();
        fs::create_dir_all(dir.join("etc")).unwrap();
        dir
    }

    #[test]
    fn details_and_sockets_from_fixture() {
        let root_dir = temp_root("fixture");
        fs::write(
            root_dir.join("etc/passwd"),
            "user:x:1000:1000:User:/home/user:/bin/bash\n",
        )
        .unwrap();
        fs::write(
            root_dir.join("proc/stat"),
            "cpu  1 0 1 10 0 0 0 0 0 0\nbtime 1700000000\n",
        )
        .unwrap();
        let stat =
            "4242 (demo-app) S 1000 4242 1000 0 -1 4194304 0 0 0 0 10 5 0 0 25 5 4 0 36000 0 0";
        fs::write(root_dir.join("proc/4242/stat"), stat).unwrap();
        fs::write(
            root_dir.join("proc/4242/status"),
            "Name:\tdemo-app\nUid:\t1000\t1000\t1000\t1000\nThreads:\t4\n",
        )
        .unwrap();
        fs::write(
            root_dir.join("proc/4242/cmdline"),
            b"/usr/bin/demo-app\0--port\08080\0",
        )
        .unwrap();
        fs::write(
            root_dir.join("proc/4242/cgroup"),
            "0::/user.slice/user-1000.slice/user@1000.service/app.slice/app-demo.scope\n",
        )
        .unwrap();
        symlink("/usr/bin/demo-app", root_dir.join("proc/4242/exe")).unwrap();
        symlink("/home/user/project", root_dir.join("proc/4242/cwd")).unwrap();
        symlink("socket:[12345]", root_dir.join("proc/4242/fd/3")).unwrap();
        symlink("socket:[67890]", root_dir.join("proc/4242/fd/4")).unwrap();
        symlink("/dev/null", root_dir.join("proc/4242/fd/5")).unwrap();

        let tcp = "\
  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode
   0: 0A0200C0:01BB 076433C6:C800 01 00000000:00000000 00:00000000 00000000  1000        0 12345 1 0
";
        fs::write(root_dir.join("proc/net/tcp"), tcp).unwrap();

        let udp6 = "\
  sl  local_address                         remote_address                        st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode
   0: B80D0120000000000000000001000000:1F90 00000000000000000000000000000000:0000 07 00000000:00000000 00:00000000 00000000  1000        0 67890 1 0
";
        fs::write(root_dir.join("proc/net/udp6"), udp6).unwrap();

        let sysroot = SysRoot::from_root(&root_dir);
        let d = details_in(&sysroot, 4242).unwrap();
        assert_eq!(d.pid, 4242);
        assert_eq!(d.ppid, 1000);
        assert_eq!(d.name, "demo-app");
        assert_eq!(d.state, "S");
        assert_eq!(d.cmdline, vec!["/usr/bin/demo-app", "--port", "8080"]);
        assert_eq!(d.exe, Some(PathBuf::from("/usr/bin/demo-app")));
        assert_eq!(d.cwd, Some(PathBuf::from("/home/user/project")));
        assert_eq!(d.uid, 1000);
        assert_eq!(d.user.as_deref(), Some("user"));
        assert_eq!(d.threads, 4);
        assert_eq!(d.open_fds, Some(3));
        assert_eq!(d.nice, 5);
        assert_eq!(d.start_time_unix, Some(1700000000 + 36000 / clk_tck()));
        assert_eq!(d.unit.as_deref(), Some("app-demo.scope"));

        let socks = sockets_in(&sysroot, 4242).unwrap().unwrap();
        assert_eq!(socks.len(), 2);
        assert_eq!(socks[0].proto, SocketProto::Tcp);
        assert_eq!(socks[0].local_addr, "192.0.2.10:443");
        assert_eq!(socks[0].remote_addr, "198.51.100.7:51200");
        assert_eq!(socks[0].state, "ESTABLISHED");
        assert_eq!(socks[0].inode, 12345);

        assert_eq!(socks[1].proto, SocketProto::Udp6);
        assert_eq!(socks[1].local_addr, "[2001:db8::1]:8080");
        assert_eq!(socks[1].remote_addr, "[::]:0");
        assert_eq!(socks[1].state, "CLOSE");
        assert_eq!(socks[1].inode, 67890);

        assert_eq!(details_in(&sysroot, 99999), Err(ActionError::NotFound));
        assert_eq!(sockets_in(&sysroot, 99999), Err(ActionError::NotFound));

        let _ = fs::remove_dir_all(&root_dir);
    }

    #[test]
    fn details_works_on_current_process() {
        let pid = std::process::id() as i32;
        let d = details(pid).unwrap();
        assert_eq!(d.pid, pid);
        assert!(d.threads >= 1);
        assert!(d.open_fds.is_some());
        assert!(d.exe.is_some());
        assert!(d.cwd.is_some());
    }
}
