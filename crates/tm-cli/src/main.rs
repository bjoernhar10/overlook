use std::process::ExitCode;
use std::time::Duration;

use tm_core::{
    autostart, mock_snapshot, procs, services, ActionError, HistoryWindow, Sampler, ServiceScope,
};

const USAGE: &str = "Usage:
  overlook-cli                       Print real measurements as JSON (two samples 1 s apart)
  overlook-cli --mock                Print a sample snapshot as JSON
  overlook-cli --procs               Print the 30 processes with the highest CPU load as JSON
  overlook-cli proc <pid>            Print detailed process metadata and TCP/UDP sockets as JSON
  overlook-cli renice <pid> <nice>   Change process priority (-20..=19)
  overlook-cli autostart             List XDG and systemd user autostart entries as JSON
  overlook-cli autostart enable <id> Enable an autostart entry
  overlook-cli autostart disable <id> Disable an autostart entry
  overlook-cli history [--window 1m|5m|15m] [--samples N] [--interval MS]
                                     Collect device-level history samples and print as JSON
  overlook-cli --term <pid>          End a process with SIGTERM
  overlook-cli --kill <pid>          End a process with SIGKILL
  overlook-cli --services system     Print systemd system services
  overlook-cli --services user       Print systemd user services
  overlook-cli --services system --mock   Print sample services (also --mock --services ...)
  overlook-cli --start <unit> [--user]    Start a service (without --user: system scope)
  overlook-cli --stop <unit> [--user]     Stop a service
  overlook-cli --restart <unit> [--user]  Restart a service
  overlook-cli gather --stream [--interval-ms MS] [--count N]
                                     Emit NDJSON snapshots on stdout (host gatherer for Flatpak)
  overlook-cli bench [--ticks N] [--procs N] [--live]
                                     Benchmark sampling tick overhead (synthetic or live)
  overlook-cli --help                Print this help";

enum ServiceAction {
    Start,
    Stop,
    Restart,
}

enum Output {
    Live,
    Mock,
    Procs,
    ProcDetails(i32),
    Renice {
        pid: i32,
        nice: i32,
    },
    AutostartList,
    AutostartToggle {
        id: String,
        enabled: bool,
    },
    History {
        window: HistoryWindow,
        samples: usize,
        interval_ms: u64,
    },
    Term(i32),
    Kill(i32),
    Services {
        scope: ServiceScope,
        mock: bool,
    },
    ServiceAction {
        action: ServiceAction,
        name: String,
        scope: ServiceScope,
    },
    Gather {
        interval_ms: u64,
        count: Option<usize>,
    },
    Bench {
        ticks: usize,
        procs: usize,
        live: bool,
    },
    Help,
}

fn parse_pid(s: &str) -> Result<i32, String> {
    s.parse::<i32>().map_err(|_| format!("Invalid PID '{s}'"))
}

fn parse_nice(s: &str) -> Result<i32, String> {
    let v = s
        .parse::<i32>()
        .map_err(|_| format!("Invalid nice value '{s}'"))?;
    if !(-20..=19).contains(&v) {
        return Err("Nice value must be between -20 and 19".into());
    }
    Ok(v)
}

fn parse_window(s: &str) -> Result<HistoryWindow, String> {
    match s {
        "1m" | "m1" => Ok(HistoryWindow::M1),
        "5m" | "m5" => Ok(HistoryWindow::M5),
        "15m" | "m15" => Ok(HistoryWindow::M15),
        other => Err(format!(
            "Unknown window '{other}', expected '1m', '5m', or '15m'"
        )),
    }
}

fn parse_scope(s: &str) -> Result<ServiceScope, String> {
    match s {
        "system" => Ok(ServiceScope::System),
        "user" => Ok(ServiceScope::User),
        other => Err(format!(
            "Unknown scope '{other}', expected 'system' or 'user'"
        )),
    }
}

