//! eDEX-UI style wireframe globe with a live network overlay.
//!
//! Lat/long grid spins around the polar axis, inclined satellite orbits sweep
//! above the surface, and every established remote connection is plotted as a
//! green meteor arcing away from the local position.

use egui::{Align2, Color32, FontId, Painter, Pos2, Rect, Shape, Stroke, pos2, vec2};

use crate::app::theme::THEME;
use crate::services::location::Fix;
use crate::services::netmon::Peer;
use crate::ui::components::panel::{clamp_text, panel};

pub mod land;

const TAU: f32 = std::f32::consts::TAU;
/// Earth's axial tilt, applied so the globe looks slightly canted.
pub(crate) const TILT: f32 = 0.408;
/// Maximum number of animated meteors drawn at once.
const MAX_METEORS: usize = 7;

pub fn draw_globe(
    painter: &Painter,
    rect: Rect,
    time: f32,
    fix: Option<&Fix>,
    peers: &[Peer],
    cursor: Option<Pos2>,
) {
    let inner = panel(painter, rect, "GLOBE // NETWATCH");
    if inner.height() < 40.0 {
        return;
    }
    let painter = painter.with_clip_rect(inner);
    let painter = &painter;

    let footer = 13.0;
    let area_bottom = inner.max.y - footer;
    let cx = inner.center().x;
    let cy = (inner.min.y + area_bottom) * 0.5 + 1.0;
    let r = ((area_bottom - inner.min.y).min(inner.width()) * 0.5 - 6.0).max(12.0);
    let spin = time * 0.22;

    draw_atmosphere(painter, cx, cy, r, time);
    draw_grid(painter, cx, cy, r, spin);
    draw_land(painter, cx, cy, r, spin);
    draw_orbits(painter, cx, cy, r, time);

    if let Some(fix) = fix {
        draw_links(painter, cx, cy, r, spin, time, fix, peers);
        draw_marker(painter, cx, cy, r, spin, time, fix);
    }

    let (coords, tag, color) = match fix {
        Some(fix) => (
            format!(
                "{:.0}°{}  {:.0}°{}",
                fix.lat.abs(),
                if fix.lat >= 0.0 { "N" } else { "S" },
                fix.lon.abs(),
                if fix.lon >= 0.0 { "E" } else { "W" },
            ),
            format!("{} {}", fix.source, clamp_text(&fix.label, 14)),
            THEME.accent,
        ),
        None => ("LOCATING…".to_string(), "WAIT".to_string(), THEME.muted),
    };
    painter.text(
        pos2(inner.min.x, inner.max.y - 1.0),
        Align2::LEFT_BOTTOM,
        coords,
        FontId::monospace(9.0),
        color,
    );
    painter.text(
        pos2(inner.max.x, inner.max.y - 1.0),
        Align2::RIGHT_BOTTOM,
        format!("{tag} · {} PEERS", peers.len()),
        FontId::monospace(8.0),
        if peers.is_empty() {
            THEME.muted
        } else {
            THEME.accent
        },
    );
    // Hover affordance: the whole panel opens the global threat map.
    if cursor.is_some_and(|cursor| rect.contains(cursor)) {
        painter.rect_stroke(
            Rect::from_min_max(inner.min, pos2(inner.max.x, inner.max.y - footer)),
            0.0,
            Stroke::new(1.0, with_alpha(THEME.accent, 110.0)),
            egui::StrokeKind::Inside,
        );
        painter.text(
            pos2(inner.max.x - 2.0, inner.min.y + 1.0),
            Align2::RIGHT_TOP,
            "OPEN ▸ THREAT MAP",
            FontId::monospace(6.5),
            with_alpha(THEME.accent, 200.0),
        );
    }
}

/// Continent outlines wrapped around the sphere. The polygons are deliberately
/// coarse; front-facing segments are brighter than the hidden hemisphere.
fn draw_land(painter: &Painter, cx: f32, cy: f32, r: f32, spin: f32) {
    let mut points = Vec::with_capacity(64);
    for polygon in land::LAND {
        points.clear();
        for (lon, lat) in polygon.iter() {
            points.push(project(*lat, *lon, spin));
        }
        if let Some(&first) = points.first() {
            points.push(first);
        }
        draw_curve_colored(
            painter,
            &points,
            cx,
            cy,
            r,
            Color32::from_rgb(60, 190, 130),
            (150.0, 26.0),
        );
    }
}

