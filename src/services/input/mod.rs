//! Raw evdev keyboard input.
//!
//! Reads `/dev/input/event*` directly (no libinput dependency yet), translates
//! key codes into terminal byte sequences and emits key events for the HUD.

use std::fs::{File, OpenOptions};
use std::io::Read;
use std::os::unix::io::AsRawFd;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;

pub enum InputEvent {
    Key {
        code: u16,
        pressed: bool,
    },
    /// Live modifier state (Shift / Ctrl / Alt), also forwarded to the HUD
    /// for shortcuts such as Alt+Tab and Shift+PrintScreen.
    Modifiers {
        shift: bool,
        ctrl: bool,
        alt: bool,
    },
    Bytes(Vec<u8>),
    Pointer {
        dx: i32,
        dy: i32,
    },
    PointerAbs {
        x: f32,
        y: f32,
    },
    Button {
        button: u16,
        pressed: bool,
    },
    Wheel {
        delta: i32,
    },
    SwitchVt(u32),
}

pub struct Input {
    rx: Receiver<InputEvent>,
    stop: Arc<AtomicBool>,
    grab: Arc<AtomicBool>,
}

impl Input {
    pub fn start() -> Self {
        let (tx, rx) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let grab = Arc::new(AtomicBool::new(true));

        let devices = keyboard_devices();
        eprintln!("[input] {} keyboard device(s) found", devices.len());
        for path in devices {
            let tx = tx.clone();
            let stop = Arc::clone(&stop);
            let grab = Arc::clone(&grab);
            thread::spawn(move || read_device(path, tx, stop, grab));
        }

        let pointers = pointer_devices();
        eprintln!("[input] {} pointer device(s) found", pointers.len());
        for (path, wheel_only) in pointers {
            let tx = tx.clone();
            let stop = Arc::clone(&stop);
            thread::spawn(move || read_pointer(path, tx, stop, wheel_only));
        }

        Self { rx, stop, grab }
    }

    pub fn set_grabbed(&self, grabbed: bool) {
        self.grab.store(grabbed, Ordering::Relaxed);
    }

    pub fn poll(&mut self) -> Vec<InputEvent> {
        let mut events = Vec::new();
        while let Ok(event) = self.rx.try_recv() {
            events.push(event);
        }
        events
    }
}

