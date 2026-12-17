# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/).

## [Unreleased]

### Planned

- Additional UI translations and fonts
- More theme presets

## [0.3.0] - 2026-12-17

### Added

- **GPU renderer** (`src/ui/render/gpu.rs` + `src/services/gl.rs`): EGL/GLES3
  backend that uploads egui meshes and textures to the GPU and renders into an
  offscreen framebuffer, then reads the frame back for KMS, screenshots and
  recording. EGL/GLES/GBM are resolved at runtime with `dlopen` (no headers or
  development packages needed) and the DRM fd is opened independently, so VT
  pause/resume does not invalidate the GL context.
  - `--renderer auto|gpu|software`: `auto` prefers the GPU, but falls back to
    the software rasterizer when the driver is a CPU fallback
    (llvmpipe/softpipe/swrast) or EGL initialisation fails; `gpu` forces GL.
  - `--gpu-probe`: probes EGL/GBM on the DRM node, prints vendor / renderer /
    version and the backend `auto` would pick.
- **Window compositor effects** (toggle in Settings → Performance or
  `window_effects=false`): rounded window frames and content corners, layered
  drop shadows, and a scale/slide open animation for new windows. Implemented
  at the egui layer + alpha masking of the window texture, so both renderers
  get identical results.
- **Capture pipeline** (`src/services/capture/`):
  - `PrintScreen` saves a PNG to `~/Pictures/blackk-ui-<stamp>.png`;
    `--screenshot <png>` with `--screenshot-delay <s>` captures from the CLI.
  - `Super+R` toggles ffmpeg recording (`libx264`, `~/Videos/blackk-ui-<stamp>.mp4`)
    with a blinking REC elapsed badge in the top bar; `--record <mp4>` and
    `--record-fps <n>` do the same from the CLI. A bounded channel drops frames
    when ffmpeg falls behind.
- **System login screen**: the old single-password lock is now a display-manager
  style login. Username and password fields (`Tab` / click to switch, `Esc`
  clears the field, `Enter` signs in), PAM authentication (`login`/`su`) for any
  local account including root, `Super+L`/`Super+A` to lock.
  - The systemd unit runs as `root` (greeter); `BLACKK_DEFAULT_USER` selects
    the pre-filled account. After sign-in the HUD reloads that user's settings,
    wallpaper, files and apps, and desktop children (apps, terminal via
    `su -l`, file openers) drop to the signed-in account via
    `setgroups/setgid/setuid` in `pre_exec`.
  - `--no-login` skips the prompt for debugging; `home_dir()` now honours
    `$HOME` so `/root` and other homes work.

### Changed

- Status bar session label now shows the signed-in user's initial.
- Settings → Performance gains the window-effects switch and updated hint.
- `blackk-ui --set window_effects=true|false` added to the CLI keys.

## [0.2.2] - 2026-12-17

### Added

- Built-in terminal wallpaper transparency: Settings → Session →
  `壁纸透明度` is a stepper (5–100%, 5% steps) controlling how much of the
  desktop wallpaper shows through the `磨砂` / `壁纸` terminal backgrounds; it
  applies live, persists as `terminal_alpha=` and can be set with
  `blackk-ui --set terminal_alpha=70`.
- `blackk-ui --set wallpaper=/path/to/image` (or `wallpaper=none` to clear),
  matching the Settings → Appearance picker.

### Changed

- Wallpaper settings now render cropped thumbnail previews with a caption
  strip and a selected glow; the add tile uses HUD corner brackets.
- The wallpaper browser shows a thumbnail per image (decoded lazily, cached,
  a few per frame) and marks the active image with an accent bar.
- Chinese name is now 布莱克客.

## [0.2.1] - 2026-12-13

### Added

- Wallpaper picker: Appearance → `+ 添加壁纸` opens an in-HUD file browser
  (folders and images, wheel scrolling, ESC to close) that applies any image on
  the filesystem with one click.
- Wallpapers now accept PNG, JPG/JPEG, WEBP, BMP and GIF instead of PNG only;
  oversized photos are downscaled to 2560×1600 before upload.
- The wallpaper strip also scans `~/Downloads` and `~/Desktop` (and the
  localized `图片` / `下载` / `桌面` names), and always keeps the active image in
  the grid so it renders as selected.
- Unreadable wallpapers raise a notification instead of silently doing nothing.

## [0.2.0] - 2026-12-13

### Added

- Pinned applications no longer produce a second task button when their window
  is open: the pinned icon shows a running indicator instead, and clicking it
  focuses the existing window. Task buttons are icon-only, so window titles no
  longer leak into the bar.
- Sound styles: synthesised (default), retro 8-bit, soft, or `自定义` for WAV
  files dropped into `~/.cache/blackk-ui/sfx`.