fn parse_history(args: &[&str]) -> Result<Output, String> {
    let mut window = HistoryWindow::M5;
    let mut samples: usize = 2;
    let mut interval_ms: u64 = 500;
    let mut i = 0;
    while i < args.len() {
        match args[i] {
            "--window" => {
                i += 1;
                let v = args.get(i).ok_or("--window requires 1m, 5m, or 15m")?;
                window = parse_window(v)?;
            }
            arg if arg.starts_with("--window=") => {
                window = parse_window(&arg["--window=".len()..])?;
            }
            "--samples" => {
                i += 1;
                let v = args.get(i).ok_or("--samples requires a positive integer")?;
                samples = v
                    .parse::<usize>()
                    .ok()
                    .filter(|&n| n >= 1)
                    .ok_or_else(|| format!("Invalid sample count '{v}'"))?;
            }
            "--interval" => {
                i += 1;
                let v = args.get(i).ok_or("--interval requires milliseconds")?;
                interval_ms = v
                    .parse::<u64>()
                    .map_err(|_| format!("Invalid interval '{v}'"))?;
            }
            other => return Err(format!("Invalid history argument: {other}")),
        }
        i += 1;
    }
    Ok(Output::History {
        window,
        samples,
        interval_ms,
    })
}

fn parse_gather(args: &[&str]) -> Result<Output, String> {
    let mut stream = false;
    let mut interval_ms: u64 = 1000;
    let mut count: Option<usize> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i] {
            "--stream" => stream = true,
            "--interval-ms" => {
                i += 1;
                let v = args.get(i).ok_or("--interval-ms requires milliseconds")?;
                interval_ms = v
                    .parse::<u64>()
                    .map_err(|_| format!("Invalid interval '{v}'"))?;
            }
            "--count" => {
                i += 1;
                let v = args.get(i).ok_or("--count requires a positive integer")?;
                let n = v
                    .parse::<usize>()
                    .ok()
                    .filter(|&n| n >= 1)
                    .ok_or_else(|| format!("Invalid count '{v}'"))?;
                count = Some(n);
            }
            other => return Err(format!("Invalid gather argument: {other}")),
        }
        i += 1;
    }
    if !stream {
        return Err("gather requires --stream".into());
    }
    Ok(Output::Gather { interval_ms, count })
}

fn parse_bench(args: &[&str]) -> Result<Output, String> {
    let mut ticks: usize = 50;
    let mut procs: usize = 500;
    let mut live = false;
    let mut i = 0;
    while i < args.len() {
        match args[i] {
            "--live" => live = true,
            "--ticks" => {
                i += 1;
                let v = args.get(i).ok_or("--ticks requires a positive integer")?;
                ticks = v
                    .parse::<usize>()
                    .ok()
                    .filter(|&n| n >= 1)
                    .ok_or_else(|| format!("Invalid tick count '{v}'"))?;
            }
            "--procs" => {
                i += 1;
                let v = args.get(i).ok_or("--procs requires a positive integer")?;
                procs = v
                    .parse::<usize>()
                    .ok()
                    .filter(|&n| n >= 1)
                    .ok_or_else(|| format!("Invalid process count '{v}'"))?;
            }
            other => return Err(format!("Invalid bench argument: {other}")),
        }
        i += 1;
    }
    Ok(Output::Bench { ticks, procs, live })
}

