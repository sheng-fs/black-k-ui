//! Mirrors the finished HUD frame into an Xvfb display so OBS Studio can
//! capture the desktop with its standard "Display Capture (XSHM)" source.
//!
//! The HUD renders straight to KMS; Xwayland (:0) is rootless and only holds
//! individual client windows, so an X11 screen grab on :0 is black. A private
//! Xvfb display receives every composited frame through MIT-SHM and shows up
//! to OBS as a normal X server (usually `:1`, see `/tmp/blackk-mirror-display`).

use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use x11rb::connection::Connection;
use x11rb::protocol::shm;
use x11rb::protocol::xproto::{self, CreateGCAux, CreateWindowAux, WindowClass};
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

const DISPLAY_FILE: &str = "/tmp/blackk-mirror-display";
const PID_FILE: &str = "/tmp/blackk-mirror.pid";
const LOG_FILE: &str = "/tmp/blackk-mirror.log";

struct SharedMem {
    shmid: i32,
    ptr: *mut u8,
    size: usize,
}

impl SharedMem {
    fn new(size: usize) -> Option<Self> {
        let shmid = unsafe { libc::shmget(libc::IPC_PRIVATE, size, libc::IPC_CREAT | 0o600) };
        if shmid < 0 {
            eprintln!(
                "[mirror] shmget failed: {}",
                std::io::Error::last_os_error()
            );
            return None;
        }
        let ptr = unsafe { libc::shmat(shmid, std::ptr::null(), 0) };
        if ptr as isize == -1 {
            eprintln!("[mirror] shmat failed: {}", std::io::Error::last_os_error());
            unsafe {
                libc::shmctl(shmid, libc::IPC_RMID, std::ptr::null_mut());
            }
            return None;
        }
        Some(Self {
            shmid,
            ptr: ptr as *mut u8,
            size,
        })
    }
}

impl Drop for SharedMem {
    fn drop(&mut self) {
        unsafe {
            libc::shmdt(self.ptr as *const libc::c_void);
            libc::shmctl(self.shmid, libc::IPC_RMID, std::ptr::null_mut());
        }
    }
}

pub struct Mirror {
    child: Child,
    display: String,
    width: u16,
    height: u16,
    depth: u8,
    connection: RustConnection,
    window: xproto::Window,
    gc: xproto::Gcontext,
    segment: shm::Seg,
    shm: SharedMem,
    last_push: Option<Instant>,
    failed: bool,
}

