//! Wi-Fi scanning and connection through NetworkManager (`nmcli`).
//!
//! Every operation runs on a short-lived background thread so the render loop
//! never blocks on a scan or on the association handshake. The UI polls
//! [`Wifi::snapshot`] each frame and mirrors new messages into the
//! notification centre.

use std::sync::{Arc, Mutex};
use std::time::Instant;

/// One visible access point.
#[derive(Clone, Debug, Default)]
pub struct WifiNet {
    pub ssid: String,
    pub signal: u8,
    pub security: String,
    pub active: bool,
}

/// Latest scanner state shared with the UI thread.
#[derive(Clone, Debug, Default)]
pub struct WifiState {
    pub scanning: bool,
    pub networks: Vec<WifiNet>,
    /// Human readable result of the last scan/connect attempt.
    pub message: Option<String>,
    pub message_ok: bool,
    /// SSID currently being associated, if any.
    pub connecting: Option<String>,
    pub last_refresh: Option<Instant>,
}

pub struct Wifi {
    state: Arc<Mutex<WifiState>>,
}

impl Wifi {
    pub fn start() -> Self {
        Self {
            state: Arc::new(Mutex::new(WifiState::default())),
        }
    }

    pub fn snapshot(&self) -> WifiState {
        self.state
            .lock()
            .map(|state| state.clone())
            .unwrap_or_default()
    }

    /// Starts an asynchronous scan; ignored while one is already running.
    pub fn refresh(&self) {
        {
            let Ok(mut state) = self.state.lock() else {
                return;
            };
            if state.scanning {
                return;
            }
            state.scanning = true;
        }
        let slot = Arc::clone(&self.state);
        std::thread::spawn(move || {
            let result = run(&[
                "-t",
                "-f",
                "IN-USE,SSID,SIGNAL,SECURITY",
                "device",
                "wifi",
                "list",
                "--rescan",
                "yes",
            ]);
            let Ok(mut state) = slot.lock() else {
                return;
            };
            state.scanning = false;
            state.last_refresh = Some(Instant::now());
            match result {
                Ok(text) => {
                    state.networks = parse_list(&text);
                    if state.networks.is_empty() {
                        state.message_ok = false;
                        state.message = Some(
                            crate::app::i18n::tr("未发现无线网络", "No wireless networks found")
                                .to_string(),
                        );
                    }
                }
                Err(error) => {
                    state.networks.clear();
                    state.message_ok = false;
                    state.message = Some(crate::app::i18n::pick(
                        format!("无线不可用: {}", first_line(&error)),
                        format!("Wi-Fi unavailable: {}", first_line(&error)),
                    ));
                }
            }
        });
    }

    /// Associates with `ssid`, optionally supplying a WPA passphrase.
    pub fn connect(&self, ssid: String, password: Option<String>) {
        {
            let Ok(mut state) = self.state.lock() else {
                return;
            };
            if state.connecting.is_some() {
                return;
            }
            state.connecting = Some(ssid.clone());
            state.message = None;
        }
        let slot = Arc::clone(&self.state);
        std::thread::spawn(move || {
            let mut args = vec![
                String::from("device"),
                String::from("wifi"),
                String::from("connect"),
                ssid.clone(),
            ];
            if let Some(password) = password.as_ref().filter(|value| !value.is_empty()) {
                args.push(String::from("password"));
                args.push(password.clone());
            }
            let borrowed: Vec<&str> = args.iter().map(String::as_str).collect();
            let result = run(&borrowed);
            let Ok(mut state) = slot.lock() else {
                return;
            };
            state.connecting = None;
            match result {
                Ok(_) => {
                    state.message_ok = true;
                    state.message = Some(crate::app::i18n::pick(
                        format!("已连接到 {ssid}"),
                        format!("Connected to {ssid}"),
                    ));
                }
                Err(error) => {
                    state.message_ok = false;
                    state.message = Some(crate::app::i18n::pick(
                        format!("连接 {ssid} 失败: {}", first_line(&error)),
                        format!("Failed to connect to {ssid}: {}", first_line(&error)),
                    ));
                }
            }
        });
    }

    /// Disconnects the active Wi-Fi device.
    pub fn disconnect(&self) {
        let slot = Arc::clone(&self.state);
        std::thread::spawn(move || {
            let message = match wifi_device() {
                Some(device) => match run(&["device", "disconnect", &device]) {
                    Ok(_) => {
                        let Ok(mut state) = slot.lock() else {
                            return;
                        };
                        state.message_ok = true;
                        state.message = Some(
                            crate::app::i18n::tr("已断开无线连接", "Wi-Fi disconnected")
                                .to_string(),
                        );
                        return;
                    }
                    Err(error) => crate::app::i18n::pick(
                        format!("断开失败: {}", first_line(&error)),
                        format!("Disconnect failed: {}", first_line(&error)),
                    ),
                },
                None => {
                    crate::app::i18n::tr("未找到无线设备", "No wireless device found").to_string()
                }
            };
            if let Ok(mut state) = slot.lock() {
                state.message_ok = false;
                state.message = Some(message);
            }
        });
    }
}

/// Parses `nmcli -t` output, honouring its backslash escapes.
fn parse_list(text: &str) -> Vec<WifiNet> {
    let mut networks: Vec<WifiNet> = Vec::new();
    for line in text.lines() {
        let fields = split_fields(line);
        if fields.len() < 4 {
            continue;
        }
        let ssid = fields[1].clone();
        if ssid.trim().is_empty() {
            continue;
        }
        let signal = fields[2].trim().parse::<u8>().unwrap_or(0);
        let active = fields[0].trim() == "*";
        let security = fields[3].trim().to_string();
        if let Some(existing) = networks.iter_mut().find(|net| net.ssid == ssid) {
            existing.signal = existing.signal.max(signal);
            existing.active |= active;
            if existing.security.is_empty() {
                existing.security = security;
            }
            continue;
        }
        networks.push(WifiNet {
            ssid,
            signal,
            security,
            active,
        });
    }
    networks.sort_by(|a, b| {
        b.active
            .cmp(&a.active)
            .then_with(|| b.signal.cmp(&a.signal))
            .then_with(|| a.ssid.cmp(&b.ssid))
    });
    networks
}

fn split_fields(line: &str) -> Vec<String> {
    let mut fields = Vec::new();
    let mut current = String::new();
    let mut chars = line.chars();
    while let Some(character) = chars.next() {
        match character {
            '\\' => {
                if let Some(next) = chars.next() {
                    current.push(next);
                }
            }
            ':' => {
                fields.push(current.clone());
                current.clear();
            }
            _ => current.push(character),
        }
    }
    fields.push(current);
    fields
}

fn wifi_device() -> Option<String> {
    let text = run(&["-t", "-f", "DEVICE,TYPE", "device"]).ok()?;
    text.lines().find_map(|line| {
        let (device, kind) = line.split_once(':')?;
        (kind.trim() == "wifi").then(|| device.trim().to_string())
    })
}

fn run(args: &[&str]) -> Result<String, String> {
    let output = std::process::Command::new("nmcli")
        .args(args)
        .output()
        .map_err(|error| error.to_string())?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).to_string())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr).to_string();
        let stdout = String::from_utf8_lossy(&output.stdout).to_string();
        if stderr.trim().is_empty() {
            Err(stdout)
        } else {
            Err(stderr)
        }
    }
}

fn first_line(text: &str) -> String {
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or(text)
        .to_string()
}
