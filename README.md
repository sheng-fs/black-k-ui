<div align="center">

# BLACK//K UI

**A full-screen sci-fi HUD desktop for Linux — Rust + egui, software-rasterized straight to DRM/KMS.**

**English** · [简体中文](README.zh-CN.md) · [日本語](README.ja.md) · [한국어](README.ko.md) · [Español](README.es.md)

[![Rust](https://img.shields.io/badge/Rust-1.85%2B-dea584?logo=rust&logoColor=white)](https://www.rust-lang.org/)
[![egui](https://img.shields.io/badge/UI-egui-2f8f5b)](https://github.com/emilk/egui)
[![Renderer](https://img.shields.io/badge/Renderer-CPU%20software-6e6e6e)](#tech-stack)
[![DRM/KMS](https://img.shields.io/badge/Display-DRM%2FKMS-blue)](#tech-stack)
[![Wayland](https://img.shields.io/badge/Compositor-Wayland-orange)](https://wayland.freedesktop.org/)
[![Xwayland](https://img.shields.io/badge/X11-Xwayland-yellow)](#tech-stack)
[![systemd](https://img.shields.io/badge/Service-systemd-111111?logo=systemd&logoColor=white)](#tech-stack)
[![Platform](https://img.shields.io/badge/Platform-Linux-informational?logo=linux&logoColor=white)](#)
[![License](https://img.shields.io/badge/License-GPL--3.0-blue)](LICENSE)
[![Version](https://img.shields.io/badge/version-0.5.1-blue)](#)
[![Status](https://img.shields.io/badge/Status-active-success)](#)

</div>

---

## Running state

<div align="center">

![BLACK//K UI running](preview-running.png)

*Live desktop: system / files / memory / launcher on the left, a real shell in the center,
globe + CPU + processes + traffic on the right, on-screen keyboard and status bar at the bottom.*

</div>

---

<a id="tech-stack"></a>

## Tech stack

| Layer | Technology |
| :--- | :--- |
| Language | **Rust** (edition 2024) |
| UI & layout | **egui** — used as a painter/layout layer only, no OpenGL backend |
| Rendering | **Custom CPU rasterizer** (`src/ui/render/software.rs`) or **EGL/GLES3 GPU renderer** (`src/ui/render/gpu.rs`, loaded at runtime with `dlopen`), auto-selected with fallback |
| Display | **DRM/KMS dumb buffers** (XRGB8888); the GPU backend renders to an FBO and presents through the same output |
| Session & device access | **systemd-logind** over D-Bus (`TakeDevice`, pause/resume on VT switch) |
| Compositor | **Wayland server + Xwayland + openbox + xcompmgr** built into the process; window chrome with rounded corners, drop shadows and open animations |
| Terminal | **portable-pty + vte** with a custom screen buffer |
| Metrics | **sysinfo** + `/proc` (`cpu`, memory, load, processes, sockets) |
| Audio | Procedurally generated **WAV** + `pw-play` / `paplay` / `aplay` / `ffplay` / `mpv` |
| Service | **systemd** unit on `tty1` with PAM session |

---

## Features

| Area | Capability |
| :--- | :--- |
| HUD desktop | System info, files, memory, app launcher, terminal, globe, CPU / process / traffic panels, on-screen keyboard |
| Dock | Bottom-left shortcut bar: browser, trash and home by default; drag icons to reorder, drag app icons from the start menu or the status bar to add them |
| Status bars | Top / bottom / left / right, any combination; workspace switcher, pinned apps, icon-only task buttons, real volume/battery glyphs, notification bell, clock (click for calendar), power |
| App search & run | Tap `Super` (`Win`) to open the start menu; type to filter apps, `↑`/`↓` select, `Enter` launches. `Alt+F2` or a leading `>` runs a command. Categories come from the system menu (Kali's 01–17 groups, then XDG categories) |
| Workspaces & windows | 4 virtual desktops (`Super+1..4`, `Super+Shift+1..4` to move), `Alt+Tab` switcher, edge snapping with preview, `Super+Arrows` snap/maximize/restore, double-click titlebar to maximize, `Super+D/M/Q/E` |
| Tray & OSD | Network interface/IP and rates, real volume/mute (PipeWire/PulseAudio/ALSA, click the output name to cycle devices), brightness slider (software dimming without a backlight), battery/AC status, running apps; wired/Wi-Fi status glyph; drag or wheel sliders; media keys show an OSD |
| Third-party tray & autostart | Implements `org.kde.StatusNotifierWatcher` and DBusMenu: AppIndicator items such as PortalAutoLogin, nm-applet and blueman-applet appear left of the bell with clickable menus; login runs XDG autostart entries from `~/.config/autostart` and `/etc/xdg/autostart` |
| Input | evdev keyboard/mouse/touchpad with hot-plug detection; CapsLock/Ctrl/Shift/Alt; touchpad single-finger motion, two-finger scrolling, tap-to-click plus configurable pointer speed and natural scrolling; built-in terminal mouse selection, `Ctrl+Shift+C/V` and X11 clipboard interop |
| Notifications | D-Bus `org.freedesktop.Notifications` support (`notify-send`, apps), top-right toast cards, message centre with Do Not Disturb; calendar popup on clock click |
| Task manager | Click the `CPU // LOAD` panel — launches the system task manager (`xfce4-taskmanager`, `gnome-system-monitor`, …) with a built-in fallback |
| Wi-Fi | Click the network glyph: scan, pick an SSID, enter the passphrase (`nmcli`), results mirrored into the notification centre |
| Power menu | Suspend (locks first, requires password on resume) / reboot / shutdown / log out / cancel, with confirmation for reboot and shutdown; power button pinned to the far right |
| Threat map | Click the globe for a Robinson-projection world map with meteor-style DDoS attacks; falls back to simulated data offline |
| Terminal | Real PTY + `vte`; works with `fastfetch`, `htop` and other ANSI programs. Console apps (`Terminal=true`) launched from the menu run in this shell |
| X11 apps | Built-in compositor + Xwayland + openbox; drag, edge-resize, minimize / maximize / close; rounded corners, shadows and open animation |
| Capture | `PrintScreen` full screenshot, `Shift+PrintScreen` interactive region capture, ffmpeg recording with `Super+R` (REC badge in the top bar), plus `--screenshot` / `--record` CLI flags; a private Xvfb mirror display lets OBS Studio record the full desktop with Display Capture (XSHM) and PulseAudio audio |
| Login & session | PAM login/unlock/user switching, `Super+L` lock; logout terminates the account's processes, clears windows/terminal/wallpaper and returns to a clean login screen; login starts the systemd user manager with linger, loads locale/`/etc/environment`, runs `xdg-user-dirs-update` and XDG autostart |
| Settings | Desktop-style settings app: icon sidebar categories (Performance / Interface / Session / Input / Appearance / Icons), rounded cards with descriptions, toggle switches and segmented controls, larger crisp typography with corrected text sampling; up to 240 FPS, window effects, animated cursor, status-bar layout, lock screen, auto-lock, terminal background & external terminal, pointer speed, touchpad scrolling/natural scrolling/tap-to-click, accent colour, wallpaper (add button; PNG/JPG/WEBP/BMP/GIF), bitmap cursors (3 styles/sizes), key effects, sound, UI scale; **custom component icons** (18 slots for status bar, top bar, dock and window buttons; PNG/SVG/JPG/WEBP/BMP/GIF via the settings picker or `blackk-ui --set icon.<slot>=<path>`, live reload on external edits); footer shows resolution/version and two-step Restore Defaults |
| Login screen | PAM authentication for any system account (root or regular users), editable username + password with user quick-select chips, `Super+L`/`Super+A` to lock; terminals, apps and file browsers run as the signed-in user |
| i18n | UI follows the system locale (`zh*` → Chinese, otherwise English) |

---

## Screenshots

| Desktop | Threat map |
| :---: | :---: |
| ![Desktop](preview-desktop.png) | ![Threat map](preview-threatmap.png) |

| Settings | Power menu |
| :---: | :---: |
| ![Settings](preview-settings.png) | ![Power](preview-power.png) |

| Boot animation | 125% UI scale |
| :---: | :---: |
| ![Boot](preview-boot.png) | ![UI scale](preview-ui-125.png) |

---

## Quick start

### Build

```bash
cargo build --release
```

Requires Rust 1.85+ (edition 2024).

### Recommended: download the installer and tarball locally, then deploy from a text console

From an environment with GitHub access (graphical terminal or browser),
download both the installer script and the matching tarball into your home
directory:

```bash
wget -qO ~/blackk-ui-install.sh https://github.com/sheng-fs/black-k-ui/releases/download/v0.5.1/blackk-ui-install.sh
wget -qO ~/blackk-ui-0.5.1-x86_64-unknown-linux-gnu.tar.gz https://github.com/sheng-fs/black-k-ui/releases/download/v0.5.1/blackk-ui-0.5.1-x86_64-unknown-linux-gnu.tar.gz
```

You can also download both files from the Assets section of the release page
with a browser into `~/` or `~/Downloads`.

Switch to a text console with `Ctrl+Alt+F2`, log in, then extract and deploy:

```bash
tar -xzf ~/blackk-ui-0.5.1-x86_64-unknown-linux-gnu.tar.gz -C ~
sudo sh ~/blackk-ui-0.5.1-x86_64-unknown-linux-gnu/install.sh
```

With the tarball already local, this step does not need GitHub access from the
text console. Alternatively run the script directly; it finds
`~/blackk-ui-0.5.1-x86_64-unknown-linux-gnu.tar.gz` (as well as the script
dir, `~/Downloads` and the current directory) and skips downloading:

```bash
sudo bash ~/blackk-ui-install.sh
```

`install.sh` installs missing dependencies, stops/removes LightDM/GDM/SDDM and
enables `blackk-ui.service`; the installer script only downloads the tarball
when no local copy is found. Reboot when it finishes:

```bash
sudo reboot
```

> **Important:** do not run the installer from a terminal inside a graphical
> desktop such as XFCE. The installation stops LightDM/GDM/SDDM, which closes
> the active graphical session and aborts the installation (leaving the next
> boot with no login screen). The script also detects graphical/pseudo
> terminals and refuses to run there; switch to a text console (tty2, etc.)
> first.

### Alternative: online install straight from a text console (wget + tar + automatic dependencies)

If the text console itself has working GitHub access, one command can download,
extract and install:

```bash
wget -qO ~/blackk-ui.tar.gz https://github.com/sheng-fs/black-k-ui/releases/download/v0.5.1/blackk-ui-0.5.1-x86_64-unknown-linux-gnu.tar.gz \
  && tar xzf ~/blackk-ui.tar.gz -C ~ \
  && sudo ~/blackk-ui-0.5.1-x86_64-unknown-linux-gnu/install.sh \
  && rm -rf ~/blackk-ui.tar.gz ~/blackk-ui-0.5.1-x86_64-unknown-linux-gnu
```

This alternative must also be run from a text console. You can also run the
hosted installer script directly (same content as the release asset):

```bash
wget -qO- https://raw.githubusercontent.com/sheng-fs/black-k-ui/main/packaging/install-online.sh | sudo bash
```

### One-command rollback

Remove BLACK//K, restore the replaced display manager and default boot target, then reboot:

```bash
sudo /usr/local/bin/blackk-ui-uninstall && sudo reboot
```

Settings in `~/.config/blackk-ui` are kept; remove them with `rm -rf ~/.config/blackk-ui` if you want a clean system. If the uninstaller is not in PATH, run `sudo ./uninstall.sh` from the extracted package.

By default `install.sh` does everything in one shot: it installs missing
runtime dependencies with apt/dnf/pacman (Xwayland, openbox, xcompmgr, xdotool,
Xvfb, xclip, ffmpeg, NetworkManager, PipeWire, CJK fonts, curl, libpam,
EGL/GLES), stops and disables lightdm/gdm/sddm, removes
`display-manager.service`, sets `graphical.target` as the default boot target,
enables BLACK//K as the default graphical desktop and starts the login screen
immediately (so a reboot goes straight to the BLACK//K user login screen).
`--install-deps` and `--replace-dm` are still accepted (now default on); use
`--skip-deps` / `--keep-dm` to opt out. Other options: `--prefix DIR`,
`--user NAME`, `--vt /dev/ttyN`, `--card /dev/dri/cardN`, `--mode WxH`,
`--check` and `--no-service`. `sudo /usr/local/bin/blackk-ui-uninstall` (or
`sudo ./uninstall.sh`) removes the service and binary, restores the replaced
display manager and previous default target, and keeps `~/.config/blackk-ui`.

### Command-line settings

```bash
blackk-ui --version
blackk-ui --print-settings
blackk-ui --set fps_cap=120 terminal_bg=壁纸 sound_pack=复古
blackk-ui --set pointer_speed=1.5 touchpad_natural=true
blackk-ui --icons
blackk-ui --set icon.wifi=icons/wifi.svg icon.gear=/path/gear.png
blackk-ui --set icon.gear=
```

### Install as a desktop service

```bash
sudo install -m755 target/release/blackk-ui /usr/local/bin/blackk-ui
sudo install -m644 packaging/blackk-ui.service /etc/systemd/system/blackk-ui.service
sudo systemctl daemon-reload
sudo systemctl enable --now blackk-ui
```

The unit runs as `root` on `tty1` because the login screen authenticates any
system account through PAM and launches desktop applications, terminals and
file openers as the account you sign in with. `Environment=BLACKK_DEFAULT_USER`
selects the account pre-filled on the login screen; adjust `ExecStart` /
`TTYPath` for other distributions.

### Run manually

```bash
sudo ./target/release/blackk-ui --vt /dev/tty1 --card /dev/dri/card0
```

| Flag | Description |
| :--- | :--- |
| `--card <path>` | DRM device, default `/dev/dri/card0` |
| `--vt <path>` | Virtual terminal to take over, default `/dev/tty1` |
| `--no-vt` | Do not switch to `KD_GRAPHICS` (debugging) |
| `--seconds <n>` | Exit after n seconds (smoke test) |
| `--renderer auto\|gpu\|software` | Pick the rendering backend (`auto` prefers the GPU and falls back to software) |
| `--gpu-probe` | Probe EGL/GBM on the DRM node, print the driver and exit |
| `--no-login` | Skip the login prompt when started as root (debugging) |
| `--screenshot <png>` | Save one composited frame and exit (`--screenshot-delay <s>`, default 5) |
| `--record <mp4>` / `--record-fps <n>` | Record the desktop with ffmpeg while running |

Runtime dependencies (`./packaging/install.sh --check` verifies them, `./install.sh` installs them automatically):

- `Xwayland`, `openbox`, `xcompmgr` — graphical applications (required)
- `xdotool` — X11 window move/resize (required)
- `dbus-daemon` — session bus, notifications and third-party tray (required)
- `libpam.so.0`, systemd-logind — login, DRM authorization, VT switch, suspend/resume (required)
- `xclip` — clipboard bridge between the built-in terminal and X11 apps
- `Xvfb` — OBS Studio X11 mirror display (`/tmp/blackk-mirror-display`)
- `ffmpeg` — built-in recording (`Super+R` / `--record`)
- `nmcli` (NetworkManager) — Wi-Fi scan/connect; pairs with autostarted `nm-applet`
- `wpctl` / `pactl` / `amixer` + PipeWire/PulseAudio — volume and OBS audio capture
- `pw-play` / `paplay` / `aplay` / `ffplay` / `mpv` / `play` — UI sound
- `xfce4-taskmanager` / `gnome-system-monitor` — system task manager (built-in fallback)
- `curl` — online threat feed; CJK fonts (`fonts-noto-cjk` etc.) for Chinese text

---

## Build checks

```bash
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo build --release
```

> All three commands pass with zero warnings on the current tree.

---

<a id="problems_and_diagnostics"></a>

## Problems and diagnostics

| Symptom | Check | Fix |
| :--- | :--- | :--- |
| Black screen / won't start | `journalctl -u blackk-ui -n 100` | Ensure `video` / `input` group access; no other process owns the VT or DRM master |
| CJK text shows as boxes | `fc-list :lang=zh` | Install `NotoSansCJK`, `DroidSansFallback` or `wqy-microhei` |
| Black screen / cannot take over display | `./packaging/install.sh --check` | Ensure a connected `/dev/dri/cardN` exists; the installer replaces lightdm/gdm/sddm and sets `graphical.target` by default; do not keep another X server on the same DRM device |
| Graphical apps fail to open | `echo $DISPLAY` | Install `Xwayland`, `openbox`, `xcompmgr`; check `/tmp/blackk-app.log` and the "Missing tools" notification after login |
| OBS capture is black / no display found | `cat /tmp/blackk-mirror-display` | Install `xvfb`; in OBS add Display Capture (XSHM) → Advanced Settings → X Server = file contents (usually `:1`); capture audio via PulseAudio Output |
| Task manager doesn't open | `pgrep -af taskmanager` | Install a system monitor; inspect `/tmp/blackk-app.log`; the built-in panel is the fallback |
| Wi-Fi list is empty | `nmcli device` | Make sure a `wifi` device exists; `sudo rfkill unblock wifi`, then hit Refresh |
| Threat map stays SIMULATED | `curl -I https://radware.com` | No network or missing `curl` — offline fallback is expected |
| No sound | `wpctl status` / `pw-play file.wav` | Enable Settings → Appearance → Sound; VMs need an audio device (see `run-vm.sh`) |
| Window content doesn't reflow while resizing | `xdotool windowsize <id> <w> <h>` | Install `xdotool`; X11 clients depend on it |
| Mouse dead / cursor stuck | `ls /dev/input/event*` | Devices must be in the `input` group; VNC needs VMMouse absolute coordinates |
| Wrong UI language | `locale` | UI follows the system locale (`zh*` → Chinese, otherwise English) |

See also the [usage guide FAQ](docs/USAGE.md#11-常见问题) (Chinese).

---

## Documentation

| Document | Contents |
| :--- | :--- |
| [Usage guide](docs/USAGE.md) | Panels, mouse & shortcuts, status bar, settings, task manager, Wi-Fi, threat map, config file |
| [Architecture](docs/ARCHITECTURE.md) | Render pipeline, threading, Wayland/X11 bridge, terminal, data collection, i18n |
| [Contributing](CONTRIBUTING.md) | Development setup, coding standards, commit convention, translations, PR process |
| [Code of Conduct](CODE_OF_CONDUCT.md) | Community expectations and enforcement |
| [Security Policy](SECURITY.md) | Supported versions and private vulnerability reporting |
| [Changelog](CHANGELOG.md) | Release history (current: **v0.5.1**) |

> The detailed docs are currently written in Chinese.

---

## Project layout

```text
src/
├── main.rs              # entry: KMS + logind + frame loop
├── app/                 # HUD shell, theme, i18n, boot animation
├── modules/             # terminal / globe / threat map / keyboard / system / network / files
├── services/            # display / input / wayland / session / vt / location /
│                        # netmon / telemetry / threats / sound / settings /
│                        # apps / auth / wifi
└── ui/                  # software renderer, panels, charts
packaging/               # systemd unit
tools/wlprobe/           # Wayland protocol probe
docs/                    # USAGE.md / ARCHITECTURE.md
```

---

## License

Licensed under the [GNU General Public License v3.0](LICENSE).

This is an independent implementation; it is not affiliated with the eDEX-UI project
and only draws stylistic inspiration from it.
