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

# A text console has no CJK font: keep tool output ASCII-only.
LC_ALL=C
LANG=C
export LC_ALL LANG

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

if ! command -v tar >/dev/null 2>&1; then
    echo "missing required tool: tar (install it first, e.g. apt-get install tar)" >&2
    exit 1
fi
if ! command -v curl >/dev/null 2>&1 && ! command -v wget >/dev/null 2>&1; then
    echo "missing required tool: curl or wget (install one first, e.g. apt-get install curl)" >&2
    exit 1
fi

# Some setups (Steam++ / Watt Toolkit) add github.com -> 127.0.0.1 to
# /etc/hosts while their local proxy is not listening. Ask the resolver
# directly (dig/nslookup ignore /etc/hosts) and pass the real address to curl.
public_ip() {
    h="$1"
    ip=""
    if command -v dig >/dev/null 2>&1; then
        ip="$(dig +short +time=3 +tries=1 "$h" A 2>/dev/null | grep -E '^[0-9]+(\.[0-9]+){3}$' | head -n 1)"
    fi
    if [ -z "$ip" ] && command -v nslookup >/dev/null 2>&1; then
        ip="$(nslookup -type=A "$h" 2>/dev/null | sed -n '/^Name:/,$p' | awk '/^Address/{print $2; exit}')"
    fi
    echo "$ip"
}

host_is_loopback() {
    addr="$(getent hosts "$1" 2>/dev/null | awk '{print $1; exit}')"
    case "$addr" in
        127.*|::1|0.0.0.0) return 0 ;;
    esac
    return 1
}

download() {
    url="$1"
    out="$2"
    if command -v curl >/dev/null 2>&1; then
        primary="$(printf '%s\n' "$url" | sed -n 's#^https\{0,1\}://\([^/:]*\).*#\1#p')"
        flags=""
        for h in $primary release-assets.githubusercontent.com objects.githubusercontent.com; do
            if host_is_loopback "$h"; then
                ip="$(public_ip "$h")"
                if [ -n "$ip" ]; then
                    flags="$flags --resolve $h:443:$ip"
                fi
            fi
        done
        if [ -n "$flags" ]; then
            echo "[net] $primary points to loopback in /etc/hosts; using the real IP"
        fi
        # shellcheck disable=SC2086
        if curl -fsSL --connect-timeout 15 --retry 2 $flags -o "$out" "$url"; then
            return 0
        fi
    else
        if wget -O "$out" "$url"; then
            return 0
        fi
    fi
    echo "download failed: $url" >&2
    echo "Check network access to GitHub, or disable the hosts-file proxy (Steam++/Watt Toolkit)." >&2
    return 1
}

# Drop an explicit URL argument before forwarding installer flags.
if [ $# -gt 0 ]; then
    shift
fi

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT INT TERM

echo "[download] $URL"
download "$URL" "$tmp/blackk-ui.tar.gz"
tar -xzf "$tmp/blackk-ui.tar.gz" -C "$tmp"
dir="$(find "$tmp" -mindepth 1 -maxdepth 1 -type d | head -n 1)"
if [ -z "$dir" ] || [ ! -f "$dir/install.sh" ]; then
    echo "downloaded archive does not contain install.sh" >&2
    exit 1
fi
# Run the installer, then remove the downloaded archive/extracted directory
# through the EXIT trap (exec would replace this shell and skip cleanup).
sh "$dir/install.sh" "$@"
