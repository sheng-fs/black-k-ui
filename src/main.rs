use std::os::unix::io::OwnedFd;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow};
use egui::{Rect, pos2, vec2};
use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};

use crate::app::Hud;
use crate::services::display::legacy::KmsDisplay;
use crate::services::session::{Logind, SessionEvent};
use crate::services::settings::Settings;
use crate::services::vt::{VtController, VtGuard};
use crate::ui::render::SoftwareRenderer;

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
  --card <path>      DRM device, default /dev/dri/card0
  --vt <path>        virtual terminal to take over, default /dev/tty1
  --no-vt            do not switch to KD_GRAPHICS (debugging)
  --seconds <n>      exit after n seconds (smoke test)

Configuration:
  --print-settings   print the settings file path and contents
  --set key=value    update one or more settings and exit
                     keys: fps_cap idle_fps sound sound_pack terminal_bg
                           terminal_alpha terminal_external wallpaper
                           lock_on_start keyboard ui_scale accent dock pinned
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
    vt: Option<String>,
    seconds: u64,
}

fn parse_args() -> Args {
    let mut args = Args {
        card: "/dev/dri/card0".to_string(),
        vt: Some("/dev/tty1".to_string()),
        seconds: 0,
    };
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--card" => {
                if let Some(value) = it.next() {
                    args.card = value;
                }
            }
            "--vt" => args.vt = it.next(),
            "--no-vt" => args.vt = None,
            "--seconds" => {
                if let Some(value) = it.next() {
                    args.seconds = value.parse().unwrap_or(0);
                }
            }
            other => eprintln!("unknown argument: {other}"),
        }
    }
    args
}

fn main() -> Result<()> {
    if let Some(code) = handle_cli() {
        std::process::exit(code);
    }
    let args = parse_args();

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
            Ok((fd, false)) => Some(KmsDisplay::from_fd(fd)?),
            Ok((_fd, true)) => {
                println!("[logind] DRM device paused, waiting for ResumeDevice");
                None
            }
            Err(err) => {
                eprintln!("[logind] TakeDevice failed: {err:#}; falling back to direct KMS");
                Some(KmsDisplay::open(&args.card)?)
            }
        },
        None => Some(KmsDisplay::open(&args.card)?),
    };
    if display.is_none() {
        display = wait_for_resume(&session_rx, Duration::from_secs(10))
            .map(KmsDisplay::from_fd)
            .transpose()?;
        if display.is_none() {
            eprintln!("[logind] no ResumeDevice; falling back to direct KMS");
            display = Some(KmsDisplay::open(&args.card)?);
        }
    }
    let (width, height, pitch, connector_name) = {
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

    let mut renderer = SoftwareRenderer::new(width as usize, height as usize);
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
    let mut hud = Hud::new();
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
                SessionEvent::Resume(fd) => match KmsDisplay::from_fd(fd) {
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
        let presented = disp.present_argb(renderer.pixels());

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

/// Loads a system CJK fallback font so Chinese labels render in egui.
fn load_cjk_font(ctx: &egui::Context) {
    const CANDIDATES: [&str; 3] = [
        "/usr/share/fonts/truetype/droid/DroidSansFallbackFull.ttf",
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/truetype/wqy/wqy-microhei.ttc",
    ];
    let Some(data) = CANDIDATES.iter().find_map(|path| std::fs::read(path).ok()) else {
        return;
    };
    let mut fonts = egui::FontDefinitions::default();
    fonts
        .font_data
        .insert("cjk".to_string(), egui::FontData::from_owned(data).into());
    for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
        fonts
            .families
            .entry(family)
            .or_default()
            .push("cjk".to_string());
    }
    ctx.set_fonts(fonts);
}