impl Drop for Input {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn keyboard_devices() -> Vec<PathBuf> {
    let mut devices = Vec::new();
    if let Ok(entries) = std::fs::read_dir("/dev/input") {
        for entry in entries.flatten() {
            if !entry.file_name().to_string_lossy().starts_with("event") {
                continue;
            }
            let path = entry.path();
            if is_keyboard(&path) {
                devices.push(path);
            }
        }
    }
    devices
}

fn is_keyboard(path: &PathBuf) -> bool {
    let Ok(file) = File::open(path) else {
        return false;
    };
    let fd = file.as_raw_fd();

    let mut event_bits = [0u8; 8];
    let rc = unsafe { libc::ioctl(fd, eviocgbit(0, event_bits.len()), event_bits.as_mut_ptr()) };
    if rc < 0 || event_bits[0] & (1 << 1) == 0 {
        return false; // EV_KEY not supported
    }

    let mut key_bits = [0u8; 96];
    let rc = unsafe { libc::ioctl(fd, eviocgbit(1, key_bits.len()), key_bits.as_mut_ptr()) };
    if rc < 0 {
        return false;
    }
    let has = |code: usize| key_bits[code / 8] & (1u8 << (code % 8)) != 0;
    has(30) && has(28) && has(57) // KEY_A, KEY_ENTER, KEY_SPACE
}

const fn eviocgbit(event_type: u32, len: usize) -> libc::c_ulong {
    // _IOC(_IOC_READ, 'E', 0x20 + type, len)
    ((2u64 << 30) | ((len as u64) << 16) | ((b'E' as u64) << 8) | (0x20 + event_type as u64))
        as libc::c_ulong
}

/// Returns `(device, wheel_only)` pairs. VMMouse splits motion/absolute
/// coordinates and the scroll wheel across two nodes with the same name, so
/// the non-primary node is kept around for its wheel events only.
fn pointer_devices() -> Vec<(PathBuf, bool)> {
    let mut groups: std::collections::BTreeMap<String, Vec<PathBuf>> =
        std::collections::BTreeMap::new();
    if let Ok(entries) = std::fs::read_dir("/dev/input") {
        for entry in entries.flatten() {
            if !entry.file_name().to_string_lossy().starts_with("event") {
                continue;
            }
            let path = entry.path();
            if !is_pointer(&path) {
                continue;
            }
            let name = device_name(&path).unwrap_or_else(|| path.display().to_string());
            groups.entry(name).or_default().push(path);
        }
    }
    let mut devices = Vec::new();
    for paths in groups.into_values() {
        let primary = paths
            .iter()
            .find(|path| has_abs(path))
            .unwrap_or(&paths[0])
            .clone();
        let primary_wheel = has_rel_wheel(&primary);
        for path in paths {
            if path == primary {
                devices.push((path, false));
            } else if !primary_wheel && has_rel_wheel(&path) {
                devices.push((path, true));
            }
        }
    }
    devices
}

fn has_rel_wheel(path: &PathBuf) -> bool {
    let Ok(file) = File::open(path) else {
        return false;
    };
    let fd = file.as_raw_fd();
    let mut rel_bits = [0u8; 8];
    let rc = unsafe { libc::ioctl(fd, eviocgbit(2, rel_bits.len()), rel_bits.as_mut_ptr()) };
    if rc < 0 {
        return false;
    }
    // Bitmask is little-endian: byte 1, bit 0 is REL_WHEEL (code 8).
    rel_bits[1] & 1 != 0
}

fn has_abs(path: &PathBuf) -> bool {
    let Ok(file) = File::open(path) else {
        return false;
    };
    let fd = file.as_raw_fd();
    abs_range(fd, 0).is_some() && abs_range(fd, 1).is_some()
}

fn device_name(path: &PathBuf) -> Option<String> {
    let file = File::open(path).ok()?;
    let fd = file.as_raw_fd();
    let mut buffer = [0u8; 128];
    let request = ((2u64 << 30) | (128u64 << 16) | ((b'E' as u64) << 8) | 0x06) as libc::c_ulong;
    let rc = unsafe { libc::ioctl(fd, request, buffer.as_mut_ptr()) };
    if rc < 0 {
        return None;
    }
    let end = buffer.iter().position(|byte| *byte == 0).unwrap_or(0);
    if end == 0 {
        return None;
    }
    Some(String::from_utf8_lossy(&buffer[..end]).into_owned())
}

fn is_pointer(path: &PathBuf) -> bool {
    let Ok(file) = File::open(path) else {
        return false;
    };
    let fd = file.as_raw_fd();

    let mut event_bits = [0u8; 8];
    let rc = unsafe { libc::ioctl(fd, eviocgbit(0, event_bits.len()), event_bits.as_mut_ptr()) };
    if rc < 0 || (event_bits[0] & (1 << 2) == 0 && event_bits[0] & (1 << 3) == 0) {
        return false; // neither EV_REL nor EV_ABS
    }

    let mut key_bits = [0u8; 96];
    let rc = unsafe { libc::ioctl(fd, eviocgbit(1, key_bits.len()), key_bits.as_mut_ptr()) };
    if rc < 0 {
        return false;
    }
    key_bits[272 / 8] & (1u8 << (272 % 8)) != 0 // BTN_LEFT
}

fn read_pointer(path: PathBuf, tx: Sender<InputEvent>, stop: Arc<AtomicBool>, wheel_only: bool) {
    let Ok(mut file) = OpenOptions::new().read(true).open(&path) else {
        return;
    };
    let fd = file.as_raw_fd();
    let abs_x = abs_range(fd, 0);
    let abs_y = abs_range(fd, 1);
    let mut buffer = [0u8; 24];
    let mut delta = (0i32, 0i32);
    let mut absolute: (Option<f32>, Option<f32>) = (None, None);

    while !stop.load(Ordering::Relaxed) {
        let mut poll_fd = libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        };
        let ready = unsafe { libc::poll(&mut poll_fd, 1, 100) };
        if ready <= 0 {
            continue;
        }
        if file.read_exact(&mut buffer).is_err() {
            break;
        }
        let event: RawEvent =
            unsafe { std::ptr::read_unaligned(buffer.as_ptr() as *const RawEvent) };

        match (event.kind, event.code) {
            (2, 8) => {
                let _ = tx.send(InputEvent::Wheel { delta: event.value });
            }
            _ if wheel_only => {}
            (2, 0) => delta.0 += event.value,
            (2, 1) => delta.1 += event.value,
            (1, 272..=274) => {
                let _ = tx.send(InputEvent::Button {
                    button: event.code,
                    pressed: event.value != 0,
                });
            }
            (3, 0) => {
                if let Some((min, max)) = abs_x {
                    absolute.0 =
                        Some(((event.value - min) as f32 / (max - min) as f32).clamp(0.0, 1.0));
                }
            }
            (3, 1) => {
                if let Some((min, max)) = abs_y {
                    absolute.1 =
                        Some(((event.value - min) as f32 / (max - min) as f32).clamp(0.0, 1.0));
                }
            }
            (0, 0) => {
                if delta.0 != 0 || delta.1 != 0 {
                    let _ = tx.send(InputEvent::Pointer {
                        dx: delta.0,
                        dy: delta.1,
                    });
                    delta = (0, 0);
                }
                if let (Some(x), Some(y)) = absolute {
                    let _ = tx.send(InputEvent::PointerAbs { x, y });
                }
            }
            _ => {}
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
struct AbsInfo {
    _value: i32,
    minimum: i32,
    maximum: i32,
    _fuzz: i32,
    _flat: i32,
    _resolution: i32,
}

fn abs_range(fd: i32, axis: u32) -> Option<(i32, i32)> {
    // _IOR('E', 0x40 + axis, struct input_absinfo)
    let request = ((2u64 << 30) | (24u64 << 16) | ((b'E' as u64) << 8) | (0x40 + axis as u64))
        as libc::c_ulong;
    let mut info: AbsInfo = unsafe { std::mem::zeroed() };
    let rc = unsafe { libc::ioctl(fd, request, &mut info) };
    if rc < 0 || info.maximum <= info.minimum {
        None
    } else {
        Some((info.minimum, info.maximum))
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
struct RawEvent {
    _sec: i64,
    _usec: i64,
    kind: u16,
    code: u16,
    value: i32,
}

fn read_device(
    path: PathBuf,
    tx: Sender<InputEvent>,
    stop: Arc<AtomicBool>,
    grab: Arc<AtomicBool>,
) {
    let Ok(mut file) = OpenOptions::new().read(true).open(&path) else {
        return;
    };
    let fd = file.as_raw_fd();
    const EVIOCGRAB: libc::c_ulong = 0x4004_4590;
    let mut grabbed = false;
    let mut buffer = [0u8; 24];
    let mut shift = false;
    let mut ctrl = false;
    let mut alt = false;

    while !stop.load(Ordering::Relaxed) {
        let wanted = grab.load(Ordering::Relaxed);
        if wanted != grabbed {
            let rc = unsafe { libc::ioctl(fd, EVIOCGRAB, if wanted { 1 } else { 0 }) };
            if rc >= 0 {
                grabbed = wanted;
                eprintln!(
                    "[input] {} {path:?}",
                    if wanted { "grabbed" } else { "released" }
                );
            }
        }

        let mut poll_fd = libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        };
        let ready = unsafe { libc::poll(&mut poll_fd, 1, 100) };
        if ready <= 0 {
            continue;
        }
        if file.read_exact(&mut buffer).is_err() {
            break;
        }
        let event: RawEvent =
            unsafe { std::ptr::read_unaligned(buffer.as_ptr() as *const RawEvent) };
        if event.kind != 1 {
            continue; // EV_KEY only
        }

        match event.code {
            42 | 54 => {
                shift = event.value != 0;
                let _ = tx.send(InputEvent::Modifiers { shift, ctrl, alt });
                continue;
            }
            29 | 97 => {
                ctrl = event.value != 0;
                let _ = tx.send(InputEvent::Modifiers { shift, ctrl, alt });
                continue;
            }
            56 | 100 => {
                alt = event.value != 0;
                let _ = tx.send(InputEvent::Modifiers { shift, ctrl, alt });
                continue;
            }
            _ => {}
        }

        if event.value != 0
            && ctrl
            && alt
            && let Some(index) = vt_index(event.code)
        {
            let _ = tx.send(InputEvent::SwitchVt(index));
            continue;
        }

        let pressed = event.value != 0;
        let _ = tx.send(InputEvent::Key {
            code: event.code,
            pressed,
        });
        if pressed && let Some(bytes) = map_key(event.code, shift, ctrl) {
            let _ = tx.send(InputEvent::Bytes(bytes));
        }
    }

    if grabbed {
        unsafe {
            libc::ioctl(fd, EVIOCGRAB, 0);
        }
    }
}

fn vt_index(code: u16) -> Option<u32> {
    match code {
        59..=68 => Some((code - 58) as u32),
        87 => Some(11),
        88 => Some(12),
        _ => None,
    }
}

fn map_key(code: u16, shift: bool, ctrl: bool) -> Option<Vec<u8>> {
    if ctrl {
        if let Some(letter) = letter(code) {
            return Some(vec![(letter as u8) & 0x1f]);
        }
        return match code {
            26 => Some(vec![0x1b]), // Ctrl+[
            27 => Some(vec![0x1d]), // Ctrl+]
            43 => Some(vec![0x1c]), // Ctrl+\
            57 => Some(vec![0x00]), // Ctrl+Space
            _ => None,
        };
    }

    let bytes = match code {
        28 => b"\r".to_vec(),
        14 => vec![0x7f],
        15 => b"\t".to_vec(),
        57 => b" ".to_vec(),
        1 => vec![0x1b],
        103 => b"\x1b[A".to_vec(),
        108 => b"\x1b[B".to_vec(),
        105 => b"\x1b[D".to_vec(),
        106 => b"\x1b[C".to_vec(),
        102 => b"\x1b[H".to_vec(),
        107 => b"\x1b[F".to_vec(),
        111 => b"\x1b[3~".to_vec(),
        104 => b"\x1b[5~".to_vec(),
        109 => b"\x1b[6~".to_vec(),
        _ => {
            let character = character_for(code, shift)?;
            let mut buffer = [0u8; 4];
            character.encode_utf8(&mut buffer).as_bytes().to_vec()
        }
    };
    Some(bytes)
}

fn letter(code: u16) -> Option<char> {
    Some(match code {
        16 => 'q',
        17 => 'w',
        18 => 'e',
        19 => 'r',
        20 => 't',
        21 => 'y',
        22 => 'u',
        23 => 'i',
        24 => 'o',
        25 => 'p',
        30 => 'a',
        31 => 's',
        32 => 'd',
        33 => 'f',
        34 => 'g',
        35 => 'h',
        36 => 'j',
        37 => 'k',
        38 => 'l',
        44 => 'z',
        45 => 'x',
        46 => 'c',
        47 => 'v',
        48 => 'b',
        49 => 'n',
        50 => 'm',
        _ => return None,
    })
}

fn character_for(code: u16, shift: bool) -> Option<char> {
    if let Some(letter) = letter(code) {
        return Some(if shift {
            letter.to_ascii_uppercase()
        } else {
            letter
        });
    }

    let (plain, shifted) = match code {
        2 => ('1', '!'),
        3 => ('2', '@'),
        4 => ('3', '#'),
        5 => ('4', '$'),
        6 => ('5', '%'),
        7 => ('6', '^'),
        8 => ('7', '&'),
        9 => ('8', '*'),
        10 => ('9', '('),
        11 => ('0', ')'),
        12 => ('-', '_'),
        13 => ('=', '+'),
        26 => ('[', '{'),
        27 => (']', '}'),
        39 => (';', ':'),
        40 => ('\'', '"'),
        41 => ('`', '~'),
        43 => ('\\', '|'),
        51 => (',', '<'),
        52 => ('.', '>'),
        53 => ('/', '?'),
        _ => return None,
    };
    Some(if shift { shifted } else { plain })
}
