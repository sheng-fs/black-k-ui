#!/usr/bin/env sh
# BLACK//K UI installer — works on any Linux distribution with systemd.
set -eu

PREFIX="${PREFIX:-/usr/local}"
UNIT_DIR="${UNIT_DIR:-/etc/systemd/system}"
RUN_USER="${RUN_USER:-${SUDO_USER:-$(id -un)}}"
VT="${VT:-/dev/tty1}"
CARD="${CARD:-/dev/dri/card0}"
WITH_SERVICE=1

usage() {
    cat <<EOF
BLACK//K UI installer

  ./install.sh [options]

Options:
  --prefix DIR   install prefix (default: $PREFIX)
  --user NAME    account pre-selected on the login screen (default: $RUN_USER)
  --vt PATH      virtual terminal to take over (default: $VT)
  --card PATH    DRM device (default: $CARD)
  --no-service   only copy the binary, do not install the unit
  -h, --help     show this help

The service runs as root because the login screen authenticates system accounts
through PAM (root or regular users); desktop applications, terminals and files
are then launched as the account you sign in with.

Runtime dependencies (installed separately by your package manager):
  Xwayland openbox xcompmgr xdotool nmcli, an audio player
  (pw-play / paplay / aplay / ffplay / mpv), libpam and ffmpeg (for recording).
EOF
}

while [ $# -gt 0 ]; do
    case "$1" in
        --prefix) PREFIX="$2"; shift 2 ;;
        --user) RUN_USER="$2"; shift 2 ;;
        --vt) VT="$2"; shift 2 ;;
        --card) CARD="$2"; shift 2 ;;
        --no-service) WITH_SERVICE=0; shift ;;
        -h|--help) usage; exit 0 ;;
        *) echo "unknown option: $1" >&2; usage; exit 2 ;;
    esac
done

if [ "$(id -u)" -ne 0 ]; then
    echo "this installer needs root: sudo ./install.sh" >&2
    exit 1
fi

ROOT="$(cd "$(dirname "$0")" && pwd)"
if [ -x "$ROOT/blackk-ui" ]; then
    BIN="$ROOT/blackk-ui"
elif [ -x "$ROOT/target/release/blackk-ui" ]; then
    BIN="$ROOT/target/release/blackk-ui"
else
    echo "[1/3] building release binary with cargo"
    ( cd "$ROOT" && cargo build --release )
    BIN="$ROOT/target/release/blackk-ui"
fi

echo "[2/3] installing $PREFIX/bin/blackk-ui"
install -Dm755 "$BIN" "$PREFIX/bin/blackk-ui"

if [ "$WITH_SERVICE" -eq 1 ] && [ -f "$ROOT/packaging/blackk-ui.service" ]; then
    echo "[3/3] installing systemd unit (default login user $RUN_USER, $VT)"
    sed \
        -e "s#^ExecStart=.*#ExecStart=$PREFIX/bin/blackk-ui --vt $VT --card $CARD#" \
        -e "s#^Environment=BLACKK_DEFAULT_USER=.*#Environment=BLACKK_DEFAULT_USER=$RUN_USER#" \
        -e "s#^TTYPath=.*#TTYPath=$VT#" \
        "$ROOT/packaging/blackk-ui.service" > "$UNIT_DIR/blackk-ui.service"
    systemctl daemon-reload
    systemctl enable --now blackk-ui
    echo "done — logs: journalctl -u blackk-ui -f"
else
    echo "done — run it with: sudo $PREFIX/bin/blackk-ui --vt $VT --card $CARD"
fi
