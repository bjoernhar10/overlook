#!/usr/bin/env bash
set -euo pipefail

VERSION="${1:?Usage: $0 <version>}"

echo "==> Checking installed files..."
test -x /usr/bin/overlook
test -x /usr/bin/overlook-cli
test -x /usr/lib/overlook/tm-helper
test -f /usr/share/polkit-1/actions/io.github.bjoernhar10.overlook.policy
test -f /usr/share/applications/io.github.bjoernhar10.Overlook.desktop
test -f /usr/share/metainfo/io.github.bjoernhar10.Overlook.metainfo.xml
test -f /usr/share/icons/hicolor/scalable/apps/io.github.bjoernhar10.Overlook.svg
test -f /usr/share/icons/hicolor/symbolic/apps/io.github.bjoernhar10.Overlook-symbolic.svg

if [[ ! -f /usr/share/doc/overlook/copyright && ! -f /usr/share/licenses/overlook/LICENSE ]]; then
  echo "ERROR: LICENSE/copyright file missing" >&2
  exit 1
fi

echo "==> Installed PNG icons:"
find /usr/share/icons/hicolor -name 'io.github.bjoernhar10.Overlook.png' | sort || true

echo "==> Checking overlook --version..."
actual_ver="$(overlook --version)"
echo "overlook --version => $actual_ver"
printf '%s\n' "$actual_ver" | grep -qx "Overlook ${VERSION}"

echo "==> Checking overlook --help..."
overlook --help >/dev/null

echo "==> Checking overlook-cli --mock..."
mock_json="$(overlook-cli --mock)"
printf '%s' "$mock_json" | grep -q '"cpu"'
printf '%s' "$mock_json" | grep -q '"memory"'

echo "==> Checking /usr/lib/overlook/tm-helper invocation..."
set +e
/usr/lib/overlook/tm-helper 2>/dev/null
rc=$?
set -e
if [[ "$rc" -ne 1 ]]; then
  echo "ERROR: expected tm-helper with no args to exit 1, got $rc" >&2
  exit 1
fi

echo "==> All smoke tests passed!"
