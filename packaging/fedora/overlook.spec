%global debug_package %{nil}

Name:           overlook
Version:        %{?_overlook_version}%{!?_overlook_version:0.2.0}
Release:        1%{?dist}
Summary:        Clean task manager for Linux (performance, processes, systemd services)

License:        GPL-3.0-or-later
URL:            https://github.com/bjoernhar10/overlook
Source0:        %{name}-%{version}.tar.gz

Requires:       gtk4 >= 4.12
Requires:       libadwaita >= 1.5
Requires:       polkit

%description
Overlook is a clean, native Linux task manager built with Rust, GTK4, and
libadwaita. It monitors system performance (CPU, memory, disks, network, GPU,
and fans), manages grouped applications and processes (including privileged
termination via polkit), and controls systemd services, sockets, and timers.

%prep
%autosetup -n %{name}-%{version}

%build
cargo build --release --locked --workspace

%install
install -Dm755 target/release/tm-ui %{buildroot}%{_bindir}/overlook
install -Dm755 target/release/tm-cli %{buildroot}%{_bindir}/overlook-cli
install -Dm755 target/release/tm-helper %{buildroot}%{_prefix}/lib/overlook/tm-helper
install -Dm644 packaging/polkit/io.github.bjoernhar10.overlook.policy \
  %{buildroot}%{_datadir}/polkit-1/actions/io.github.bjoernhar10.overlook.policy
install -Dm644 packaging/linux/io.github.bjoernhar10.Overlook.desktop \
  %{buildroot}%{_datadir}/applications/io.github.bjoernhar10.Overlook.desktop
install -Dm644 packaging/linux/io.github.bjoernhar10.Overlook.metainfo.xml \
  %{buildroot}%{_datadir}/metainfo/io.github.bjoernhar10.Overlook.metainfo.xml
install -Dm644 packaging/icons/io.github.bjoernhar10.Overlook.svg \
  %{buildroot}%{_datadir}/icons/hicolor/scalable/apps/io.github.bjoernhar10.Overlook.svg
install -Dm644 packaging/icons/io.github.bjoernhar10.Overlook-symbolic.svg \
  %{buildroot}%{_datadir}/icons/hicolor/symbolic/apps/io.github.bjoernhar10.Overlook-symbolic.svg

: > files.list
for size in 16 24 32 48 64 128 256 512; do
  png="packaging/icons/hicolor/${size}x${size}/apps/io.github.bjoernhar10.Overlook.png"
  if [ -f "$png" ]; then
    install -Dm644 "$png" \
      "%{buildroot}%{_datadir}/icons/hicolor/${size}x${size}/apps/io.github.bjoernhar10.Overlook.png"
    echo "%{_datadir}/icons/hicolor/${size}x${size}/apps/io.github.bjoernhar10.Overlook.png" >> files.list
  fi
done

%files -f files.list
%license LICENSE
%{_bindir}/overlook
%{_bindir}/overlook-cli
%dir %{_prefix}/lib/overlook
%{_prefix}/lib/overlook/tm-helper
%{_datadir}/polkit-1/actions/io.github.bjoernhar10.overlook.policy
%{_datadir}/applications/io.github.bjoernhar10.Overlook.desktop
%{_datadir}/metainfo/io.github.bjoernhar10.Overlook.metainfo.xml
%{_datadir}/icons/hicolor/scalable/apps/io.github.bjoernhar10.Overlook.svg
%{_datadir}/icons/hicolor/symbolic/apps/io.github.bjoernhar10.Overlook-symbolic.svg
