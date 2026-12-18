//! Battery and backlight status from sysfs.
//!
//! A background thread refreshes the battery charge/status and the current
//! backlight level every couple of seconds. Brightness changes are written
//! directly to `/sys/class/backlight/.../brightness` (the HUD runs with
//! sufficient privileges); hosts without a backlight simply report
//! `brightness = None` and the UI hides/disables the slider.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

#[derive(Clone, Debug, Default)]
pub struct Battery {
    pub name: String,
    pub percent: u8,
    /// Raw sysfs `status` value: Charging, Discharging, Full, ...
    pub status: String,
    pub energy_now: Option<u64>,
    pub energy_full: Option<u64>,
    pub power_now: Option<u64>,
}

impl Battery {
    pub fn charging(&self) -> bool {
        matches!(self.status.as_str(), "Charging" | "Full")
    }

    pub fn discharging(&self) -> bool {
        self.status == "Discharging"
    }

    /// Rough remaining/until-full time in minutes when power draw is known.
    pub fn minutes_left(&self) -> Option<u32> {
        let power = self.power_now.filter(|power| *power > 0)?;
        let energy_now = self.energy_now?;
        let energy_full = self.energy_full.unwrap_or(energy_now).max(1);
        let watt_hours = if self.discharging() {
            energy_now
        } else {
            energy_full.saturating_sub(energy_now)
        };
        let hours = watt_hours as f64 / power as f64;
        Some((hours * 60.0).round() as u32)
    }
}

#[derive(Clone, Debug, Default)]
pub struct PowerState {
    pub battery: Option<Battery>,
    /// True when an external power supply reports online (or when no battery
    /// exists at all, which is typical for desktops).
    pub on_ac: bool,
    /// Backlight percentage 0..=100, when a backlight device exists.
    pub brightness: Option<u8>,
    /// True when brightness is emulated by dimming the compositor output
    /// because the machine exposes no hardware backlight (e.g. a VM).
    pub software: bool,
}

pub struct Power {
    state: Arc<Mutex<PowerState>>,
    backlight: Option<PathBuf>,
    backlight_max: u32,
}

impl Power {
    pub fn start() -> Self {
        let backlight = find_backlight();
        let backlight_max = backlight
            .as_ref()
            .and_then(|path| read_u32(&path.join("max_brightness")))
            .unwrap_or(0);
        let hardware = backlight
            .as_ref()
            .and_then(|path| read_brightness(path, backlight_max));
        let software = hardware.is_none();
        let state = Arc::new(Mutex::new(PowerState {
            battery: read_battery(),
            on_ac: read_ac(),
            brightness: hardware.or(software.then_some(100)),
            software,
        }));
        {
            let slot = Arc::clone(&state);
            let backlight = backlight.clone();
            thread::Builder::new()
                .name("power".into())
                .spawn(move || {
                    loop {
                        let battery = read_battery();
                        let on_ac = read_ac();
                        let brightness = backlight
                            .as_ref()
                            .and_then(|path| read_brightness(path, backlight_max));
                        if let Ok(mut guard) = slot.lock() {
                            guard.battery = battery;
                            guard.on_ac = on_ac;
                            if brightness.is_some() {
                                guard.brightness = brightness;
                            }
                        }
                        thread::sleep(Duration::from_millis(2500));
                    }
                })
                .ok();
        }
        Self {
            state,
            backlight,
            backlight_max,
        }
    }

    pub fn snapshot(&self) -> PowerState {
        self.state
            .lock()
            .map(|state| state.clone())
            .unwrap_or_default()
    }

    pub fn has_backlight(&self) -> bool {
        self.backlight.is_some() && self.backlight_max > 0
    }

    /// Writes a new backlight level; returns the resulting percentage. Without
    /// a hardware backlight the level drives the compositor dim overlay.
    pub fn set_brightness(&self, percent: u8) -> Option<u8> {
        let percent = percent.clamp(1, 100);
        if !self.has_backlight() {
            if let Ok(mut guard) = self.state.lock() {
                if !guard.software {
                    return None;
                }
                guard.brightness = Some(percent);
            }
            return Some(percent);
        }
        let path = self.backlight.as_ref()?;
        let raw = ((percent as u32 * self.backlight_max + 50) / 100).clamp(1, self.backlight_max);
        if std::fs::write(path.join("brightness"), raw.to_string()).is_err() {
            return None;
        }
        if let Ok(mut guard) = self.state.lock() {
            guard.brightness = Some(percent);
        }
        Some(percent)
    }

    /// Steps brightness by `delta` percentage points.
    pub fn step_brightness(&self, delta: i16) -> Option<u8> {
        let current = self.snapshot().brightness? as i16;
        self.set_brightness((current + delta).clamp(1, 100) as u8)
    }
}

fn find_backlight() -> Option<PathBuf> {
    let entries = std::fs::read_dir("/sys/class/backlight").ok()?;
    let mut candidates: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.join("brightness").exists() && path.join("max_brightness").exists())
        .collect();
    candidates.sort();
    candidates.into_iter().next()
}

fn read_brightness(path: &Path, max: u32) -> Option<u8> {
    if max == 0 {
        return None;
    }
    let value = read_u32(&path.join("brightness"))?;
    Some(((value as u64 * 100 + max as u64 / 2) / max as u64).min(100) as u8)
}

fn read_u32(path: &Path) -> Option<u32> {
    std::fs::read_to_string(path).ok()?.trim().parse().ok()
}

fn read_battery() -> Option<Battery> {
    let entries = std::fs::read_dir("/sys/class/power_supply").ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        if std::fs::read_to_string(path.join("type"))
            .ok()
            .is_none_or(|kind| kind.trim() != "Battery")
        {
            continue;
        }
        let Some(percent) = read_u32(&path.join("capacity")).map(|value| value.min(100) as u8)
        else {
            continue;
        };
        let status = std::fs::read_to_string(path.join("status"))
            .map(|value| value.trim().to_string())
            .unwrap_or_default();
        // Newer kernels expose battery energy in µWh; older ones in µAh.
        let energy_now = read_u64(&path.join("energy_now"));
        let energy_full = read_u64(&path.join("energy_full"));
        let power_now = read_u64(&path.join("power_now"));
        let name = entry.file_name().to_string_lossy().into_owned();
        return Some(Battery {
            name,
            percent,
            status,
            energy_now,
            energy_full,
            power_now,
        });
    }
    None
}

fn read_u64(path: &Path) -> Option<u64> {
    std::fs::read_to_string(path).ok()?.trim().parse().ok()
}

fn read_ac() -> bool {
    let Ok(entries) = std::fs::read_dir("/sys/class/power_supply") else {
        return true;
    };
    let mut saw_external = false;
    for entry in entries.flatten() {
        let path = entry.path();
        let kind = std::fs::read_to_string(path.join("type"))
            .map(|value| value.trim().to_string())
            .unwrap_or_default();
        if kind != "Mains" && kind != "USB" {
            continue;
        }
        saw_external = true;
        if read_u32(&path.join("online")).is_some_and(|online| online > 0) {
            return true;
        }
    }
    // Desktops without any battery/AC entry count as on mains power.
    !saw_external || read_battery().is_none()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn battery_time_estimate() {
        let battery = Battery {
            name: "BAT0".into(),
            percent: 50,
            status: "Discharging".into(),
            energy_now: Some(25_000),
            energy_full: Some(50_000),
            power_now: Some(10_000),
        };
        assert!(battery.discharging());
        assert_eq!(battery.minutes_left(), Some(150));
    }
}
