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

if [ "${BLACKK_ALLOW_NON_TTY:-0}" != "1" ]; then
    if [ -n "${DISPLAY:-}${WAYLAND_DISPLAY:-}" ]; then
        echo "请勿在图形桌面终端里运行本脚本：安装过程会停止 LightDM/GDM/SDDM，从而关闭当前图形会话。" >&2
        echo "请按 Ctrl+Alt+F2 切到纯文本终端登录后再执行；如确需继续，请设置 BLACKK_ALLOW_NON_TTY=1。" >&2
        exit 1
    fi
    case "$(ps -o tty= -p $$ 2>/dev/null | tr -d ' ')" in
        tty[0-9]*) ;;
        *)
            echo "请在纯文本终端（Ctrl+Alt+F2）登录后运行本脚本，不要在图形终端或伪终端里执行。" >&2
            echo "如确需在当前环境继续，请设置 BLACKK_ALLOW_NON_TTY=1。" >&2
            exit 1
            ;;
    esac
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
