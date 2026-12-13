#!/usr/bin/env sh
# Removes the BLACK//K UI service and binary; user settings are kept.
set -eu

PREFIX="${PREFIX:-/usr/local}"
UNIT_DIR="${UNIT_DIR:-/etc/systemd/system}"

if [ "$(id -u)" -ne 0 ]; then
    echo "this uninstaller needs root: sudo ./uninstall.sh" >&2
    exit 1
fi

systemctl disable --now blackk-ui 2>/dev/null || true
rm -f "$UNIT_DIR/blackk-ui.service"
systemctl daemon-reload || true
rm -f "$PREFIX/bin/blackk-ui"

echo "removed blackk-ui (settings in ~/.config/blackk-ui were kept)"
