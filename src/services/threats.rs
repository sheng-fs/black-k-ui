//! Rolling global attack feed for the threat map.
//!
//! The map tries to pull the public Radware Live Threat Map JSON feed with
//! `curl`. When the machine is offline (or the feed changes shape) a local
//! generator keeps the map animated with plausible DDoS traffic so the
//! display never goes blank. `live()` reports which mode is active.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[derive(Clone)]
pub struct Attack {
    pub from: (f32, f32),
    pub to: (f32, f32),
    pub origin: String,
    pub target: String,
    pub kind: String,
    pub born: Instant,
    pub duration: f32,
}

pub struct ThreatFeed {
    attacks: Arc<Mutex<Vec<Attack>>>,
    live: Arc<AtomicBool>,
    total: Arc<AtomicU64>,
    last_success: Arc<AtomicU64>,
    rng: Mutex<u64>,
    last_spawn: Mutex<Instant>,
}

const LIVE_TIMEOUT: u64 = 150;
const FEED_URL: &str = "https://livethreatmap.radware.com/api/map/attacks?limit=20";

impl ThreatFeed {
    pub fn start() -> Self {
        let attacks = Arc::new(Mutex::new(Vec::new()));
        let live = Arc::new(AtomicBool::new(false));
        let total = Arc::new(AtomicU64::new(0));
        let last_success = Arc::new(AtomicU64::new(0));
        let feed = Self {
            attacks: Arc::clone(&attacks),
            live: Arc::clone(&live),
            total: Arc::clone(&total),
            last_success: Arc::clone(&last_success),
            rng: Mutex::new(seed()),
            last_spawn: Mutex::new(Instant::now()),
        };
        std::thread::spawn(move || {
            loop {
                if let Some(entries) = fetch_live() {
                    if let Ok(mut queue) = attacks.lock() {
                        for entry in entries {
                            queue.push(entry);
                        }
                        let len = queue.len();
                        if len > 64 {
                            queue.drain(0..len - 64);
                        }
                    }
                    total.fetch_add(1, Ordering::Relaxed);
                    last_success.store(epoch_secs(), Ordering::Relaxed);
                    live.store(true, Ordering::Relaxed);
                }
                std::thread::sleep(Duration::from_secs(20));
            }
        });
        feed
    }

    /// Advances the simulated feed and prunes expired attacks.
    pub fn tick(&self) {
        let now = epoch_secs();
        if now.saturating_sub(self.last_success.load(Ordering::Relaxed)) > LIVE_TIMEOUT {
            self.live.store(false, Ordering::Relaxed);
        }
        if let Ok(mut queue) = self.attacks.lock() {
            queue.retain(|attack| attack.born.elapsed() < Duration::from_secs(10));
        }
        if self.live.load(Ordering::Relaxed) {
            return;
        }
        let mut rng = match self.rng.lock() {
            Ok(rng) => rng,
            Err(_) => return,
        };
        let mut last = match self.last_spawn.lock() {
            Ok(last) => last,
            Err(_) => return,
        };
        let gap = 0.55 + (*rng % 95) as f32 / 100.0;
        if last.elapsed().as_secs_f32() < gap {
            return;
        }
        *last = Instant::now();
        let attack = simulate(&mut rng);
        if let Ok(mut queue) = self.attacks.lock() {
            queue.push(attack);
            let len = queue.len();
            if len > 64 {
                queue.drain(0..len - 64);
            }
        }
        self.total.fetch_add(1, Ordering::Relaxed);
    }

    pub fn attacks(&self) -> Vec<Attack> {
        self.attacks
            .lock()
            .map(|queue| queue.clone())
            .unwrap_or_default()
    }

    pub fn live(&self) -> bool {
        self.live.load(Ordering::Relaxed)
    }

    pub fn total(&self) -> u64 {
        self.total.load(Ordering::Relaxed)
    }
}

fn seed() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0x9e37_79b9)
        | 1
}

fn epoch_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

const KINDS: [&str; 9] = [
    "SYN FLOOD",
    "UDP FLOOD",
    "DNS AMPLIFICATION",
    "HTTP FLOOD",
    "ICMP FLOOD",
    "NTP AMPLIFICATION",
    "SSDP AMPLIFICATION",
    "TLS FLOOD",
    "BOTNET C2",
];

