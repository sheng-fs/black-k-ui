use egui::{Color32, Painter, Pos2, Rect, Stroke, StrokeKind, pos2};

use crate::app::theme::THEME;

/// Two-series line graph, drawn directly with line segments.
pub fn line_graph(painter: &Painter, rect: Rect, series: &[(&[f32], Color32)], floor_max: f32) {
    painter.rect_filled(rect, 0.0, Color32::from_rgb(5, 10, 13));
    painter.rect_stroke(
        rect,
        0.0,
        Stroke::new(1.0, THEME.line_soft),
        StrokeKind::Inside,
    );

    for step in 1..4 {
        let y = rect.min.y + rect.height() * step as f32 / 4.0;
        painter.line_segment(
            [pos2(rect.min.x, y), pos2(rect.max.x, y)],
            Stroke::new(1.0, THEME.line_soft),
        );
    }

    let mut max = floor_max.max(1.0);
    for (data, _) in series {
        for value in data.iter() {
            if *value > max {
                max = *value;
            }
        }
    }

    for (data, color) in series {
        if data.len() < 2 {
            continue;
        }
        let mut prev: Option<Pos2> = None;
        for (index, value) in data.iter().enumerate() {
            let x =
                rect.min.x + rect.width() * index as f32 / (data.len().saturating_sub(1)) as f32;
            let y = rect.max.y - (value / max).clamp(0.0, 1.0) * (rect.height() - 2.0) - 1.0;
            let point = pos2(x, y);
            if let Some(previous) = prev {
                painter.line_segment(
                    [previous, point],
                    Stroke::new(3.0, color.gamma_multiply(0.16)),
                );
                painter.line_segment([previous, point], Stroke::new(1.2, *color));
            }
            prev = Some(point);
        }
        if let Some(last) = prev {
            painter.circle_filled(last, 2.2, *color);
        }
    }

    // Baseline.
    painter.line_segment(
        [
            pos2(rect.min.x, rect.max.y - 1.0),
            pos2(rect.max.x, rect.max.y - 1.0),
        ],
        Stroke::new(1.0, THEME.line_soft),
    );
}
