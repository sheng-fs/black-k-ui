//! Tiny procedurally generated UI sound effects.
//!
//! The samples are synthesised at startup into short WAV files under
//! `~/.cache/blackk-ui/sfx` and played through whichever audio CLI is
//! available (`pw-play`, `paplay`, `aplay`, `ffplay`, `mpv` or `play`).
//! Everything is best effort: systems without an audio stack stay silent.

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

#[derive(Clone, Copy)]
pub enum SoundKind {
    /// Short tick for key presses.
    Tick,
    /// Soft click for HUD buttons.
    Click,
    /// Two-tone chirp for toggles.
    Toggle,
}

/// Selectable synthesis style for the generated samples.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SoundPack {
    /// Default: sine blips with a light overtone.
    Synth,
    /// 8-bit square waves.
    Retro,
    /// Low, soft sine tones.
    Soft,
    /// Keep whatever WAV files are already in the cache directory.
    Custom,
}

impl SoundPack {
    pub fn from_settings(value: &str) -> Self {
        match value {
            "复古" => SoundPack::Retro,
            "柔和" => SoundPack::Soft,
            "自定义" => SoundPack::Custom,
            _ => SoundPack::Synth,
        }
    }
}

pub struct Sound {
    enabled: bool,
    player: Option<String>,
    dir: PathBuf,
    last: Mutex<Instant>,
}

impl Sound {
    pub fn new(enabled: bool, pack: SoundPack) -> Self {
        let dir = sound_dir();
        let player = PlayerKind::detect();
        if let Some(player) = player {
            let _ = std::fs::create_dir_all(&dir);
            player.write_samples(&dir, pack);
        }
        Self {
            enabled,
            player: player.map(|kind| kind.binary().to_string()),
            dir,
            last: Mutex::new(Instant::now() - Duration::from_secs(1)),
        }
    }

    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
    }

    /// Regenerates the samples for another style; `Custom` leaves the cache
    /// untouched so users can drop in their own WAV files.
    pub fn set_pack(&mut self, pack: SoundPack) {
        if pack == SoundPack::Custom {
            return;
        }
        if let Some(player) = PlayerKind::detect() {
            let _ = std::fs::create_dir_all(&self.dir);
            player.write_samples(&self.dir, pack);
        }
    }

    /// Plays one generated sample without blocking the render loop.
    pub fn play(&self, kind: SoundKind) {
        if !self.enabled {
            return;
        }
        let Some(player) = self.player.clone() else {
            return;
        };
        // Throttle so fast typing does not queue a burst of processes.
        if let Ok(mut last) = self.last.lock() {
            if last.elapsed() < Duration::from_millis(35) {
                return;
            }
            *last = Instant::now();
        }
        let file = self.dir.join(match kind {
            SoundKind::Tick => "tick.wav",
            SoundKind::Click => "click.wav",
            SoundKind::Toggle => "toggle.wav",
        });
        if !file.exists() {
            return;
        }
        std::thread::spawn(move || {
            // Play through the signed-in user's audio session so effects honour
            // the volume/mute controlled by the tray slider.
            let mut command = crate::services::audio::session_command(&player);
            match player.as_str() {
                "ffplay" => {
                    command.args(["-nodisp", "-autoexit", "-loglevel", "quiet"]);
                }
                "mpv" => {
                    command.args(["--no-video", "--really-quiet", "--no-terminal"]);
                }
                "aplay" | "play" => {
                    command.arg("-q");
                }
                _ => {}
            }
            let _ = command
                .arg(file)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn();
        });
    }
}

#[derive(Clone, Copy)]
enum PlayerKind {
    PwPlay,
    PaPlay,
    APlay,
    Ffplay,
    Mpv,
    SoxPlay,
}

impl PlayerKind {
    fn binary(self) -> &'static str {
        match self {
            PlayerKind::PwPlay => "pw-play",
            PlayerKind::PaPlay => "paplay",
            PlayerKind::APlay => "aplay",
            PlayerKind::Ffplay => "ffplay",
            PlayerKind::Mpv => "mpv",
            PlayerKind::SoxPlay => "play",
        }
    }

    fn detect() -> Option<Self> {
        for kind in [
            PlayerKind::PwPlay,
            PlayerKind::PaPlay,
            PlayerKind::APlay,
            PlayerKind::Ffplay,
            PlayerKind::Mpv,
            PlayerKind::SoxPlay,
        ] {
            let found = Command::new("which")
                .arg(kind.binary())
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .map(|status| status.success())
                .unwrap_or(false);
            if found {
                return Some(kind);
            }
        }
        None
    }

    fn write_samples(self, dir: &std::path::Path, pack: SoundPack) {
        let (tick, click, toggle) = match pack {
            SoundPack::Retro => (
                render_tick_retro(),
                render_click_retro(),
                render_toggle_retro(),
            ),
            SoundPack::Soft => (
                render_tick_soft(),
                render_click_soft(),
                render_toggle_soft(),
            ),
            _ => (render_tick(), render_click(), render_toggle()),
        };
        let _ = std::fs::write(dir.join("tick.wav"), wav(&tick));
        let _ = std::fs::write(dir.join("click.wav"), wav(&click));
        let _ = std::fs::write(dir.join("toggle.wav"), wav(&toggle));
    }
}

fn sound_dir() -> PathBuf {
    let home = std::env::var("HOME").unwrap_or_else(|_| String::from("/tmp"));
    PathBuf::from(home).join(".cache/blackk-ui/sfx")
}

