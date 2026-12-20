#!/usr/bin/env sh
# BLACK//K UI installer — works on any Linux distribution with systemd.
set -eu

PREFIX="${PREFIX:-/usr/local}"
UNIT_DIR="${UNIT_DIR:-/etc/systemd/system}"
RUN_USER="${RUN_USER:-${SUDO_USER:-$(id -un)}}"
VT="${VT:-/dev/tty1}"
CARD="${CARD:-}"
MODE="${MODE:-}"
WITH_SERVICE=1
INSTALL_DEPS=1
SKIP_DEPS=0
REPLACE_DM=1
KEEP_DM=0
CHECK_ONLY=0
USER_EXPLICIT=0

usage() {
    cat <<EOF
BLACK//K UI installer

  ./install.sh [options]

By default this is a complete one-shot installer: it installs missing runtime
dependencies with the system package manager, stops/disables the current
display manager, installs BLACK//K as the default graphical desktop, enables
it at boot and starts the login screen immediately.

Options:
  --prefix DIR     install prefix (default: $PREFIX)
  --user NAME      account pre-selected on the login screen (default: $RUN_USER)
  --vt PATH        virtual terminal to take over (default: $VT)
  --card PATH      DRM device (default: auto-detect the connected card)
  --mode WxH       force a display mode, e.g. 1920x1080 (default: preferred)
  --install-deps   install missing runtime dependencies (enabled by default)
  --skip-deps      skip the dependency check
  --replace-dm     replace the current display manager (enabled by default)
  --keep-dm        keep the existing display manager enabled (may conflict with DRM)
  --check          only run deployment diagnostics, change nothing
  --no-service     only copy the binary, do not install the unit
  -h, --help       show this help

The service runs as root because the login screen authenticates system accounts
through PAM (root or regular users); desktop applications, terminals and files
are then launched as the account you sign in with.

Runtime dependencies (auto-installed when missing):
  Xwayland openbox xcompmgr xdotool dbus-daemon xclip Xvfb ffmpeg NetworkManager,
  libpam, PipeWire/WirePlumber or PulseAudio, curl, CJK fonts, EGL/GLES.

One-command install from a release tarball:
  sudo ./install.sh
EOF
}

while [ $# -gt 0 ]; do
    case "$1" in
        --prefix) PREFIX="$2"; shift 2 ;;
        --user) RUN_USER="$2"; USER_EXPLICIT=1; shift 2 ;;
        --vt) VT="$2"; shift 2 ;;
        --card) CARD="$2"; shift 2 ;;
        --mode) MODE="$2"; shift 2 ;;
        --install-deps) INSTALL_DEPS=1; shift ;;
        --skip-deps) SKIP_DEPS=1; shift ;;
        --replace-dm) REPLACE_DM=1; shift ;;
        --keep-dm) KEEP_DM=1; shift ;;
        --check|--doctor) CHECK_ONLY=1; shift ;;
        --no-service) WITH_SERVICE=0; shift ;;
        -h|--help) usage; exit 0 ;;
        *) echo "unknown option: $1" >&2; usage; exit 2 ;;
    esac
done

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
if [ -x "$SCRIPT_DIR/blackk-ui" ] || [ -f "$SCRIPT_DIR/packaging/blackk-ui.service" ]; then
    ROOT="$SCRIPT_DIR"
else
    ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"
fi

if [ "$USER_EXPLICIT" -eq 0 ] && [ "$RUN_USER" = "root" ]; then
    first_user="$(getent passwd 2>/dev/null | awk -F: '$3 >= 1000 && $3 < 60000 && $7 !~ /(nologin|false)$/ {print $1; exit}')"
    [ -n "$first_user" ] && RUN_USER="$first_user"
fi

missing_tools() {
    missing=""
    for tool in Xwayland openbox xcompmgr xdotool dbus-daemon xclip Xvfb ffmpeg nmcli; do
        if ! command -v "$tool" >/dev/null 2>&1; then
            missing="$missing $tool"
        fi
    done
    echo "${missing# }"
}

