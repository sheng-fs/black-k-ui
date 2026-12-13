//! Minimal legacy KMS backend (M0).
//!
//! Opens the DRM primary node, picks a connected connector, creates a dumb
//! buffer and drives the CRTC directly. This is the first rung of the display
//! stack; the GBM/EGL renderer will be layered on top of the same device.

use std::fs::{File, OpenOptions};
use std::io;
use std::os::unix::io::{AsFd, BorrowedFd, OwnedFd};

use anyhow::{Context, Result, anyhow};
use drm::Device as DrmDevice;
use drm::buffer::{Buffer, DrmFourcc};
use drm::control::Device as ControlDevice;
use drm::control::{Mode, connector, crtc, dumbbuffer::DumbBuffer, framebuffer};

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
}

impl KmsDisplay {
    pub fn open(card_path: &str) -> Result<Self> {
        let card = Card::open(card_path)
            .with_context(|| format!("open DRM device {card_path} (need video group or root)"))?;

        // Best effort: if another process already owns master, the modeset
        // below will fail with a clear error.
        if let Err(err) = card.acquire_master_lock() {
            eprintln!("[kms] acquire_master_lock: {err}");
        }

        Self::setup(card)
    }

    /// Build on a fd received from logind through `Session.TakeDevice`.
    /// Logind grants DRM master itself while the session holds control.
    pub fn from_fd(fd: OwnedFd) -> Result<Self> {
        Self::setup(Card::from_fd(fd))
    }

    fn setup(card: Card) -> Result<Self> {
        let resources = card.resource_handles().context("read DRM resources")?;

        let mut selected: Option<(connector::Info, Mode)> = None;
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
            let mode = match info.modes().first() {
                Some(mode) => *mode,
                None => continue,
            };
            selected = Some((info, mode));
            break;
        }

        let (conn, mode) = selected.ok_or_else(|| anyhow!("no connected connector with modes"))?;
        let crtc_handle = *resources
            .crtcs()
            .first()
            .ok_or_else(|| anyhow!("no CRTC available"))?;

        let connector_name = format!("{}-{}", conn.interface().as_str(), conn.interface_id());
        let (width, height) = mode.size();
        let (width, height) = (width as u32, height as u32);

        let buffer = card
            .create_dumb_buffer((width, height), DrmFourcc::Xrgb8888, 32)
            .context("create dumb buffer")?;
        let fb = card
            .add_framebuffer(&buffer, 24, 32)
            .context("add framebuffer")?;
        let pitch = buffer.pitch();

        card.set_crtc(crtc_handle, Some(fb), (0, 0), &[conn.handle()], Some(mode))
            .context("set CRTC (need DRM master / root)")?;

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
        })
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

    /// Copy an ARGB frame into the dumb buffer and push it to the CRTC.
    pub fn present_argb(&mut self, pixels: &[u32]) -> Result<()> {
        let width = self.width as usize;
        let height = self.height as usize;
        let pitch = self.pitch as usize;

        if pixels.len() < width * height {
            return Err(anyhow!("frame buffer is smaller than the mode"));
        }

        {
            let mut mapping = self
                .card
                .map_dumb_buffer(&mut self.buffer)
                .context("map dumb buffer")?;
            let bytes = mapping.as_mut();

            for y in 0..height {
                let row = &mut bytes[y * pitch..y * pitch + width * 4];
                let src = &pixels[y * width..(y + 1) * width];
                // XRGB8888 little-endian: the numeric value of the four
                // destination bytes equals the ARGB pixel with alpha cleared,
                // so a masked u32 copy replaces the per-byte swizzle.
                let (_, dst, _) = unsafe { row.align_to_mut::<u32>() };
                if dst.len() >= src.len() {
                    for (out, pixel) in dst.iter_mut().zip(src) {
                        *out = *pixel & 0x00ff_ffff;
                    }
                } else {
                    for (x, pixel) in src.iter().enumerate() {
                        let i = x * 4;
                        row[i] = (*pixel & 0xff) as u8;
                        row[i + 1] = ((*pixel >> 8) & 0xff) as u8;
                        row[i + 2] = ((*pixel >> 16) & 0xff) as u8;
                        row[i + 3] = 0;
                    }
                }
            }
        }

        self.card
            .set_crtc(
                self.crtc,
                Some(self.fb),
                (0, 0),
                &[self.connector],
                Some(self.mode),
            )
            .context("present frame")?;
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
        let _ = self.card.destroy_framebuffer(self.fb);
        let _ = self.card.destroy_dumb_buffer(self.buffer);
        let _ = self.card.release_master_lock();
    }
}
