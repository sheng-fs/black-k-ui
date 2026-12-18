//! Bitmap cursor sprites captured from the legacy procedural cursor renderer.
//!
//! Each sheet is `8 × 72 × 72` pixels (8 animation frames, 72 px cell):
//! the two colour variants are `outline` (white stroke + black fill, tinted at
//! runtime with the accent colour for the Accent style) and `solid`
//! (black outline + white fill). Animated frames add a breathing halo and
//! subtle scale/motion cues; the hotspot is identical in every frame.

use egui::{Color32, ColorImage, Painter, Pos2, Rect, TextureHandle, TextureOptions, pos2, vec2};

use super::{CursorKind, CursorStyle};

pub const FRAMES: usize = 8;
/// Source pixels per frame (canvas is 36 logical points rendered at 2×).
#[cfg(test)]
pub const SOURCE_CELL: u32 = 72;
/// On-screen logical canvas size at cursor scale 1.0.
pub const LOGICAL_SIZE: f32 = 36.0;
/// Hotspot inside the logical canvas (matches the original drawing origin).
pub const HOTSPOT: egui::Vec2 = vec2(13.0, 6.0);
const KINDS: usize = 7;
const VARIANTS: usize = 2;

const SHEETS: [&[u8]; VARIANTS * KINDS] = [
    include_bytes!("../../assets/cursors/outline_arrow.png"),
    include_bytes!("../../assets/cursors/outline_hand.png"),
    include_bytes!("../../assets/cursors/outline_move.png"),
    include_bytes!("../../assets/cursors/outline_resize.png"),
    include_bytes!("../../assets/cursors/outline_resize_h.png"),
    include_bytes!("../../assets/cursors/outline_resize_v.png"),
    include_bytes!("../../assets/cursors/outline_text.png"),
    include_bytes!("../../assets/cursors/solid_arrow.png"),
    include_bytes!("../../assets/cursors/solid_hand.png"),
    include_bytes!("../../assets/cursors/solid_move.png"),
    include_bytes!("../../assets/cursors/solid_resize.png"),
    include_bytes!("../../assets/cursors/solid_resize_h.png"),
    include_bytes!("../../assets/cursors/solid_resize_v.png"),
    include_bytes!("../../assets/cursors/solid_text.png"),
];

fn kind_index(kind: CursorKind) -> usize {
    match kind {
        CursorKind::Arrow => 0,
        CursorKind::Hand => 1,
        CursorKind::Move => 2,
        CursorKind::Resize => 3,
        CursorKind::ResizeH => 4,
        CursorKind::ResizeV => 5,
        CursorKind::Text => 6,
    }
}

fn frame_for(kind: CursorKind, time: f32, moving: bool) -> usize {
    let speed = match kind {
        CursorKind::Text => 4.0,
        CursorKind::Move | CursorKind::Resize | CursorKind::ResizeH | CursorKind::ResizeV => {
            if moving {
                14.0
            } else {
                7.0
            }
        }
        _ => {
            if moving {
                10.0
            } else {
                5.0
            }
        }
    };
    ((time.max(0.0) * speed) as usize) % FRAMES
}

/// GPU textures for the cursor sprite sheets, decoded once from embedded PNGs.
pub(super) struct CursorAtlas {
    textures: [Option<TextureHandle>; VARIANTS * KINDS],
    loaded: bool,
}

impl Default for CursorAtlas {
    fn default() -> Self {
        Self {
            textures: std::array::from_fn(|_| None),
            loaded: false,
        }
    }
}

impl CursorAtlas {
    pub(super) fn new() -> Self {
        Self::default()
    }