find_display_manager() {
    dm=""
    if [ -e /etc/systemd/system/display-manager.service ]; then
        dm="$(basename "$(readlink -f /etc/systemd/system/display-manager.service)" .service)"
    fi
    for candidate in lightdm gdm3 gdm sddm xdm lxdm; do
        if systemctl is-active --quiet "$candidate" 2>/dev/null || systemctl is-enabled --quiet "$candidate" 2>/dev/null; then
            dm="$candidate"
            break
        fi
    done
    echo "$dm"
}

connected_drm_cards() {
    for card in /dev/dri/card*; do
        [ -e "$card" ] || continue
        name="$(basename "$card")"
        for status in /sys/class/drm/"$name"-*/status; do
            [ -e "$status" ] || continue
            if [ "$(cat "$status" 2>/dev/null)" = "connected" ]; then
                echo "$card"
                break
            fi
        done
    done
}

has_mixer() {
    command -v wpctl >/dev/null 2>&1 || command -v pactl >/dev/null 2>&1 || command -v amixer >/dev/null 2>&1
}

has_cjk_font() {
    for font in \
        /usr/share/fonts/truetype/droid/DroidSansFallbackFull.ttf \
        /usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc \
        /usr/share/fonts/truetype/noto/NotoSansCJK-Regular.ttc \
        /usr/share/fonts/truetype/wqy/wqy-microhei.ttc; do
        [ -f "$font" ] && return 0
    done
    command -v fc-list >/dev/null 2>&1 && [ -n "$(fc-list :lang=zh 2>/dev/null | head -n 1)" ]
}

has_egl() {
    ldconfig -p 2>/dev/null | grep -q 'libEGL\.so' && ldconfig -p 2>/dev/null | grep -q 'libGLESv2\.so'
}

install_dependencies() {
    missing="$(missing_tools)"
    extra=""
    has_mixer || extra="$extra audio"
    command -v curl >/dev/null 2>&1 || extra="$extra curl"
    has_cjk_font || extra="$extra cjk"
    [ -n "$missing$extra" ] || return 0
    echo "[deps] missing tools: ${missing:-none}; extra:${extra:- none}"

    if command -v apt-get >/dev/null 2>&1; then
        packages=""
        for tool in $missing; do
            case "$tool" in
                Xwayland) packages="$packages xwayland" ;;
                openbox) packages="$packages openbox" ;;
                xcompmgr) packages="$packages xcompmgr" ;;
                xdotool) packages="$packages xdotool" ;;
                dbus-daemon) packages="$packages dbus-daemon" ;;
                xclip) packages="$packages xclip" ;;
                Xvfb) packages="$packages xvfb" ;;
                ffmpeg) packages="$packages ffmpeg" ;;
                nmcli) packages="$packages network-manager" ;;
            esac
        done
        case " $extra " in *" audio "*) packages="$packages pipewire wireplumber pipewire-pulse" ;; esac
        case " $extra " in *" curl "*) packages="$packages curl" ;; esac
        case " $extra " in *" cjk "*) packages="$packages fonts-wqy-microhei" ;; esac
        if ! ldconfig -p 2>/dev/null | grep -q 'libpam\.so'; then
            packages="$packages libpam0g"
        fi
        if ! has_egl; then
            packages="$packages libegl1 libgles2"
        fi
        if [ -n "$(echo "$packages" | tr -d ' ')" ]; then
            echo "[deps] apt-get install$packages"
            DEBIAN_FRONTEND=noninteractive apt-get update -qq || true
            DEBIAN_FRONTEND=noninteractive apt-get install -y $packages
        fi
    elif command -v dnf >/dev/null 2>&1; then
        packages=""
        for tool in $missing; do
            case "$tool" in
                Xwayland) packages="$packages xorg-x11-server-Xwayland" ;;
                openbox) packages="$packages openbox" ;;
                xcompmgr) packages="$packages xcompmgr" ;;
                xdotool) packages="$packages xdotool" ;;
                dbus-daemon) packages="$packages dbus" ;;
                xclip) packages="$packages xclip" ;;
                Xvfb) packages="$packages xorg-x11-server-Xvfb" ;;
                ffmpeg) packages="$packages ffmpeg" ;;
                nmcli) packages="$packages NetworkManager" ;;
            esac
        done
        case " $extra " in *" audio "*) packages="$packages pipewire wireplumber pipewire-pulseaudio" ;; esac
        case " $extra " in *" curl "*) packages="$packages curl" ;; esac
        case " $extra " in *" cjk "*) packages="$packages wqy-microhei-fonts" ;; esac
        if ! ldconfig -p 2>/dev/null | grep -q 'libpam\.so'; then
            packages="$packages pam"
        fi
        if ! has_egl; then
            packages="$packages mesa-libEGL mesa-libGLES"
        fi
        [ -n "$(echo "$packages" | tr -d ' ')" ] && dnf install -y $packages
    elif command -v pacman >/dev/null 2>&1; then
        packages=""
        for tool in $missing; do
            case "$tool" in
                Xwayland) packages="$packages xorg-xwayland" ;;
                openbox) packages="$packages openbox" ;;
                xcompmgr) packages="$packages xcompmgr" ;;
                xdotool) packages="$packages xdotool" ;;
                dbus-daemon) packages="$packages dbus" ;;
                xclip) packages="$packages xclip" ;;
                Xvfb) packages="$packages xorg-server-xvfb" ;;
                ffmpeg) packages="$packages ffmpeg" ;;
                nmcli) packages="$packages networkmanager" ;;
            esac
        done
        case " $extra " in *" audio "*) packages="$packages pipewire pipewire-pulse wireplumber" ;; esac
        case " $extra " in *" curl "*) packages="$packages curl" ;; esac
        case " $extra " in *" cjk "*) packages="$packages noto-fonts-cjk" ;; esac
        if ! has_egl; then
            packages="$packages mesa"
        fi
        [ -n "$(echo "$packages" | tr -d ' ')" ] && pacman -S --needed --noconfirm $packages
    else
        echo "[deps] unsupported package manager; install manually:$missing $extra" >&2
        return 1
    fi
}