- `blackk-ui --print-settings` and `blackk-ui --set key=value …` for headless
  configuration, plus `--version` / `--help`.
- `packaging/install.sh` and `packaging/uninstall.sh` for any systemd
  distribution, and `packaging/build-tarball.sh` producing a binary tarball and
  a source tarball under `dist/`.
- Panel and status-bar chrome gained a subtle accent hairline for more depth.
- Settings → Session: choose whether console applications run in the built-in
  shell or in an external terminal (`qterminal`, `xfce4-terminal`, `konsole`,
  `xterm`, `gnome-terminal`).
- Settings → Session: terminal background presets — default, solid black,
  frosted wallpaper and wallpaper, applied live and persisted.
- Console entries (`Terminal=true`) are discovered as well and run inside the
  built-in shell instead of opening another terminal window: launching one
  interrupts the current command and types the tool into the HUD terminal.
  Kali's `exec-in-shell` wrapper is unwrapped so the real command is used.
- Start menu categories are now taken from the desktop environment's own menu
  definition (`kali-applications.menu`), so Kali's `01 - Reconnaissance` …
  `17 - Services and Other Tools` groups appear with their localized names;
  applications the menu does not cover fall back to their XDG main categories.
  The category column scrolls when there are more groups than rows.

- Bottom-left dock of draggable shortcuts. Defaults to the browser, the trash
  and the home folder; icons can be reordered by dragging, and applications
  dragged out of the start menu or off the status bar are added to the dock
  (dragging an app icon out of the dock removes it). The layout is persisted as
  `dock=` in `~/.config/blackk-ui/settings.conf`.

## [0.1.0] - 2026-12-13

Initial public release.

### Added

- Full-screen HUD desktop rendered by a custom CPU rasterizer directly to
  DRM/KMS, driven by `egui` layout primitives.
- Four configurable status bars (top / bottom / left / right) with pinned apps,
  window tasks, system tray icons, notification bell, clock and a far-right
  power button.
- Session power menu (suspend / reboot / shutdown / log out / cancel) with
  confirmation for reboot and shutdown.
- Wi-Fi panel backed by `nmcli`: scan, select an SSID, enter a passphrase and
  disconnect, with results mirrored into the notification centre.
- Notification centre with unread badge, clear action and up to 40 entries.
- System task manager integration (`xfce4-taskmanager`, `gnome-system-monitor`,
  `plasma-systemmonitor`, `ksysguard`, `lxtask`) with a built-in process panel
  fallback (`kill -9` support).
- Start menu with live application search, category filters and `Super` toggle.
- Built-in Wayland compositor with Xwayland, openbox and xcompmgr for running
  graphical applications, including drag, edge resize, minimize / maximize /
  close and per-window geometry memory.
- Real PTY terminal with `vte` parsing (`fastfetch`, `htop`, ANSI colours).
- Globe with IP-based geolocation and a Robinson-projection threat map with
  live/simulated DDoS visualisation.
- Settings panel: frame-rate caps up to 240 FPS, status-bar layout, pinned apps,
  lock on startup, accent colours, wallpapers, cursor size/style, keyboard
  effects, sound toggle and UI scale (auto / 100–200%).
- PAM-based lock screen with login prompt support.
- Procedurally generated UI sound effects (`tick`, `click`, `toggle`) with
  player auto-detection.
- Bilingual UI (Chinese / English) that follows the system locale.
- Boot animation with scrolling green log output and progress bar.
- Documentation: usage guide, architecture notes, README in English, Chinese,
  Japanese, Korean and Spanish.

### Fixed

- X11 clients now reflow correctly while windows are resized.
- Auxiliary tiny top-level windows (AT-SPI helpers) are no longer stretched to
  full screen.
- GTK task managers no longer abort on incomplete SVG icon themes.
- Pointer mapping under non-100% UI scale.
- Window geometry is clamped to the current screen on scale changes.

### Security

- Child processes drop inherited capabilities before spawning (bubblewrap
  compatibility and least privilege).

[Unreleased]: https://github.com/sheng-fs/black-k-ui/compare/v0.3.0...HEAD
[0.3.0]: https://github.com/sheng-fs/black-k-ui/releases/tag/v0.3.0
[0.2.2]: https://github.com/sheng-fs/black-k-ui/releases/tag/v0.2.2
[0.2.1]: https://github.com/sheng-fs/black-k-ui/releases/tag/v0.2.1
[0.2.0]: https://github.com/sheng-fs/black-k-ui/releases/tag/v0.2.0
[0.1.0]: https://github.com/sheng-fs/black-k-ui/releases/tag/v0.1.0