    pub(super) fn ensure(&mut self, ctx: &egui::Context) {
        if self.loaded {
            return;
        }
        self.loaded = true;
        for (index, bytes) in SHEETS.iter().enumerate() {
            let Ok(image) = image::load_from_memory(bytes) else {
                continue;
            };
            let rgba = image.to_rgba8();
            let (width, height) = rgba.dimensions();
            let color = ColorImage::from_rgba_unmultiplied(
                [width as usize, height as usize],
                rgba.as_raw(),
            );
            self.textures[index] = Some(ctx.load_texture(
                format!("cursor-sheet-{index}"),
                color,
                TextureOptions::LINEAR,
            ));
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw(
        &self,
        painter: &Painter,
        cursor: Pos2,
        kind: CursorKind,
        style: CursorStyle,
        scale: f32,
        time: f32,
        animated: bool,
        moving: bool,
    ) {
        let variant = if matches!(style, CursorStyle::Solid) {
            1
        } else {
            0
        };
        let index = variant * KINDS + kind_index(kind);
        let Some(texture) = self.textures.get(index).and_then(|slot| slot.as_ref()) else {
            return;
        };
        let frame = if animated {
            frame_for(kind, time, moving)
        } else {
            0
        };
        let scale = scale.max(0.6);
        let cell = LOGICAL_SIZE * scale;
        let rect = Rect::from_min_size(cursor - HOTSPOT * scale, vec2(cell, cell));
        let u0 = frame as f32 / FRAMES as f32;
        let u1 = (frame + 1) as f32 / FRAMES as f32;
        let uv = Rect::from_min_max(pos2(u0, 0.0), pos2(u1, 1.0));
        let tint = match style {
            CursorStyle::Accent => crate::app::theme::THEME.accent,
            CursorStyle::White | CursorStyle::Solid => Color32::WHITE,
        };
        painter.image(texture.id(), rect, uv, tint);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_sheets_have_expected_layout() {
        assert_eq!(SHEETS.len(), VARIANTS * KINDS);
        for bytes in SHEETS {
            let image = image::load_from_memory(bytes)
                .expect("cursor sheet decodes")
                .to_rgba8();
            assert_eq!(
                image.dimensions(),
                (SOURCE_CELL * FRAMES as u32, SOURCE_CELL)
            );
        }
    }
}

#[cfg(test)]
mod legacy {
    //! Original procedural cursor renderer, retained only to regenerate the
    //! PNG sprite sheets in `assets/cursors` (see the ignored test below).
    use egui::{Color32, Painter, Pos2, Rect, Shape, Stroke, StrokeKind, pos2, vec2};

    use crate::app::CursorKind;

    #[derive(Clone, Copy)]
    pub struct Paint {
        pub stroke: Color32,
        pub fill: Color32,
    }

    pub(super) fn draw(painter: &Painter, cursor: Pos2, kind: CursorKind, s: f32, paint: Paint) {
        match kind {
            CursorKind::Arrow => arrow(painter, cursor, s, paint),
            CursorKind::Hand => hand(painter, cursor, s, paint),
            CursorKind::Move => move_(painter, cursor, s, paint),
            CursorKind::Resize => resize(painter, cursor, s, paint),
            CursorKind::ResizeH => resize_h(painter, cursor, s, paint),
            CursorKind::ResizeV => resize_v(painter, cursor, s, paint),
            CursorKind::Text => text(painter, cursor, s, paint),
        }
    }

    fn arrow(painter: &Painter, cursor: Pos2, s: f32, paint: Paint) {
        let point = |x: f32, y: f32| cursor + vec2(x, y) * s;
        let head = vec![
            point(0.0, 0.0),
            point(0.0, 17.0),
            point(4.6, 12.4),
            point(7.4, 11.4),
            point(11.5, 11.8),
        ];
        let tail = vec![
            point(4.6, 12.4),
            point(6.9, 18.2),
            point(9.6, 17.1),
            point(7.4, 11.4),
        ];
        painter.add(Shape::convex_polygon(head, paint.fill, Stroke::NONE));
        painter.add(Shape::convex_polygon(tail, paint.fill, Stroke::NONE));

        let outline = [
            point(0.0, 0.0),
            point(0.0, 17.0),
            point(4.6, 12.4),
            point(6.9, 18.2),
            point(9.6, 17.1),
            point(7.4, 11.4),
            point(11.5, 11.8),
            point(0.0, 0.0),
        ];
        let stroke = Stroke::new((1.5 * s).min(2.6), paint.stroke);
        for pair in outline.windows(2) {
            painter.line_segment([pair[0], pair[1]], stroke);
        }
    }

    fn hand(painter: &Painter, cursor: Pos2, s: f32, paint: Paint) {
        let stroke = Stroke::new((1.3 * s).min(2.2), paint.stroke);
        let palm = Rect::from_min_size(cursor + vec2(2.5, 8.0) * s, vec2(11.5, 10.0) * s);
        painter.rect_filled(palm, 3.5 * s, paint.fill);
        painter.rect_stroke(palm, 3.5 * s, stroke, StrokeKind::Inside);
        let index = Rect::from_min_size(cursor + vec2(3.0, 0.0) * s, vec2(3.6, 10.0) * s);
        painter.rect_filled(index, 1.8 * s, paint.fill);
        painter.rect_stroke(index, 1.8 * s, stroke, StrokeKind::Inside);
        let middle = Rect::from_min_size(cursor + vec2(7.0, 3.0) * s, vec2(3.2, 7.0) * s);
        painter.rect_filled(middle, 1.6 * s, paint.fill);
        painter.rect_stroke(middle, 1.6 * s, stroke, StrokeKind::Inside);
        painter.add(Shape::convex_polygon(
            vec![
                cursor + vec2(2.5, 8.5) * s,
                cursor + vec2(0.0, 10.0) * s,
                cursor + vec2(1.0, 14.0) * s,
                cursor + vec2(4.0, 12.0) * s,
            ],
            paint.fill,
            stroke,
        ));
    }

    fn move_(painter: &Painter, cursor: Pos2, s: f32, paint: Paint) {
        let center = cursor + vec2(9.0, 9.0) * s;
        let arm = 10.0 * s;
        let wing = 3.4 * s;
        let stroke = Stroke::new(1.2, paint.stroke);
        for (dir, side) in [
            (vec2(0.0, -1.0), vec2(1.0, 0.0)),
            (vec2(0.0, 1.0), vec2(1.0, 0.0)),
            (vec2(-1.0, 0.0), vec2(0.0, 1.0)),
            (vec2(1.0, 0.0), vec2(0.0, 1.0)),
        ] {
            let tip = center + dir * arm;
            let base = center + dir * (arm - wing * 1.9);
            painter.add(Shape::convex_polygon(
                vec![tip, base + side * wing, base - side * wing],
                paint.fill,
                stroke,
            ));
        }
        painter.rect_filled(
            Rect::from_center_size(center, vec2(2.4, 2.4) * s),
            0.0,
            paint.stroke,
        );
    }

    fn resize(painter: &Painter, cursor: Pos2, s: f32, paint: Paint) {
        let start = cursor + vec2(1.0, 1.0) * s;
        let end = cursor + vec2(13.0, 13.0) * s;
        let stroke = Stroke::new(1.5, paint.stroke);
        painter.line_segment([start, end], stroke);
        let head = 4.6 * s;
        let outline = Stroke::new(1.0, paint.stroke);
        painter.add(Shape::convex_polygon(
            vec![start, start + vec2(head, 0.0), start + vec2(0.0, head)],
            paint.fill,
            outline,
        ));
        painter.add(Shape::convex_polygon(
            vec![end, end - vec2(head, 0.0), end - vec2(0.0, head)],
            paint.fill,
            outline,
        ));
    }

    fn resize_h(painter: &Painter, cursor: Pos2, s: f32, paint: Paint) {
        let half = 9.5 * s;
        let left = cursor - vec2(half, 0.0);
        let right = cursor + vec2(half, 0.0);
        let stroke = Stroke::new(1.5, paint.stroke);
        painter.line_segment([left, right], stroke);
        let head = 4.6 * s;
        let outline = Stroke::new(1.0, paint.stroke);
        painter.add(Shape::convex_polygon(
            vec![
                left,
                left + vec2(head, -head * 0.8),
                left + vec2(head, head * 0.8),
            ],
            paint.fill,
            outline,
        ));
        painter.add(Shape::convex_polygon(
            vec![
                right,
                right + vec2(-head, -head * 0.8),
                right + vec2(-head, head * 0.8),
            ],
            paint.fill,
            outline,
        ));
    }

    fn resize_v(painter: &Painter, cursor: Pos2, s: f32, paint: Paint) {
        let half = 9.5 * s;
        let top = cursor - vec2(0.0, half);
        let bottom = cursor + vec2(0.0, half);
        let stroke = Stroke::new(1.5, paint.stroke);
        painter.line_segment([top, bottom], stroke);
        let head = 4.6 * s;
        let outline = Stroke::new(1.0, paint.stroke);
        painter.add(Shape::convex_polygon(
            vec![
                top,
                top + vec2(-head * 0.8, head),
                top + vec2(head * 0.8, head),
            ],
            paint.fill,
            outline,
        ));
        painter.add(Shape::convex_polygon(
            vec![
                bottom,
                bottom + vec2(-head * 0.8, -head),
                bottom + vec2(head * 0.8, -head),
            ],
            paint.fill,
            outline,
        ));
    }

    fn text(painter: &Painter, cursor: Pos2, s: f32, paint: Paint) {
        let stroke = Stroke::new(1.5, paint.stroke);
        let x = cursor.x + 5.0 * s;
        let top = cursor.y + 1.0 * s;
        let bottom = cursor.y + 17.0 * s;
        painter.line_segment([pos2(x, top), pos2(x, bottom)], stroke);
        painter.line_segment([pos2(x - 3.0 * s, top), pos2(x + 3.0 * s, top)], stroke);
        painter.line_segment(
            [pos2(x - 3.0 * s, bottom), pos2(x + 3.0 * s, bottom)],
            stroke,
        );
    }
}

/// Regenerates `assets/cursors/*.png` from the legacy procedural renderer.
/// Run with `cargo test dump_cursor_sheets -- --ignored --nocapture`.
#[cfg(test)]
mod generator {
    use super::*;
    use crate::ui::render::software::SoftwareRenderer;

    const ORDER: [(&str, CursorKind); KINDS] = [
        ("arrow", CursorKind::Arrow),
        ("hand", CursorKind::Hand),
        ("move", CursorKind::Move),
        ("resize", CursorKind::Resize),
        ("resize_h", CursorKind::ResizeH),
        ("resize_v", CursorKind::ResizeV),
        ("text", CursorKind::Text),
    ];

    fn render_channel(kind: CursorKind, paint: legacy::Paint, clear: Color32) -> Vec<f32> {
        let ctx = egui::Context::default();
        let ppp = SOURCE_CELL as f32 / LOGICAL_SIZE;
        ctx.set_pixels_per_point(ppp);
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(
                Pos2::ZERO,
                vec2(LOGICAL_SIZE, LOGICAL_SIZE),
            )),
            ..Default::default()
        };
        let cell = SOURCE_CELL as usize;
        let mut renderer = SoftwareRenderer::new(cell, cell);
        // The I-beam is stroke-only; keep it white in the solid variant too
        // so it stays visible on dark surfaces.
        let paint = if kind == CursorKind::Text && paint.stroke == Color32::BLACK {
            legacy::Paint {
                stroke: Color32::WHITE,
                fill: paint.fill,
            }
        } else {
            paint
        };
        let mut primitives = Vec::new();
        for _ in 0..2 {
            let mut output = ctx.run_ui(input.clone(), |ui| {
                let painter = ui.painter_at(Rect::from_min_size(
                    Pos2::ZERO,
                    vec2(LOGICAL_SIZE, LOGICAL_SIZE),
                ));
                legacy::draw(&painter, pos2(HOTSPOT.x, HOTSPOT.y), kind, 1.0, paint);
            });
            renderer.update_textures(&output.textures_delta);
            output.textures_delta.clear();
            primitives = ctx.tessellate(output.shapes, ppp);
        }
        renderer.set_pixels_per_point(ppp);
        renderer.paint(&mut primitives, clear);
        renderer
            .pixels()
            .iter()
            .map(|pixel| ((pixel >> 16) & 0xff) as f32 / 255.0)
            .collect()
    }

    /// Recovers straight-alpha `(alpha, luma)` from renders over black/white.
    fn capture(kind: CursorKind, paint: legacy::Paint) -> (Vec<f32>, Vec<f32>) {
        let cell = SOURCE_CELL as usize;
        let on_black = render_channel(kind, paint, Color32::BLACK);
        let on_white = render_channel(kind, paint, Color32::WHITE);
        let mut alpha = vec![0.0; cell * cell];
        let mut luma = vec![0.0; cell * cell];
        for index in 0..cell * cell {
            let a = (1.0 - (on_white[index] - on_black[index])).clamp(0.0, 1.0);
            if a > 0.002 {
                alpha[index] = a;
                luma[index] = (on_black[index] / a).clamp(0.0, 1.0);
            }
        }
        (alpha, luma)
    }

    fn box_blur(field: &[f32], width: usize, height: usize, radius: i32) -> Vec<f32> {
        let mut tmp = vec![0.0; width * height];
        let mut out = vec![0.0; width * height];
        let kernel = (radius * 2 + 1) as f32;
        for y in 0..height {
            for x in 0..width {
                let mut sum = 0.0;
                for dx in -radius..=radius {
                    let sx = (x as i32 + dx).clamp(0, width as i32 - 1) as usize;
                    sum += field[y * width + sx];
                }
                tmp[y * width + x] = sum / kernel;
            }
        }
        for y in 0..height {
            for x in 0..width {
                let mut sum = 0.0;
                for dy in -radius..=radius {
                    let sy = (y as i32 + dy).clamp(0, height as i32 - 1) as usize;
                    sum += tmp[sy * width + x];
                }
                out[y * width + x] = sum / kernel;
            }
        }
        out
    }

    fn sample(field: &[f32], width: usize, height: usize, x: f32, y: f32) -> f32 {
        let fx = x - 0.5;
        let fy = y - 0.5;
        let x0 = fx.floor() as i32;
        let y0 = fy.floor() as i32;
        let tx = fx - x0 as f32;
        let ty = fy - y0 as f32;
        let get = |ix: i32, iy: i32| -> f32 {
            if ix < 0 || iy < 0 || ix >= width as i32 || iy >= height as i32 {
                0.0
            } else {
                field[iy as usize * width + ix as usize]
            }
        };
        let top = get(x0, y0) * (1.0 - tx) + get(x0 + 1, y0) * tx;
        let bottom = get(x0, y0 + 1) * (1.0 - tx) + get(x0 + 1, y0 + 1) * tx;
        top * (1.0 - ty) + bottom * ty
    }

    fn build_sheet(kind: CursorKind, paint: legacy::Paint) -> Vec<u8> {
        let cell = SOURCE_CELL as usize;
        let (alpha, luma) = capture(kind, paint);
        let glow1 = box_blur(&alpha, cell, cell, 2);
        let glow = box_blur(&glow1, cell, cell, 2);
        // (scale amplitude, anchor in source pixels)
        let (amplitude, anchor) = match kind {
            CursorKind::Arrow => (0.025, vec2(26.0, 12.0)),
            CursorKind::Hand => (0.042, vec2(26.0, 12.0)),
            CursorKind::Move => (0.075, vec2(44.0, 30.0)),
            CursorKind::Resize => (0.07, vec2(40.0, 26.0)),
            CursorKind::ResizeH | CursorKind::ResizeV => (0.08, vec2(26.0, 12.0)),
            CursorKind::Text => (0.0, vec2(26.0, 12.0)),
        };
        let sheet_width = cell * FRAMES;
        let mut sheet = vec![0u8; sheet_width * cell * 4];
        for frame in 0..FRAMES {
            let phase = std::f32::consts::TAU * frame as f32 / FRAMES as f32;
            let pulse = 0.5 - 0.5 * phase.cos();
            let scale = 1.0 + amplitude * pulse;
            let opacity = if kind == CursorKind::Text {
                1.0 - 0.45 * pulse
            } else {
                1.0
            };
            let glow_intensity = if kind == CursorKind::Text {
                0.2 + 0.35 * pulse
            } else {
                0.16 + 0.42 * pulse
            };
            for y in 0..cell {
                for x in 0..cell {
                    let px = x as f32 + 0.5;
                    let py = y as f32 + 0.5;
                    let sx = anchor.x + (px - anchor.x) / scale;
                    let sy = anchor.y + (py - anchor.y) / scale;
                    let base_a = sample(&alpha, cell, cell, sx, sy) * opacity;
                    let base_l = sample(&luma, cell, cell, sx, sy);
                    let halo =
                        (sample(&glow, cell, cell, sx, sy) * glow_intensity).clamp(0.0, 0.85);
                    let out_a = base_a + halo * (1.0 - base_a);
                    let premul = base_l * base_a + halo * (1.0 - base_a);
                    let out_l = if out_a > 0.0001 {
                        (premul / out_a).clamp(0.0, 1.0)
                    } else {
                        0.0
                    };
                    let offset = (y * sheet_width + frame * cell + x) * 4;
                    let value = (out_l * 255.0).round() as u8;
                    sheet[offset] = value;
                    sheet[offset + 1] = value;
                    sheet[offset + 2] = value;
                    sheet[offset + 3] = (out_a * 255.0).round() as u8;
                }
            }
        }
        sheet
    }

    #[test]
    #[ignore]
    fn dump_cursor_sheets() {
        let dir = std::path::Path::new("assets/cursors");
        std::fs::create_dir_all(dir).unwrap();
        let variants = [
            (
                "outline",
                legacy::Paint {
                    stroke: Color32::WHITE,
                    fill: Color32::BLACK,
                },
            ),
            (
                "solid",
                legacy::Paint {
                    stroke: Color32::BLACK,
                    fill: Color32::WHITE,
                },
            ),
        ];
        for (variant, paint) in variants {
            for (name, kind) in ORDER {
                let sheet = build_sheet(kind, paint);
                let path = dir.join(format!("{variant}_{name}.png"));
                image::save_buffer(
                    &path,
                    &sheet,
                    SOURCE_CELL * FRAMES as u32,
                    SOURCE_CELL,
                    image::ColorType::Rgba8,
                )
                .unwrap();
                eprintln!("wrote {}", path.display());
            }
        }
    }
}
