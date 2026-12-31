use std::process::ExitCode;
use std::time::Duration;

use tm_core::{mock_snapshot, services, Sampler, ServiceScope};

const USAGE: &str = "Verwendung:
  tm-cli                       Echte Messwerte als JSON ausgeben (zwei Messungen im Abstand von 1 s)
  tm-cli --mock                Einen Beispiel-Snapshot als JSON ausgeben
  tm-cli --services system     Beispielhafte Systemdienste ausgeben
  tm-cli --services user       Beispielhafte Benutzerdienste ausgeben
  tm-cli --help                Diese Hilfe ausgeben";

enum Output {
    Live,
    Mock,
    Services(ServiceScope),
    Help,
}

fn parse(args: &[String]) -> Result<Output, String> {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let scope = match args.as_slice() {
        [] => return Ok(Output::Live),
        ["--mock"] => return Ok(Output::Mock),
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