fn parse(args: &[String]) -> Result<Output, String> {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args.as_slice() {
        [] => return Ok(Output::Live),
        ["--mock"] => return Ok(Output::Mock),
        ["--procs"] => return Ok(Output::Procs),
        ["proc", pid] => return Ok(Output::ProcDetails(parse_pid(pid)?)),
        ["renice", pid, nice] => {
            return Ok(Output::Renice {
                pid: parse_pid(pid)?,
                nice: parse_nice(nice)?,
            });
        }
        ["autostart"] => return Ok(Output::AutostartList),
        ["autostart", "enable", id] => {
            return Ok(Output::AutostartToggle {
                id: (*id).to_string(),
                enabled: true,
            });
        }
        ["autostart", "disable", id] => {
            return Ok(Output::AutostartToggle {
                id: (*id).to_string(),
                enabled: false,
            });
        }
        ["history", rest @ ..] => return parse_history(rest),
        ["gather", rest @ ..] => return parse_gather(rest),
        ["bench", rest @ ..] => return parse_bench(rest),
        ["--term", pid] => return Ok(Output::Term(parse_pid(pid)?)),
        ["--kill", pid] => return Ok(Output::Kill(parse_pid(pid)?)),
        ["-h"] | ["--help"] => return Ok(Output::Help),
        _ => {}
    }

    let mut mock = false;
    let mut user = false;
    let mut scope: Option<ServiceScope> = None;
    let mut action: Option<(ServiceAction, String)> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i] {
            "--mock" => mock = true,
            "--user" => user = true,
            "--services" => {
                i += 1;
                let value = args.get(i).ok_or("--services needs system or user")?;
                scope = Some(parse_scope(value)?);
            }
            arg if arg.starts_with("--services=") => {
                scope = Some(parse_scope(&arg["--services=".len()..])?);
            }
            flag @ ("--start" | "--stop" | "--restart") => {
                if action.is_some() {
                    return Err("Only one service action at a time".into());
                }
                i += 1;
                let name = args
                    .get(i)
                    .ok_or_else(|| format!("{flag} requires a unit name"))?;
                let kind = match flag {
                    "--start" => ServiceAction::Start,
                    "--stop" => ServiceAction::Stop,
                    _ => ServiceAction::Restart,
                };
                action = Some((kind, (*name).to_string()));
            }
            other => return Err(format!("Invalid arguments: {other}")),
        }
        i += 1;
    }

    match (scope, action) {
        (Some(_), Some(_)) => Err("--services and service actions are mutually exclusive".into()),
        (Some(scope), None) => {
            if user {
                return Err("--user only applies to --start, --stop and --restart".into());
            }
            Ok(Output::Services { scope, mock })
        }
        (None, Some((action, name))) => {
            if mock {
                return Err("--mock does not apply to service actions".into());
            }
            Ok(Output::ServiceAction {
                action,
                name,
                scope: if user {
                    ServiceScope::User
                } else {
                    ServiceScope::System
                },
            })
        }
        (None, None) => Err(format!("Invalid arguments: {}", args.join(" "))),
    }
}

fn live_snapshot() -> Result<tm_core::Snapshot, String> {
    let rx = Sampler::spawn(Duration::from_secs(1));
    let timeout = Duration::from_secs(10);
    rx.recv_timeout(timeout)
        .map_err(|e| format!("No measurements received: {e}"))?;
    rx.recv_timeout(timeout)
        .map_err(|e| format!("No measurements received: {e}"))
}

fn action_error(e: ActionError) -> (u8, String) {
    let code = match e {
        ActionError::PermissionDenied => 3,
        ActionError::NotFound => 4,
        _ => 1,
    };
    (code, e.to_string())
}

