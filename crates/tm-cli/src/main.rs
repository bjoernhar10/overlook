use std::process::ExitCode;

use tm_core::{mock_snapshot, services, ServiceScope};

const USAGE: &str = "Verwendung:
  tm-cli [--mock]              Einen Beispiel-Snapshot als JSON ausgeben
  tm-cli --services system     Beispielhafte Systemdienste ausgeben
  tm-cli --services user       Beispielhafte Benutzerdienste ausgeben
  tm-cli --help                Diese Hilfe ausgeben";

enum Output {
    Snapshot,
    Services(ServiceScope),
    Help,
}

fn parse(args: &[String]) -> Result<Output, String> {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let scope = match args.as_slice() {
        [] | ["--mock"] => return Ok(Output::Snapshot),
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

fn run() -> Result<String, (u8, String)> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let output = parse(&args).map_err(|e| (2, format!("{e}\n\n{USAGE}")))?;
    let json = match output {
        Output::Help => return Ok(USAGE.to_owned()),
        Output::Snapshot => serde_json::to_string_pretty(&mock_snapshot()),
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
