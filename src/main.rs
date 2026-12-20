use std::os::unix::io::OwnedFd;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow};
use egui::{Rect, pos2, vec2};
use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};

use crate::app::Hud;
use crate::app::i18n::{pick, tr};
use crate::app::theme::THEME;
use crate::services::capture::{self, Recorder};
use crate::services::display::legacy::KmsDisplay;
use crate::services::gl;
use crate::services::session::{Logind, SessionEvent};
use crate::services::settings::Settings;
use crate::services::vt::{VtController, VtGuard};
use crate::ui::render::{GpuRenderer, Renderer, SoftwareRenderer};

mod app;
mod core;
mod modules;
mod services;
mod ui;

const CLI_HELP: &str = "\
BLACK//K UI — full-screen sci-fi HUD desktop for Linux

Usage:
  blackk-ui [options]

Run:
  --card <path>      DRM device, default auto-detects the connected card
  --mode <WxH>       display mode, e.g. 1920x1080 (default: connector preferred)
  --vt <path>        virtual terminal to take over, default /dev/tty1
  --no-vt            do not switch to KD_GRAPHICS (debugging)
  --seconds <n>      exit after n seconds (smoke test)
  --renderer MODE    auto (default) | gpu | software
  --gpu-probe        probe EGL/GBM on the DRM node, print the driver and exit
  --no-login         skip the login prompt when started as root (debugging)

Capture:
  --screenshot <png> save one frame and exit
  --screenshot-delay <s>  seconds to wait before the screenshot (default 5)
  --record <mp4>     record the composited desktop with ffmpeg while running
  --record-fps <n>   recording frame rate (default 30)

Configuration:
  --print-settings   print the settings file path and contents
  --icons            list customisable component icon slots and current overrides
  --set key=value    update one or more settings and exit
                     keys: fps_cap idle_fps sound sound_pack terminal_bg
                           terminal_alpha terminal_external wallpaper
                           window_effects cursor_animation dnd
                           auto_lock lock_on_start keyboard ui_scale accent
                           pointer_speed touchpad_scroll touchpad_natural
                           touchpad_tap dock pinned
  --set icon.<slot>=<path>
                     replace a component icon (PNG/SVG/JPG/WEBP/BMP/GIF);
                     empty path restores the built-in glyph, e.g.
                     blackk-ui --set icon.gear=icons/gear.svg
                     slots: logo brand show_desktop wifi volume volume_muted
                            battery battery_charging bell bell_dnd gear power
                            trash home win_min win_max win_close window

Shortcuts:
  Super              start menu; type >cmd or Alt+F2 to run a command
  Super+1..4         switch virtual desktop
  Super+Shift+1..4   move focused window to another desktop
  Super+Left/Right   snap window to half screen; Super+Up maximize
  Super+Down         restore / minimize; Super+M minimize; Super+Q close
  Super+D            show desktop; Super+E file manager
  Alt+Tab            window switcher (hold Alt, Tab to cycle)
  Super+L / Super+A  lock session; Super+K settings
  Super+R            start / stop screen recording
  PrintScreen        screenshot; Shift+PrintScreen capture region
  Volume/Brightness keys control audio and backlight with an OSD

  --version, -V      print the version
  --help, -h         print this help
";

