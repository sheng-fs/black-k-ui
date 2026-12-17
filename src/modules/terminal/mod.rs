//! Real shell session: kernel PTY, reader thread, VT parser and renderer.

mod screen;

use std::io::{Read, Write};
use std::sync::mpsc::{self, Receiver};
use std::thread;

use egui::{Align2, Color32, FontId, Painter, Rect, Stroke, pos2, vec2};
use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, native_pty_system};

use crate::app::theme::THEME;
use crate::modules::files::home_dir;
use crate::ui::components::panel::panel;
use screen::{Color, Screen, Style};

pub struct Terminal {
    master: Box<dyn MasterPty + Send>,
    writer: Box<dyn Write + Send>,
    child: Box<dyn Child + Send + Sync>,
    rx: Receiver<Vec<u8>>,
    parser: vte::Parser,
    screen: Screen,
    cols: usize,
    rows: usize,
}

impl Terminal {
    pub fn spawn(cols: usize, rows: usize) -> Option<Self> {
        let pty = native_pty_system();
        let pair = pty
            .openpty(PtySize {
                rows: rows as u16,
                cols: cols as u16,
                pixel_width: 0,
                pixel_height: 0,
            })
            .ok()?;

        let shell = std::env::var("SHELL").unwrap_or_else(|_| String::from("/bin/bash"));
        // When the HUD runs as root for a logged-in account, start the shell
        // through `su` so the interactive session belongs to that user.
        let mut command = match crate::services::auth::child_identity() {
            Some(_) => {
                let user = crate::services::auth::session_user()
                    .map(|user| user.name)
                    .unwrap_or_else(|| String::from("root"));
                let mut command = CommandBuilder::new("/bin/su");
                command.args(["-l", "-s", &shell, &user]);
                command
            }
            None => CommandBuilder::new(shell),
        };
        command.env("TERM", "xterm-256color");
        command.env("COLORTERM", "truecolor");
        command.cwd(home_dir());

        let child = pair.slave.spawn_command(command).ok()?;
        drop(pair.slave);

        let mut reader = pair.master.try_clone_reader().ok()?;
        let writer = pair.master.take_writer().ok()?;

        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let mut buffer = [0u8; 8192];
            loop {
                match reader.read(&mut buffer) {
                    Ok(0) | Err(_) => break,
                    Ok(read) => {
                        if tx.send(buffer[..read].to_vec()).is_err() {
                            break;
                        }
                    }
                }
            }
        });

        Some(Self {
            master: pair.master,
            writer,
            child,
            rx,
            parser: vte::Parser::new(),
            screen: Screen::new(cols, rows),
            cols,
            rows,
        })
    }

    pub fn poll(&mut self) {
        while let Ok(chunk) = self.rx.try_recv() {
            self.parser.advance(&mut self.screen, &chunk);
            // Answer pending DSR/DA queries so clients such as vim and htop
            // see the cursor position and the emulated terminal type.
            let reply = self.screen.take_output();
            if !reply.is_empty() {
                self.write(&reply);
            }
        }
    }

    pub fn write(&mut self, bytes: &[u8]) {
        let _ = self.writer.write_all(bytes);
        let _ = self.writer.flush();
    }

    pub fn scroll(&mut self, lines: i32) {
        self.screen.scroll_view(lines);
    }

    fn resize(&mut self, cols: usize, rows: usize) {
        if cols == self.cols && rows == self.rows {
            return;
        }
        self.cols = cols;
        self.rows = rows;
        self.screen.resize(cols, rows);
        let _ = self.master.resize(PtySize {
            rows: rows as u16,
            cols: cols as u16,
            pixel_width: 0,
            pixel_height: 0,
        });
    }

    pub fn draw(
        &mut self,
        painter: &Painter,
        rect: Rect,
        time: f32,
        background: Color32,
        wallpaper: Option<egui::TextureId>,
    ) {
        let inner = panel(painter, rect, "SHELL // bk-sh");

        let font = FontId::monospace(11.0);
        let cell_width = 6.6;
        let cell_height = 15.0;
        let cols = ((inner.width() / cell_width).floor() as usize).clamp(1, 300);
        let rows = ((inner.height() / cell_height).floor() as usize).clamp(1, 120);
        self.resize(cols, rows);

        painter.text(
            pos2(rect.max.x - 14.0, rect.min.y + 17.0),
            Align2::RIGHT_CENTER,
            format!("{}×{}  ·  xterm-256color", self.cols, self.rows),
            FontId::monospace(8.5),
            THEME.muted,
        );

        match wallpaper {
            Some(texture) => {
                painter.image(
                    texture,
                    inner,
                    Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                    Color32::WHITE,
                );
                painter.rect_filled(inner, 0.0, background);
            }
            None => {
                painter.rect_filled(inner, 0.0, background);
            }
        }

        for row in 0..self.screen.rows {
            let y = inner.min.y + row as f32 * cell_height;
            if y + cell_height > inner.max.y + 1.0 {
                break;
            }
            let mut col = 0;
            while col < self.screen.cols {
                let style = self.screen.cell_view(row, col).style;
                let start = col;
                let mut text = String::new();
                while col < self.screen.cols {
                    let cell = self.screen.cell_view(row, col);
                    if cell.style != style {
                        break;
                    }
                    text.push(cell.ch);
                    col += 1;
                }

                let (fg, bg) = resolve(style);
                let x = inner.min.x + start as f32 * cell_width;
                let width = (col - start) as f32 * cell_width;
                if let Some(bg) = bg {
                    painter.rect_filled(
                        Rect::from_min_size(pos2(x, y), vec2(width, cell_height)),
                        0.0,
                        bg,
                    );
                }
                if !text.trim().is_empty() {
                    painter.text(pos2(x, y), Align2::LEFT_TOP, &text, font.clone(), fg);
                }
                if style.underline {
                    painter.line_segment(
                        [
                            pos2(x, y + cell_height - 1.0),
                            pos2(x + width, y + cell_height - 1.0),
                        ],
                        Stroke::new(1.0, fg),
                    );
                }
            }
        }

        if self.screen.cursor_visible
            && self.screen.view_offset() == 0
            && (time * 1.6).fract() < 0.55
        {
            let cursor_x = inner.min.x + self.screen.cursor_x as f32 * cell_width;
            let cursor_y = inner.min.y + self.screen.cursor_y as f32 * cell_height;
            if cursor_x + cell_width <= inner.max.x && cursor_y + cell_height <= inner.max.y {
                painter.rect_filled(
                    Rect::from_min_size(pos2(cursor_x, cursor_y), vec2(cell_width, cell_height)),
                    0.0,
                    THEME.accent.gamma_multiply(0.5),
                );
            }
        }
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        let _ = self.child.kill();
    }
}

