//! Global threat map drawn in the Robinson projection.
//!
//! The map uses the classic rounded world outline (curved sides, flattened
//! poles) seen in printed atlases, and animates DDoS attacks as meteors
//! flying from source to target.

use egui::{Align2, Color32, FontId, Painter, Pos2, Rect, Shape, Stroke, pos2, vec2};

use crate::app::theme::THEME;
use crate::modules::globe::land::LAND;
use crate::services::location::Fix;
use crate::services::threats::{Attack, ThreatFeed};
use crate::ui::components::panel::clamp_text;

#[derive(Clone, Copy)]
pub struct MapHits {
    pub close: Rect,
}

impl Default for MapHits {
    fn default() -> Self {
        Self {
            close: Rect::NOTHING,
        }
    }
}

const SOURCES: [&str; 6] = [
    "RADWARE LIVE THREAT MAP",
    "NETSCOUT CYBER THREAT HORIZON",
    "SOCRADAR DDoS INTELLIGENCE",
    "DIGITAL ATTACK MAP",
    "CLOUDFLARE RADAR",
    "FLOWTRIQ LIVE DDoS MAP",
];

pub fn draw_threat_map(
    painter: &Painter,
    screen: Rect,
    time: f32,
    feed: &ThreatFeed,
    fix: Option<&Fix>,
    cursor: Option<Pos2>,
) -> MapHits {
    feed.tick();

    // Dim the desktop behind the overlay, then draw a compact centred panel.
    painter.rect_filled(screen, 0.0, Color32::from_rgba_unmultiplied(0, 0, 0, 210));
    let frame = Rect::from_center_size(
        screen.center(),
        vec2(screen.width() * 0.78, screen.height() * 0.74),
    );
    painter.rect_filled(frame, 6.0, Color32::from_rgb(2, 8, 5));
    painter.rect_stroke(
        frame,
        6.0,
        Stroke::new(1.0, THEME.accent),
        egui::StrokeKind::Inside,
    );
    painter.rect_stroke(
        frame.shrink(2.0),
        5.0,
        Stroke::new(1.0, THEME.line),
        egui::StrokeKind::Inside,
    );

    painter.text(
        pos2(frame.min.x + 16.0, frame.min.y + 18.0),
        Align2::LEFT_CENTER,
        crate::app::i18n::tr("全球 // 威胁地图", "GLOBAL // THREAT MAP"),
        FontId::monospace(12.0),
        THEME.accent,
    );
    painter.text(
        pos2(frame.min.x + 224.0, frame.min.y + 18.0),
        Align2::LEFT_CENTER,
        crate::app::i18n::tr(
            "全球网络安全态势 · DDoS 实时可视化",
            "GLOBAL CYBER THREAT PICTURE · DDoS LIVE VISUALISATION",
        ),
        FontId::monospace(8.0),
        THEME.muted,
    );
    painter.line_segment(
        [
            pos2(frame.min.x + 12.0, frame.min.y + 34.0),
            pos2(frame.max.x - 12.0, frame.min.y + 34.0),
        ],
        Stroke::new(1.0, THEME.line),
    );

    // Close button.
    let close = Rect::from_center_size(
        pos2(frame.max.x - 20.0, frame.min.y + 18.0),
        vec2(16.0, 16.0),
    );
    if cursor.is_some_and(|cursor| close.contains(cursor)) {
        painter.rect_filled(close, 3.0, THEME.panel_alt);
    }
    let glyph = close.shrink(4.0);
    painter.line_segment(
        [glyph.left_top(), glyph.right_bottom()],
        Stroke::new(1.5, THEME.accent),
    );
    painter.line_segment(
        [glyph.right_top(), glyph.left_bottom()],
        Stroke::new(1.5, THEME.accent),
    );

    // Live/simulated badge.
    let live = feed.live();
    let badge = Rect::from_center_size(
        pos2(frame.max.x - 104.0, frame.min.y + 18.0),
        vec2(118.0, 16.0),
    );
    painter.rect_filled(
        badge,
        3.0,
        if live {
            THEME.accent_dim
        } else {
            Color32::from_rgb(52, 44, 14)
        },
    );
    painter.rect_stroke(
        badge,
        3.0,
        Stroke::new(1.0, if live { THEME.accent } else { THEME.warn }),
        egui::StrokeKind::Inside,
    );
    painter.text(
        badge.center(),
        Align2::CENTER_CENTER,
        if live {
            crate::app::i18n::tr("实时 · RADWARE 数据源", "LIVE · RADWARE FEED")
        } else {
            crate::app::i18n::tr("模拟 · 离线", "SIMULATED · OFFLINE")
        },
        FontId::monospace(7.5),
        if live { THEME.accent } else { THEME.warn },
    );

    let body_top = frame.min.y + 42.0;
    let body_bottom = frame.max.y - 30.0;
    let side_width = 200.0;
    let map_slot = Rect::from_min_max(
        pos2(frame.min.x + 14.0, body_top),
        pos2(frame.max.x - side_width - 20.0, body_bottom),
    );
    draw_map_body(painter, map_slot, time, feed, fix);
    // Right column with the rolling attack list and the source list.
    let side = Rect::from_min_max(
        pos2(frame.max.x - side_width - 6.0, body_top),
        pos2(frame.max.x - 14.0, body_bottom),
    );
    draw_side_panel(painter, side, feed, cursor);

    // Footer strip.
    painter.line_segment(
        [
            pos2(frame.min.x + 12.0, frame.max.y - 26.0),
            pos2(frame.max.x - 12.0, frame.max.y - 26.0),
        ],
        Stroke::new(1.0, THEME.line),
    );
    painter.text(
        pos2(frame.min.x + 14.0, frame.max.y - 13.0),
        Align2::LEFT_CENTER,
        crate::app::i18n::tr(
            "弧线 = DDoS 攻击向量 · 罗宾逊投影 · 点击 ✕ 或 ESC 关闭",
            "ARC = DDoS ATTACK VECTOR · ROBINSON PROJECTION · CLICK ✕ OR ESC TO CLOSE",
        ),
        FontId::monospace(7.0),
        THEME.muted,
    );
    painter.text(
        pos2(frame.max.x - 14.0, frame.max.y - 13.0),
        Align2::RIGHT_CENTER,
        crate::app::i18n::pick(
            format!(
                "已观测 {} 次攻击 · {} 个数据源",
                feed.total(),
                SOURCES.len()
            ),
            format!(
                "{} ATTACKS OBSERVED · {} SOURCES",
                feed.total(),
                SOURCES.len()
            ),
        ),
        FontId::monospace(7.0),
        THEME.accent_dim,
    );

    MapHits { close }
}

