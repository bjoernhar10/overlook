# Linux Task Manager

Übersichtlicher Task-Manager für Linux (Arch Linux, KDE Plasma) mit Leistungsanzeige für CPU, RAM, Laufwerke, Netzwerk, GPUs und Lüfter sowie Verwaltung von Prozessen und systemd-Diensten. Die Oberfläche wird mit GTK4 umgesetzt.

## Aufteilung

| Crate | Aufgabe | Verantwortlich |
| --- | --- | --- |
| `crates/tm-core` | Modelle, Datenerfassung, Prozess- und Dienstaktionen (Backend) | Paul |
| `crates/tm-cli` | Kommandozeilenausgabe der Messwerte als JSON (Backend) | Paul |
| `crates/tm-helper` | Privilegierte Aktionen über pkexec/polkit (Backend, folgt später) | Paul |
| `crates/tm-ui` | GTK4-Oberfläche | Lukas |

Die öffentliche Schnittstelle zwischen Backend und UI steht in `crates/tm-core/src/api.rs`. Den Verlauf für Graphen hält die UI selbst. Fehlende Hardwarewerte sind `None` und werden als „n/v“ angezeigt.

Aktuell liefert das Backend nur Beispieldaten; Aktionen sind noch nicht implementiert.

## Arbeitsablauf

- Backend: Branch `feat/core`
- UI: Branch `feat/ui`
- Jeder arbeitet nur in seinen eigenen Crates. Übernahme nach `main` ausschließlich per Pull Request nach gegenseitigem Review.

## Entwicklung

```sh
cargo run -p tm-cli -- --mock
cargo run -p tm-cli -- --services system
cargo run -p tm-cli -- --services user

cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

Die Fixture `crates/tm-core/fixtures/snapshot.json` lässt sich so neu erzeugen:

```sh
cargo run -q -p tm-cli -- --mock > crates/tm-core/fixtures/snapshot.json
```

## Lizenz

GPL-3.0-or-later, siehe `LICENSE`.
