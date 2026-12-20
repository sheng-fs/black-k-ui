use std::path::{Path, PathBuf};

use egui::{Align2, Color32, FontId, Painter, Rect, Stroke, StrokeKind, pos2, vec2};

use crate::app::theme::THEME;
use crate::ui::components::panel::{clamp_text, panel};

pub struct FileEntry {
    pub name: String,
    pub is_dir: bool,
    pub path: PathBuf,
}

/// Home directory of the active session (`$HOME` first, then `/home/<user>`).
pub fn home_dir() -> PathBuf {
    if let Ok(home) = std::env::var("HOME") {
        let path = PathBuf::from(&home);
        if !home.is_empty() && path.is_dir() {
            return path;
        }
    }
    if let Ok(entries) = std::fs::read_dir("/home")
        && let Some(first) = entries.flatten().find(|entry| entry.path().is_dir())
    {
        return first.path();
    }
    PathBuf::from("/")
}

pub fn scan(dir: &Path, limit: usize) -> Vec<FileEntry> {
    let mut entries = Vec::new();
    if let Ok(read) = std::fs::read_dir(dir) {
        for entry in read.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            let meta = entry.metadata().ok();
            entries.push(FileEntry {
                name,
                is_dir: meta.map(|m| m.is_dir()).unwrap_or(false),
                path: entry.path(),
            });
        }
    }
    entries.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then_with(|| a.name.cmp(&b.name)));
    entries.truncate(limit);
    entries
}

/// Opens a file or directory through the desktop opener.
pub fn open_path(path: &Path) {
    let _ =
        crate::services::apps::spawn_detached("xdg-open", &[path.to_string_lossy().into_owned()]);
}

/// Draws the folder-icon grid and returns clickable cells as `(entry, rect)`.
pub fn draw_files(
    painter: &Painter,
    rect: Rect,
    dir: &Path,
    entries: &[FileEntry],
    scroll: usize,
) -> Vec<(usize, Rect)> {
    let name = dir
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "/".to_string());
    let title = crate::app::i18n::pick(format!("文件 // {name}"), format!("FILES // {name}"));
    let inner = panel(painter, rect, &title);
    if inner.height() < 24.0 {
        return Vec::new();
    }

    painter.text(
        pos2(inner.min.x, inner.min.y),
        Align2::LEFT_TOP,
        clamp_text(
            &dir.to_string_lossy(),
            ((inner.width() / 5.0) as usize).max(10),
        ),
        FontId::monospace(8.0),
        THEME.muted,
    );

    let grid = Rect::from_min_max(
        pos2(inner.min.x, inner.min.y + 13.0),
        pos2(inner.max.x, inner.max.y),
    );
    let cell_width = 56.0f32.min(grid.width() / 2.0);
    let cell_height = 50.0;
    let columns = ((grid.width() / cell_width).floor() as usize).max(1);
    let rows = ((grid.height() / cell_height).floor() as usize).max(1);
    let start = scroll * columns;
    let mut rects = Vec::new();

    for (slot, index) in (start..entries.len()).take(columns * rows).enumerate() {
        let entry = &entries[index];
        let column = slot % columns;
        let row = slot / columns;
        let cell = Rect::from_min_size(
            pos2(
                grid.min.x + column as f32 * cell_width,
                grid.min.y + row as f32 * cell_height,
            ),
            vec2(cell_width, cell_height),
        );
        let icon =
            Rect::from_center_size(pos2(cell.center().x, cell.min.y + 15.0), vec2(26.0, 24.0));
        if entry.is_dir {
            draw_folder(painter, icon, THEME.accent);
        } else {
            draw_file(painter, icon, THEME.text);
        }
        painter.text(
            pos2(cell.center().x, icon.max.y + 6.0),
            Align2::CENTER_CENTER,
            clamp_text(&entry.name, 9),
            FontId::monospace(7.5),
            if entry.is_dir {
                THEME.text
            } else {
                THEME.muted
            },
        );
        rects.push((index, cell));
    }

    if entries.len() > columns * rows {
        let fraction = (columns * rows) as f32 / entries.len() as f32;
        let track_h = grid.height();
        let thumb = (track_h * fraction).max(10.0);
        let max_scroll = (entries.len() / columns).saturating_sub(rows).max(1) as f32;
        let offset = (scroll as f32 / max_scroll).min(1.0);
        painter.rect_filled(
            Rect::from_min_size(
                pos2(rect.max.x - 2.0, grid.min.y + (track_h - thumb) * offset),
                vec2(1.0, thumb),
            ),
            0.0,
            THEME.accent_dim,
        );
    }
    rects
}

fn draw_folder(painter: &Painter, rect: Rect, color: Color32) {
    let tab = Rect::from_min_size(rect.min + vec2(2.0, 4.0), vec2(rect.width() * 0.42, 4.0));
    let body = Rect::from_min_max(rect.min + vec2(1.0, 7.0), rect.max - vec2(1.0, 2.0));
    painter.rect_filled(
        tab,
        2.0,
        Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 60),
    );
    painter.rect_filled(
        body,
        2.0,
        Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 34),
    );
    painter.rect_stroke(body, 2.0, Stroke::new(1.0, color), StrokeKind::Inside);
    painter.line_segment(
        [body.min + vec2(0.0, 3.0), body.max - vec2(0.0, 5.0)],
        Stroke::new(
            1.0,
            Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 70),
        ),
    );
}

fn draw_file(painter: &Painter, rect: Rect, color: Color32) {
    let page = Rect::from_min_max(rect.min + vec2(4.0, 2.0), rect.max - vec2(4.0, 3.0));
    painter.rect_filled(
        page,
        1.0,
        Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 18),
    );
    painter.rect_stroke(page, 1.0, Stroke::new(1.0, THEME.muted), StrokeKind::Inside);
    for line in 0..3 {
        let y = page.min.y + 5.0 + line as f32 * 4.0;
        painter.line_segment(
            [pos2(page.min.x + 3.0, y), pos2(page.max.x - 3.0, y)],
            Stroke::new(
                1.0,
                Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 60),
            ),
        );
    }
}
