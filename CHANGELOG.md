# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/).

## [0.5.1] - 2026-12-20

### Added

- **Hide local position on the globe**: new `设置 → 界面 → 地球仪位置` toggle
  (`globe_location=true|false`, also settable via `blackk-ui --set`). Hiding
  removes the local marker, route arcs/meteors and coordinate/location footer
  while keeping peer markers visible.
- Documented a one-command rollback to the pre-install system state:
  `sudo /usr/local/bin/blackk-ui-uninstall && sudo reboot`.
- **Standalone one-command installer asset**: published `blackk-ui-install.sh`
  on the release page (same content as `packaging/install-online.sh`). Download
  it, switch to a text console with `Ctrl+Alt+F2`, and run
  `sudo bash ~/blackk-ui-install.sh`; it downloads the release tarball, runs
  the bundled installer and cleans up temporary downloads. The script refuses
  to run inside a graphical or pseudo terminal so replacing LightDM/GDM/SDDM
  cannot terminate its own session.

## [0.5.0] - 2026-12-20

### Added

- **Custom component icons**: 18 replaceable HUD icon slots (`logo`, `brand`,
  `show_desktop`, `wifi`, `volume`, `volume_muted`, `battery`,
  `battery_charging`, `bell`, `bell_dnd`, `gear`, `power`, `trash`, `home`,
  `win_min`, `win_max`, `win_close`, `window`) configurable through
  `icon.<slot>=<path>` in `settings.conf`, `blackk-ui --set`, and the new
  Settings → Icons page with an image picker; PNG/SVG/JPG/WEBP/BMP/GIF
  supported, external edits reload automatically.
- **Settings → Input**: pointer speed presets, touchpad scrolling, natural
  scrolling and tap-to-click toggles (live-updated to the evdev thread).
- **Tray output selection**: click the output device name in the tray popup to
  cycle PipeWire/PulseAudio playback devices.
- **One-shot installer**: `install.sh` now auto-installs missing dependencies
  (including CJK fonts, curl, PipeWire, EGL/GLES), replaces the display manager,
  clears `display-manager.service`, sets `graphical.target` and enables
  BLACK//K as the default boot desktop; `packaging/install-online.sh` downloads
  the release tarball with `wget` and runs it in one command.

### Changed

- Redesigned the settings window as a desktop settings app: larger panel,
  icon sidebar, rounded cards with descriptions, toggle switches, segmented
  controls and larger crisp proportional typography.
- **Automatic UI scaling** now uses the 1280×800 design canvas
  (`min(w/1280, h/800)`, clamped to 1.0–3.0) instead of the old 1080p baseline,
  so HUD frames and their typography/cards scale together at any resolution.
- Settings panel sizing and rows adapt to the available logical viewport
  (compact sidebar and option controls), keeping every tab visible at
  1280×800.
- **Live display resize**: the HUD now re-probes the DRM connector (every
  400 ms) and switches to the new preferred mode when a remote viewer such as
  QEMU VNC forwards a window resize, resizing the dumb buffer, renderer and
  mirror display on the fly; Input and Wayland layout follow the new size.
  Automatic UI scaling then enlarges the whole interface with the window.

### Performance

- **Desktop CPU usage reduced** (idle VM desktop from ~85–93 % of a core down
  to ~7–10 %): adaptive idle throttling (full speed on input; ≤4 FPS after
  1.2 s; 1 FPS after 8 s), activity tracking based on real Wayland/terminal
  frame updates instead of "any window exists", persistent dumb-buffer mapping
  with `dirty_framebuffer` instead of a full `set_crtc` per frame, scanline
  rasterizer with incremental edge stepping, fast flat/gradient/texture
  branches, byte-copy present path, and simplified globe wireframe/atmosphere
  and keyboard key meshes.
- **Multi-core software rasterization**: the framebuffer is split into
  horizontal bands and rendered in parallel across `available_parallelism × 2`
  scoped threads (up to 16) while preserving primitive/blend order per band;
  active rendering now spreads evenly over all CPU cores instead of pinning one
  core at 100 %.

### Fixed

- Fixed software font atlas sampling (half-texel offset) so 1:1 text is sharp
  instead of blurry.
- Fixed the settings panel touching the top edge at 1280×800.
- Resizing the QEMU VNC window no longer leaves the guest stuck at 1280×800
  with black borders; `SetDesktopSize failed: 4` in TigerVNC logs is QEMU's
  "request forwarded" status and the guest now reacts to it.

### Removed

- Removed the redundant **Night Light** setting (the desktop is already dark);
  old `night_light` keys in existing configs are ignored.

### Planned

- Additional UI translations and fonts
- More theme presets

## [0.4.0] - 2026-12-18

### Added

- **Window management parity**:
  - Four virtual desktops with clickable numbered indicators in the status bars
    and `Super+1..4` / `Super+Shift+1..4` to switch or move the focused window.
    The active workspace is persisted; apps launched from the menu open on the
    current desktop and hidden workspaces keep their window state.
  - `Alt+Tab` window switcher overlay with app icons, titles and workspace tags
    (`Tab` cycles, release `Alt` to confirm, `Esc` cancels).
  - Edge snapping while dragging with a live preview (left/right halves,
    top-left/top-right quarters, top to maximize), plus keyboard snapping via
    `Super+Left/Right/Up/Down`, double-click titlebar to maximize/restore,
    `Super+M` minimize, `Super+Q` close, `Super+D` show desktop and `Super+E`
    file manager.
  - Window work area now respects the top bar and enabled status bars, so
    maximised and snapped windows no longer hide the HUD chrome.
