//! Output volume and mute control.
//!
//! Shells out to the first available mixer CLI (`wpctl`, `pactl` or
//! `amixer`) on a background thread so polling and adjustments never stall the
//! render loop. When no audio stack is present the state simply reports
//! `available = false` and the UI degrades gracefully.

use std::process::Command;
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

#[derive(Clone, Debug)]
pub struct AudioState {
    pub available: bool,
    pub volume: u8,
    pub muted: bool,
    pub backend: Option<&'static str>,
}

impl Default for AudioState {
    fn default() -> Self {
        Self {
            available: false,
            volume: 50,
            muted: false,
            backend: None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Backend {
    Wpctl,
    Pactl,
    Amixer,
}

impl Backend {
    fn label(self) -> &'static str {
        match self {
            Backend::Wpctl => "pipewire",
            Backend::Pactl => "pulse",
            Backend::Amixer => "alsa",
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum MixerCommand {
    Volume(u8),
    Mute(bool),
}

pub struct Audio {
    state: Arc<Mutex<AudioState>>,
    backend: Option<Backend>,
    commands: Option<Sender<MixerCommand>>,
    /// Last optimistic update; lets the poller skip stale readings mid-drag.
    last_set: Arc<Mutex<Option<Instant>>>,
}

impl Audio {
    pub fn start() -> Self {
        let backend = detect_backend();
        let state = Arc::new(Mutex::new(AudioState {
            available: backend.is_some(),
            volume: 50,
            muted: false,
            backend: backend.map(Backend::label),
        }));
        let mut commands = None;
        let last_set: Arc<Mutex<Option<Instant>>> = Arc::new(Mutex::new(None));
        if let Some(backend) = backend {
            // Polling thread keeps the cached level in sync with the mixer.
            let slot = Arc::clone(&state);
            let set_mark = Arc::clone(&last_set);
            thread::Builder::new()
                .name("audio".into())
                .spawn(move || {
                    let mut failures: u32 = 0;
                    loop {
                        let racing = set_mark
                            .lock()
                            .ok()
                            .and_then(|mark| *mark)
                            .is_some_and(|at| at.elapsed() < Duration::from_millis(450));
                        if !racing {
                            if let Some((volume, muted)) = query(backend) {
                                failures = 0;
                                if let Ok(mut guard) = slot.lock() {
                                    guard.available = true;
                                    guard.volume = volume;
                                    guard.muted = muted;
                                }
                            } else {
                                // A single missed poll (PipeWire restarting, etc.)
                                // should not flash the tray to "N/A".
                                failures += 1;
                                if failures >= 3
                                    && let Ok(mut guard) = slot.lock()
                                {
                                    guard.available = false;
                                }
                            }
                        }
                        thread::sleep(Duration::from_millis(2000));
                    }
                })
                .ok();
            // A single debounced worker applies changes, so dragging a slider
            // does not spawn a process per pointer event.
            let (tx, rx) = mpsc::channel::<MixerCommand>();
            thread::Builder::new()
                .name("audio-ctl".into())
                .spawn(move || {
                    while let Ok(first) = rx.recv() {
                        let mut latest = first;
                        while let Ok(next) = rx.try_recv() {
                            latest = next;
                        }
                        thread::sleep(Duration::from_millis(35));
                        while let Ok(next) = rx.try_recv() {
                            latest = next;
                        }
                        apply(backend, latest);
                    }
                })
                .ok();
            commands = Some(tx);
        }
        Self {
            state,
            backend,
            commands,
            last_set,
        }
    }

    pub fn snapshot(&self) -> AudioState {
        self.state
            .lock()
            .map(|state| state.clone())
            .unwrap_or_default()
    }

    /// Forces an immediate mixer query (e.g. right after a user signs in).
    pub fn refresh(&self) {
        let Some(backend) = self.backend else {
            return;
        };
        let slot = Arc::clone(&self.state);
        thread::spawn(move || {
            if let Some((volume, muted)) = query(backend) {
                if let Ok(mut guard) = slot.lock() {
                    guard.available = true;
                    guard.volume = volume;
                    guard.muted = muted;
                }
            } else if let Ok(mut guard) = slot.lock() {
                guard.available = false;
            }
        });
    }

    /// Sets the output volume in percent and unmutes when raising it.
    pub fn set_volume(&self, percent: u8) {
        let percent = percent.min(100);
        if self.backend.is_none() {
            return;
        }
        if let Ok(mut mark) = self.last_set.lock() {
            *mark = Some(Instant::now());
        }
        if let Ok(mut guard) = self.state.lock() {
            guard.available = true;
            guard.volume = percent;
            if percent > 0 {
                guard.muted = false;
            }
        }
        if let Some(commands) = self.commands.as_ref() {
            let _ = commands.send(MixerCommand::Volume(percent));
        }
    }

    /// Adjusts the volume by `delta` percentage points and returns the new level.
    pub fn step(&self, delta: i16) -> u8 {
        let current = self.snapshot().volume as i16;
        let next = (current + delta).clamp(0, 100) as u8;
        self.set_volume(next);
        next
    }

    pub fn toggle_mute(&self) {
        if self.backend.is_none() {
            return;
        }
        if let Ok(mut mark) = self.last_set.lock() {
            *mark = Some(Instant::now());
        }
        let muted = if let Ok(mut guard) = self.state.lock() {
            guard.available = true;
            guard.muted = !guard.muted;
            guard.muted
        } else {
            return;
        };
        if let Some(commands) = self.commands.as_ref() {
            let _ = commands.send(MixerCommand::Mute(muted));
        }
    }
}

fn apply(backend: Backend, command: MixerCommand) {
    match command {
        MixerCommand::Volume(percent) => match backend {
            Backend::Wpctl => {
                run(&[
                    "wpctl",
                    "set-volume",
                    "@DEFAULT_AUDIO_SINK@",
                    &format!("{:.0}%", percent.min(150)),
                ]);
                if percent > 0 {
                    run(&["wpctl", "set-mute", "@DEFAULT_AUDIO_SINK@", "0"]);
                }
            }
            Backend::Pactl => {
                run(&[
                    "pactl",
                    "set-sink-volume",
                    "@DEFAULT_SINK@",
                    &format!("{percent}%"),
                ]);
                if percent > 0 {
                    run(&["pactl", "set-sink-mute", "@DEFAULT_SINK@", "0"]);
                }
            }
            Backend::Amixer => {
                run(&["amixer", "-q", "sset", "Master", &format!("{percent}%")]);
                if percent > 0 {
                    run(&["amixer", "-q", "sset", "Master", "unmute"]);
                }
            }
        },
        MixerCommand::Mute(muted) => match backend {
            Backend::Wpctl => {
                run(&[
                    "wpctl",
                    "set-mute",
                    "@DEFAULT_AUDIO_SINK@",
                    if muted { "1" } else { "0" },
                ]);
            }
            Backend::Pactl => {
                run(&[
                    "pactl",
                    "set-sink-mute",
                    "@DEFAULT_SINK@",
                    if muted { "1" } else { "0" },
                ]);
            }
            Backend::Amixer => {
                run(&[
                    "amixer",
                    "-q",
                    "sset",
                    "Master",
                    if muted { "mute" } else { "unmute" },
                ]);
            }
        },
    }
}

fn detect_backend() -> Option<Backend> {
    if in_path("wpctl") {
        return Some(Backend::Wpctl);
    }
    if in_path("pactl") {
        return Some(Backend::Pactl);
    }
    if in_path("amixer") {
        return Some(Backend::Amixer);
    }
    None
}

fn in_path(program: &str) -> bool {
    let Some(paths) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&paths).any(|dir| dir.join(program).is_file())
        || ["/usr/bin", "/bin", "/usr/local/bin"]
            .iter()
            .any(|dir| std::path::Path::new(dir).join(program).is_file())
}

/// Builds a mixer command targeting the signed-in desktop session, so the
/// root greeter talks to that user's PipeWire/PulseAudio instance.
fn mixer_command(program: &str, args: &[&str]) -> Command {
    let mut command = Command::new(program);
    command.args(args);
    if let Some((uid, _, _)) = crate::services::auth::child_identity() {
        let runtime = format!("/run/user/{uid}");
        if std::path::Path::new(&runtime).is_dir() {
            command.env("XDG_RUNTIME_DIR", &runtime);
        }
        if let Some(user) = crate::services::auth::session_user() {
            command.env("HOME", user.home);
        }
        crate::services::apps::apply_child_identity(&mut command);
    } else {
        // Session managers started by systemd do not always export
        // XDG_RUNTIME_DIR, so point the mixer at our own runtime directory.
        let runtime = format!("/run/user/{}", unsafe { libc::getuid() });
        let current_ok = std::env::var_os("XDG_RUNTIME_DIR")
            .is_some_and(|dir| std::path::Path::new(&dir).is_dir());
        if !current_ok && std::path::Path::new(&runtime).is_dir() {
            command.env("XDG_RUNTIME_DIR", &runtime);
        }
    }
    command
}

fn run(args: &[&str]) -> Option<String> {
    let (program, rest) = args.split_first()?;
    let output = mixer_command(program, rest).output().ok()?;
    if !output.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

fn query(backend: Backend) -> Option<(u8, bool)> {
    match backend {
        Backend::Wpctl => {
            let text = run(&["wpctl", "get-volume", "@DEFAULT_AUDIO_SINK@"])?;
            parse_wpctl(&text)
        }
        Backend::Pactl => {
            let volume = run(&["pactl", "get-sink-volume", "@DEFAULT_SINK@"])?;
            let mute = run(&["pactl", "get-sink-mute", "@DEFAULT_SINK@"])?;
            Some((
                parse_pactl_volume(&volume)?,
                mute.to_ascii_lowercase().contains("mute: yes"),
            ))
        }
        Backend::Amixer => {
            let text = run(&["amixer", "get", "Master"])?;
            parse_amixer(&text)
        }
    }
}

/// Parses `Volume: 0.65` / `Volume: 0.65 [MUTED]`.
fn parse_wpctl(text: &str) -> Option<(u8, bool)> {
    let value = text.split_whitespace().nth(1)?.parse::<f32>().ok()?;
    let muted = text.contains("[MUTED]");
    let volume = ((value * 100.0).round() as u8).min(100);
    Some((volume, muted))
}

/// Parses `Volume: Front Left: 65536 / 65536 (100%)` style output.
fn parse_pactl_volume(text: &str) -> Option<u8> {
    let open = text.find('(')?;
    let rest = &text[open + 1..];
    let percent = rest.split('%').next()?.trim();
    percent.parse::<u8>().ok().map(|value| value.min(100))
}

/// Parses the `Master` control from `amixer get Master`.
fn parse_amixer(text: &str) -> Option<(u8, bool)> {
    for line in text.lines() {
        if !line.contains('[') {
            continue;
        }
        if let Some(start) = line.find('[')
            && let Some(end) = line[start..].find('%')
        {
            let percent = line[start + 1..start + end].trim().parse::<u8>().ok()?;
            let muted = line.contains("[off]");
            return Some((percent.min(100), muted));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_wpctl() {
        assert_eq!(parse_wpctl("Volume: 0.65"), Some((65, false)));
        assert_eq!(parse_wpctl("Volume: 0.30 [MUTED]"), Some((30, true)));
    }

    #[test]
    fn parses_pactl() {
        let text = "Volume: Front Left: 65536 / 65536 (100%),   Front Right: 32768 / 65536 (50%)";
        assert_eq!(parse_pactl_volume(text), Some(100));
    }

    #[test]
    fn parses_amixer() {
        let text = "Front Left: Playback 40 [62%] [-15.00dB] [on]";
        assert_eq!(parse_amixer(text), Some((62, false)));
        let muted = "Front Left: Playback 40 [62%] [-15.00dB] [off]";
        assert_eq!(parse_amixer(muted), Some((62, true)));
    }
}