/// Keeps the local longitude facing the viewer, slowly rotating over time.
/// Robinson projection coefficients sampled every 5° of latitude.
const ROBINSON_X: [f32; 19] = [
    1.0000, 0.9986, 0.9954, 0.9900, 0.9822, 0.9730, 0.9600, 0.9427, 0.9216, 0.8962, 0.8679, 0.8350,
    0.7986, 0.7597, 0.7186, 0.6732, 0.6213, 0.5722, 0.5322,
];
const ROBINSON_Y: [f32; 19] = [
    0.0000, 0.0620, 0.1240, 0.1860, 0.2480, 0.3100, 0.3720, 0.4340, 0.4958, 0.5571, 0.6176, 0.6769,
    0.7346, 0.7903, 0.8435, 0.8936, 0.9394, 0.9761, 1.0000,
];
const MAP_WIDTH: f32 = 2.0 * 0.8487 * std::f32::consts::PI;
const MAP_HEIGHT: f32 = 2.0 * 1.3523;

/// Projects a geographic coordinate into Robinson map units.
fn robinson(lat: f32, lon: f32) -> (f32, f32) {
    let lat = lat.clamp(-90.0, 90.0);
    let index = (lat.abs() / 5.0).min(18.0);
    let low = index.floor() as usize;
    let high = (low + 1).min(18);
    let t = index - low as f32;
    let x = ROBINSON_X[low] + (ROBINSON_X[high] - ROBINSON_X[low]) * t;
    let y = ROBINSON_Y[low] + (ROBINSON_Y[high] - ROBINSON_Y[low]) * t;
    (0.8487 * x * lon.to_radians(), 1.3523 * y * lat.signum())
}