- **Real system controls**:
  - Audio service (`src/services/audio.rs`) with PipeWire (`wpctl`), PulseAudio
    (`pactl`) and ALSA (`amixer`) backends, debounced/filtered for slider drags,
    targeting the signed-in user's session runtime dir.
  - Battery and backlight service (`src/services/power.rs`) reading sysfs,
    estimating remaining time and driving the backlight slider. When no
    hardware backlight exists (VMs, desktops) the slider falls back to software
    dimming (`BRIGHTNESS · SW`).
  - Redesigned tray popup: interface/IP and rates, volume + mute, brightness
    and battery status, running apps with `WS`/`MIN` tags; sliders support
    click-drag and mouse wheel.
  - Status-bar network glyph now reflects the default-route NIC type: wired
    (RJ45) for Ethernet, Wi-Fi for wireless, slashed when offline. Volume and
    battery glyphs reflect real state and charge.
  - The mixer helper now locates `XDG_RUNTIME_DIR` even when the HUD runs as a
    root systemd session, and ignores single missed polls while PipeWire
    restarts.
  - Volume/brightness media keys (`KEY_MUTE`/`KEY_VOLUME*`/`KEY_BRIGHTNESS*`)
    with a transient on-screen display (OSD).
- **Desktop notifications**: a D-Bus `org.freedesktop.Notifications` server
  (`src/services/notify.rs`) on the session bus, with transient top-right
  toast cards, urgency colouring, message-centre integration and a persisted
  **Do Not Disturb** toggle (notification panel footer, `dnd=true`, top-bar
  `DND` indicator, muted bell glyph). The private session bus now uses a
  world-connectable socket so root-launched and user-launched apps share it.
- **Clock calendar popup**: clicking the clock opens a month grid
  (Monday-first, today highlighted) with `<` / `>` navigation (`Esc` closes).
- **Command runner**: `Alt+F2` (or typing `>` in the start menu) shows an
  inline `RUN // <command>` row; `Enter` executes it in the session shell and
  reports the result as a notification.
- **Start menu keyboard navigation**: `↑`/`↓` select, `Enter` launches the
  selected result, and the list auto-scrolls to keep the selection visible.
- **Screenshot region capture**: `Shift+PrintScreen` opens a dimmed interactive
  selector; dragging saves just that region as PNG (also validated and
  chowned to the session user, like full screenshots).
- **Bitmap animated cursors**: the procedural cursor renderer was captured
  into PNG sprite sheets under `assets/cursors/` (7 shapes × outline/solid
  variants × 8 frames, 72×72 px per frame, 36 pt logical canvas with captured
  hotspot). Runtime drawing now uses these textures with accent tinting and
  animation: breathing glow + subtle scale pulse for arrow/hand, expanding
  pulse for move/resize arrows, blinking caret for the text cursor, and faster
  animation while the pointer moves. New Settings → Performance → **Cursor
  Motion** toggle / `cursor_animation=false` disables animation (static frame).
  The legacy procedural renderer is retained only in a `#[cfg(test)]` asset
  generator (`cargo test dump_cursor_sheets -- --ignored`).
- **Session & appearance extras**:
  - Auto-lock timeout (off / 1 / 5 / 10 / 15 / 30 minutes) in Settings →
    Session with idle detection from all input events.
  - Warm **night light** tint overlay in Settings → Performance, persisted as
    `night_light`.
  - Login screen quick-select **user chips** for regular local accounts.
  - Desktop context menu gained *Change wallpaper* and *Show desktop*.
  - CLI: `--set autolock=…`, `--set night_light=…`, `--set dnd=…` (see
    `--help`), updated shortcuts reference.

### Changed

- Window task buttons on the status bar show only app icons (no title text),
  using the application's own icon (PNG or SVG via `resvg`) with a generic
  window glyph fallback.
- App backend failures (no mixer, no backlight, no battery) degrade cleanly to
  `N/A`/`AC POWER` instead of static placeholders.
- Xwayland runs with `-ac` so apps dropped to the logged-in user can connect
  to `:0` after a root logon.

### Fixed

- Window buttons no longer duplicate pinned apps; status-bar task icons map to
  the launched application via a pending-launch queue and title/command
  matching.
- SVG-only system icons now render (previously only PNG themes were indexed).
- Modifier state (Shift/Ctrl/Alt) is forwarded to the HUD and to Wayland
  clients, fixing shortcuts like `Alt+Tab`, `Shift+PrintScreen` and shifted
  keys in applications.

### Performance

- App icons decode/rasterise on a background worker and stream into textures
  over 32 items per frame instead of blocking the first desktop frame.
- `MetricsSnapshot` is shared behind an `Arc` (was cloned every frame).
- Wayland window list is cached once per frame for status bars/tray/switcher.
- Audio commands use one debounced worker thread instead of spawning a process
  and thread per slider event.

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

[Unreleased]: https://github.com/sheng-fs/black-k-ui/compare/v0.5.1...HEAD
[0.5.1]: https://github.com/sheng-fs/black-k-ui/releases/tag/v0.5.1
[0.5.0]: https://github.com/sheng-fs/black-k-ui/releases/tag/v0.5.0
[0.3.0]: https://github.com/sheng-fs/black-k-ui/releases/tag/v0.3.0
[0.2.2]: https://github.com/sheng-fs/black-k-ui/releases/tag/v0.2.2
[0.2.1]: https://github.com/sheng-fs/black-k-ui/releases/tag/v0.2.1
[0.2.0]: https://github.com/sheng-fs/black-k-ui/releases/tag/v0.2.0
[0.1.0]: https://github.com/sheng-fs/black-k-ui/releases/tag/v0.1.0