/// Handles the command-line helpers; returns the process exit code.
fn handle_cli() -> Option<i32> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let has = |flag: &str| args.iter().any(|arg| arg == flag);
    if has("--version") || has("-V") {
        println!("blackk-ui {}", env!("CARGO_PKG_VERSION"));
        return Some(0);
    }
    if has("--help") || has("-h") {
        print!("{CLI_HELP}");
        return Some(0);
    }
    if has("--print-settings") {
        println!("{}", Settings::path().display());
        print!("{}", Settings::load().render());
        return Some(0);
    }
    if has("--icons") {
        let settings = Settings::load();
        println!("{}", Settings::path().display());
        for slot in crate::services::icons::SLOTS {
            let current = settings
                .icons
                .get(slot.key)
                .map(String::as_str)
                .unwrap_or("(default)");
            println!(
                "icon.{:<16} {:<22} {}",
                slot.key,
                current,
                slot.en.to_lowercase()
            );
        }
        println!("set with: blackk-ui --set icon.<slot>=<path>  (empty path restores default)");
        return Some(0);
    }
    if has("--gpu-probe") {
        let mut card = detect_drm_card().unwrap_or_else(|| String::from("/dev/dri/card0"));
        let mut rest = args.iter();
        while let Some(arg) = rest.next() {
            if arg == "--card"
                && let Some(value) = rest.next()
            {
                card = value.clone();
            }
        }
        match gl::probe(&card) {
            Ok(info) => {
                println!("[gpu-probe] card: {card}");
                println!("[gpu-probe] vendor: {}", info.vendor);
                println!("[gpu-probe] renderer: {}", info.renderer);
                println!("[gpu-probe] version: {}", info.version);
                println!(
                    "[gpu-probe] auto renderer: {}",
                    if info.is_software() {
                        "software (GL driver is a CPU fallback)"
                    } else {
                        "gpu"
                    }
                );
                return Some(0);
            }
            Err(err) => {
                eprintln!("[gpu-probe] EGL/GBM unavailable on {card}: {err:#}");
                eprintln!("[gpu-probe] auto renderer: software");
                return Some(1);
            }
        }
    }
    if let Some(index) = args.iter().position(|arg| arg == "--set") {
        let mut pairs: Vec<(String, String)> = Vec::new();
        let mut rest = args[index + 1..].iter();
        while let Some(item) = rest.next() {
            if let Some((key, value)) = item.split_once('=') {
                pairs.push((key.to_string(), value.to_string()));
            } else if let Some(value) = rest.next() {
                pairs.push((item.clone(), value.clone()));
            } else {
                eprintln!("--set expects key=value");
                return Some(2);
            }
        }
        let mut settings = Settings::load();
        for (key, value) in &pairs {
            if !settings.set_key(key, value) {
                eprintln!("unknown or invalid setting: {key}={value}");
                return Some(2);
            }
        }
        settings.save();
        println!("{}", Settings::path().display());
        return Some(0);
    }
    None
}

struct Args {
    card: String,
    card_explicit: bool,
    mode: Option<(u32, u32)>,
    vt: Option<String>,
    seconds: u64,
    renderer: String,
    screenshot: Option<String>,
    screenshot_delay: f32,
    record: Option<String>,
    record_fps: u32,
    no_login: bool,
}

/// Finds the first `/dev/dri/cardN` with a connected DRM connector. Hybrid
/// laptops often expose two cards, and card0 is not always the one driving
/// the internal panel.
fn detect_drm_card() -> Option<String> {
    let mut cards: Vec<(u32, String)> = Vec::new();
    if let Ok(entries) = std::fs::read_dir("/dev/dri") {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let Some(number) = name
                .strip_prefix("card")
                .and_then(|n| n.parse::<u32>().ok())
            else {
                continue;
            };
            cards.push((number, entry.path().to_string_lossy().into_owned()));
        }
    }
    cards.sort_by_key(|(number, _)| *number);
    for (number, path) in &cards {
        let prefix = format!("card{number}-");
        let Ok(statuses) = std::fs::read_dir("/sys/class/drm") else {
            continue;
        };
        let connected = statuses.flatten().any(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            name.starts_with(&prefix)
                && std::fs::read_to_string(entry.path().join("status"))
                    .is_ok_and(|status| status.trim() == "connected")
        });
        if connected {
            return Some(path.clone());
        }
    }
    None
}

