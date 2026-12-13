use crate::app::theme::THEME;
use egui::{Color32, Painter, Rect, Stroke, StrokeKind, vec2};

pub fn bar(painter: &Painter, rect: Rect, fraction: f32, color: Color32) {
    painter.rect_filled(rect, 0.0, Color32::from_rgb(12, 21, 26));
    painter.rect_stroke(
        rect,
        0.0,
        Stroke::new(1.0, THEME.line_soft),
        StrokeKind::Inside,
    );

    let fraction = fraction.clamp(0.0, 1.0);
    if fraction > 0.0 {
        let filled = Rect::from_min_size(rect.min, vec2(rect.width() * fraction, rect.height()));
        painter.rect_filled(filled, 0.0, color);
    }
}

pub fn usage_color(percent: f32) -> Color32 {
    if percent < 55.0 {
        THEME.accent
    } else if percent < 82.0 {
        THEME.warn
    } else {
        THEME.danger
    }
}
