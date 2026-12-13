use egui::{Align2, Color32, FontId, Painter, Rect, pos2, vec2};

use crate::app::theme::THEME;

/// Boot log topics streamed through the upper half of the screen.
const TOPICS: [&str; 20] = [
    "drm / kms modeset",
    "framebuffer allocation",
    "vt / kd_graphics",
    "evdev keyboard scan",
    "evdev pointer scan",
    "telemetry sampler",
    "netmon /proc/net",
    "geolocation probe",
    "wayland compositor",
    "xwayland bridge",
    "openbox / wm start",
    "session bus",
    "theme / accent map",
    "font atlas build",
    "launcher discovery",
    "hud panels online",
    "audio backend probe",
    "threat feed link",
    "status bars attach",
    "session ready",
];

const LOG_LINES: usize = 48;
const LINE_HEIGHT: f32 = 22.0;
const REVEAL_INTERVAL: f32 = 0.105;

/// Full-screen boot sequence, drawn over the desktop and fading out.
pub fn draw(painter: &Painter, width: f32, height: f32, time: f32) {
    if time > 4.4 {
        return;
    }

    let fade = if time < 3.7 {
        1.0
    } else {
        ((4.4 - time) / 0.7).clamp(0.0, 1.0)
    };
    if fade <= 0.0 {
        return;
    }

    let fade_color = |color: Color32| color.gamma_multiply(fade);
    painter.rect_filled(
        Rect::from_min_size(pos2(0.0, 0.0), vec2(width, height)),
        0.0,
        fade_color(THEME.bg),
    );

    painter.text(
        pos2(64.0, 92.0),
        Align2::LEFT_CENTER,
        "BLACK//K",
        FontId::monospace(46.0),
        fade_color(THEME.accent),
    );
    painter.text(
        pos2(66.0, 128.0),
        Align2::LEFT_CENTER,
        "OBSIDIAN BUILD  ·  v0.1.0  ·  SESSION 01",
        FontId::monospace(10.5),
        fade_color(THEME.muted),
    );

    painter.line_segment(
        [pos2(64.0, 152.0), pos2(width - 64.0, 152.0)],
        egui::Stroke::new(1.0, fade_color(THEME.line)),
    );

    // Streaming log viewport: entries appear at the bottom and scroll up.
    let log_top = 172.0;
    let log_bottom = (height * 0.64).max(log_top + LINE_HEIGHT * 6.0);
    let visible_rows = ((log_bottom - log_top) / LINE_HEIGHT).floor().max(1.0);
    let reveal = ((time - 0.3) / REVEAL_INTERVAL).max(0.0);
    let revealed = (reveal as usize).min(LOG_LINES - 1);
    let scroll = (reveal - (visible_rows - 1.0)).max(0.0);
    for index in 0..=revealed {
        let y = log_top + (index as f32 - scroll) * LINE_HEIGHT;
        if y < log_top - LINE_HEIGHT || y + LINE_HEIGHT > log_bottom + LINE_HEIGHT {
            continue;
        }
        let topic = TOPICS[index % TOPICS.len()];
        let newest = index == revealed;
        let stamp_ms = 18 + index * 11;
        let status = if index % 9 == 8 {
            "INFO"
        } else if index == LOG_LINES - 1 {
            "READY"
        } else {
            "OK"
        };
        let text_color = if newest {
            fade_color(THEME.accent)
        } else {
            fade_color(THEME.accent_dim)
        };
        painter.text(
            pos2(64.0, y),
            Align2::LEFT_CENTER,
            format!("[00.{stamp_ms:03}]"),
            FontId::monospace(9.5),
            fade_color(THEME.accent_dim),
        );
        painter.text(
            pos2(160.0, y),
            Align2::LEFT_CENTER,
            topic,
            FontId::monospace(10.5),
            text_color,
        );
        painter.text(
            pos2(width - 64.0, y),
            Align2::RIGHT_CENTER,
            status,
            FontId::monospace(9.5),
            fade_color(if status == "INFO" {
                THEME.warn
            } else {
                THEME.accent
            }),
        );
        if newest && (time * 6.0).fract() < 0.6 {
            painter.rect_filled(
                Rect::from_min_size(
                    pos2(160.0 + topic.len() as f32 * 6.4, y - 6.0),
                    vec2(6.0, 12.0),
                ),
                0.0,
                fade_color(THEME.accent),
            );
        }
    }

    let progress = ((time - 0.2) / 3.3).clamp(0.0, 1.0);
    let track = Rect::from_min_size(pos2(64.0, height - 110.0), vec2(420.0, 5.0));
    painter.rect_filled(track, 0.0, fade_color(THEME.line_soft));
    painter.rect_filled(
        Rect::from_min_size(track.min, vec2(track.width() * progress, track.height())),
        0.0,
        fade_color(THEME.accent),
    );
    painter.text(
        pos2(64.0, height - 88.0),
        Align2::LEFT_CENTER,
        format!("{:>3.0}%", progress * 100.0),
        FontId::monospace(10.0),
        fade_color(THEME.accent),
    );
    painter.text(
        pos2(120.0, height - 88.0),
        Align2::LEFT_CENTER,
        if progress >= 1.0 {
            "SESSION READY"
        } else {
            "LOADING SESSION"
        },
        FontId::monospace(10.0),
        fade_color(THEME.muted),
    );
}
