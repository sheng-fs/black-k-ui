#!/usr/bin/env sh
# One-command BLACK//K installer (released as blackk-ui-install.sh).
#
# Download this script from the GitHub release page, switch to a text console
# with Ctrl+Alt+F2, log in and run:
#   sudo bash ~/blackk-ui-install.sh
#
# It downloads the release tarball with wget, extracts it and runs the bundled
# install.sh, which installs dependencies, replaces the display manager and
# makes BLACK//K the default graphical desktop.
#
# It refuses to run inside a graphical or pseudo terminal: install.sh stops
# LightDM/GDM/SDDM, which would kill the invoking session and abort midway.
#
# Usage:
#   sudo sh blackk-ui-install.sh [TARBALL_URL] [install.sh options...]
set -eu

VERSION="${VERSION:-0.5.1}"
TARGET="${TARGET:-x86_64-unknown-linux-gnu}"
URL="${1:-${BLACKK_TARBALL_URL:-https://github.com/sheng-fs/black-k-ui/releases/download/v${VERSION}/blackk-ui-${VERSION}-${TARGET}.tar.gz}}"

if [ "$(id -u)" -ne 0 ]; then
    echo "this installer needs root: run it with sudo" >&2
    exit 1
fi

# sudo may run the script inside its own pty (Defaults use_pty), so check the
# whole parent chain to recognize a real text console (tty2, etc.).
on_console_tty() {
    pid=$$
    i=0
    while [ "$i" -lt 8 ] && [ -n "$pid" ]; do
        [ "$pid" -gt 1 ] 2>/dev/null || break
        t="$(ps -o tty= -p "$pid" 2>/dev/null | tr -d ' ')"
        case "$t" in
            tty[0-9]*) return 0 ;;
        esac
        pid="$(ps -o ppid= -p "$pid" 2>/dev/null | tr -d ' ')"
        i=$((i + 1))
    done
    return 1
}

if [ "${BLACKK_ALLOW_NON_TTY:-0}" != "1" ]; then
    if [ -n "${DISPLAY:-}${WAYLAND_DISPLAY:-}" ] || ! on_console_tty; then
        echo "Refusing to run: this installer stops LightDM/GDM/SDDM, which would close the current graphical session." >&2
        echo "Switch to a text console (Ctrl+Alt+F2), log in there, and run: sudo bash ~/blackk-ui-install.sh" >&2
        echo "To override anyway (not recommended), set BLACKK_ALLOW_NON_TTY=1." >&2
        exit 1
    fi
fi

for tool in wget tar; do
    if ! command -v "$tool" >/dev/null 2>&1; then
        echo "missing required tool: $tool (install it first, e.g. apt-get install $tool)" >&2
        exit 1
    fi
done

# Drop an explicit URL argument before forwarding installer flags.
if [ $# -gt 0 ]; then
    shift
fi

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT INT TERM

echo "[wget] $URL"
wget -O "$tmp/blackk-ui.tar.gz" "$URL"
tar -xzf "$tmp/blackk-ui.tar.gz" -C "$tmp"
dir="$(find "$tmp" -mindepth 1 -maxdepth 1 -type d | head -n 1)"
if [ -z "$dir" ] || [ ! -f "$dir/install.sh" ]; then
    echo "downloaded archive does not contain install.sh" >&2
    exit 1
fi
# Run the installer, then remove the downloaded archive/extracted directory
# through the EXIT trap (exec would replace this shell and skip cleanup).
sh "$dir/install.sh" "$@"
