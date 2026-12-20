#!/usr/bin/env sh
# Removes the BLACK//K UI service and binary; user settings are kept.
set -eu

PREFIX="${PREFIX:-/usr/local}"
UNIT_DIR="${UNIT_DIR:-/etc/systemd/system}"
DM_STATE="/etc/blackk-ui/disabled-display-manager"

if [ "$(id -u)" -ne 0 ]; then
    echo "this uninstaller needs root: sudo ./uninstall.sh" >&2
    exit 1
fi

systemctl disable --now blackk-ui 2>/dev/null || true
rm -f "$UNIT_DIR/blackk-ui.service"
systemctl daemon-reload || true
rm -f "$PREFIX/bin/blackk-ui" "$PREFIX/bin/blackk-ui-uninstall"

if [ -f "$DM_STATE" ] || [ -f /etc/blackk-ui/display-manager-link ] || [ -f /etc/blackk-ui/previous-default-target ]; then
    dm="$(cat "$DM_STATE" 2>/dev/null || true)"
    if [ -n "$dm" ] && systemctl list-unit-files "${dm}.service" >/dev/null 2>&1; then
        echo "restoring display manager $dm"
        systemctl enable "$dm" 2>/dev/null || systemctl enable "${dm}.service" || true
    fi
    if [ -f /etc/blackk-ui/display-manager-link ]; then
        link_target="$(cat /etc/blackk-ui/display-manager-link 2>/dev/null || true)"
        if [ -n "$link_target" ] && [ -e "$link_target" ]; then
            ln -sf "$link_target" /etc/systemd/system/display-manager.service
            systemctl daemon-reload || true
        fi
    elif [ -n "$dm" ]; then
        unit_path="$(systemctl show -p FragmentPath "${dm}.service" 2>/dev/null | sed 's/^FragmentPath=//')"
        if [ -n "$unit_path" ] && [ -e "$unit_path" ]; then
            ln -sf "$unit_path" /etc/systemd/system/display-manager.service
            systemctl daemon-reload || true
        fi
    fi
    if [ -f /etc/blackk-ui/previous-default-target ]; then
        prev_target="$(cat /etc/blackk-ui/previous-default-target 2>/dev/null || true)"
        [ -n "$prev_target" ] && systemctl set-default "$prev_target" >/dev/null 2>&1 || true
    fi
fi
rm -f "$DM_STATE" /etc/blackk-ui/display-manager-link /etc/blackk-ui/previous-default-target
rmdir /etc/blackk-ui 2>/dev/null || true

# Clean up the OBS mirror display left by a running instance.
if [ -f /tmp/blackk-mirror.pid ]; then
    pid="$(cat /tmp/blackk-mirror.pid 2>/dev/null || true)"
    if [ -n "$pid" ] && [ -r "/proc/$pid/comm" ] && [ "$(cat "/proc/$pid/comm" 2>/dev/null)" = "Xvfb" ]; then
        kill "$pid" 2>/dev/null || true
    fi
fi
rm -f /tmp/blackk-mirror-display /tmp/blackk-mirror.pid

echo "removed blackk-ui (settings in ~/.config/blackk-ui were kept)"
