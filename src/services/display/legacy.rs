//! Minimal legacy KMS backend (M0).
//!
//! Opens the DRM primary node, picks a connected connector, creates a dumb
//! buffer and drives the CRTC directly. This is the first rung of the display
//! stack; the GBM/EGL renderer will be layered on top of the same device.

use std::fs::{File, OpenOptions};
use std::io;
use std::os::unix::io::{AsFd, BorrowedFd, OwnedFd};
use std::path::PathBuf;

use anyhow::{Context, Result, anyhow};
use drm::Device as DrmDevice;
use drm::buffer::{Buffer, DrmFourcc};
use drm::control::Device as ControlDevice;
use drm::control::{ClipRect, Mode, connector, crtc, dumbbuffer::DumbBuffer, framebuffer};

/// Thin wrapper over the DRM device node.
pub struct Card(File);

impl AsFd for Card {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.0.as_fd()
    }
}

impl DrmDevice for Card {}
impl ControlDevice for Card {}

impl Card {
    fn open(path: &str) -> io::Result<Self> {
        let file = OpenOptions::new().read(true).write(true).open(path)?;
        Ok(Card(file))
    }

    /// Wrap an fd handed over by logind (already authorised, master included).
    fn from_fd(fd: OwnedFd) -> Self {
        Self(File::from(fd))
    }
}

pub struct KmsDisplay {
    card: Card,
    crtc: crtc::Handle,
    connector: connector::Handle,
    mode: Mode,
    buffer: DumbBuffer,
    fb: framebuffer::Handle,
    connector_name: String,
    width: u32,
    height: u32,
    pitch: u32,
    /// Follow the connector's preferred mode when a remote viewer asks the
    /// host for a new desktop size (e.g. VNC window resize). Disabled when
    /// `--mode` pinned a specific resolution.
    follow_preferred: bool,
    status_path: Option<PathBuf>,
    /// Persistent mapping of the dumb buffer. Re-mapping every frame costs an
    /// ioctl + mmap/munmap pair and shows up clearly in software rendering.
    map_ptr: *mut u8,
    map_len: usize,
}

impl KmsDisplay {
    pub fn open(card_path: &str, mode: Option<(u32, u32)>) -> Result<Self> {
        let card = Card::open(card_path)
            .with_context(|| format!("open DRM device {card_path} (need video group or root)"))?;

        // Best effort: if another process already owns master, the modeset
        // below will fail with a clear error.
        if let Err(err) = card.acquire_master_lock() {
            eprintln!("[kms] acquire_master_lock: {err}");
        }

        Self::setup(card, mode)
    }

    /// Build on a fd received from logind through `Session.TakeDevice`.
    /// Logind grants DRM master itself while the session holds control.
    pub fn from_fd(fd: OwnedFd, mode: Option<(u32, u32)>) -> Result<Self> {
        Self::setup(Card::from_fd(fd), mode)
    }