fn parse_args() -> Args {
    let mut args = Args {
        card: "/dev/dri/card0".to_string(),
        card_explicit: false,
        mode: None,
        vt: Some("/dev/tty1".to_string()),
        seconds: 0,
        renderer: String::from("auto"),
        screenshot: None,
        screenshot_delay: 5.0,
        record: None,
        record_fps: 30,
        no_login: false,
    };
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--card" => {
                if let Some(value) = it.next() {
                    args.card = value;
                    args.card_explicit = true;
                }
            }
            "--mode" => {
                if let Some(value) = it.next() {
                    let parsed = value
                        .split_once(['x', 'X'])
                        .and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?)));
                    match parsed {
                        Some(mode) => args.mode = Some(mode),
                        None => eprintln!("--mode expects WxH, e.g. 1920x1080"),
                    }
                }
            }
            "--vt" => args.vt = it.next(),
            "--no-vt" => args.vt = None,
            "--seconds" => {
                if let Some(value) = it.next() {
                    args.seconds = value.parse().unwrap_or(0);
                }
            }
            "--renderer" => {
                if let Some(value) = it.next() {
                    args.renderer = value;
                }
            }
            "--screenshot" => args.screenshot = it.next(),
            "--screenshot-delay" => {
                if let Some(value) = it.next() {
                    args.screenshot_delay = value.parse().unwrap_or(5.0);
                }
            }
            "--record" => args.record = it.next(),
            "--record-fps" => {
                if let Some(value) = it.next() {
                    args.record_fps = value.parse().unwrap_or(30);
                }
            }
            "--no-login" => args.no_login = true,
            other => eprintln!("unknown argument: {other}"),
        }
    }
    args
}

/// Picks the rendering backend: `auto` prefers the GPU unless EGL reports a
/// CPU fallback driver (llvmpipe/swrast), where the software rasterizer is
/// faster; `gpu` forces GL and falls back to software only on failure.
fn build_renderer(args: &Args, width: usize, height: usize) -> Renderer {
    let software = || Renderer::Software(SoftwareRenderer::new(width, height));
    match args.renderer.as_str() {
        "software" => {
            println!("[renderer] software (requested)");
            software()
        }
        "gpu" => match GpuRenderer::new(&args.card, width, height) {
            Ok(renderer) => {
                let info = renderer.info();
                println!(
                    "[renderer] gpu: {} ({}, {})",
                    info.renderer, info.vendor, info.version
                );
                Renderer::Gpu(Box::new(renderer))
            }
            Err(err) => {
                eprintln!("[renderer] gpu unavailable: {err:#}; falling back to software");
                software()
            }
        },
        _ => match GpuRenderer::new(&args.card, width, height) {
            Ok(renderer) if !renderer.info().is_software() => {
                let info = renderer.info();
                println!(
                    "[renderer] gpu: {} ({}, {})",
                    info.renderer, info.vendor, info.version
                );
                Renderer::Gpu(Box::new(renderer))
            }
            Ok(renderer) => {
                println!(
                    "[renderer] GL driver is a CPU fallback ({}); using software rasterizer",
                    renderer.info().renderer
                );
                software()
            }
            Err(err) => {
                eprintln!("[renderer] gpu unavailable: {err:#}; using software rasterizer");
                software()
            }
        },
    }
}

/// Gives files written by the root HUD (screenshots) to the desktop user.
fn hand_over(path: &std::path::Path) {
    if let Some((uid, gid, _)) = crate::services::auth::child_identity() {
        let _ = std::os::unix::fs::chown(path, Some(uid), Some(gid));
    }
}

