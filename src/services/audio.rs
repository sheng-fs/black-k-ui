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

/// One playback device (sink) reported by the audio server.
#[derive(Clone, Debug, Default)]
pub struct SinkInfo {
    /// Backend-specific handle passed to `set-default` (`wpctl` id or Pulse sock name).
    pub id: String,
    /// Human-readable device name.
    pub label: String,
    pub default: bool,
}

#[derive(Clone, Debug)]
pub struct AudioState {
    pub available: bool,
    pub volume: u8,
    pub muted: bool,
    pub backend: Option<&'static str>,
    /// Playback devices and which one is currently the default output.
    pub sinks: Vec<SinkInfo>,
}

impl Default for AudioState {
    fn default() -> Self {
        Self {
            available: false,
            volume: 50,
            muted: false,
            backend: None,
            sinks: Vec::new(),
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
            sinks: Vec::new(),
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
                            let sinks = query_sinks(backend);
                            if let Some((volume, muted)) = query(backend) {
                                failures = 0;
                                if let Ok(mut guard) = slot.lock() {
                                    guard.available = true;
                                    guard.volume = volume;
                                    guard.muted = muted;
                                    guard.sinks = sinks;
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
            // The user's PipeWire session may still be starting right after
            // sign-in; retry briefly before reporting the mixer unavailable.
            for attempt in 0..6 {
                if let Some((volume, muted)) = query(backend) {
                    if let Ok(mut guard) = slot.lock() {
                        guard.available = true;
                        guard.volume = volume;
                        guard.muted = muted;
                    }
                    return;
                }
                if attempt < 5 {
                    thread::sleep(Duration::from_millis(400));
                }
            }
            if let Ok(mut guard) = slot.lock() {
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

    /// Switches the default playback device and returns its label.
    pub fn cycle_sink(&self) -> Option<String> {
        let sinks = self.snapshot().sinks;
        if sinks.len() < 2 {
            return None;
        }
        let current = sinks.iter().position(|sink| sink.default).unwrap_or(0);
        let next = &sinks[(current + 1) % sinks.len()];
        self.set_default_sink(&next.id);
        Some(next.label.clone())
    }

    /// Selects a playback device by its backend handle.
    pub fn set_default_sink(&self, id: &str) {
        let Some(backend) = self.backend else {
            return;
        };
        if !matches!(backend, Backend::Wpctl | Backend::Pactl) {
            return;
        }
        if let Ok(mut mark) = self.last_set.lock() {
            *mark = Some(Instant::now());
        }
        if let Ok(mut guard) = self.state.lock() {
            for sink in &mut guard.sinks {
                sink.default = sink.id == id;
            }
        }
        let id = id.to_string();
        thread::spawn(move || match backend {
            Backend::Wpctl => {
                run(&["wpctl", "set-default", &id]);
            }
            Backend::Pactl => {
                run(&["pactl", "set-default-sink", &id]);
            }
            Backend::Amixer => {}
        });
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
                let target = wpctl_sink_target();
                run(&[
                    "wpctl",
                    "set-volume",
                    &target,
                    &format!("{:.0}%", percent.min(150)),
                ]);
                if percent > 0 {
                    run(&["wpctl", "set-mute", &target, "0"]);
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
                let target = wpctl_sink_target();
                run(&["wpctl", "set-mute", &target, if muted { "1" } else { "0" }]);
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
pub(crate) fn session_command(program: &str) -> Command {
    let mut command = Command::new(program);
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
    let output = session_command(program).args(rest).output().ok()?;
    if !output.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

/// Resolves the default sink, falling back to the first listed sink when
/// WirePlumber has not published default-node metadata yet.
fn wpctl_sink_target() -> String {
    if run(&["wpctl", "get-volume", "@DEFAULT_AUDIO_SINK@"]).is_some() {
        return String::from("@DEFAULT_AUDIO_SINK@");
    }
    wpctl_sink_id().unwrap_or_else(|| String::from("@DEFAULT_AUDIO_SINK@"))
}

fn wpctl_sink_id() -> Option<String> {
    let text = run(&["wpctl", "status"])?;
    parse_wpctl_sink_id(&text)
}

/// Lists playback devices from `wpctl status` output.
fn parse_wpctl_sinks(text: &str) -> Vec<SinkInfo> {
    let mut in_sinks = false;
    let mut sinks = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.ends_with("Sinks:") {
            in_sinks = true;
            continue;
        }
        if !in_sinks {
            continue;
        }
        let cleaned = trimmed.trim_start_matches(['│', ' ']).trim();
        if cleaned.is_empty()
            || !(cleaned.starts_with('*') || cleaned.starts_with(|ch: char| ch.is_ascii_digit()))
        {
            break;
        }
        let default = cleaned.starts_with('*');
        let rest = cleaned.trim_start_matches('*').trim();
        let Some((id, tail)) = rest.split_once('.') else {
            break;
        };
        let id = id.trim();
        if id.is_empty() || !id.chars().all(|ch| ch.is_ascii_digit()) {
            break;
        }
        let label = tail
            .split(" [vol:")
            .next()
            .unwrap_or(tail)
            .trim()
            .to_string();
        sinks.push(SinkInfo {
            id: id.to_string(),
            label: if label.is_empty() {
                format!("Sink {id}")
            } else {
                label
            },
            default,
        });
    }
    sinks
}

/// Builds sink entries from `pactl list short sinks` plus the default name.
fn parse_pactl_sinks(list: &str, default: &str) -> Vec<SinkInfo> {
    let default = default.trim();
    let mut sinks: Vec<SinkInfo> = list
        .lines()
        .filter_map(|line| {
            let mut cols = line.split('\t');
            let _id = cols.next()?.trim();
            let name = cols.next()?.trim();
            if name.is_empty() {
                return None;
            }
            Some(SinkInfo {
                id: name.to_string(),
                label: name.replace('_', " "),
                default: name == default,
            })
        })
        .collect();
    if !sinks.is_empty() && !sinks.iter().any(|sink| sink.default) {
        sinks[0].default = true;
    }
    sinks
}

fn query_sinks(backend: Backend) -> Vec<SinkInfo> {
    match backend {
        Backend::Wpctl => {
            let Some(status) = run(&["wpctl", "status"]) else {
                return Vec::new();
            };
            let mut sinks = parse_wpctl_sinks(&status);
            if !sinks.is_empty() && !sinks.iter().any(|sink| sink.default) {
                sinks[0].default = true;
            }
            sinks
        }
        Backend::Pactl => {
            let Some(list) = run(&["pactl", "list", "short", "sinks"]) else {
                return Vec::new();
            };
            let default = run(&["pactl", "get-default-sink"]).unwrap_or_default();
            parse_pactl_sinks(&list, &default)
        }
        Backend::Amixer => Vec::new(),
    }
}

/// Extracts the first sink id from `wpctl status` output.
fn parse_wpctl_sink_id(text: &str) -> Option<String> {
    let mut in_sinks = false;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.ends_with("Sinks:") {
            in_sinks = true;
            continue;
        }
        if in_sinks {
            let cleaned = trimmed.trim_start_matches(['│', ' ']).trim();
            if cleaned.is_empty()
                || !(cleaned.starts_with('*')
                    || cleaned.starts_with(|ch: char| ch.is_ascii_digit()))
            {
                break;
            }
            let token = cleaned
                .trim_start_matches('*')
                .split_whitespace()
                .next()?
                .trim_end_matches('.');
            if token.chars().all(|ch| ch.is_ascii_digit()) {
                return Some(token.to_string());
            }
            break;
        }
    }
    None
}

fn query(backend: Backend) -> Option<(u8, bool)> {
    match backend {
        Backend::Wpctl => {
            let default = run(&["wpctl", "get-volume", "@DEFAULT_AUDIO_SINK@"]);
            let text = match default {
                Some(text) => text,
                None => {
                    let id = wpctl_sink_id()?;
                    run(&["wpctl", "get-volume", &id])?
                }
            };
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
    fn finds_first_wpctl_sink() {
        let status = "Audio\n ├─ Devices:\n │      49. 内置音频 [alsa]\n │  \n ├─ Sinks:\n │  *   53. 内置音频 模拟立体声 [vol: 0.51]\n │  \n ├─ Sources:\n │  *   54. 内置音频 模拟立体声 [vol: 1.00]\n";
        assert_eq!(parse_wpctl_sink_id(status).as_deref(), Some("53"));
        let sinks = parse_wpctl_sinks(status);
        assert_eq!(sinks.len(), 1);
        assert_eq!(sinks[0].id, "53");
        assert_eq!(sinks[0].label, "内置音频 模拟立体声");
        assert!(sinks[0].default);
    }

    #[test]
    fn parses_pactl_sinks() {
        let list = "51\talsa_output.pci-0000_00_1f.3.analog-stereo\tPipeWire\ts16le 2ch\tRUNNING\n52\tbluez_output.headset\tPipeWire\ts16le 2ch\tSUSPENDED\n";
        let sinks = parse_pactl_sinks(list, "bluez_output.headset");
        assert_eq!(sinks.len(), 2);
        assert_eq!(sinks[0].label, "alsa output.pci-0000 00 1f.3.analog-stereo");
        assert!(!sinks[0].default);
        assert!(sinks[1].default);
        assert_eq!(sinks[1].id, "bluez_output.headset");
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