    fn setup(card: Card, mode_hint: Option<(u32, u32)>) -> Result<Self> {
        let resources = card.resource_handles().context("read DRM resources")?;

        let mut selected: Option<(connector::Info, Mode)> = None;
        let mut fallback: Option<(connector::Info, Mode)> = None;
        for handle in resources.connectors() {
            let info = match card.get_connector(*handle, true) {
                Ok(info) => info,
                Err(err) => {
                    eprintln!("[kms] connector {handle:?}: {err}");
                    continue;
                }
            };
            if info.state() != connector::State::Connected {
                continue;
            }
            let Some(first) = info.modes().first().copied() else {
                continue;
            };
            if let Some((w, h)) = mode_hint {
                if let Some(found) = info
                    .modes()
                    .iter()
                    .copied()
                    .find(|mode| mode.size() == (w as u16, h as u16))
                {
                    selected = Some((info, found));
                    break;
                }
                if fallback.is_none() {
                    fallback = Some((info, first));
                }
            } else {
                selected = Some((info, first));
                break;
            }
        }

        let (conn, mode) = selected
            .or(fallback)
            .ok_or_else(|| anyhow!("no connected connector with modes"))?;
        if let Some((w, h)) = mode_hint {
            let (actual_w, actual_h) = mode.size();
            if (actual_w as u32, actual_h as u32) != (w, h) {
                eprintln!("[kms] requested mode {w}x{h} unavailable; using {actual_w}x{actual_h}");
            }
        }
        let crtc_handle = *resources
            .crtcs()
            .first()
            .ok_or_else(|| anyhow!("no CRTC available"))?;

        let connector_name = format!("{}-{}", conn.interface().as_str(), conn.interface_id());
        let (width, height) = mode.size();
        let (width, height) = (width as u32, height as u32);

        let mut buffer = card
            .create_dumb_buffer((width, height), DrmFourcc::Xrgb8888, 32)
            .context("create dumb buffer")?;
        let fb = card
            .add_framebuffer(&buffer, 24, 32)
            .context("add framebuffer")?;
        let pitch = buffer.pitch();
        let (map_ptr, map_len) = map_persistent(&card, &mut buffer)?;

        card.set_crtc(crtc_handle, Some(fb), (0, 0), &[conn.handle()], Some(mode))
            .context("set CRTC (need DRM master / root)")?;

        let status_path = find_connector_status(&connector_name);
        Ok(Self {
            card,
            crtc: crtc_handle,
            connector: conn.handle(),
            mode,
            buffer,
            fb,
            connector_name,
            width,
            height,
            pitch,
            follow_preferred: mode_hint.is_none(),
            status_path,
            map_ptr,
            map_len,
        })
    }