fn run() -> Result<String, (u8, String)> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let output = parse(&args).map_err(|e| (2, format!("{e}\n\n{USAGE}")))?;
    let json = match output {
        Output::Help => return Ok(USAGE.to_owned()),
        Output::Gather { interval_ms, count } => {
            run_gather_stream(interval_ms, count).map_err(|e| (1, e))?;
            return Ok(String::new());
        }
        Output::Bench { ticks, procs, live } => {
            let report = run_bench(ticks, procs, live).map_err(|e| (1, e))?;
            serde_json::to_string_pretty(&report)
        }
        Output::Mock => serde_json::to_string_pretty(&mock_snapshot()),
        Output::Live => {
            let snapshot = live_snapshot().map_err(|e| (1, e))?;
            serde_json::to_string_pretty(&snapshot)
        }
        Output::Procs => {
            let mut snapshot = live_snapshot().map_err(|e| (1, e))?;
            snapshot.processes.sort_by(|a, b| {
                b.cpu_pct
                    .partial_cmp(&a.cpu_pct)
                    .unwrap_or(std::cmp::Ordering::Equal)
                    .then(a.pid.cmp(&b.pid))
            });
            snapshot.processes.truncate(30);
            serde_json::to_string_pretty(&snapshot.processes)
        }
        Output::ProcDetails(pid) => {
            let details = procs::details(pid).map_err(action_error)?;
            let sockets = procs::sockets(pid).map_err(action_error)?;
            let payload = serde_json::json!({
                "details": details,
                "sockets": sockets,
            });
            serde_json::to_string_pretty(&payload)
        }
        Output::Renice { pid, nice } => {
            procs::set_nice(pid, nice).map_err(action_error)?;
            return Ok(format!("Set nice value of PID {pid} to {nice}"));
        }
        Output::AutostartList => {
            let list = autostart::list();
            serde_json::to_string_pretty(&list)
        }
        Output::AutostartToggle { id, enabled } => {
            autostart::set_enabled(&id, enabled).map_err(action_error)?;
            let verb = if enabled { "enabled" } else { "disabled" };
            return Ok(format!("Autostart entry {id} {verb}"));
        }
        Output::History {
            window,
            samples,
            interval_ms,
        } => {
            let (sampler, rx) = Sampler::start(Duration::from_millis(interval_ms));
            let timeout = Duration::from_secs(15);
            for _ in 0..samples {
                rx.recv_timeout(timeout)
                    .map_err(|e| (1, format!("No measurements received: {e}")))?;
            }
            let hist = sampler.history(window);
            serde_json::to_string_pretty(&hist)
        }
        Output::Term(pid) => {
            procs::terminate(pid).map_err(action_error)?;
            return Ok(format!("Sent SIGTERM to PID {pid}"));
        }
        Output::Kill(pid) => {
            procs::kill(pid).map_err(action_error)?;
            return Ok(format!("Sent SIGKILL to PID {pid}"));
        }
        Output::Services { scope, mock } => {
            let list = if mock {
                services::list_mock(scope)
            } else {
                services::list(scope)
            }
            .map_err(|e| (1, e.to_string()))?;
            serde_json::to_string_pretty(&list)
        }
        Output::ServiceAction {
            action,
            name,
            scope,
        } => {
            let (verb, result) = match action {
                ServiceAction::Start => ("started", services::start(scope, &name)),
                ServiceAction::Stop => ("stopped", services::stop(scope, &name)),
                ServiceAction::Restart => ("restarted", services::restart(scope, &name)),
            };
            result.map_err(action_error)?;
            let area = match scope {
                ServiceScope::System => "system",
                ServiceScope::User => "user",
            };
            return Ok(format!("{name} ({area}) {verb}"));
        }
    };
    json.map_err(|e| (1, e.to_string()))
}

fn main() -> ExitCode {
    match run() {
        Ok(out) => {
            println!("{out}");
            ExitCode::SUCCESS
        }
        Err((code, err)) => {
            eprintln!("{err}");
            ExitCode::from(code)
        }
    }
}

fn self_cpu_secs() -> f64 {
    let Ok(stat) = std::fs::read_to_string("/proc/self/stat") else {
        return 0.0;
    };
    let Some(close) = stat.rfind(')') else {
        return 0.0;
    };
    let mut it = stat[close + 1..].split_whitespace();
    let utime: u64 = it.nth(11).and_then(|s| s.parse().ok()).unwrap_or(0);
    let stime: u64 = it.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    let hz = unsafe { libc_clk_tck() };
    (utime + stime) as f64 / hz
}

unsafe fn libc_clk_tck() -> f64 {
    extern "C" {
        fn sysconf(name: i32) -> i64;
    }
    const _SC_CLK_TCK: i32 = 2;
    let v = sysconf(_SC_CLK_TCK);
    if v > 0 {
        v as f64
    } else {
        100.0
    }
}

fn self_rss_kib() -> u64 {
    let Ok(status) = std::fs::read_to_string("/proc/self/status") else {
        return 0;
    };
    status
        .lines()
        .find_map(|l| {
            let (k, v) = l.split_once(':')?;
            (k == "VmRSS")
                .then(|| v.split_whitespace().next()?.parse::<u64>().ok())
                .flatten()
        })
        .unwrap_or(0)
}

