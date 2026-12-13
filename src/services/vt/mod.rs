//! Virtual terminal control.
//!
//! The compositor has to silence the kernel console before taking over the
//! display, and restore it when it exits. Only the kernel VT mode ioctls are
//! needed for M0; VT switching (VT_ACTIVATE) follows in M6.

use std::fs::{File, OpenOptions};
use std::io;
use std::os::unix::io::AsRawFd;

use anyhow::{Context, Result};

const KDGETMODE: libc::c_ulong = 0x4B3B;
const KDSETMODE: libc::c_ulong = 0x4B3A;
const VT_ACTIVATE: libc::c_ulong = 0x5606;
const VT_GETSTATE: libc::c_ulong = 0x5603;

const KD_GRAPHICS: libc::c_int = 0x01;
const KD_TEXT: libc::c_int = 0x00;

/// Owns a VT and keeps it in `KD_GRAPHICS` until dropped.
pub struct VtGuard {
    fd: File,
    saved_mode: libc::c_int,
}

impl VtGuard {
    pub fn new(path: &str) -> Result<Self> {
        let (fd, readable) = match OpenOptions::new().read(true).write(true).open(path) {
            Ok(file) => (file, true),
            Err(err) if err.kind() == io::ErrorKind::PermissionDenied => (
                OpenOptions::new()
                    .write(true)
                    .open(path)
                    .with_context(|| format!("open {path} (write-only)"))?,
                false,
            ),
            Err(err) => return Err(err).with_context(|| format!("open {path}")),
        };

        let mut mode: libc::c_int = KD_TEXT;
        if readable {
            let rc = unsafe { libc::ioctl(fd.as_raw_fd(), KDGETMODE, &mut mode) };
            if rc < 0 {
                return Err(io::Error::last_os_error()).context("KDGETMODE");
            }
        }

        let rc = unsafe { libc::ioctl(fd.as_raw_fd(), KDSETMODE, KD_GRAPHICS) };
        if rc < 0 {
            return Err(io::Error::last_os_error()).context("KDSETMODE(KD_GRAPHICS)");
        }

        Ok(Self {
            fd,
            saved_mode: mode,
        })
    }

    /// Toggle between graphics and text mode for the owned VT.
    pub fn set_graphics(&self, enabled: bool) {
        unsafe {
            libc::ioctl(
                self.fd.as_raw_fd(),
                KDSETMODE,
                if enabled { KD_GRAPHICS } else { KD_TEXT },
            );
        }
    }
}

impl Drop for VtGuard {
    fn drop(&mut self) {
        unsafe {
            libc::ioctl(self.fd.as_raw_fd(), KDSETMODE, self.saved_mode);
        }
    }
}

#[repr(C)]
struct VtStat {
    active: u16,
    _signal: u16,
    _state: u16,
}

/// Switches the active virtual terminal (requires root or seat control).
pub struct VtController {
    fd: File,
}

impl VtController {
    pub fn new() -> Result<Self> {
        // Write-only is enough for VT ioctls and works for the `tty` group,
        // which holds write (not read) permission on /dev/tty0.
        let fd = match OpenOptions::new().read(true).write(true).open("/dev/tty0") {
            Ok(file) => file,
            Err(_) => OpenOptions::new()
                .write(true)
                .open("/dev/tty0")
                .context("open /dev/tty0")?,
        };
        Ok(Self { fd })
    }

    pub fn activate(&self, index: u32) {
        unsafe {
            libc::ioctl(self.fd.as_raw_fd(), VT_ACTIVATE, index as libc::c_int);
        }
    }

    pub fn current(&self) -> u32 {
        let mut stat = VtStat {
            active: 0,
            _signal: 0,
            _state: 0,
        };
        let rc = unsafe { libc::ioctl(self.fd.as_raw_fd(), VT_GETSTATE, &mut stat) };
        if rc < 0 { 0 } else { stat.active as u32 }
    }
}
