#!/usr/bin/env bash
set -euo pipefail

VERSION="${1:?Usage: $0 <version> <output-dir>}"
OUT_DIR="${2:?Usage: $0 <version> <output-dir>}"
ARCH="$(dpkg --print-architecture)"

STAGING="$(mktemp -d)"
trap 'rm -rf "$STAGING"' EXIT

PKGROOT="$STAGING/overlook_${VERSION}-1_${ARCH}"
mkdir -p "$PKGROOT/DEBIAN"

install -Dm755 target/release/tm-ui "$PKGROOT/usr/bin/overlook"
install -Dm755 target/release/tm-cli "$PKGROOT/usr/bin/overlook-cli"
install -Dm755 target/release/tm-helper "$PKGROOT/usr/lib/overlook/tm-helper"
install -Dm644 packaging/polkit/io.github.bjoernhar10.overlook.policy \
  "$PKGROOT/usr/share/polkit-1/actions/io.github.bjoernhar10.overlook.policy"
install -Dm644 packaging/linux/io.github.bjoernhar10.Overlook.desktop \
  "$PKGROOT/usr/share/applications/io.github.bjoernhar10.Overlook.desktop"
install -Dm644 packaging/linux/io.github.bjoernhar10.Overlook.metainfo.xml \
  "$PKGROOT/usr/share/metainfo/io.github.bjoernhar10.Overlook.metainfo.xml"
install -Dm644 packaging/icons/io.github.bjoernhar10.Overlook.svg \
  "$PKGROOT/usr/share/icons/hicolor/scalable/apps/io.github.bjoernhar10.Overlook.svg"
install -Dm644 packaging/icons/io.github.bjoernhar10.Overlook-symbolic.svg \
  "$PKGROOT/usr/share/icons/hicolor/symbolic/apps/io.github.bjoernhar10.Overlook-symbolic.svg"

for size in 16 24 32 48 64 128 256 512; do
  png="packaging/icons/hicolor/${size}x${size}/apps/io.github.bjoernhar10.Overlook.png"
  if [[ -f "$png" ]]; then
    install -Dm644 "$png" \
      "$PKGROOT/usr/share/icons/hicolor/${size}x${size}/apps/io.github.bjoernhar10.Overlook.png"
  fi
done

install -Dm644 LICENSE "$PKGROOT/usr/share/doc/overlook/copyright"

INSTALLED_SIZE="$(du -sk "$PKGROOT/usr" | awk '{print $1}')"

cat > "$PKGROOT/DEBIAN/control" <<EOF
Package: overlook
Version: ${VERSION}-1
Section: utils
Priority: optional
Architecture: ${ARCH}
Maintainer: Overlook contributors <https://github.com/bjoernhar10/overlook>
Homepage: https://github.com/bjoernhar10/overlook
Installed-Size: ${INSTALLED_SIZE}
Depends: libgtk-4-1 (>= 4.12), libadwaita-1-0 (>= 1.5), polkitd, pkexec, libc6 (>= 2.39)
Description: Clean task manager for Linux
 Overlook monitors system performance (CPU, memory, disks, network, GPU, fans),
 manages grouped applications and processes (including privileged termination
 via polkit), and controls systemd services, sockets, and timers.
EOF

mkdir -p "$OUT_DIR"
dpkg-deb --root-owner-group --build "$PKGROOT" "$OUT_DIR/overlook_${VERSION}-1_${ARCH}.deb"
