//! Established-connection watcher for the globe's network overlay.
//!
//! Reads `/proc/net/tcp` and `/proc/net/tcp6` for sockets in `ESTABLISHED`
//! state, ignores local traffic, and resolves public peers through the
//! ip-api.com geolocation service (cached for an hour). Everything runs on a
//! background thread so the render loop never blocks on DNS or HTTP.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, TcpStream, ToSocketAddrs};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// A remote endpoint that the machine is currently talking to.
#[derive(Clone, Debug)]
pub struct Peer {
    pub ip: IpAddr,
    pub port: u16,
    pub lat: f32,
    pub lon: f32,
    pub place: String,
    pub local: bool,
}

#[derive(Clone, Debug, Default)]
pub struct NetState {
    pub peers: Vec<Peer>,
    pub total: usize,
    /// Default-route network interface (e.g. `eth0`).
    pub iface: String,
    /// Primary IPv4 address on that interface.
    pub local_ip: String,
}

pub struct NetMon {
    state: Arc<Mutex<NetState>>,
}

impl NetMon {
    pub fn start() -> Self {
        let state = Arc::new(Mutex::new(NetState::default()));
        let slot = Arc::clone(&state);
        std::thread::spawn(move || {
            let mut cache: HashMap<IpAddr, Geo> = HashMap::new();
            loop {
                let peers = poll_once(&mut cache);
                let (iface, local_ip) = local_network();
                if let Ok(mut guard) = slot.lock() {
                    guard.total = peers.len();
                    guard.peers = peers;
                    guard.iface = iface;
                    guard.local_ip = local_ip;
                }
                std::thread::sleep(Duration::from_secs(4));
            }
        });
        Self { state }
    }

    pub fn snapshot(&self) -> NetState {
        self.state
            .lock()
            .map(|state| state.clone())
            .unwrap_or_default()
    }
}

/// True when the interface is a wireless NIC (driven by cfg80211/mac80211).
pub fn iface_is_wireless(name: &str) -> bool {
    if name.is_empty() {
        return false;
    }
    if name.starts_with("wl") {
        return true;
    }
    let base = std::path::Path::new("/sys/class/net").join(name);
    base.join("wireless").exists() || base.join("phy80211").exists()
}

/// Resolves the default-route interface and its primary IPv4 address.
fn local_network() -> (String, String) {
    let iface = default_iface().unwrap_or_default();
    let mut addresses: Vec<(String, String)> = Vec::new();
    unsafe {
        let mut list: *mut libc::ifaddrs = std::ptr::null_mut();
        if libc::getifaddrs(&mut list) == 0 && !list.is_null() {
            let mut cursor = list;
            while !cursor.is_null() {
                let entry = &*cursor;
                if !entry.ifa_addr.is_null() && !entry.ifa_name.is_null() {
                    let family = (*entry.ifa_addr).sa_family as i32;
                    if family == libc::AF_INET {
                        let name = std::ffi::CStr::from_ptr(entry.ifa_name)
                            .to_string_lossy()
                            .into_owned();
                        if name != "lo" {
                            let addr = &*(entry.ifa_addr as *const libc::sockaddr_in);
                            let ip = std::net::Ipv4Addr::from(addr.sin_addr.s_addr.to_ne_bytes());
                            let text = ip.to_string();
                            if !text.starts_with("169.254.") {
                                addresses.push((name, text));
                            }
                        }
                    }
                }
                cursor = entry.ifa_next;
            }
            libc::freeifaddrs(list);
        }
    }
    let chosen = addresses
        .iter()
        .find(|(name, _)| name == &iface)
        .or_else(|| addresses.first())
        .map(|(_, ip)| ip.clone())
        .unwrap_or_default();
    let chosen_iface = if iface.is_empty() {
        addresses
            .first()
            .map(|(name, _)| name.clone())
            .unwrap_or_default()
    } else {
        iface
    };
    (chosen_iface, chosen)
}

fn default_iface() -> Option<String> {
    if let Ok(text) = std::fs::read_to_string("/proc/net/route") {
        for line in text.lines().skip(1) {
            let fields: Vec<&str> = line.split_whitespace().collect();
            if fields.len() >= 2 && fields[1] == "00000000" {
                return Some(fields[0].to_string());
            }
        }
    }
    let entries = std::fs::read_dir("/sys/class/net").ok()?;
    entries.flatten().find_map(|entry| {
        let name = entry.file_name().to_string_lossy().into_owned();
        (name != "lo").then_some(name)
    })
}

#[derive(Clone, Debug)]
struct Geo {
    lat: f32,
    lon: f32,
    place: String,
    at: f64,
}

