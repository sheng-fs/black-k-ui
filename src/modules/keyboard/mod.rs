use std::collections::HashMap;

use egui::epaint::{Mesh, Vertex};
use egui::{Align2, Color32, FontId, Painter, Rect, Shape, Stroke, StrokeKind, pos2, vec2};

use crate::app::theme::THEME;
use crate::ui::components::panel::panel;

/// Dark key cap that still reads as a distinct surface on the black panel.
const KEY_FACE: Color32 = Color32::from_rgb(7, 23, 16);
/// Bright green label; brighter than the accent outlines for legibility.
const KEY_LABEL: Color32 = Color32::from_rgb(206, 255, 224);

const ROW_1: [(&str, f32); 14] = [
    ("ESC", 1.3),
    ("1", 1.0),
    ("2", 1.0),
    ("3", 1.0),
    ("4", 1.0),
    ("5", 1.0),
    ("6", 1.0),
    ("7", 1.0),
    ("8", 1.0),
    ("9", 1.0),
    ("0", 1.0),
    ("-", 1.0),
    ("=", 1.0),
    ("BACKSPACE", 2.2),
];

const ROW_2: [(&str, f32); 14] = [
    ("TAB", 1.6),
    ("Q", 1.0),
    ("W", 1.0),
    ("E", 1.0),
    ("R", 1.0),
    ("T", 1.0),
    ("Y", 1.0),
    ("U", 1.0),
    ("I", 1.0),
    ("O", 1.0),
    ("P", 1.0),
    ("[", 1.0),
    ("]", 1.0),
    ("\\", 1.4),
];

const ROW_3: [(&str, f32); 13] = [
    ("CAPS", 1.9),
    ("A", 1.0),
    ("S", 1.0),
    ("D", 1.0),
    ("F", 1.0),
    ("G", 1.0),
    ("H", 1.0),
    ("J", 1.0),
    ("K", 1.0),
    ("L", 1.0),
    (";", 1.0),
    ("'", 1.0),
    ("ENTER", 2.3),
];

const ROW_4: [(&str, f32); 12] = [
    ("SHIFT", 2.4),
    ("Z", 1.0),
    ("X", 1.0),
    ("C", 1.0),
    ("V", 1.0),
    ("B", 1.0),
    ("N", 1.0),
    ("M", 1.0),
    (",", 1.0),
    (".", 1.0),
    ("/", 1.0),
    ("SHIFT", 2.4),
];

const ROW_5: [(&str, f32); 5] = [
    ("CTRL", 1.6),
    ("ALT", 1.6),
    ("SPACE", 6.4),
    ("ALT", 1.6),
    ("CTRL", 1.6),
];

/// Selectable press animation for the on-screen keyboard.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum KeyEffect {
    /// Instant fill that fades out with the click.
    Standard,
    /// Breathing glow while the key is held.
    Pulse,
    /// Colour wave sweeping across the keyboard, plus press highlights.
    Sweep,
    /// No animation at all.
    Off,
}

impl KeyEffect {
    pub fn from_index(index: u8) -> Self {
        match index {
            1 => KeyEffect::Pulse,
            2 => KeyEffect::Sweep,
            3 => KeyEffect::Off,
            _ => KeyEffect::Standard,
        }
    }
}