    /// Re-probe the connector and switch to its new preferred mode when the
    /// host (for example QEMU's VNC server) forwarded a desktop resize request.
    /// Returns the new `(width, height)` when a modeset was applied.
    pub fn poll_mode(&mut self) -> Option<(u32, u32)> {
        if !self.follow_preferred {
            return None;
        }
        let _ = &self.status_path;
        let info = match self.card.get_connector(self.connector, true) {
            Ok(info) => info,
            Err(err) => {
                eprintln!("[kms] connector probe failed: {err}");
                return None;
            }
        };
        let preferred = info.modes().first().copied()?;
        let (w, h) = preferred.size();
        let (w, h) = (w as u32, h as u32);
        if (w, h) == (self.width, self.height) || w < 320 || h < 240 {
            return None;
        }

        let mut buffer = match self
            .card
            .create_dumb_buffer((w, h), DrmFourcc::Xrgb8888, 32)
        {
            Ok(buffer) => buffer,
            Err(err) => {
                eprintln!("[kms] resize to {w}x{h}: create buffer failed: {err}");
                return None;
            }
        };
        let fb = match self.card.add_framebuffer(&buffer, 24, 32) {
            Ok(fb) => fb,
            Err(err) => {
                eprintln!("[kms] resize to {w}x{h}: add framebuffer failed: {err}");
                let _ = self.card.destroy_dumb_buffer(buffer);
                return None;
            }
        };
        let (map_ptr, map_len) = match map_persistent(&self.card, &mut buffer) {
            Ok(mapped) => mapped,
            Err(err) => {
                eprintln!("[kms] resize to {w}x{h}: map buffer failed: {err:#}");
                let _ = self.card.destroy_framebuffer(fb);
                let _ = self.card.destroy_dumb_buffer(buffer);
                return None;
            }
        };
        if let Err(err) = self.card.set_crtc(
            self.crtc,
            Some(fb),
            (0, 0),
            &[self.connector],
            Some(preferred),
        ) {
            eprintln!("[kms] resize to {w}x{h} failed: {err}");
            unsafe {
                libc::munmap(map_ptr as *mut libc::c_void, map_len);
            }
            let _ = self.card.destroy_framebuffer(fb);
            let _ = self.card.destroy_dumb_buffer(buffer);
            return None;
        }

        let old_fb = std::mem::replace(&mut self.fb, fb);
        let old_buffer = std::mem::replace(&mut self.buffer, buffer);
        if !self.map_ptr.is_null() {
            unsafe {
                libc::munmap(self.map_ptr as *mut libc::c_void, self.map_len);
            }
        }
        self.map_ptr = map_ptr;
        self.map_len = map_len;
        let _ = self.card.destroy_framebuffer(old_fb);
        let _ = self.card.destroy_dumb_buffer(old_buffer);
        self.mode = preferred;
        self.width = w;
        self.height = h;
        self.pitch = self.buffer.pitch();
        println!(
            "[kms] resized to {w}x{h} pitch={} connector={}",
            self.pitch, self.connector_name
        );
        Some((w, h))
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    pub fn pitch(&self) -> u32 {
        self.pitch
    }

    pub fn connector_name(&self) -> &str {
        &self.connector_name
    }

    /// Copy an ARGB frame into the mapped dumb buffer. The CRTC scans this
    /// memory continuously, so no per-frame modeset ioctl is needed; modesets
    /// only happen on startup, resume and dynamic resolution changes.
    pub fn present_argb(&mut self, pixels: &[u32]) -> Result<()> {
        let width = self.width as usize;
        let height = self.height as usize;
        let pitch = self.pitch as usize;

        if pixels.len() < width * height {
            return Err(anyhow!("frame buffer is smaller than the mode"));
        }
        if self.map_ptr.is_null() || self.map_len < pitch * height {
            return Err(anyhow!("dumb buffer mapping is unavailable"));
        }

        let bytes = unsafe { std::slice::from_raw_parts_mut(self.map_ptr, self.map_len) };
        let row_bytes = width * 4;
        // Frames are already packed as 0xAARRGGBB in native byte order;
        // XRGB8888 ignores the top byte, so a plain byte copy is exact and
        // far cheaper than a per-pixel mask loop on full-HD frames.
        let src_bytes =
            unsafe { std::slice::from_raw_parts(pixels.as_ptr() as *const u8, row_bytes * height) };
        if pitch == row_bytes {
            bytes[..row_bytes * height].copy_from_slice(src_bytes);
        } else {
            for y in 0..height {
                bytes[y * pitch..y * pitch + row_bytes]
                    .copy_from_slice(&src_bytes[y * row_bytes..(y + 1) * row_bytes]);
            }
        }
        let clip = ClipRect::new(0, 0, width as u16, height as u16);
        let _ = self.card.dirty_framebuffer(self.fb, &[clip]);
        Ok(())
    }
    /// Release DRM master before switching away from our VT.
    pub fn suspend(&mut self) {
        let _ = self.card.release_master_lock();
    }

    /// Re-acquire master and restore the modeset when our VT becomes active.
    pub fn resume(&mut self) -> Result<()> {
        self.card
            .acquire_master_lock()
            .context("re-acquire DRM master")?;
        self.card
            .set_crtc(
                self.crtc,
                Some(self.fb),
                (0, 0),
                &[self.connector],
                Some(self.mode),
            )
            .context("restore CRTC after VT switch")?;
        Ok(())
    }
}

impl Drop for KmsDisplay {
    fn drop(&mut self) {
        if !self.map_ptr.is_null() {
            unsafe {
                libc::munmap(self.map_ptr as *mut libc::c_void, self.map_len);
            }
        }
        let _ = self.card.destroy_framebuffer(self.fb);
        let _ = self.card.destroy_dumb_buffer(self.buffer);
        let _ = self.card.release_master_lock();
    }
}

/// Maps the dumb buffer once and leaks the slice wrapper; callers unmap via
/// `libc::munmap` when the buffer is replaced or dropped.
fn map_persistent(card: &Card, buffer: &mut DumbBuffer) -> Result<(*mut u8, usize)> {
    let mut mapping = card.map_dumb_buffer(buffer).context("map dumb buffer")?;
    let slice = mapping.as_mut();
    let ptr = slice.as_mut_ptr();
    let len = slice.len();
    std::mem::forget(mapping);
    Ok((ptr, len))
}

/// Locates `/sys/class/drm/<card>-<connector>/status` so the connector can be
/// force-probed through sysfs when the host requests a new desktop size.
fn find_connector_status(connector_name: &str) -> Option<PathBuf> {
    let suffix = format!("-{connector_name}");
    for entry in std::fs::read_dir("/sys/class/drm").ok()?.flatten() {
        let name = entry.file_name();
        if !name.to_string_lossy().ends_with(&suffix) {
            continue;
        }
        let path = entry.path().join("status");
        if path.exists() {
            return Some(path);
        }
    }
    None
}
