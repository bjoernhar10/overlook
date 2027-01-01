use std::process::ExitCode;
use std::time::Duration;

use tm_core::{mock_snapshot, procs, services, ActionError, Sampler, ServiceScope};

const USAGE: &str = "Usage:
  tm-cli                       Print real measurements as JSON (two samples 1 s apart)
  tm-cli --mock                Print a sample snapshot as JSON
  tm-cli --procs               Print the 30 processes with the highest CPU load as JSON
  tm-cli --term <pid>          End a process with SIGTERM
  tm-cli --kill <pid>          End a process with SIGKILL
  tm-cli --services system     Print systemd system services
  tm-cli --services user       Print systemd user services
  tm-cli --services system --mock   Print sample services (also --mock --services ...)
  tm-cli --start <unit> [--user]    Start a service (without --user: system scope)
  tm-cli --stop <unit> [--user]     Stop a service
  tm-cli --restart <unit> [--user]  Restart a service
  tm-cli --help                Print this help";

enum ServiceAction {
    Start,
    Stop,
    Restart,
}

enum Output {
    Live,
    Mock,
    Procs,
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

fn parse_scope(s: &str) -> Result<ServiceScope, String> {
    match s {
        "system" => Ok(ServiceScope::System),
        "user" => Ok(ServiceScope::User),
        other => Err(format!(
            "Unknown scope '{other}', expected 'system' or 'user'"
        )),
    }
}

fn parse(args: &[String]) -> Result<Output, String> {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args.as_slice() {
        [] => return Ok(Output::Live),
        ["--mock"] => return Ok(Output::Mock),
        ["--procs"] => return Ok(Output::Procs),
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
                    .ok_or_else(|| format!("{flag} braucht einen Unit-Namen"))?;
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
