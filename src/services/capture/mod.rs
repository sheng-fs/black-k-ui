//! Frame capture: PNG screenshots and ffmpeg-backed video recording.
//!
//! Both consume the same ARGB frame slice that the display presents, so the
//! HUD and application windows are captured exactly as composited.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::thread::JoinHandle;
use std::time::Instant;

use anyhow::{Context, Result, anyhow, bail};

/// `YYYYMMDD-HHMMSS` local timestamp used for generated file names.
pub fn timestamp() -> String {
    unsafe {
        let now = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&now, &mut tm);
        format!(
            "{:04}{:02}{:02}-{:02}{:02}{:02}",
            tm.tm_year + 1900,
            tm.tm_mon + 1,
            tm.tm_mday,
            tm.tm_hour,
            tm.tm_min,
            tm.tm_sec
        )
    }
}

/// Saves an ARGB frame (the layout used by `KmsDisplay::present_argb`) as PNG.
pub fn save_png(path: &Path, width: u32, height: u32, pixels: &[u32]) -> Result<()> {
    let count = (width as usize) * (height as usize);
    if pixels.len() < count {
        bail!("frame smaller than {width}x{height}");
    }
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        let _ = std::fs::create_dir_all(parent);
    }
    let file = std::fs::File::create(path).with_context(|| format!("create {}", path.display()))?;
    let mut encoder = png::Encoder::new(std::io::BufWriter::new(file), width, height);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header()?;
    let mut rgb = Vec::with_capacity(count * 3);
    for pixel in &pixels[..count] {
        rgb.push(((pixel >> 16) & 0xff) as u8);
        rgb.push(((pixel >> 8) & 0xff) as u8);
        rgb.push((pixel & 0xff) as u8);
    }
    writer.write_image_data(&rgb)?;
    Ok(())
}

/// Saves a cropped rectangle of an ARGB frame as PNG.
#[allow(clippy::too_many_arguments)]
pub fn save_png_region(
    path: &Path,
    width: u32,
    height: u32,
    pixels: &[u32],
    x: u32,
    y: u32,
    crop_width: u32,
    crop_height: u32,
) -> Result<()> {
    if width == 0 || height == 0 || pixels.len() < (width as usize) * (height as usize) {
        bail!("frame smaller than {width}x{height}");
    }
    let x = x.min(width.saturating_sub(1));
    let y = y.min(height.saturating_sub(1));
    let crop_width = crop_width.min(width - x).max(1);
    let crop_height = crop_height.min(height - y).max(1);
    let mut cropped = Vec::with_capacity((crop_width * crop_height) as usize);
    for row in 0..crop_height {
        let start = ((y + row) * width + x) as usize;
        cropped.extend_from_slice(&pixels[start..start + crop_width as usize]);
    }
    save_png(path, crop_width, crop_height, &cropped)
}

/// `~/Pictures/blackk-ui-<stamp>.png`, falling back to the home directory.
pub fn default_screenshot_path() -> PathBuf {
    let home = std::env::var("HOME").unwrap_or_else(|_| String::from("/tmp"));
    let pictures = PathBuf::from(&home).join("Pictures");
    let dir = if pictures.is_dir() {
        pictures
    } else {
        PathBuf::from(home)
    };
    dir.join(format!("blackk-ui-{}.png", timestamp()))
}

/// `~/Videos/blackk-ui-<stamp>.mp4`, falling back to the home directory.
pub fn default_recording_path() -> PathBuf {
    let home = std::env::var("HOME").unwrap_or_else(|_| String::from("/tmp"));
    let videos = PathBuf::from(&home).join("Videos");
    let dir = if videos.is_dir() {
        videos
    } else {
        PathBuf::from(home)
    };
    dir.join(format!("blackk-ui-{}.mp4", timestamp()))
}

/// Live ffmpeg recorder fed with raw BGRA frames over stdin.
pub struct Recorder {
    path: PathBuf,
    width: u32,
    height: u32,
    fps: u32,
    child: Child,
    tx: Option<SyncSender<Vec<u8>>>,
    writer: Option<JoinHandle<()>>,
    last_at: Option<Instant>,
    frames: u64,
    dropped: u64,
}

impl Recorder {
    pub fn start(path: &Path, width: u32, height: u32, fps: u32) -> Result<Self> {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            let _ = std::fs::create_dir_all(parent);
        }
        let fps = fps.clamp(5, 120);
        let size = format!("{width}x{height}");
        let rate = fps.to_string();
        let mut child = Command::new("ffmpeg")
            .args([
                "-y",
                "-loglevel",
                "error",
                "-f",
                "rawvideo",
                "-pix_fmt",
                "bgra",
                "-s",
                &size,
                "-r",
                &rate,
                "-i",
                "-",
                "-c:v",
                "libx264",
                "-preset",
                "veryfast",
                "-crf",
                "20",
                "-pix_fmt",
                "yuv420p",
                "-movflags",
                "+faststart",
            ])
            .arg(path)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::inherit())
            .spawn()
            .with_context(|| "spawn ffmpeg (install ffmpeg to record video)")?;
        let mut stdin = child
            .stdin
            .take()
            .ok_or_else(|| anyhow!("ffmpeg stdin unavailable"))?;
        let (tx, rx): (SyncSender<Vec<u8>>, Receiver<Vec<u8>>) = mpsc::sync_channel(2);
        let writer = std::thread::spawn(move || {
            while let Ok(frame) = rx.recv() {
                if stdin.write_all(&frame).is_err() {
                    break;
                }
            }
            let _ = stdin.flush();
        });
        Ok(Self {
            path: path.to_path_buf(),
            width,
            height,
            fps,
            child,
            tx: Some(tx),
            writer: Some(writer),
            last_at: None,
            frames: 0,
            dropped: 0,
        })
    }

    pub fn frames(&self) -> u64 {
        self.frames
    }

    pub fn dropped(&self) -> u64 {
        self.dropped
    }

    /// Offers a frame; frames arriving faster than `fps` (or while ffmpeg is
    /// behind) are skipped instead of slowing the UI down.
    pub fn push(&mut self, pixels: &[u32]) {
        let now = Instant::now();
        if let Some(last) = self.last_at
            && now.duration_since(last).as_secs_f32() < 1.0 / self.fps as f32
        {
            return;
        }
        self.last_at = Some(now);
        if pixels.len() < (self.width * self.height) as usize {
            return;
        }
        let Some(tx) = &self.tx else {
            return;
        };
        // The frame layout is already BGRA in memory (little-endian ARGB).
        let bytes =
            unsafe { std::slice::from_raw_parts(pixels.as_ptr() as *const u8, pixels.len() * 4) };
        match tx.try_send(bytes.to_vec()) {
            Ok(()) => self.frames += 1,
            Err(_) => self.dropped += 1,
        }
    }

    /// Closes ffmpeg's stdin, waits for it to finish and returns the file path.
    pub fn stop(mut self) -> Result<PathBuf> {
        self.finish()?;
        Ok(self.path.clone())
    }

    fn finish(&mut self) -> Result<()> {
        self.tx = None;
        if let Some(writer) = self.writer.take() {
            let _ = writer.join();
        }
        let status = self.child.wait()?;
        if !status.success() {
            bail!("ffmpeg exited with {status}");
        }
        Ok(())
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        if self.tx.is_some() || self.writer.is_some() {
            let _ = self.finish();
        }
    }
}