fn main() -> Result<()> {
    if let Some(code) = handle_cli() {
        std::process::exit(code);
    }
    let mut args = parse_args();
    if !args.card_explicit
        && let Some(detected) = detect_drm_card()
    {
        args.card = detected;
    }
    let missing = crate::services::apps::missing_runtime_tools();
    if !missing.is_empty() {
        eprintln!("[preflight] missing runtime tools: {}", missing.join(", "));
    }
    println!("[kms] using DRM device {}", args.card);

    // Silence the kernel console before driving KMS; restored by Drop.
    let vt_guard = match &args.vt {
        Some(path) => match VtGuard::new(path) {
            Ok(guard) => {
                println!("[vt] {path} switched to KD_GRAPHICS");
                Some(guard)
            }
            Err(err) => {
                eprintln!("[vt] failed to claim {path}: {err}");
                None
            }
        },
        None => None,
    };

    // Preferred path: logind hands us an authorised DRM fd and pauses/resumes
    // it around VT switches, so no CAP_SYS_ADMIN is needed.
    let logind = match Logind::connect(&args.card) {
        Ok(session) => {
            println!("[logind] session {} acquired", session.session_id());
            Some(session)
        }
        Err(err) => {
            eprintln!("[logind] unavailable: {err:#}; falling back to direct KMS");
            None
        }
    };

    let (session_tx, session_rx) = mpsc::channel();
    if let Some(session) = &logind {
        session.spawn_listener(session_tx);
    }

    let mut display = match &logind {
        Some(session) => match session.take_card(&args.card) {
            Ok((fd, false)) => Some(KmsDisplay::from_fd(fd, args.mode)?),
            Ok((_fd, true)) => {
                println!("[logind] DRM device paused, waiting for ResumeDevice");
                None
            }
            Err(err) => {
                eprintln!("[logind] TakeDevice failed: {err:#}; falling back to direct KMS");
                Some(KmsDisplay::open(&args.card, args.mode)?)
            }
        },
        None => Some(KmsDisplay::open(&args.card, args.mode)?),
    };
    if display.is_none() {
        display = wait_for_resume(&session_rx, Duration::from_secs(10))
            .map(|fd| KmsDisplay::from_fd(fd, args.mode))
            .transpose()?;
        if display.is_none() {
            eprintln!("[logind] no ResumeDevice; falling back to direct KMS");
            display = Some(KmsDisplay::open(&args.card, args.mode)?);
        }
    }
    let (mut width, mut height, pitch, connector_name) = {
        let disp = display
            .as_ref()
            .ok_or_else(|| anyhow!("DRM device unavailable"))?;
        (
            disp.width(),
            disp.height(),
            disp.pitch(),
            disp.connector_name().to_string(),
        )
    };
    println!(
        "[kms] {}x{} pitch={} connector={}",
        width, height, pitch, connector_name
    );

    let mut renderer = build_renderer(&args, width as usize, height as usize);
    println!("[renderer] active: {}", renderer.backend());
    let mut recorder = match &args.record {
        Some(path) => {
            match Recorder::start(std::path::Path::new(path), width, height, args.record_fps) {
                Ok(recorder) => {
                    println!("[record] {} @ {} fps", path, args.record_fps);
                    Some(recorder)
                }
                Err(err) => {
                    eprintln!("[record] {err:#}");
                    None
                }
            }
        }
        None => None,
    };
    let screenshot_at = args
        .screenshot
        .as_ref()
        .map(|_| Duration::from_secs_f32(args.screenshot_delay.max(0.0)));
    let ctx = egui::Context::default();
    ctx.set_pixels_per_point(1.0);
    ctx.set_visuals(egui::Visuals::dark());
    load_cjk_font(&ctx);

    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    signal_hook::flag::register(SIGINT, Arc::clone(&stop))?;
    signal_hook::flag::register(SIGTERM, Arc::clone(&stop))?;
    signal_hook::flag::register(SIGHUP, Arc::clone(&stop))?;

    let start = Instant::now();
    let mut next_frame = Instant::now();
    let mut hud = Hud::new(args.no_login);
    let mut mirror = crate::services::mirror::Mirror::start(width as u16, height as u16);
    let mut next_mode_poll = Instant::now() + Duration::from_millis(400);
    let vt_controller = VtController::new().ok();
    let my_vt = args
        .vt
        .as_deref()
        .and_then(|path| path.rsplit('/').next())
        .and_then(|name| name.trim_start_matches("tty").parse::<u32>().ok())
        .unwrap_or(1);
    // Legacy suspend flag: only used without logind (root/direct-KMS mode).
    let mut suspended = false;

    while !stop.load(Ordering::Relaxed)
        && (args.seconds == 0 || start.elapsed().as_secs() < args.seconds)
    {
        // Logind tells us when the DRM device is taken away or handed back.
        while let Ok(event) = session_rx.try_recv() {
            match event {
                SessionEvent::Pause => {
                    if display.take().is_some() {
                        println!("[logind] DRM device paused");
                    }
                    if let Some(guard) = vt_guard.as_ref() {
                        guard.set_graphics(false);
                    }
                    hud.set_input_grabbed(false);
                }
                SessionEvent::Resume(fd) => match KmsDisplay::from_fd(fd, args.mode) {
                    Ok(restored) => {
                        println!("[logind] DRM device resumed");
                        display = Some(restored);
                        if let Some(guard) = vt_guard.as_ref() {
                            guard.set_graphics(true);
                        }
                        hud.flush_input();
                        hud.set_input_grabbed(true);
                    }
                    Err(err) => eprintln!("[logind] resume failed: {err:#}"),
                },
                SessionEvent::Disconnect => {
                    eprintln!("[logind] session signal stream ended");
                }
            }
        }

        if let Some(index) = hud.take_vt_request()
            && index != my_vt
        {
            hud.set_input_grabbed(false);
            if logind.is_none() && !suspended {
                if let Some(guard) = vt_guard.as_ref() {
                    guard.set_graphics(false);
                }
                if let Some(disp) = display.as_mut() {
                    disp.suspend();
                }
                suspended = true;
            }
            let mut switched = false;
            if let Some(session) = &logind {
                match session.switch_vt(index) {
                    Ok(()) => switched = true,
                    Err(err) => eprintln!("[logind] switch to tty{index}: {err:#}"),
                }
            }
            if !switched && let Some(controller) = vt_controller.as_ref() {
                controller.activate(index);
            }
            println!("[vt] switching to tty{index}");
        }

        if logind.is_none() && suspended {
            let current = vt_controller.as_ref().map(|c| c.current()).unwrap_or(0);
            if current == my_vt {
                if let Some(disp) = display.as_mut() {
                    disp.resume()?;
                }
                if let Some(guard) = vt_guard.as_ref() {
                    guard.set_graphics(true);
                }
                hud.flush_input();
                hud.set_input_grabbed(true);
                suspended = false;
                println!("[vt] resumed tty{my_vt}");
            } else {
                std::thread::sleep(Duration::from_millis(50));
                continue;
            }
        }

        // While logind holds the device paused, just idle.
        let Some(disp) = display.as_mut() else {
            std::thread::sleep(Duration::from_millis(50));
            continue;
        };

        // Remote viewers (QEMU VNC) forward window resizes to the display
        // connector; follow the new preferred mode without restarting.
        if Instant::now() >= next_mode_poll {
            next_mode_poll = Instant::now() + Duration::from_millis(400);
            if let Some((new_width, new_height)) = disp.poll_mode() {
                width = new_width;
                height = new_height;
                renderer.resize(width as usize, height as usize);
                if let Some(rec) = recorder.take() {
                    let frames = rec.frames();
                    match rec.stop() {
                        Ok(path) => hud.notify(
                            tr("录制", "RECORDING"),
                            &pick(
                                format!(
                                    "分辨率已变化，录制已结束 → {}（{frames} 帧）",
                                    path.display()
                                ),
                                format!(
                                    "Resolution changed, recording finished → {} ({frames} frames)",
                                    path.display()
                                ),
                            ),
                            THEME.accent,
                        ),
                        Err(err) => hud.notify(
                            tr("录制", "RECORDING"),
                            &pick(
                                format!("分辨率已变化，录制结束失败: {err:#}"),
                                format!("Resolution changed, stopping recording failed: {err:#}"),
                            ),
                            THEME.danger,
                        ),
                    }
                    hud.set_recording(false);
                }
                mirror = crate::services::mirror::Mirror::start(width as u16, height as u16);
                println!("[kms] display resized to {width}x{height}");
            }
        }

        let time = start.elapsed().as_secs_f32();
        // Interface scaling: layout uses logical points, the renderer outputs
        // physical pixels, so high-resolution panels keep a readable density.
        let scale = hud.ui_scale_factor(width as f32, height as f32);
        ctx.set_pixels_per_point(scale);
        let logical_width = (width as f32 / scale).round().max(320.0) as u32;
        let logical_height = (height as f32 / scale).round().max(240.0) as u32;
        let logical_screen = Rect::from_min_size(
            pos2(0.0, 0.0),
            vec2(logical_width as f32, logical_height as f32),
        );
        let input = egui::RawInput {
            screen_rect: Some(logical_screen),
            time: Some(time as f64),
            ..Default::default()
        };

        let output = ctx.run_ui(input, |ui| {
            hud.draw(ui, time, logical_width, logical_height, scale)
        });
        renderer.update_textures(&output.textures_delta);
        let mut primitives = ctx.tessellate(output.shapes, scale);
        renderer.set_pixels_per_point(scale);
        renderer.paint(&mut primitives, egui::Color32::from_rgb(4, 7, 10));
        let frame = renderer.pixels();
        if let Some(rec) = recorder.as_mut() {
            rec.push(frame);
        }
        if let Some(mirror) = mirror.as_mut() {
            mirror.push(frame);
        }
        let presented = disp.present_argb(frame);

        if let Err(err) = presented {
            if logind.is_some() {
                // Revoked fd: treat as a pause and wait for ResumeDevice.
                eprintln!("[kms] present failed: {err:#}; pausing until resume");
                display = None;
                if let Some(guard) = vt_guard.as_ref() {
                    guard.set_graphics(false);
                }
                hud.set_input_grabbed(false);
            } else {
                return Err(err);
            }
        }

        if hud.take_record_toggle() {
            if let Some(rec) = recorder.take() {
                let frames = rec.frames();
                match rec.stop() {
                    Ok(path) => {
                        hud.set_recording(false);
                        hud.notify(
                            tr("录制", "RECORDING"),
                            &pick(
                                format!("录制完成 → {}（{frames} 帧）", path.display()),
                                format!("Recorded → {} ({frames} frames)", path.display()),
                            ),
                            THEME.accent,
                        );
                    }
                    Err(err) => {
                        hud.set_recording(false);
                        hud.notify(
                            tr("录制", "RECORDING"),
                            &pick(
                                format!("录制失败: {err:#}"),
                                format!("Recording failed: {err:#}"),
                            ),
                            THEME.danger,
                        );
                    }
                }
            } else {
                let path = capture::default_recording_path();
                match Recorder::start(&path, width, height, args.record_fps) {
                    Ok(rec) => {
                        recorder = Some(rec);
                        hud.set_recording(true);
                        hud.notify(
                            tr("录制", "RECORDING"),
                            &pick(
                                format!("开始录制 → {}", path.display()),
                                format!("Recording → {}", path.display()),
                            ),
                            THEME.accent,
                        );
                    }
                    Err(err) => {
                        hud.notify(
                            tr("录制", "RECORDING"),
                            &pick(
                                format!("无法录制: {err:#}"),
                                format!("Cannot record: {err:#}"),
                            ),
                            THEME.danger,
                        );
                    }
                }
            }
        }
        if hud.take_screenshot_request() {
            let path = capture::default_screenshot_path();
            match capture::save_png(&path, width, height, frame) {
                Ok(()) => {
                    hand_over(&path);
                    hud.notify(
                        tr("截图", "SCREENSHOT"),
                        &pick(
                            format!("截图已保存 → {}", path.display()),
                            format!("Screenshot saved → {}", path.display()),
                        ),
                        THEME.accent,
                    );
                }
                Err(err) => hud.notify(
                    tr("截图", "SCREENSHOT"),
                    &pick(
                        format!("截图失败: {err:#}"),
                        format!("Screenshot failed: {err:#}"),
                    ),
                    THEME.danger,
                ),
            }
        }
        if let Some((x, y, region_width, region_height)) = hud.take_screenshot_region() {
            let path = capture::default_screenshot_path();
            match capture::save_png_region(
                &path,
                width,
                height,
                frame,
                x,
                y,
                region_width,
                region_height,
            ) {
                Ok(()) => {
                    hand_over(&path);
                    hud.notify(
                        tr("截图", "SCREENSHOT"),
                        &pick(
                            format!(
                                "截图已保存 → {}（{}×{}）",
                                path.display(),
                                region_width,
                                region_height
                            ),
                            format!(
                                "Screenshot saved → {} ({}×{})",
                                path.display(),
                                region_width,
                                region_height
                            ),
                        ),
                        THEME.accent,
                    );
                }
                Err(err) => hud.notify(
                    tr("截图", "SCREENSHOT"),
                    &pick(
                        format!("截图失败: {err:#}"),
                        format!("Screenshot failed: {err:#}"),
                    ),
                    THEME.danger,
                ),
            }
        }

        if let (Some(path), Some(at)) = (&args.screenshot, screenshot_at)
            && start.elapsed() >= at
        {
            match capture::save_png(std::path::Path::new(path), width, height, frame) {
                Ok(()) => println!("[capture] wrote {path}"),
                Err(err) => eprintln!("[capture] {err:#}"),
            }
            break;
        }

        // Frame budget follows the settings panel: interactive states use the
        // configured cap, the idle desktop a lower rate to save CPU.
        let frame_budget = hud.frame_budget();
        next_frame += frame_budget;
        let now = Instant::now();
        if next_frame > now {
            std::thread::sleep(next_frame - now);
        } else {
            next_frame = now;
        }
    }

    if let Some(rec) = recorder.take() {
        let frames = rec.frames();
        let dropped = rec.dropped();
        match rec.stop() {
            Ok(path) => println!(
                "[record] wrote {} ({frames} frames, {dropped} dropped)",
                path.display()
            ),
            Err(err) => eprintln!("[record] {err:#}"),
        }
    }
    println!("[kms] released after {:?}", start.elapsed());
    Ok(())
}