fn fit_map(slot: Rect) -> Rect {
    let scale = (slot.width() / MAP_WIDTH).min(slot.height() / MAP_HEIGHT);
    Rect::from_center_size(slot.center(), vec2(MAP_WIDTH * scale, MAP_HEIGHT * scale))
}

fn geo_to_map(map: Rect, lat: f32, lon: f32) -> Pos2 {
    let (x, y) = robinson(lat, lon);
    let scale = map.width() / MAP_WIDTH;
    pos2(map.center().x + x * scale, map.center().y - y * scale)
}

/// Closed outline of the projected world: curved sides and flat pole edges.
fn map_outline(map: Rect) -> Vec<Pos2> {
    let mut outline = Vec::with_capacity(74);
    for lat in (-90..=90).step_by(5) {
        outline.push(geo_to_map(map, lat as f32, 180.0));
    }
    for lat in (-90..=90).rev().step_by(5) {
        outline.push(geo_to_map(map, lat as f32, -180.0));
    }
    outline
}

fn draw_map_body(painter: &Painter, slot: Rect, time: f32, feed: &ThreatFeed, fix: Option<&Fix>) {
    let map = fit_map(slot);

    // Rounded world plate: curved sides, flattened poles, slightly filled so
    // the outline reads as a map rather than a plain rectangle.
    painter.add(Shape::convex_polygon(
        map_outline(map),
        Color32::from_rgb(3, 13, 9),
        Stroke::new(1.0, Color32::from_rgba_unmultiplied(47, 163, 107, 150)),
    ));

    // Graticule: parallels narrow towards the poles, meridians bow outwards.
    for lat in (-75..=75).step_by(15) {
        let major = lat % 45 == 0;
        let color = if major {
            Color32::from_rgba_unmultiplied(47, 163, 107, 52)
        } else {
            Color32::from_rgba_unmultiplied(47, 163, 107, 26)
        };
        let mut line = Vec::with_capacity(37);
        for lon in (-180..=180).step_by(10) {
            line.push(geo_to_map(map, lat as f32, lon as f32));
        }
        painter.add(Shape::line(line, Stroke::new(1.0, color)));
    }
    for lon in (-180..=180).step_by(15) {
        let major = lon % 90 == 0;
        let color = if major {
            Color32::from_rgba_unmultiplied(47, 163, 107, 52)
        } else {
            Color32::from_rgba_unmultiplied(47, 163, 107, 26)
        };
        let mut line = Vec::with_capacity(37);
        for lat in (-90..=90).step_by(10) {
            line.push(geo_to_map(map, lat as f32, lon as f32));
        }
        painter.add(Shape::line(line, Stroke::new(1.0, color)));
    }

    // Continent outlines. Rings that cross the antimeridian are split into
    // runs so no false line is drawn across the map.
    for polygon in LAND {
        let mut run: Vec<Pos2> = Vec::with_capacity(polygon.len());
        let mut previous_lon: Option<f32> = None;
        let mut jumped = false;
        for (lon, lat) in polygon.iter() {
            if let Some(previous) = previous_lon
                && (lon - previous).abs() > 180.0
            {
                flush_run(painter, &mut run);
                jumped = true;
            }
            run.push(geo_to_map(map, *lat, *lon));
            previous_lon = Some(*lon);
        }
        if !jumped
            && run.len() > 2
            && let (Some(first), Some(last)) = (polygon.first(), polygon.last())
            && (first.0 - last.0).abs() <= 180.0
        {
            run.push(run[0]);
        }
        flush_run(painter, &mut run);
    }

    // Longitude ticks below the flattened south pole edge.
    for lon in (-180..=180).step_by(60) {
        let point = geo_to_map(map, -90.0, lon as f32);
        painter.text(
            pos2(point.x + 2.0, map.max.y + 2.0),
            Align2::LEFT_TOP,
            format!("{lon}"),
            FontId::monospace(6.0),
            THEME.muted,
        );
    }

    // Local position marker.
    if let Some(fix) = fix {
        let point = geo_to_map(map, fix.lat as f32, fix.lon as f32);
        let pulse = 1.0 + ((time * 1.8).sin() * 0.5 + 0.5) * 5.0;
        painter.circle_stroke(
            point,
            pulse + 2.0,
            Stroke::new(1.0, with_alpha(THEME.warn, 120.0)),
        );
        painter.circle_filled(point, 3.0, THEME.warn);
        painter.circle_stroke(point, 7.0, Stroke::new(1.0, THEME.warn));
        painter.text(
            point + vec2(6.0, -5.0),
            Align2::LEFT_BOTTOM,
            crate::app::i18n::tr("当前", "YOU"),
            FontId::monospace(7.0),
            THEME.warn,
        );
    }

    // Meteors travelling between source and target.
    for attack in feed.attacks() {
        draw_meteor(painter, map, &attack);
    }
}