/// Faint body plus layered limb glow so the sphere reads as a volume.
fn draw_atmosphere(painter: &Painter, cx: f32, cy: f32, r: f32, time: f32) {
    painter.circle_filled(
        pos2(cx, cy),
        r,
        Color32::from_rgba_unmultiplied(7, 34, 22, 120),
    );
    // Terminator-side shading: a slightly offset darker disc.
    painter.circle_filled(
        pos2(cx + r * 0.16, cy + r * 0.10),
        r * 0.97,
        Color32::from_rgba_unmultiplied(0, 0, 0, 24),
    );
    for step in 0..4 {
        let alpha = 26.0 - step as f32 * 5.0;
        painter.circle_stroke(
            pos2(cx, cy),
            r + 1.5 + step as f32 * 2.0,
            Stroke::new(1.0, with_alpha(THEME.accent, alpha)),
        );
    }
    let pulse = (time * 0.7).sin() * 0.5 + 0.5;
    painter.circle_stroke(
        pos2(cx, cy),
        r + 7.0 + pulse * 2.0,
        Stroke::new(1.0, with_alpha(THEME.accent, 18.0)),
    );
    painter.circle_stroke(
        pos2(cx, cy),
        r,
        Stroke::new(1.0, Color32::from_rgba_unmultiplied(47, 163, 107, 130)),
    );
}

fn draw_grid(painter: &Painter, cx: f32, cy: f32, r: f32, spin: f32) {
    let mut points = Vec::with_capacity(49);
    for meridian in 0..16 {
        points.clear();
        let lon = meridian as f32 * 22.5;
        for step in 0..=48 {
            let lat = -90.0 + step as f32 * 3.75;
            points.push(project(lat, lon, spin));
        }
        draw_curve(painter, &points, cx, cy, r, 96.0, 22.0);
    }
    for lat in [-80.0, -60.0, -40.0, -20.0, 0.0, 20.0, 40.0, 60.0, 80.0] {
        points.clear();
        for step in 0..=48 {
            let lon = step as f32 * 7.5;
            points.push(project(lat, lon, spin));
        }
        let front = if lat == 0.0 { 130.0 } else { 85.0 };
        draw_curve(painter, &points, cx, cy, r, front, 18.0);
    }
}

/// Projects a lat/lon point (degrees) with a rotation around the polar axis.
/// Returns screen-space `(x, y, z)` where `z > 0` is the visible hemisphere.
pub(crate) fn project(lat: f32, lon: f32, spin: f32) -> (f32, f32, f32) {
    let (sin_lat, cos_lat) = lat.to_radians().sin_cos();
    let (sin_lon, cos_lon) = (lon.to_radians() + spin).sin_cos();
    let (x, y, z) = (cos_lat * sin_lon, sin_lat, cos_lat * cos_lon);
    tilt(x, y, z)
}

fn tilt(x: f32, y: f32, z: f32) -> (f32, f32, f32) {
    let (sin_t, cos_t) = TILT.sin_cos();
    (x, y * cos_t - z * sin_t, y * sin_t + z * cos_t)
}

fn draw_orbits(painter: &Painter, cx: f32, cy: f32, r: f32, time: f32) {
    struct Orbit {
        radius: f32,
        incline: f32,
        speed: f32,
        phase: f32,
        tone: Color32,
    }
    let orbits = [
        Orbit {
            radius: 1.16,
            incline: 0.55,
            speed: 0.9,
            phase: 0.0,
            tone: THEME.warn,
        },
        Orbit {
            radius: 1.3,
            incline: -0.75,
            speed: 0.62,
            phase: 2.1,
            tone: THEME.cyan,
        },
        Orbit {
            radius: 1.44,
            incline: 0.22,
            speed: 0.45,
            phase: 4.2,
            tone: THEME.accent,
        },
    ];

    let mut points = Vec::with_capacity(97);
    for orbit in &orbits {
        points.clear();
        for step in 0..=96 {
            let angle = step as f32 / 96.0 * TAU;
            points.push(orbit_point(angle, orbit.incline, orbit.radius));
        }
        draw_curve_colored(painter, &points, cx, cy, r, orbit.tone, (40.0, 12.0));

        let angle = time * orbit.speed + orbit.phase;
        for trail in (0..6).rev() {
            let (x, y, z) = orbit_point(angle - trail as f32 * 0.035, orbit.incline, orbit.radius);
            let alpha = if trail == 0 {
                255.0
            } else {
                120.0 - trail as f32 * 18.0
            };
            let radius = if trail == 0 { 2.0 } else { 1.0 };
            painter.circle_filled(
                pos2(cx + r * x, cy - r * y),
                radius,
                with_alpha(
                    orbit.tone,
                    alpha.max(0.0) * if z > -0.2 { 1.0 } else { 0.35 },
                ),
            );
        }
    }
}

