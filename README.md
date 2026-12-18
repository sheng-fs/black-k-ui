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
[![Version](https://img.shields.io/badge/version-0.4.0-blue)](#)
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
| Tray & OSD | Network interface/IP and rates, real volume/mute (PipeWire/PulseAudio/ALSA), brightness slider (software dimming without a backlight), battery/AC status, running apps; wired/Wi-Fi status glyph; drag or wheel sliders; media keys show an OSD |
| Notifications | D-Bus `org.freedesktop.Notifications` support (`notify-send`, apps), top-right toast cards, message centre with Do Not Disturb; calendar popup on clock click |
| Task manager | Click the `CPU // LOAD` panel — launches the system task manager (`xfce4-taskmanager`, `gnome-system-monitor`, …) with a built-in fallback |
| Wi-Fi | Click the network glyph: scan, pick an SSID, enter the passphrase (`nmcli`), results mirrored into the notification centre |
| Power menu | Suspend / reboot / shutdown / log out / cancel, with confirmation for reboot and shutdown; power button pinned to the far right |
| Threat map | Click the globe for a Robinson-projection world map with meteor-style DDoS attacks; falls back to simulated data offline |
| Terminal | Real PTY + `vte`; works with `fastfetch`, `htop` and other ANSI programs. Console apps (`Terminal=true`) launched from the menu run in this shell |
| X11 apps | Built-in compositor + Xwayland + openbox; drag, edge-resize, minimize / maximize / close; rounded corners, shadows and open animation |
| Capture | `PrintScreen` full screenshot, `Shift+PrintScreen` interactive region capture, ffmpeg recording with `Super+R` (REC badge in the top bar), plus `--screenshot` / `--record` CLI flags |
| Settings | Up to 240 FPS, window effects, night light, animated cursor toggle, status-bar layout, lock screen, auto-lock timeout, terminal background & external-terminal switch, accent colour, wallpaper (add button; PNG/JPG/WEBP/BMP/GIF), bitmap cursors (3 styles/sizes), key effects, sound, UI scale |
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

### Install from the release tarball

```bash
tar xzf blackk-ui-0.4.0-x86_64-unknown-linux-gnu.tar.gz
cd blackk-ui-0.4.0-x86_64-unknown-linux-gnu
sudo ./install.sh --user "$USER"
```

`install.sh` accepts `--prefix DIR`, `--user NAME`, `--vt /dev/ttyN`,
`--card /dev/dri/cardN` and `--no-service`; `./uninstall.sh` removes the unit
and binary but keeps `~/.config/blackk-ui`. Any systemd distribution works —
the binary has no runtime dependencies beyond the optional helpers listed below.

### Command-line settings

```bash
blackk-ui --version
blackk-ui --print-settings
blackk-ui --set fps_cap=120 terminal_bg=壁纸 sound_pack=复古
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

Optional runtime dependencies (features degrade gracefully when missing):

- `xdotool` — X11 window move/resize
- `Xwayland`, `openbox`, `xcompmgr` — graphical applications
- `nmcli` (NetworkManager) — Wi-Fi scan/connect
- `xfce4-taskmanager` / `gnome-system-monitor` — system task manager
- `curl` — online threat feed
- `pw-play` / `paplay` / `aplay` / `ffplay` / `mpv` / `play` — UI sound
- `libpam.so.0` — lock-screen authentication
- systemd-logind — DRM authorization, VT switch, session pause/resume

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
| Graphical apps fail to open | `echo $DISPLAY` | Install `Xwayland`, `openbox`, `xcompmgr`; check `/tmp/blackk-app.log` |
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
| [Changelog](CHANGELOG.md) | Release history (current: **v0.4.0**) |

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