fn poll_once(cache: &mut HashMap<IpAddr, Geo>) -> Vec<Peer> {
    let mut remotes: HashMap<IpAddr, u16> = HashMap::new();
    for (path, v6) in [("/proc/net/tcp", false), ("/proc/net/tcp6", true)] {
        let Ok(text) = std::fs::read_to_string(path) else {
            continue;
        };
        for line in text.lines().skip(1) {
            let fields: Vec<&str> = line.split_whitespace().collect();
            if fields.len() < 4 || fields[3] != "01" {
                continue;
            }
            let Some((ip, port)) = parse_endpoint(fields[2], v6) else {
                continue;
            };
            if ip.is_loopback() || ip.is_unspecified() || ip.is_multicast() {
                continue;
            }
            remotes.entry(ip).or_insert(port);
        }
    }

    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|time| time.as_secs_f64())
        .unwrap_or(0.0);
    let mut fresh: Vec<IpAddr> = remotes
        .keys()
        .copied()
        .filter(|ip| !is_private(ip) && !cache.contains_key(ip))
        .collect();
    fresh.sort();
    for ip in fresh.into_iter().take(8) {
        if let Some(geo) = lookup(ip) {
            cache.entry(ip).or_insert(geo);
        }
    }

    let mut peers = Vec::new();
    for (ip, port) in remotes {
        let local = is_private(&ip);
        if let Some(geo) = cache.get(&ip) {
            if now - geo.at > 3600.0 {
                continue;
            }
            peers.push(Peer {
                ip,
                port,
                lat: geo.lat,
                lon: geo.lon,
                place: geo.place.clone(),
                local,
            });
        } else if local {
            peers.push(Peer {
                ip,
                port,
                lat: 0.0,
                lon: 0.0,
                place: "LAN".to_string(),
                local,
            });
        }
    }
    peers.sort_by(|a, b| a.place.cmp(&b.place).then_with(|| a.ip.cmp(&b.ip)));
    peers.truncate(24);
    peers
}

fn parse_endpoint(value: &str, v6: bool) -> Option<(IpAddr, u16)> {
    let (addr, port) = value.split_once(':')?;
    let port = u16::from_str_radix(port, 16).ok()?;
    if v6 {
        if addr.len() != 32 {
            return None;
        }
        let mut bytes = [0u8; 16];
        for (index, chunk) in addr.as_bytes().chunks(8).enumerate() {
            let word = u32::from_str_radix(std::str::from_utf8(chunk).ok()?, 16).ok()?;
            bytes[index * 4..index * 4 + 4].copy_from_slice(&word.to_le_bytes());
        }
        Some((IpAddr::V6(Ipv6Addr::from(bytes)), port))
    } else {
        let word = u32::from_str_radix(addr, 16).ok()?;
        let bytes = word.to_le_bytes();
        Some((
            IpAddr::V4(Ipv4Addr::new(bytes[0], bytes[1], bytes[2], bytes[3])),
            port,
        ))
    }
}

fn is_private(ip: &IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            v4.is_private() || v4.is_link_local() || v4.is_broadcast() || v4.is_documentation()
        }
        IpAddr::V6(v6) => {
            let first = v6.segments()[0];
            (first & 0xfe00) == 0xfc00 || (first & 0xffc0) == 0xfe80 || v6.is_loopback()
        }
    }
}

fn lookup(ip: IpAddr) -> Option<Geo> {
    let addr = ("ip-api.com", 80).to_socket_addrs().ok()?.next()?;
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_secs(2)).ok()?;
    stream.set_read_timeout(Some(Duration::from_secs(3))).ok()?;
    stream
        .set_write_timeout(Some(Duration::from_secs(2)))
        .ok()?;

    let request = format!(
        "GET /json/{ip}?fields=status,lat,lon,city,country HTTP/1.0\r\n\
         Host: ip-api.com\r\n\
         User-Agent: blackk-ui\r\n\
         Connection: close\r\n\r\n"
    );
    stream.write_all(request.as_bytes()).ok()?;

    let mut raw = String::new();
    stream.take(16 * 1024).read_to_string(&mut raw).ok()?;
    if !raw.contains("success") {
        return None;
    }
    let body = raw
        .split_once("\r\n\r\n")
        .map(|(_, body)| body)
        .unwrap_or(&raw);
    let lat = json_number(body, "\"lat\":")? as f32;
    let lon = json_number(body, "\"lon\":")? as f32;
    if !(-90.0..=90.0).contains(&lat) || !(-180.0..=180.0).contains(&lon) {
        return None;
    }
    let city = json_string(body, "\"city\":\"").unwrap_or_default();
    let country = json_string(body, "\"country\":\"").unwrap_or_default();
    let place = match (city.is_empty(), country.is_empty()) {
        (false, false) => format!("{city}, {country}"),
        (false, true) => city,
        (true, false) => country,
        (true, true) => ip.to_string(),
    };
    Some(Geo {
        lat,
        lon,
        place,
        at: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|time| time.as_secs_f64())
            .unwrap_or(0.0),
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