fn resolve(style: Style) -> (Color32, Option<Color32>) {
    let mut fg = to_color(style.fg, true);
    let mut bg = match style.bg {
        Color::Default => None,
        other => Some(to_color(other, false)),
    };

    if style.bold
        && let Color::Indexed(index) = style.fg
        && index < 8
    {
        fg = to_color(Color::Indexed(index + 8), true);
    }

    if style.reverse {
        let original = fg;
        fg = bg.unwrap_or(Color32::from_rgb(5, 9, 12));
        bg = Some(original);
    }

    (fg, bg)
}

fn to_color(color: Color, foreground: bool) -> Color32 {
    match color {
        Color::Default => {
            if foreground {
                THEME.text
            } else {
                Color32::from_rgb(5, 9, 12)
            }
        }
        Color::Indexed(index) => indexed(index),
        Color::Rgb(r, g, b) => Color32::from_rgb(r, g, b),
    }
}

fn indexed(index: u8) -> Color32 {
    const BASIC: [Color32; 16] = [
        Color32::from_rgb(12, 24, 18),
        Color32::from_rgb(200, 70, 85),
        Color32::from_rgb(47, 163, 107),
        Color32::from_rgb(190, 160, 70),
        Color32::from_rgb(80, 130, 180),
        Color32::from_rgb(150, 110, 180),
        Color32::from_rgb(70, 150, 145),
        Color32::from_rgb(191, 214, 201),
        Color32::from_rgb(60, 85, 70),
        Color32::from_rgb(230, 110, 125),
        Color32::from_rgb(86, 190, 135),
        Color32::from_rgb(220, 190, 110),
        Color32::from_rgb(110, 170, 160),
        Color32::from_rgb(180, 150, 205),
        Color32::from_rgb(140, 200, 185),
        Color32::from_rgb(235, 245, 240),
    ];

    match index {
        0..=15 => BASIC[index as usize],
        16..=231 => {
            let value = index - 16;
            let r = value / 36;
            let g = (value % 36) / 6;
            let b = value % 6;
            Color32::from_rgb(cube_level(r), cube_level(g), cube_level(b))
        }
        _ => {
            let gray = 8 + (index - 232) * 10;
            Color32::from_rgb(gray, gray, gray)
        }
    }
}

fn cube_level(value: u8) -> u8 {
    match value {
        0 => 0,
        1 => 95,
        2 => 135,
        3 => 175,
        4 => 215,
        _ => 255,
    }
}
