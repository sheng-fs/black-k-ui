//! Shared panel chrome used by every HUD module.

use egui::{Align2, Color32, FontId, Painter, Rect, Stroke, StrokeKind, pos2, vec2};

use crate::app::theme::THEME;

/// Draws the panel frame and returns the inner content rect.
pub fn panel(painter: &Painter, rect: Rect, title: &str) -> Rect {
    painter.rect_filled(rect, 0.0, THEME.panel);
    // Hairline accent along the top edge adds depth without costing fills.
    painter.rect_filled(
        Rect::from_min_max(rect.min, pos2(rect.max.x, rect.min.y + 1.0)),
        0.0,
        THEME.accent.linear_multiply(0.22),
    );
    painter.rect_stroke(rect, 0.0, Stroke::new(1.0, THEME.line), StrokeKind::Inside);

    let tick = 8.0;
    let tick_color = THEME.line;
    let corners = [
        (rect.left_top(), vec2(tick, 0.0), vec2(0.0, tick)),
        (rect.right_top(), vec2(-tick, 0.0), vec2(0.0, tick)),
        (rect.left_bottom(), vec2(tick, 0.0), vec2(0.0, -tick)),
        (rect.right_bottom(), vec2(-tick, 0.0), vec2(0.0, -tick)),
    ];
    for (corner, dx, dy) in corners {
        painter.line_segment([corner, corner + dx], Stroke::new(1.0, tick_color));
        painter.line_segment([corner, corner + dy], Stroke::new(1.0, tick_color));
    }

    painter.circle_filled(
        pos2(rect.min.x + 9.0, rect.min.y + 17.0),
        2.0,
        THEME.accent_dim,
    );
    painter.text(
        pos2(rect.min.x + 16.0, rect.min.y + 17.0),
        Align2::LEFT_CENTER,
        title,
        FontId::monospace(10.0),
        THEME.muted,
    );

    painter.line_segment(
        [
            pos2(rect.min.x + 12.0, rect.min.y + 32.0),
            pos2(rect.max.x - 12.0, rect.min.y + 32.0),
        ],
        Stroke::new(1.0, THEME.line_soft),
    );

    Rect::from_min_max(
        pos2(rect.min.x + 14.0, rect.min.y + 42.0),
        pos2(rect.max.x - 14.0, rect.max.y - 10.0),
    )
}

/// One label/value row inside a panel. Returns the y used.
pub fn kv_row(
    painter: &Painter,
    inner: Rect,
    index: usize,
    label: &str,
    value: &str,
    value_color: Color32,
) -> f32 {
    let y = inner.min.y + 2.0 + index as f32 * 21.0;
    painter.text(
        pos2(inner.min.x, y),
        Align2::LEFT_TOP,
        label,
        FontId::monospace(10.0),
        THEME.muted,
    );
    painter.text(
        pos2(inner.max.x, y),
        Align2::RIGHT_TOP,
        value,
        FontId::monospace(10.5),
        value_color,
    );
    y
}

pub fn clamp_text(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        text.to_string()
    } else {
        let mut out: String = text.chars().take(max_chars.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}
