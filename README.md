# Linux Task Manager

Übersichtlicher Task-Manager für Linux (Arch Linux, KDE Plasma) mit Leistungsanzeige für CPU, RAM, Laufwerke, Netzwerk, GPUs und Lüfter sowie Verwaltung von Prozessen und systemd-Diensten. Die Oberfläche wird mit GTK4 umgesetzt.

## Aufteilung

| Crate | Aufgabe | Verantwortlich |
| --- | --- | --- |
| `crates/tm-core` | Modelle, Datenerfassung, Prozess- und Dienstaktionen (Backend) | Paul |
| `crates/tm-cli` | Kommandozeilenausgabe der Messwerte als JSON (Backend) | Paul |
| `crates/tm-helper` | Privilegierte Aktionen über pkexec/polkit (Backend) | Paul |
| `crates/tm-ui` | GTK4-Oberfläche | Lukas |

Die öffentliche Schnittstelle zwischen Backend und UI steht in `crates/tm-core/src/api.rs`. Den Verlauf für Graphen hält die UI selbst. Fehlende Hardwarewerte sind `None` und werden als „n/v“ angezeigt.

Das Backend liefert echte Messwerte, Prozess- und systemd-Daten und führt Aktionen aus. Mit `--mock` gibt `tm-cli` Beispieldaten aus.

## Arbeitsablauf

- Backend: Branch `feat/core`
- UI: Branch `feat/ui`
- Jeder arbeitet nur in seinen eigenen Crates. Übernahme nach `main` ausschließlich per Pull Request nach gegenseitigem Review.

## Build und Installation

Unter Arch Linux werden für den Build benötigt:

```sh
sudo pacman -S --needed base-devel rust cargo gtk4 libadwaita polkit systemd-libs
```

Release-Build im Wurzelverzeichnis des Repositories:

```sh
cargo build --release --locked --workspace
```

Das Backend lässt sich auch ohne Oberfläche bauen:

```sh
cargo build --release --locked -p tm-core -p tm-cli -p tm-helper
```

Manuelle Installation des Backends:

```sh
sudo install -Dm755 target/release/tm-cli /usr/bin/linux-taskmanager-cli
sudo install -Dm755 target/release/tm-helper /usr/lib/linux-taskmanager/tm-helper
sudo install -Dm644 packaging/polkit/io.github.bjoernhar10.taskmanager.policy \
  /usr/share/polkit-1/actions/io.github.bjoernhar10.taskmanager.policy
sudo install -Dm644 packaging/linux/io.github.bjoernhar10.TaskManager.desktop \
  /usr/share/applications/io.github.bjoernhar10.TaskManager.desktop
```

Der Helper muss unter `/usr/lib/linux-taskmanager/tm-helper` liegen und root gehören.
Er wird über `pkexec` gestartet; die polkit-Policy bezieht sich über
`org.freedesktop.policykit.exec.path` genau auf diesen Pfad. Der Helper selbst
braucht kein setuid-Bit. Nur Debug- und Test-Builds berücksichtigen die
Umgebungsvariable `TM_HELPER_PATH`; Release-Builds verwenden immer den festen Pfad.

Mit eingebundener Oberfläche wird zusätzlich `target/release/tm-ui` als
`/usr/bin/linux-taskmanager` installiert.

Arch-Paket bauen und installieren:

```sh
cd packaging/arch
makepkg -si
```

Das PKGBUILD lädt das Repository am Tag `v$pkgver` und benötigt die Oberfläche
`crates/tm-ui`.

TODO: Das Icon `io.github.bjoernhar10.TaskManager` wird vom UI-/Design-Team
erstellt und muss anschließend noch in die Installation aufgenommen werden.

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

Die Fixture `crates/tm-core/fixtures/units.json` enthält die Beispiel-Units
aus System- und Benutzerbereich aus `mock_units` hintereinander als JSON-Liste.

## Lizenz

GPL-3.0-or-later, siehe `LICENSE`.