const CITIES: [(&str, f32, f32); 36] = [
    ("NEW YORK", 40.7, -74.0),
    ("LOS ANGELES", 34.1, -118.2),
    ("CHICAGO", 41.9, -87.6),
    ("TORONTO", 43.7, -79.4),
    ("MEXICO CITY", 19.4, -99.1),
    ("SAO PAULO", -23.5, -46.6),
    ("BUENOS AIRES", -34.6, -58.4),
    ("SANTIAGO", -33.4, -70.7),
    ("LIMA", -12.0, -77.0),
    ("LONDON", 51.5, -0.1),
    ("PARIS", 48.9, 2.4),
    ("AMSTERDAM", 52.4, 4.9),
    ("FRANKFURT", 50.1, 8.7),
    ("MADRID", 40.4, -3.7),
    ("ROME", 41.9, 12.5),
    ("STOCKHOLM", 59.3, 18.1),
    ("WARSAW", 52.2, 21.0),
    ("MOSCOW", 55.8, 37.6),
    ("KIEV", 50.5, 30.5),
    ("ISTANBUL", 41.0, 29.0),
    ("DUBAI", 25.2, 55.3),
    ("TEHRAN", 35.7, 51.4),
    ("CAIRO", 30.0, 31.2),
    ("LAGOS", 6.5, 3.4),
    ("NAIROBI", -1.3, 36.8),
    ("JOHANNESBURG", -26.2, 28.0),
    ("MUMBAI", 19.1, 72.9),
    ("SINGAPORE", 1.3, 103.8),
    ("JAKARTA", -6.2, 106.8),
    ("BANGKOK", 13.8, 100.5),
    ("HANOI", 21.0, 105.8),
    ("HONG KONG", 22.3, 114.2),
    ("SHANGHAI", 31.2, 121.5),
    ("BEIJING", 39.9, 116.4),
    ("SEOUL", 37.6, 127.0),
    ("TOKYO", 35.7, 139.7),
];

fn simulate(rng: &mut u64) -> Attack {
    let mut next = |bound: usize| -> usize {
        *rng ^= *rng << 13;
        *rng ^= *rng >> 7;
        *rng ^= *rng << 17;
        (*rng as usize) % bound.max(1)
    };
    let source = CITIES[next(CITIES.len())];
    let mut target = CITIES[next(CITIES.len())];
    if target.0 == source.0 {
        target = CITIES[(next(CITIES.len()) + 1) % CITIES.len()];
    }
    let kind = KINDS[next(KINDS.len())];
    Attack {
        from: (source.1, source.2),
        to: (target.1, target.2),
        origin: source.0.to_string(),
        target: target.0.to_string(),
        kind: kind.to_string(),
        born: Instant::now(),
        duration: 1.7 + next(90) as f32 / 100.0,
    }
}

/// Pulls the public feed through `curl` and converts the entries we grok.
fn fetch_live() -> Option<Vec<Attack>> {
    let output = std::process::Command::new("curl")
        .args(["-s", "-m", "8", FEED_URL])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let body = String::from_utf8_lossy(&output.stdout);
    let trimmed = body.trim_start();
    if !trimmed.starts_with('[') {
        return None;
    }
    let mut attacks = Vec::new();
    for object in split_objects(trimmed).into_iter().take(20) {
        let source_lat = number_field(&object, "\"latitude\":");
        let source_lon = number_field(&object, "\"longitude\":");
        let target_lat = number_field(&object, "\"latitude_target\":");
        let target_lon = number_field(&object, "\"longitude_target\":");
        let (Some(from_lat), Some(from_lon), Some(to_lat), Some(to_lon)) =
            (source_lat, source_lon, target_lat, target_lon)
        else {
            continue;
        };
        if !(-90.0..=90.0).contains(&from_lat)
            || !(-180.0..=180.0).contains(&from_lon)
            || !(-90.0..=90.0).contains(&to_lat)
            || !(-180.0..=180.0).contains(&to_lon)
        {
            continue;
        }
        let origin = string_field(&object, "\"sourcecountry\":\"")
            .or_else(|| string_field(&object, "\"source_country\":\""))
            .unwrap_or_else(|| String::from("UNKNOWN"));
        let target = string_field(&object, "\"destinationcountry\":\"")
            .or_else(|| string_field(&object, "\"destination_country\":\""))
            .unwrap_or_else(|| String::from("UNKNOWN"));
        let kind = string_field(&object, "\"type\":\"").unwrap_or_else(|| String::from("DDoS"));
        attacks.push(Attack {
            from: (from_lat as f32, from_lon as f32),
            to: (to_lat as f32, to_lon as f32),
            origin,
            target,
            kind,
            born: Instant::now(),
            duration: 2.4,
        });
    }
    if attacks.is_empty() {
        None
    } else {
        Some(attacks)
    }
}

fn split_objects(body: &str) -> Vec<String> {
    let mut objects = Vec::new();
    let mut depth = 0usize;
    let mut start = 0usize;
    for (index, character) in body.char_indices() {
        match character {
            '{' => {
                if depth == 0 {
                    start = index;
                }
                depth += 1;
            }
            '}' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    objects.push(body[start..=index].to_string());
                }
            }
            _ => {}
        }
    }
    objects
}

fn number_field(object: &str, key: &str) -> Option<f64> {
    let index = object.find(key)? + key.len();
    let rest = &object[index..];
    let start = rest.find(|c: char| c.is_ascii_digit() || c == '-')?;
    let tail = &rest[start..];
    let end = tail
        .find(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-' || c == 'e' || c == 'E'))
        .unwrap_or(tail.len());
    tail[..end].parse().ok()
}

fn string_field(object: &str, key: &str) -> Option<String> {
    let index = object.find(key)? + key.len();
    let rest = &object[index..];
    let end = rest.find('"')?;
    Some(rest[..end].to_string())
}