pub fn draw_keyboard(
    painter: &Painter,
    rect: Rect,
    levels: &HashMap<u16, f32>,
    time: f32,
    effect: KeyEffect,
) -> Vec<(String, Rect)> {
    let inner = panel(
        painter,
        rect,
        crate::app::i18n::tr("输入 // 键盘", "INPUT // KEYBOARD"),
    );

    let rows: [&[(&str, f32)]; 5] = [&ROW_1, &ROW_2, &ROW_3, &ROW_4, &ROW_5];
    let gap = 5.0;
    let row_height = ((inner.height() - gap * 4.0) / 5.0).max(16.0);
    let mut hits = Vec::new();

    for (row_index, keys) in rows.iter().enumerate() {
        let y = inner.min.y + row_index as f32 * (row_height + gap);
        let units: f32 = keys.iter().map(|(_, width)| *width).sum();
        let unit_width = (inner.width() - gap * (keys.len() as f32 - 1.0)) / units.max(0.1);
        let mut x = inner.min.x;

        for (label, weight) in keys.iter() {
            let key_width = unit_width * weight;
            let key = Rect::from_min_size(
                pos2(x.round(), y.round()),
                vec2(key_width.floor().max(8.0), row_height.round().max(12.0)),
            );
            let level = label_code(label)
                .and_then(|code| levels.get(&code).copied())
                .unwrap_or(0.0)
                .clamp(0.0, 1.0);

            // Per-effect accent intensity for this key.
            let (intensity, text_tint) = match effect {
                KeyEffect::Off => (0.0, 0.0),
                KeyEffect::Standard => (level, level),
                KeyEffect::Pulse => {
                    let breathe = 0.65 + 0.35 * (time * 9.0).sin();
                    (level * breathe, level)
                }
                KeyEffect::Sweep => {
                    let travel = (time * 0.11
                        + row_index as f32 * 0.09
                        + (x - inner.min.x) / inner.width().max(1.0) * 0.5)
                        .rem_euclid(1.0);
                    let distance = (travel - 0.5).abs();
                    let wave = (-(distance * distance) * 60.0).exp() * 0.45;
                    (level.max(wave), level.max(wave * 0.8))
                }
            };

            // Dark key caps with a bright outline; flat quads avoid the
            // tessellator turning every key into dozens of feather triangles.
            let mut cap = Mesh::default();
            push_quad(
                &mut cap,
                key,
                with_alpha(THEME.accent, 200.0 + intensity * 55.0),
            );
            push_quad(
                &mut cap,
                key.shrink(1.0),
                mix(KEY_FACE, THEME.accent, intensity * 0.95),
            );
            painter.add(Shape::mesh(cap));
            // Pulse rings expand away from held keys.
            if effect == KeyEffect::Pulse && level > 0.05 {
                let phase = (time * 1.7).fract();
                painter.rect_stroke(
                    key.expand(2.0 + phase * 5.0),
                    3.0,
                    Stroke::new(1.0, with_alpha(THEME.accent, (1.0 - phase) * level * 90.0)),
                    StrokeKind::Inside,
                );
            }
            let base_font = (row_height * 0.68).clamp(11.5, 12.0);
            let length = label.chars().count() as f32;
            let font = if length > 1.0 {
                (key_width / (length * 0.62)).clamp(7.0, base_font)
            } else {
                base_font
            };
            let label_color = mix(KEY_LABEL, Color32::WHITE, text_tint * 0.55);
            // Two passes half a pixel apart thicken the thin monospace strokes
            // so the labels stay readable on a software renderer.
            painter.text(
                key.center(),
                Align2::CENTER_CENTER,
                *label,
                FontId::monospace(font),
                label_color,
            );
            painter.text(
                key.center() + vec2(0.45, 0.0),
                Align2::CENTER_CENTER,
                *label,
                FontId::monospace(font),
                label_color,
            );
            x += key_width + gap;
            hits.push(((*label).to_string(), key));
        }
    }
    hits
}

fn push_quad(mesh: &mut Mesh, rect: Rect, color: Color32) {
    let base = mesh.vertices.len() as u32;
    for point in [
        rect.left_top(),
        rect.right_top(),
        rect.right_bottom(),
        rect.left_bottom(),
    ] {
        mesh.vertices.push(Vertex::untextured(point, color));
    }
    mesh.indices
        .extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
}

fn mix(from: Color32, to: Color32, amount: f32) -> Color32 {
    let t = amount.clamp(0.0, 1.0);
    let blend = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * t) as u8;
    Color32::from_rgb(
        blend(from.r(), to.r()),
        blend(from.g(), to.g()),
        blend(from.b(), to.b()),
    )
}

fn with_alpha(color: Color32, alpha: f32) -> Color32 {
    Color32::from_rgba_unmultiplied(
        color.r(),
        color.g(),
        color.b(),
        alpha.clamp(0.0, 255.0) as u8,
    )
}

pub fn label_code(label: &str) -> Option<u16> {
    if label.len() == 1 {
        let character = label.chars().next()?;
        let code = match character {
            'Q' => 16,
            'W' => 17,
            'E' => 18,
            'R' => 19,
            'T' => 20,
            'Y' => 21,
            'U' => 22,
            'I' => 23,
            'O' => 24,
            'P' => 25,
            'A' => 30,
            'S' => 31,
            'D' => 32,
            'F' => 33,
            'G' => 34,
            'H' => 35,
            'J' => 36,
            'K' => 37,
            'L' => 38,
            'Z' => 44,
            'X' => 45,
            'C' => 46,
            'V' => 47,
            'B' => 48,
            'N' => 49,
            'M' => 50,
            '1'..='9' => 2 + (character as u16 - b'1' as u16),
            '0' => 11,
            '-' => 12,
            '=' => 13,
            '[' => 26,
            ']' => 27,
            '\\' => 43,
            ';' => 39,
            '\'' => 40,
            ',' => 51,
            '.' => 52,
            '/' => 53,
            _ => return None,
        };
        return Some(code);
    }

    Some(match label {
        "ESC" => 1,
        "BACKSPACE" => 14,
        "TAB" => 15,
        "CAPS" => 58,
        "ENTER" => 28,
        "SHIFT" => 42,
        "CTRL" => 29,
        "ALT" => 56,
        "SPACE" => 57,
        _ => return None,
    })
}