report_environment() {
    echo "[check] user: $RUN_USER"
    echo "[check] vt: $VT, card: ${CARD:-auto}"
    missing="$(missing_tools)"
    if [ -n "$missing" ]; then
        echo "[check] MISSING tools: $missing"
    else
        echo "[check] runtime tools: OK"
    fi
    if ! ldconfig -p 2>/dev/null | grep -q 'libpam\.so'; then
        echo "[check] WARNING: libpam not found (login screen will fail)"
    fi
    cards="$(connected_drm_cards)"
    if [ -n "$cards" ]; then
        echo "[check] connected DRM cards:"
        echo "$cards" | sed 's/^/  /'
    else
        echo "[check] WARNING: no connected DRM card found under /dev/dri"
    fi
    if has_mixer; then
        echo "[check] audio mixer tools: OK"
    else
        echo "[check] WARNING: no wpctl/pactl/amixer found"
    fi
    if ! has_cjk_font; then
        echo "[check] WARNING: no CJK font found (installer can add fonts-wqy-microhei)"
    fi
    dm="$(find_display_manager)"
    if [ -n "$dm" ]; then
        echo "[check] display manager '$dm' is active/enabled; installation will replace it automatically"
    else
        echo "[check] no conflicting display manager"
    fi
    echo "[check] default systemd target: $(systemctl get-default 2>/dev/null || echo unknown)"
}

if [ "$CHECK_ONLY" -eq 1 ]; then
    report_environment
    exit 0
fi

if [ "$(id -u)" -ne 0 ]; then
    echo "this installer needs root: sudo ./install.sh" >&2
    exit 1
fi

need_deps=0
if [ -n "$(missing_tools)" ] || ! has_mixer || ! command -v curl >/dev/null 2>&1 || ! has_cjk_font; then
    need_deps=1
fi
if [ "$need_deps" -eq 1 ] && [ "$SKIP_DEPS" -eq 0 ]; then
    if [ "$INSTALL_DEPS" -eq 1 ]; then
        install_dependencies
    fi
    missing="$(missing_tools)"
    if [ -n "$missing" ]; then
        echo "missing runtime dependencies:$missing" >&2
        echo "install them with your package manager or re-run with --install-deps" >&2
        exit 1
    fi
    has_mixer || echo "[deps] warning: no wpctl/pactl/amixer, volume control will show N/A" >&2
    has_cjk_font || echo "[deps] warning: no CJK font found, Chinese text may show boxes" >&2
