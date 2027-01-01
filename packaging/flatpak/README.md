# Flatpak Packaging for Overlook

## Architecture (Host Gatherer)

Inside a Flatpak sandbox, `/proc` only exposes processes in the sandbox's own
PID namespace. To show real host processes and hardware metrics, `tm-core`
detects the Flatpak environment (`FLATPAK_ID` or `/.flatpak-info`) and spawns
the bundled `overlook-cli gather --stream` binary on the host via:

```
flatpak-spawn --host <app-path>/bin/overlook-cli gather --stream --interval-ms <ms>
```

`app-path` is read from `/.flatpak-info` (`[Instance]`). The host gatherer
streams newline-delimited JSON `Snapshot` objects over stdout and accepts
runtime `interval <ms>` updates on stdin. If `flatpak-spawn` is unavailable or
revoked, `Sampler` falls back cleanly to local sampling.

## Generating `cargo-sources.json`

Flatpak builds run without network access, so crates must be vendored via
`flatpak-cargo-generator`:

```bash
# Install flatpak-cargo-generator from flatpak-builder-tools
python3 flatpak-cargo-generator.py Cargo.lock -o packaging/flatpak/cargo-sources.json
```

## Building Locally

```bash
flatpak install flathub org.gnome.Platform//47 org.gnome.Sdk//47 \
  org.freedesktop.Sdk.Extension.rust-stable//24.08
flatpak-builder --user --install --force-clean build-flatpak \
  packaging/flatpak/io.github.bjoernhar10.Overlook.yml
flatpak run io.github.bjoernhar10.Overlook
```

## Known Limitations in Flatpak

- **Privileged actions (`pkexec` / polkit)**: Flatpak cannot install files
  into the host's `/usr/share/polkit-1/actions/`. Killing or renicing other
  users' processes and privileged `read-procs` require either a native package
  (`.deb`, `.rpm`, Arch `.pkg.tar.zst`) or manually installing
  `packaging/polkit/io.github.bjoernhar10.overlook.policy` on the host.
- **Host permission**: Requires `--talk-name=org.freedesktop.Flatpak` for
  `flatpak-spawn --host`. Revoking it limits Overlook to sandbox-local metrics.
- **systemd units**: Accessed over the host D-Bus via
  `--system-talk-name=org.freedesktop.systemd1` and
  `--talk-name=org.freedesktop.systemd1`.