fn flush_run(painter: &Painter, run: &mut Vec<Pos2>) {
    if run.len() > 1 {
        painter.add(Shape::line(
            std::mem::take(run),
            Stroke::new(1.0, Color32::from_rgba_unmultiplied(47, 163, 107, 158)),
        ));
    }
    run.clear();
}

fn draw_meteor(painter: &Painter, map: Rect, attack: &Attack) {
    let age = attack.born.elapsed().as_secs_f32();
    if age > attack.duration + 1.2 {
        return;
    }
    let from = geo_to_map(map, attack.from.0, attack.from.1);
    let to = geo_to_map(map, attack.to.0, attack.to.1);
    let distance = from.distance(to);
    if distance < 2.0 {
        return;
    }
    let control = Pos2::new(
        (from.x + to.x) * 0.5,
        (from.y + to.y) * 0.5 - distance * 0.28 - 10.0,
    );

    let progress = (age / attack.duration).clamp(0.0, 1.0);
    let fade = if progress < 0.9 {
        1.0
    } else {
        (1.0 - (progress - 0.9) / 0.25).max(0.0)
    };

    // Faint route.
    let mut route = Vec::with_capacity(21);
    for step in 0..=20 {
        route.push(bezier(from, control, to, step as f32 / 20.0));
    }
    painter.add(Shape::line(
        route,
        Stroke::new(1.0, Color32::from_rgba_unmultiplied(47, 163, 107, 34)),
    ));

    // Travelling head with a comet tail.
    let head = bezier(from, control, to, progress);
    let mut tail = Vec::with_capacity(9);
    for step in 0..9 {
        let t = (progress - step as f32 * 0.028).clamp(0.0, 1.0);
        tail.push(bezier(from, control, to, t));
    }
    for index in 1..tail.len() {
        let alpha = fade * (1.0 - index as f32 / 9.0) * 225.0;
        painter.line_segment(
            [tail[index], tail[index - 1]],
            Stroke::new(1.8, with_alpha(THEME.accent, alpha)),
        );
    }
    if progress < 1.0 {
        painter.circle_filled(head, 6.0, with_alpha(THEME.accent, fade * 40.0));
        painter.circle_filled(
            head,
            2.0,
            with_alpha(Color32::from_rgb(235, 255, 245), fade * 235.0),
        );
    }

    // Impact ripple at the destination.
    if progress > 0.72 {
        let ring = ((progress - 0.72) / 0.28).clamp(0.0, 1.0);
        painter.circle_stroke(
            to,
            2.0 + ring * 12.0,
            Stroke::new(1.2, with_alpha(THEME.warn, (1.0 - ring) * 200.0 * fade)),
        );
        painter.circle_filled(to, 1.8, with_alpha(THEME.warn, (1.0 - ring) * 255.0 * fade));
    }
}

