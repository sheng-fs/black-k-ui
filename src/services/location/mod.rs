//! Best-effort approximate position for the globe widget.
//!
//! Resolution order: `BLACKK_LAT`/`BLACKK_LON` override, public-IP
//! geolocation over plain HTTP, then a timezone-derived longitude estimate.
//! Everything runs in a background thread so startup never blocks.

use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Clone, Debug)]
pub struct Fix {
    pub lat: f64,
    pub lon: f64,
    pub label: String,
    /// How the fix was obtained: `ENV`, `IP` or `TZ`.
    pub source: &'static str,
}

pub struct Location {
    latest: Arc<Mutex<Option<Fix>>>,
}

impl Location {
    pub fn start() -> Self {
        let latest = Arc::new(Mutex::new(None));
        let slot = Arc::clone(&latest);
        std::thread::spawn(move || {
            loop {
                if let Some(fix) = resolve()
                    && let Ok(mut guard) = slot.lock()
                {
                    *guard = Some(fix);
                }
                std::thread::sleep(Duration::from_secs(300));
            }
        });
        Self { latest }
    }

    pub fn latest(&self) -> Option<Fix> {
        self.latest.lock().ok().and_then(|guard| guard.clone())
    }
}

fn resolve() -> Option<Fix> {
    from_env().or_else(from_ip).or_else(from_tz)
}

fn from_env() -> Option<Fix> {
    let lat = std::env::var("BLACKK_LAT").ok()?.parse().ok()?;
    let lon = std::env::var("BLACKK_LON").ok()?.parse().ok()?;
    Some(Fix {
        lat,
        lon,
        label: "ENV".to_string(),
        source: "ENV",
    })
}

fn from_ip() -> Option<Fix> {
    let addr = ("ip-api.com", 80).to_socket_addrs().ok()?.next()?;
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_secs(2)).ok()?;
    stream.set_read_timeout(Some(Duration::from_secs(3))).ok()?;
    stream
        .set_write_timeout(Some(Duration::from_secs(2)))
        .ok()?;

    let request = "GET /json/?fields=status,lat,lon,city,country HTTP/1.0\r\n\
                   Host: ip-api.com\r\n\
                   User-Agent: blackk-ui\r\n\
                   Connection: close\r\n\r\n";
    stream.write_all(request.as_bytes()).ok()?;

    let mut raw = String::new();
    stream.take(16 * 1024).read_to_string(&mut raw).ok()?;
    if !raw.contains("\"status\":\"success\"") {
        return None;
    }
    let body = raw
        .split_once("\r\n\r\n")
        .map(|(_, body)| body)
        .unwrap_or(&raw);

    let lat = json_number(body, "\"lat\":")?;
    let lon = json_number(body, "\"lon\":")?;
    if !(-90.0..=90.0).contains(&lat) || !(-180.0..=180.0).contains(&lon) {
        return None;
    }
    let city = json_string(body, "\"city\":\"").unwrap_or_default();
    let country = json_string(body, "\"country\":\"").unwrap_or_default();
    let label = match (city.is_empty(), country.is_empty()) {
        (false, false) => format!("{city}, {country}"),
        (false, true) => city,
        (true, false) => country,
        (true, true) => String::new(),
    };

    Some(Fix {
        lat,
        lon,
        label,
        source: "IP",
    })
}

fn from_tz() -> Option<Fix> {
    let offset = unsafe {
        let now = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        if libc::localtime_r(&now, &mut tm).is_null() {
            return None;
        }
        tm.tm_gmtoff
    } as f64;

    let lon = (offset / 3600.0 * 15.0).clamp(-180.0, 180.0);
    let label = std::fs::read_to_string("/etc/timezone")
        .ok()
        .map(|text| text.trim().to_string())
        .filter(|text| !text.is_empty())
        .unwrap_or_else(|| "TZ".to_string());
    Some(Fix {
        lat: 0.0,
        lon,
        label,
        source: "TZ",
    })
}

fn json_number(body: &str, key: &str) -> Option<f64> {
    let index = body.find(key)? + key.len();
    let rest = &body[index..];
    let start = rest.find(|c: char| c.is_ascii_digit() || c == '-')?;
    let tail = &rest[start..];
    let end = tail
        .find(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-'))
        .unwrap_or(tail.len());
    tail[..end].parse().ok()
}

fn json_string(body: &str, key: &str) -> Option<String> {
    let index = body.find(key)? + key.len();
    let rest = &body[index..];
    let end = rest.find('"')?;
    Some(rest[..end].to_string())
}
