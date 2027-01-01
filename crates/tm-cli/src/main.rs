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