const RATE: u32 = 44_100;

fn render_tick() -> Vec<f32> {
    let mut samples = Vec::with_capacity(1200);
    for index in 0..1200 {
        let t = index as f32 / RATE as f32;
        let envelope = (-t * 190.0).exp();
        let tone = (t * std::f32::consts::TAU * 2100.0).sin();
        let overtone = (t * std::f32::consts::TAU * 3400.0).sin() * 0.35;
        samples.push((tone + overtone) * envelope * 0.38);
    }
    samples
}

fn render_click() -> Vec<f32> {
    let mut samples = Vec::with_capacity(2600);
    let mut noise = 0x2545_f491_u32;
    for index in 0..2600 {
        let t = index as f32 / RATE as f32;
        let envelope = (-t * 95.0).exp();
        noise ^= noise << 13;
        noise ^= noise >> 17;
        noise ^= noise << 5;
        let white = (noise as f32 / u32::MAX as f32) * 2.0 - 1.0;
        let tone = (t * std::f32::consts::TAU * 1150.0).sin();
        samples.push((tone * 0.7 + white * 0.3) * envelope * 0.32);
    }
    samples
}

fn render_toggle() -> Vec<f32> {
    let mut samples = Vec::with_capacity(4000);
    for index in 0..4000 {
        let t = index as f32 / RATE as f32;
        let frequency = if t < 0.045 { 720.0 } else { 1080.0 };
        let local = if t < 0.045 { t } else { t - 0.045 };
        let envelope = (-local * 55.0).exp() * (-t * 12.0).exp();
        let tone = (t * std::f32::consts::TAU * frequency).sin();
        samples.push(tone * envelope * 0.28);
    }
    samples
}

/// 8-bit style square wave.
fn square(t: f32, frequency: f32) -> f32 {
    if (t * frequency).fract() < 0.5 {
        1.0
    } else {
        -1.0
    }
}

fn render_tick_retro() -> Vec<f32> {
    let mut samples = Vec::with_capacity(900);
    for index in 0..900 {
        let t = index as f32 / RATE as f32;
        let envelope = (-t * 230.0).exp();
        let tone = square(t, 1560.0);
        samples.push(tone * envelope * 0.22);
    }
    samples
}

fn render_click_retro() -> Vec<f32> {
    let mut samples = Vec::with_capacity(2000);
    for index in 0..2000 {
        let t = index as f32 / RATE as f32;
        let envelope = (-t * 120.0).exp();
        let tone = square(t, 880.0) * 0.8 + square(t, 440.0) * 0.2;
        samples.push(tone * envelope * 0.2);
    }
    samples
}

fn render_toggle_retro() -> Vec<f32> {
    let mut samples = Vec::with_capacity(3200);
    for index in 0..3200 {
        let t = index as f32 / RATE as f32;
        let frequency = if t < 0.04 { 620.0 } else { 1240.0 };
        let local = if t < 0.04 { t } else { t - 0.04 };
        let envelope = (-local * 80.0).exp() * (-t * 10.0).exp();
        samples.push(square(t, frequency) * envelope * 0.18);
    }
    samples
}

fn render_tick_soft() -> Vec<f32> {
    let mut samples = Vec::with_capacity(1400);
    for index in 0..1400 {
        let t = index as f32 / RATE as f32;
        let envelope = (-t * 150.0).exp();
        let tone = (t * std::f32::consts::TAU * 1450.0).sin();
        samples.push(tone * envelope * 0.2);
    }
    samples
}

fn render_click_soft() -> Vec<f32> {
    let mut samples = Vec::with_capacity(3200);
    for index in 0..3200 {
        let t = index as f32 / RATE as f32;
        let envelope = (-t * 70.0).exp();
        let tone = (t * std::f32::consts::TAU * 760.0).sin();
        let overtone = (t * std::f32::consts::TAU * 1140.0).sin() * 0.2;
        samples.push((tone + overtone) * envelope * 0.22);
    }
    samples
}

fn render_toggle_soft() -> Vec<f32> {
    let mut samples = Vec::with_capacity(4400);
    for index in 0..4400 {
        let t = index as f32 / RATE as f32;
        let frequency = if t < 0.05 { 560.0 } else { 840.0 };
        let local = if t < 0.05 { t } else { t - 0.05 };
        let envelope = (-local * 40.0).exp() * (-t * 8.0).exp();
        samples.push((t * std::f32::consts::TAU * frequency).sin() * envelope * 0.2);
    }
    samples
}

fn wav(samples: &[f32]) -> Vec<u8> {
    let data_len = samples.len() * 2;
    let mut bytes = Vec::with_capacity(44 + data_len);
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&((36 + data_len) as u32).to_le_bytes());
    bytes.extend_from_slice(b"WAVEfmt ");
    bytes.extend_from_slice(&16u32.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&RATE.to_le_bytes());
    bytes.extend_from_slice(&(RATE * 2).to_le_bytes());
    bytes.extend_from_slice(&2u16.to_le_bytes());
    bytes.extend_from_slice(&16u16.to_le_bytes());
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&(data_len as u32).to_le_bytes());
    for sample in samples {
        let value = (sample.clamp(-1.0, 1.0) * i16::MAX as f32) as i16;
        bytes.extend_from_slice(&value.to_le_bytes());
    }
    bytes
}