fn wait_for_resume(rx: &Receiver<SessionEvent>, timeout: Duration) -> Option<OwnedFd> {
    let deadline = Instant::now() + timeout;
    loop {
        let remaining = deadline.checked_duration_since(Instant::now())?;
        match rx.recv_timeout(remaining) {
            Ok(SessionEvent::Resume(fd)) => return Some(fd),
            Ok(_) => continue,
            Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => return None,
        }
    }
}

/// Loads system fallback fonts so Chinese, Japanese, Korean, Cyrillic and
/// other system-language glyphs render in egui instead of showing tofu.
fn load_cjk_font(ctx: &egui::Context) {
    const CANDIDATES: [&str; 7] = [
        "/usr/share/fonts/truetype/droid/DroidSansFallbackFull.ttf",
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/truetype/noto/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/truetype/wqy/wqy-microhei.ttc",
        "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
        "/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf",
        "/usr/share/fonts/truetype/liberation/LiberationSans-Regular.ttf",
    ];
    let mut fonts = egui::FontDefinitions::default();
    let mut loaded = false;
    for (index, path) in CANDIDATES.iter().enumerate() {
        let Ok(data) = std::fs::read(path) else {
            continue;
        };
        let name = format!("fallback-{index}");
        fonts
            .font_data
            .insert(name.clone(), egui::FontData::from_owned(data).into());
        for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
            fonts.families.entry(family).or_default().push(name.clone());
        }
        loaded = true;
    }
    if loaded {
        ctx.set_fonts(fonts);
    }
}