fn bezier(a: Pos2, control: Pos2, b: Pos2, t: f32) -> Pos2 {
    let one = 1.0 - t;
    Pos2::new(
        one * one * a.x + 2.0 * one * t * control.x + t * t * b.x,
        one * one * a.y + 2.0 * one * t * control.y + t * t * b.y,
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

fn draw_side_panel(painter: &Painter, side: Rect, feed: &ThreatFeed, cursor: Option<Pos2>) {
    painter.rect_filled(side, 3.0, Color32::from_rgb(2, 9, 6));
    painter.rect_stroke(
        side,
        3.0,
        Stroke::new(1.0, THEME.line),
        egui::StrokeKind::Inside,
    );
    let mut y = side.min.y + 12.0;
    painter.text(
        pos2(side.min.x + 8.0, y),
        Align2::LEFT_TOP,
        crate::app::i18n::tr("实时攻击", "LIVE ATTACKS"),
        FontId::monospace(8.0),
        THEME.muted,
    );
    painter.text(
        pos2(side.max.x - 8.0, y),
        Align2::RIGHT_TOP,
        crate::app::i18n::pick(
            format!("总计 // {}", feed.total()),
            format!("TOTAL // {}", feed.total()),
        ),
        FontId::monospace(8.0),
        THEME.accent_dim,
    );
    y += 16.0;
    painter.line_segment(
        [pos2(side.min.x + 6.0, y), pos2(side.max.x - 6.0, y)],
        Stroke::new(1.0, THEME.line),
    );
    y += 6.0;

    let mut attacks = feed.attacks();
    attacks.sort_by_key(|attack| std::cmp::Reverse(attack.born));
    let row_height = 27.0;
    let rows = (((side.max.y - 96.0 - y) / row_height) as usize).clamp(1, 10);
    for (index, attack) in attacks.iter().take(rows).enumerate() {
        let row = Rect::from_min_size(
            pos2(side.min.x + 5.0, y + index as f32 * row_height),
            vec2(side.width() - 10.0, row_height - 2.0),
        );
        let hovered = cursor.is_some_and(|cursor| row.contains(cursor));
        if hovered || index % 2 == 1 {
            painter.rect_filled(
                row,
                2.0,
                if hovered {
                    THEME.panel_alt
                } else {
                    THEME.panel
                },
            );
        }
        let age = attack.born.elapsed().as_secs_f32();
        let alpha = (1.0 - (age / 10.0)).clamp(0.0, 1.0);
        let tone = Color32::from_rgba_unmultiplied(
            THEME.accent.r(),
            THEME.accent.g(),
            THEME.accent.b(),
            (alpha * 255.0) as u8,
        );
        painter.text(
            pos2(row.min.x + 4.0, row.min.y + 8.0),
            Align2::LEFT_CENTER,
            format!(
                "{} → {}",
                clamp_text(&attack.origin, 9),
                clamp_text(&attack.target, 9)
            ),
            FontId::monospace(7.5),
            tone,
        );
        painter.text(
            pos2(row.min.x + 4.0, row.min.y + 19.0),
            Align2::LEFT_CENTER,
            clamp_text(&attack.kind, 17),
            FontId::monospace(6.5),
            THEME.muted,
        );
        painter.text(
            pos2(row.max.x - 4.0, row.min.y + 19.0),
            Align2::RIGHT_CENTER,
            format!("{age:.1}s"),
            FontId::monospace(6.5),
            THEME.muted,
        );
    }

    // Source attribution list pinned to the bottom of the column.
    let list_top = side.max.y - 86.0;
    painter.line_segment(
        [
            pos2(side.min.x + 6.0, list_top - 8.0),
            pos2(side.max.x - 6.0, list_top - 8.0),
        ],
        Stroke::new(1.0, THEME.line),
    );
    painter.text(
        pos2(side.min.x + 8.0, list_top),
        Align2::LEFT_TOP,
        crate::app::i18n::tr("数据源", "FEED SOURCES"),
        FontId::monospace(7.0),
        THEME.muted,
    );
    for (index, source) in SOURCES.iter().enumerate() {
        painter.text(
            pos2(side.min.x + 8.0, list_top + 11.0 + index as f32 * 9.5),
            Align2::LEFT_TOP,
            format!("· {source}"),
            FontId::monospace(6.0),
            THEME.accent_dim,
        );
    }
    let mode = if feed.live() {
        (
            crate::app::i18n::tr("模式 // 实时", "MODE // LIVE"),
            THEME.accent,
        )
    } else {
        (
            crate::app::i18n::tr("模式 // 模拟（离线）", "MODE // SIMULATED (OFFLINE)"),
            THEME.warn,
        )
    };
    painter.text(
        pos2(side.max.x - 8.0, side.max.y - 8.0),
        Align2::RIGHT_BOTTOM,
        mode.0,
        FontId::monospace(6.5),
        mode.1,
    );
}