fn orbit_point(angle: f32, incline: f32, radius: f32) -> (f32, f32, f32) {
    let (sin_a, cos_a) = angle.sin_cos();
    let (sin_i, cos_i) = incline.sin_cos();
    let (x, y, z) = (
        cos_a * radius,
        sin_a * radius * cos_i,
        sin_a * radius * sin_i,
    );
    tilt(x, y, z)
}

fn draw_marker(painter: &Painter, cx: f32, cy: f32, r: f32, spin: f32, time: f32, fix: &Fix) {
    let (x, y, z) = project(fix.lat as f32, fix.lon as f32, spin);
    if z <= 0.0 {
        return;
    }
    let point = pos2(cx + r * x, cy - r * y);
    let pulse = 1.5 + 2.5 * ((time * 2.2).sin() * 0.5 + 0.5);
    painter.circle_stroke(
        point,
        pulse + 1.5,
        Stroke::new(1.0, with_alpha(THEME.warn, 110.0)),
    );
    painter.circle_filled(point, 1.8, THEME.warn);
    painter.text(
        point + vec2(6.0, -5.0),
        Align2::LEFT_BOTTOM,
        "LOC",
        FontId::monospace(7.0),
        THEME.warn,
    );
}

/// Draws faint route arcs plus animated meteors from the local position to
/// every geolocated peer.
#[allow(clippy::too_many_arguments)]
fn draw_links(
    painter: &Painter,
    cx: f32,
    cy: f32,
    r: f32,
    spin: f32,
    time: f32,
    fix: &Fix,
    peers: &[Peer],
) {
    let start = unit(fix.lat as f32, fix.lon as f32);
    let mut points = Vec::with_capacity(26);
    let mut head_points = Vec::with_capacity(26);

    for (index, peer) in peers
        .iter()
        .filter(|peer| !peer.local)
        .take(MAX_METEORS)
        .enumerate()
    {
        let end = unit(peer.lat, peer.lon);
        let omega = dot(start, end).clamp(-1.0, 1.0).acos();
        if omega < 0.02 {
            continue;
        }

        // Static route, very dim.
        points.clear();
        for step in 0..=24 {
            let t = step as f32 / 24.0;
            let raised = slerp(
                start,
                end,
                omega,
                t,
                1.10 + 0.22 * (t * std::f32::consts::PI).sin(),
            );
            points.push(project_vec(raised, spin));
        }
        draw_curve_colored(painter, &points, cx, cy, r, THEME.accent, (26.0, 7.0));

        // Meteor: travel for 90% of the cycle, then pause briefly.
        let cycle = (time * 0.32 + index as f32 * 0.31) % 1.0;
        let t = (cycle / 0.9).min(1.0);
        let fade = (t * 14.0).min(1.0) * ((1.0 - t) * 10.0).min(1.0);
        if cycle <= 0.9 {
            head_points.clear();
            for step in 0..8 {
                let tail_t = (t - step as f32 * 0.022).clamp(0.0, 1.0);
                let raised = slerp(
                    start,
                    end,
                    omega,
                    tail_t,
                    1.10 + 0.22 * (tail_t * std::f32::consts::PI).sin(),
                );
                head_points.push(project_vec(raised, spin));
            }
            for (step, &(x, y, z)) in head_points.iter().enumerate() {
                if step > 0 {
                    let previous = head_points[step - 1];
                    let front = if z > -0.2 { 1.0 } else { 0.35 };
                    let alpha = (fade * (1.0 - step as f32 / 8.0) * 245.0 * front).max(0.0);
                    painter.line_segment(
                        [
                            pos2(cx + r * previous.0, cy - r * previous.1),
                            pos2(cx + r * x, cy - r * y),
                        ],
                        Stroke::new(2.0, with_alpha(THEME.accent, alpha)),
                    );
                }
            }
            if let Some(&(x, y, z)) = head_points.first() {
                let alpha = (fade * 255.0).max(0.0) * if z > 0.0 { 1.0 } else { 0.45 };
                let point = pos2(cx + r * x, cy - r * y);
                painter.circle_filled(point, 5.0, with_alpha(THEME.accent, alpha * 0.18));
                painter.circle_filled(point, 2.2, with_alpha(THEME.accent, alpha));
            }
        }

        // Destination marker and label stay visible between meteors.
        let (ex, ey, ez) = project(peer.lat, peer.lon, spin);
        if ez > 0.05 {
            let target = pos2(cx + r * ex, cy - r * ey);
            painter.circle_stroke(
                target,
                3.0,
                Stroke::new(1.0, with_alpha(THEME.accent, 120.0)),
            );
            painter.circle_filled(target, 1.2, with_alpha(THEME.accent, 170.0));
            painter.text(
                target + vec2(5.0, -4.0),
                Align2::LEFT_BOTTOM,
                clamp_text(&peer.place, 14),
                FontId::monospace(7.0),
                with_alpha(THEME.accent, 150.0),
            );
        }
    }
}