fn build_synthetic_sysroot(n_procs: usize) -> Result<std::path::PathBuf, String> {
    use std::fs;
    use std::os::unix::fs::symlink;

    let root = std::env::temp_dir().join(format!("overlook-bench-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(root.join("proc")).map_err(|e| e.to_string())?;
    fs::create_dir_all(root.join("sys/class/drm")).map_err(|e| e.to_string())?;
    fs::create_dir_all(root.join("sys/class/net")).map_err(|e| e.to_string())?;
    fs::create_dir_all(root.join("sys/block")).map_err(|e| e.to_string())?;
    fs::create_dir_all(root.join("sys/class/hwmon")).map_err(|e| e.to_string())?;

    fs::write(
        root.join("proc/stat"),
        "cpu  10000 0 5000 85000 0 0 0 0 0 0\ncpu0 5000 0 2500 42500 0 0 0 0 0 0\ncpu1 5000 0 2500 42500 0 0 0 0 0 0\n",
    )
    .map_err(|e| e.to_string())?;
    fs::write(
        root.join("proc/meminfo"),
        "MemTotal:       32768000 kB\nMemAvailable:   20000000 kB\nSwapTotal:       8388608 kB\nSwapFree:        8000000 kB\n",
    )
    .map_err(|e| e.to_string())?;
    fs::write(root.join("proc/diskstats"), "").map_err(|e| e.to_string())?;

    for i in 0..n_procs {
        let pid = 1000 + i as i32;
        let pdir = root.join("proc").join(pid.to_string());
        let fd_dir = pdir.join("fd");
        let fdinfo_dir = pdir.join("fdinfo");
        fs::create_dir_all(&fd_dir).map_err(|e| e.to_string())?;
        fs::create_dir_all(&fdinfo_dir).map_err(|e| e.to_string())?;

        let name = format!("worker-{i}");
        fs::write(
            pdir.join("stat"),
            format!(
                "{pid} ({name}) S 1 {pid} {pid} 0 -1 4194304 0 0 0 0 120 30 0 0 20 0 4 0 {} 0 4096",
                100 + i
            ),
        )
        .map_err(|e| e.to_string())?;
        fs::write(
            pdir.join("status"),
            format!(
                "Name:\t{name}\nUid:\t1000\t1000\t1000\t1000\nVmRSS:\t32768 kB\nVmSwap:\t0 kB\n"
            ),
        )
        .map_err(|e| e.to_string())?;
        fs::write(
            pdir.join("cmdline"),
            format!("/usr/bin/{name}\0--flag\0value\0"),
        )
        .map_err(|e| e.to_string())?;
        fs::write(
            pdir.join("io"),
            "rchar: 100000\nwchar: 50000\nread_bytes: 40960\nwrite_bytes: 16384\n",
        )
        .map_err(|e| e.to_string())?;
        fs::write(
            pdir.join("smaps_rollup"),
            "00400000-7fff00000000 ---p 00000000 00:00 0\nRss:               32768 kB\nPss:               24576 kB\n",
        )
        .map_err(|e| e.to_string())?;
        let app_group = i % 20;
        fs::write(
            pdir.join("cgroup"),
            format!("0::/user.slice/user-1000.slice/user@1000.service/app.slice/app-org.example.app{app_group}-12345.scope\n"),
        )
        .map_err(|e| e.to_string())?;

        // 16 non-DRI fds per process (realistic baseline)
        for fd in 0..16 {
            let target = if fd < 3 {
                "/dev/null"
            } else {
                "socket:[12345]"
            };
            let _ = symlink(target, fd_dir.join(fd.to_string()));
            fs::write(
                fdinfo_dir.join(fd.to_string()),
                "pos:\t0\nflags:\t0100002\nmnt_id:\t24\n",
            )
            .map_err(|e| e.to_string())?;
        }
        // 10 processes also hold a DRM render node fd
        if i < 10 {
            let _ = symlink("/dev/dri/renderD128", fd_dir.join("20"));
            fs::write(
                fdinfo_dir.join("20"),
                format!("pos:\t0\nflags:\t0100002\ndrm-driver:\txe\ndrm-client-id:\t{i}\ndrm-pdev:\t0000:03:00.0\ndrm-resident-vram0:\t16384 KiB\ndrm-cycles-rcs:\t1000\ndrm-total-cycles-rcs:\t10000\n"),
            )
            .map_err(|e| e.to_string())?;
        }
    }
    Ok(root)
}

fn run_bench(ticks: usize, n_procs: usize, live: bool) -> Result<serde_json::Value, String> {
    use std::time::Instant;
    use tm_core::collect::{Collector, SysRoot};

    let tmp = if live {
        None
    } else {
        Some(build_synthetic_sysroot(n_procs)?)
    };
    let root = match &tmp {
        Some(p) => SysRoot::from_root(p),
        None => SysRoot::system(),
    };
    let mut collector = Collector::with_root(root);

    // Warmup
    for _ in 0..5 {
        let _ = collector.sample();
    }

    let rss_start_kib = self_rss_kib();
    let cpu_before = self_cpu_secs();
    let mut times_ms = Vec::with_capacity(ticks);
    let mut last_procs = 0usize;
    for _ in 0..ticks {
        let t0 = Instant::now();
        let snap = collector.sample();
        times_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
        last_procs = snap.processes.len();
    }
    let cpu_after = self_cpu_secs();
    let rss_kib = self_rss_kib();

    if let Some(p) = tmp {
        let _ = std::fs::remove_dir_all(p);
    }

    times_ms.sort_by(|a, b| a.total_cmp(b));
    let sum: f64 = times_ms.iter().sum();
    let mean_ms = sum / times_ms.len() as f64;
    let median_ms = times_ms[times_ms.len() / 2];
    let p95_idx = ((times_ms.len() as f64 * 0.95).ceil() as usize)
        .saturating_sub(1)
        .min(times_ms.len() - 1);
    let p95_ms = times_ms[p95_idx];
    let min_ms = times_ms[0];
    let max_ms = *times_ms.last().unwrap();
    let cpu_secs_per_tick = (cpu_after - cpu_before) / ticks as f64;
    let cpu_pct_at_1s = cpu_secs_per_tick * 100.0;

    Ok(serde_json::json!({
        "mode": if live { "live" } else { "synthetic" },
        "ticks": ticks,
        "processes": last_procs,
        "mean_ms": (mean_ms * 1000.0).round() / 1000.0,
        "median_ms": (median_ms * 1000.0).round() / 1000.0,
        "p95_ms": (p95_ms * 1000.0).round() / 1000.0,
        "min_ms": (min_ms * 1000.0).round() / 1000.0,
        "max_ms": (max_ms * 1000.0).round() / 1000.0,
        "cpu_pct_at_1s": (cpu_pct_at_1s * 1000.0).round() / 1000.0,
        "rss_kib": rss_kib,
        "rss_start_kib": rss_start_kib,
        "rss_delta_kib": rss_kib as i64 - rss_start_kib as i64,
    }))
}

fn run_gather_stream(interval_ms: u64, count: Option<usize>) -> Result<(), String> {
    use std::io::{BufRead, Write};
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::Arc;
    use std::time::Instant;
    use tm_core::collect::Collector;

    let clamp_ms = |ms: u64| Sampler::clamp_interval(Duration::from_millis(ms)).as_millis() as u64;
    let shared_ms = Arc::new(AtomicU64::new(clamp_ms(interval_ms)));

    // Listen for optional runtime interval updates ("interval <ms>") on stdin.
    let bg_ms = Arc::clone(&shared_ms);
    std::thread::spawn(move || {
        let stdin = std::io::stdin();
        for line in stdin.lock().lines().map_while(Result::ok) {
            if let Some(rest) = line.trim().strip_prefix("interval ") {
                if let Ok(ms) = rest.trim().parse::<u64>() {
                    bg_ms.store(clamp_ms(ms), Ordering::Relaxed);
                }
            }
        }
    });

    let mut collector = Collector::new();
    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    let mut emitted = 0usize;

    loop {
        let started = Instant::now();
        let snap = collector.sample();
        let line = serde_json::to_string(&snap).map_err(|e| e.to_string())?;
        if writeln!(out, "{line}").is_err() || out.flush().is_err() {
            break;
        }
        emitted += 1;
        if let Some(max) = count {
            if emitted >= max {
                break;
            }
        }
        let target = Duration::from_millis(shared_ms.load(Ordering::Relaxed));
        if let Some(rest) = target.checked_sub(started.elapsed()) {
            std::thread::sleep(rest);
        }
    }
    Ok(())
}
