use std::process::ExitCode;
use std::time::Duration;

use tm_core::{mock_snapshot, procs, services, ActionError, Sampler, ServiceScope};

const USAGE: &str = "Verwendung:
  tm-cli                       Echte Messwerte als JSON ausgeben (zwei Messungen im Abstand von 1 s)
  tm-cli --mock                Einen Beispiel-Snapshot als JSON ausgeben
  tm-cli --procs               Die 30 Prozesse mit der höchsten CPU-Last als JSON ausgeben
  tm-cli --term <pid>          Prozess mit SIGTERM beenden
  tm-cli --kill <pid>          Prozess mit SIGKILL beenden
  tm-cli --services system     Beispielhafte Systemdienste ausgeben
  tm-cli --services user       Beispielhafte Benutzerdienste ausgeben
  tm-cli --help                Diese Hilfe ausgeben";

enum Output {
    Live,
    Mock,
    Procs,
    Term(i32),
    Kill(i32),
    Services(ServiceScope),
    Help,
}

fn parse_pid(s: &str) -> Result<i32, String> {
    s.parse::<i32>().map_err(|_| format!("Ungültige PID '{s}'"))
}

fn parse(args: &[String]) -> Result<Output, String> {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let scope = match args.as_slice() {
        [] => return Ok(Output::Live),
        ["--mock"] => return Ok(Output::Mock),
        ["--procs"] => return Ok(Output::Procs),
        ["--term", pid] => return Ok(Output::Term(parse_pid(pid)?)),
        ["--kill", pid] => return Ok(Output::Kill(parse_pid(pid)?)),
        ["-h"] | ["--help"] => return Ok(Output::Help),
        ["--services", scope] => *scope,
        [arg] if arg.starts_with("--services=") => &arg["--services=".len()..],
        _ => return Err(format!("Ungültige Argumente: {}", args.join(" "))),
    };
    match scope {
        "system" => Ok(Output::Services(ServiceScope::System)),
        "user" => Ok(Output::Services(ServiceScope::User)),
        other => Err(format!(
            "Unbekannter Bereich '{other}', erwartet 'system' oder 'user'"
        )),
    }
}

fn live_snapshot() -> Result<tm_core::Snapshot, String> {
    let rx = Sampler::spawn(Duration::from_secs(1));
    let timeout = Duration::from_secs(10);
    rx.recv_timeout(timeout)
        .map_err(|e| format!("Keine Messwerte erhalten: {e}"))?;
    rx.recv_timeout(timeout)
        .map_err(|e| format!("Keine Messwerte erhalten: {e}"))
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
            return Ok(format!("SIGTERM an PID {pid} gesendet"));
        }
        Output::Kill(pid) => {
            procs::kill(pid).map_err(action_error)?;
            return Ok(format!("SIGKILL an PID {pid} gesendet"));
        }
        Output::Services(scope) => {
            let list = services::list(scope).map_err(|e| (1, e.to_string()))?;
            serde_json::to_string_pretty(&list)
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
