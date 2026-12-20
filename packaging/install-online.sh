#!/usr/bin/env sh
# One-line BLACK//K installer.
#
# Downloads the release tarball with wget, extracts it and runs the bundled
# install.sh, which installs dependencies, replaces the display manager and
# makes BLACK//K the default graphical desktop.
#
# Usage:
#   sudo sh install-online.sh [TARBALL_URL] [install.sh options...]
# or:
#   wget -qO- <script URL> | sudo bash -s -- [TARBALL_URL]
set -eu

VERSION="${VERSION:-0.5.0}"
TARGET="${TARGET:-x86_64-unknown-linux-gnu}"
URL="${1:-${BLACKK_TARBALL_URL:-https://github.com/sheng-fs/black-k-ui/releases/download/v${VERSION}/blackk-ui-${VERSION}-${TARGET}.tar.gz}}"

if [ "$(id -u)" -ne 0 ]; then
    echo "this installer needs root: run it with sudo" >&2
    exit 1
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