pub(crate) fn unit(lat: f32, lon: f32) -> [f32; 3] {
    let (sin_lat, cos_lat) = lat.to_radians().sin_cos();
    let (sin_lon, cos_lon) = lon.to_radians().sin_cos();
    [cos_lat * sin_lon, sin_lat, cos_lat * cos_lon]
}

pub(crate) fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// Spherical interpolation raised above the surface to form an arc.
pub(crate) fn slerp(a: [f32; 3], b: [f32; 3], omega: f32, t: f32, radius: f32) -> [f32; 3] {
    let sin_omega = omega.sin();
    let scale_a = ((1.0 - t) * omega).sin() / sin_omega;
    let scale_b = (t * omega).sin() / sin_omega;
    let mut v = [
        a[0] * scale_a + b[0] * scale_b,
        a[1] * scale_a + b[1] * scale_b,
        a[2] * scale_a + b[2] * scale_b,
    ];
    let len = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt().max(1e-5);
    v[0] = v[0] / len * radius;
    v[1] = v[1] / len * radius;
    v[2] = v[2] / len * radius;
    v
}

pub(crate) fn project_vec(v: [f32; 3], spin: f32) -> (f32, f32, f32) {
    let (sin_s, cos_s) = spin.sin_cos();
    let x = v[0] * cos_s + v[2] * sin_s;
    let z = -v[0] * sin_s + v[2] * cos_s;
    tilt(x, v[1], z)
}

fn draw_curve(
    painter: &Painter,
    points: &[(f32, f32, f32)],
    cx: f32,
    cy: f32,
    r: f32,
    front_alpha: f32,
    back_alpha: f32,
) {
    draw_curve_colored(
        painter,
        points,
        cx,
        cy,
        r,
        THEME.accent,
        (front_alpha, back_alpha),
    );
}

pub(crate) fn draw_curve_colored(
    painter: &Painter,
    points: &[(f32, f32, f32)],
    cx: f32,
    cy: f32,
    r: f32,
    tone: Color32,
    alpha: (f32, f32),
) {
    let (front_alpha, back_alpha) = alpha;
    let mut run: Vec<Pos2> = Vec::new();
    let mut run_front = true;
    let mut started = false;

    for &(x, y, z) in points {
        let front = z > 0.0;
        if !started {
            started = true;
            run_front = front;
        } else if front != run_front {
            if let Some(&last) = run.last() {
                run.push(last);
            }
            flush(painter, &mut run, run_front, tone, front_alpha, back_alpha);
            run_front = front;
        }
        run.push(pos2(cx + r * x, cy - r * y));
    }
    if started {
        flush(painter, &mut run, run_front, tone, front_alpha, back_alpha);
    }
}

fn flush(
    painter: &Painter,
    run: &mut Vec<Pos2>,
    front: bool,
    tone: Color32,
    front_alpha: f32,
    back_alpha: f32,
) {
    if run.len() >= 2 {
        let alpha = if front { front_alpha } else { back_alpha };
        let points = std::mem::take(run);
        painter.add(Shape::line(
            points,
            Stroke::new(1.0, with_alpha(tone, alpha)),
        ));
    } else {
        run.clear();
    }
}

fn with_alpha(color: Color32, alpha: f32) -> Color32 {
    Color32::from_rgba_unmultiplied(
        color.r(),
        color.g(),
        color.b(),
        alpha.clamp(0.0, 255.0) as u8,
    )
}