fi

dm="$(find_display_manager)"
dm_link="/etc/systemd/system/display-manager.service"
if [ -n "$dm" ] || [ -L "$dm_link" ]; then
    if [ "$REPLACE_DM" -eq 1 ]; then
        echo "[dm] replacing display manager '${dm:-existing}' with BLACK//K on $VT"
        mkdir -p /etc/blackk-ui
        [ -n "$dm" ] && printf '%s\n' "$dm" > /etc/blackk-ui/disabled-display-manager
        if [ -L "$dm_link" ]; then
            readlink -f "$dm_link" > /etc/blackk-ui/display-manager-link
        elif [ -n "$dm" ]; then
            unit_path="$(systemctl show -p FragmentPath "$dm.service" 2>/dev/null | sed 's/^FragmentPath=//')"
            [ -n "$unit_path" ] && printf '%s\n' "$unit_path" > /etc/blackk-ui/display-manager-link
        fi
        if [ -n "$dm" ]; then
            systemctl disable --now "$dm.service" 2>/dev/null || systemctl disable --now "$dm" || true
        fi
        systemctl stop display-manager.service 2>/dev/null || true
        systemctl disable display-manager.service 2>/dev/null || true
        rm -f "$dm_link"
    elif [ "$KEEP_DM" -eq 1 ]; then
        echo "[dm] warning: keeping ${dm:-display-manager} enabled; it may conflict with BLACK//K for DRM" >&2
    else
        echo "display manager '${dm:-display-manager}' is active/enabled and may fight BLACK//K for DRM/VT." >&2
        echo "re-run with --replace-dm to disable it, or --keep-dm to proceed anyway." >&2
        exit 1
    fi
fi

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
if [ -f "$ROOT/uninstall.sh" ]; then
    install -Dm755 "$ROOT/uninstall.sh" "$PREFIX/bin/blackk-ui-uninstall"
fi

if [ "$WITH_SERVICE" -eq 1 ] && [ -f "$ROOT/packaging/blackk-ui.service" ]; then
    echo "[3/3] installing systemd unit (default login user $RUN_USER, $VT)"
    mkdir -p /etc/blackk-ui
    if [ ! -f /etc/blackk-ui/previous-default-target ]; then
        systemctl get-default > /etc/blackk-ui/previous-default-target 2>/dev/null || true
    fi
    exec_line="$PREFIX/bin/blackk-ui --vt $VT"
    [ -n "$MODE" ] && exec_line="$exec_line --mode $MODE"
    [ -n "$CARD" ] && exec_line="$exec_line --card $CARD"
    sed \
        -e "s#^ExecStart=.*#ExecStart=$exec_line#" \
        -e "s#^Environment=BLACKK_DEFAULT_USER=.*#Environment=BLACKK_DEFAULT_USER=$RUN_USER#" \
        -e "s#^TTYPath=.*#TTYPath=$VT#" \
        "$ROOT/packaging/blackk-ui.service" > "$UNIT_DIR/blackk-ui.service"
    systemctl daemon-reload
    systemctl set-default graphical.target >/dev/null 2>&1 || ln -sf /lib/systemd/system/graphical.target /etc/systemd/system/default.target
    systemctl enable blackk-ui.service
    systemctl restart blackk-ui.service
    echo "done — BLACK//K is now the default graphical desktop (login screen on boot)."
    echo "logs: journalctl -u blackk-ui -f"
    echo "uninstall: sudo $PREFIX/bin/blackk-ui-uninstall"
    echo "OBS display capture uses X Server $(cat /tmp/blackk-mirror-display 2>/dev/null || echo ':1') (Display Capture XSHM -> Advanced Settings -> X Server)."
else
    echo "done — run it with: sudo $PREFIX/bin/blackk-ui --vt $VT${CARD:+ --card $CARD}${MODE:+ --mode $MODE}"
fi