impl Mirror {
    /// Starts a private Xvfb display and mirrors frames into a full-screen
    /// window. Returns `None` when Xvfb or MIT-SHM is unavailable.
    pub fn start(width: u16, height: u16) -> Option<Self> {
        if width == 0 || height == 0 {
            return None;
        }
        cleanup_previous();
        let display = pick_display()?;
        let geometry = format!("{width}x{height}x24");
        let stderr = std::fs::File::create(LOG_FILE)
            .map(Stdio::from)
            .unwrap_or_else(|_| Stdio::null());
        let mut child = match Command::new("Xvfb")
            .args([
                &display,
                "-screen",
                "0",
                &geometry,
                "-ac",
                "-nolisten",
                "tcp",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(stderr)
            .spawn()
        {
            Ok(child) => child,
            Err(err) => {
                eprintln!("[mirror] failed to start Xvfb: {err}");
                return None;
            }
        };
        if !wait_ready(&display, &mut child) {
            eprintln!("[mirror] Xvfb {display} did not become ready");
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        match Self::connect(child, &display, width, height) {
            Ok(mirror) => {
                let _ = std::fs::write(DISPLAY_FILE, &mirror.display);
                let _ = std::fs::write(PID_FILE, mirror.child.id().to_string());
                println!(
                    "[mirror] Xvfb {} ready {}x{} (OBS: Display Capture XSHM -> X Server {})",
                    mirror.display, width, height, mirror.display
                );
                Some(mirror)
            }
            Err(err) => {
                eprintln!("[mirror] X11 setup failed: {err:#}");
                None
            }
        }
    }

    fn connect(child: Child, display: &str, width: u16, height: u16) -> anyhow::Result<Self> {
        let (connection, screen_num) = RustConnection::connect(Some(display))?;
        let screen = &connection.setup().roots[screen_num];
        let root = screen.root;
        let depth = screen.root_depth;
        // Verify MIT-SHM is present before allocating client shared memory.
        shm::query_version(&connection)?.reply()?;

        let size = width as usize * height as usize * 4;
        let shm =
            SharedMem::new(size).ok_or_else(|| anyhow::anyhow!("cannot allocate shared memory"))?;
        let segment = connection.generate_id()?;
        shm::attach(&connection, segment, shm.shmid as u32, false)?.check()?;
        let window = connection.generate_id()?;
        let aux = CreateWindowAux::new()
            .override_redirect(1)
            .background_pixel(0);
        xproto::create_window(
            &connection,
            depth,
            window,
            root,
            0,
            0,
            width,
            height,
            0,
            WindowClass::INPUT_OUTPUT,
            0,
            &aux,
        )?
        .check()?;
        let gc = connection.generate_id()?;
        xproto::create_gc(&connection, gc, window, &CreateGCAux::new())?.check()?;
        xproto::map_window(&connection, window)?.check()?;
        connection.sync()?;

        Ok(Self {
            child,
            display: display.to_string(),
            width,
            height,
            depth,
            connection,
            window,
            gc,
            segment,
            shm,
            last_push: None,
            failed: false,
        })
    }

    /// Copies a finished ARGB/XRGB frame into the mirrored X11 window.
    pub fn push(&mut self, frame: &[u32]) {
        if self.failed || frame.len() * 4 != self.shm.size {
            return;
        }
        if self
            .last_push
            .is_some_and(|at| at.elapsed() < Duration::from_millis(15))
        {
            return;
        }
        let bytes =
            unsafe { std::slice::from_raw_parts(frame.as_ptr() as *const u8, frame.len() * 4) };
        let current = unsafe { std::slice::from_raw_parts(self.shm.ptr, self.shm.size) };
        if current == bytes {
            return;
        }
        unsafe {
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), self.shm.ptr, bytes.len());
        }
        self.last_push = Some(Instant::now());
        let result: anyhow::Result<()> = (|| {
            shm::put_image(
                &self.connection,
                self.window,
                self.gc,
                self.width,
                self.height,
                0,
                0,
                self.width,
                self.height,
                0,
                0,
                self.depth,
                2, // ZPixmap
                false,
                self.segment,
                0,
            )?
            .check()?;
            self.connection.sync()?;
            Ok(())
        })();
        if let Err(err) = result {
            eprintln!("[mirror] frame update failed: {err}");
            self.failed = true;
        }
    }
}

impl Drop for Mirror {
    fn drop(&mut self) {
        let _ = self.connection.sync();
        if !self.failed
            && let Ok(cookie) = shm::detach(&self.connection, self.segment)
        {
            let _ = cookie.check();
            let _ = self.connection.sync();
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_file(DISPLAY_FILE);
        let _ = std::fs::remove_file(PID_FILE);
    }
}

fn pick_display() -> Option<String> {
    for number in 1..=9 {
        let socket = format!("/tmp/.X11-unix/X{number}");
        let lock = format!("/tmp/.X{number}-lock");
        if let Ok(text) = std::fs::read_to_string(&lock) {
            let alive = text
                .trim()
                .parse::<i32>()
                .ok()
                .filter(|pid| *pid > 1)
                .is_some_and(|pid| Path::new(&format!("/proc/{pid}")).exists());
            if alive {
                continue;
            }
            // Lock left behind by a dead X server (for example an earlier
            // Xvfb that failed to start): reclaim the display number.
            let _ = std::fs::remove_file(&lock);
            let _ = std::fs::remove_file(&socket);
            return Some(format!(":{number}"));
        }
        if Path::new(&socket).exists() {
            if UnixStream::connect(&socket).is_ok() {
                continue;
            }
            let _ = std::fs::remove_file(&socket);
        }
        return Some(format!(":{number}"));
    }
    eprintln!("[mirror] no free X display number for Xvfb");
    None
}

fn wait_ready(display: &str, child: &mut Child) -> bool {
    let number = display.trim_start_matches(':');
    let socket = format!("/tmp/.X11-unix/X{number}");
    let deadline = Instant::now() + Duration::from_secs(4);
    while Instant::now() < deadline {
        if child.try_wait().ok().flatten().is_some() {
            log_tail();
            return false;
        }
        if Path::new(&socket).exists() {
            unsafe {
                let path = std::ffi::CString::new(socket.as_str()).ok();
                if let Some(path) = path {
                    libc::chmod(path.as_ptr(), 0o777);
                }
            }
            if UnixStream::connect(&socket).is_ok() {
                return true;
            }
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    log_tail();
    false
}

fn log_tail() {
    if let Ok(text) = std::fs::read_to_string(LOG_FILE) {
        let trimmed = text.trim();
        if !trimmed.is_empty() {
            eprintln!("[mirror] Xvfb log: {trimmed}");
        }
    }
}

/// Stops an Xvfb left behind by a previous HUD process (e.g. SIGKILL).
fn cleanup_previous() {
    let old_display = std::fs::read_to_string(DISPLAY_FILE)
        .ok()
        .map(|value| value.trim().to_string());
    let mut killed = false;
    if let Ok(text) = std::fs::read_to_string(PID_FILE)
        && let Ok(pid) = text.trim().parse::<i32>()
        && pid > 1
    {
        let comm = std::fs::read_to_string(format!("/proc/{pid}/comm")).unwrap_or_default();
        if comm.trim() == "Xvfb" {
            unsafe {
                libc::kill(pid, libc::SIGTERM);
            }
            for _ in 0..20 {
                if !Path::new(&format!("/proc/{pid}")).exists() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            if Path::new(&format!("/proc/{pid}")).exists() {
                unsafe {
                    libc::kill(pid, libc::SIGKILL);
                }
            }
            killed = true;
        }
    }
    if killed && let Some(number) = old_display.as_deref().and_then(|d| d.strip_prefix(':')) {
        // Xvfb normally cleans these up, but a killed instance can leave
        // stale socket/lock files that would push the next HUD onto :2.
        let _ = std::fs::remove_file(format!("/tmp/.X11-unix/X{number}"));
        let _ = std::fs::remove_file(format!("/tmp/.X{number}-lock"));
    }
    let _ = std::fs::remove_file(PID_FILE);
    let _ = std::fs::remove_file(DISPLAY_FILE);
}
