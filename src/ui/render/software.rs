//! CPU rasterizer for egui meshes.
//!
//! Software rendering keeps the compositor dependency-free (no EGL/GBM) and
//! works reliably on virtual GPUs. It consumes the same tessellated primitives
//! that a GPU backend would, so a GL backend can be added later behind the
//! same interface.

use std::collections::HashMap;

use egui::epaint::{ClippedPrimitive, Primitive, Vertex};
use egui::{Color32, Rect, TextureId, TexturesDelta};

struct Texture {
    width: usize,
    height: usize,
    pixels: Vec<Color32>,
}

pub struct SoftwareRenderer {
    width: usize,
    height: usize,
    textures: HashMap<TextureId, Texture>,
    frame: Vec<u32>,
    /// Logical points → physical pixels, applied when rasterizing.
    pixels_per_point: f32,
}

impl SoftwareRenderer {
    pub fn new(width: usize, height: usize) -> Self {
        Self {
            width,
            height,
            textures: HashMap::new(),
            frame: vec![0; width * height],
            pixels_per_point: 1.0,
        }
    }

    pub fn set_pixels_per_point(&mut self, scale: f32) {
        self.pixels_per_point = scale.max(0.1);
    }

    pub fn resize(&mut self, width: usize, height: usize) {
        if width == self.width && height == self.height {
            return;
        }
        self.width = width;
        self.height = height;
        self.frame = vec![0; width * height];
    }

    pub fn update_textures(&mut self, delta: &TexturesDelta) {
        for id in &delta.free {
            self.textures.remove(id);
        }

        for (id, patches) in &delta.set {
            for patch in patches {
                let image = match &patch.image {
                    egui::ImageData::Color(image) => image.clone(),
                };
                let iw = image.width();
                let ih = image.height();

                match patch.pos {
                    None => {
                        self.textures.insert(
                            *id,
                            Texture {
                                width: iw,
                                height: ih,
                                pixels: image.pixels().to_vec(),
                            },
                        );
                    }
                    Some([px, py]) => {
                        if let Some(texture) = self.textures.get_mut(id) {
                            for y in 0..ih {
                                for x in 0..iw {
                                    let (dx, dy) = (px + x, py + y);
                                    if dx < texture.width && dy < texture.height {
                                        texture.pixels[dy * texture.width + dx] =
                                            image.pixels()[y * iw + x];
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    pub fn paint(&mut self, primitives: &mut [ClippedPrimitive], clear: Color32) {
        let width = self.width;
        let height = self.height;
        let scale = self.pixels_per_point;

        // egui hands us logical points; convert the mesh into framebuffer pixels
        // once per frame (positions and clip rects scale together).
        for clipped in primitives.iter_mut() {
            clipped.clip_rect = Rect::from_min_max(
                egui::pos2(
                    clipped.clip_rect.min.x * scale,
                    clipped.clip_rect.min.y * scale,
                ),
                egui::pos2(
                    clipped.clip_rect.max.x * scale,
                    clipped.clip_rect.max.y * scale,
                ),
            );
            if let Primitive::Mesh(mesh) = &mut clipped.primitive {
                for vertex in &mut mesh.vertices {
                    vertex.pos *= scale;
                }
            }
        }

        if width == 0 || height == 0 {
            return;
        }

        // Split the framebuffer into horizontal bands and rasterize them in
        // parallel. Every band visits the primitives in their original order,
        // so blending stays identical to a single-threaded render while the
        // software compositor can use all available CPU cores.
        let primitives: &[ClippedPrimitive] = primitives;
        let textures = &self.textures;
        let cores = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(1);
        let max_bands = height.div_ceil(64).max(1);
        let band_count = (cores * 2).clamp(1, 16).min(max_bands);
        let band_height = height.div_ceil(band_count).max(1);
        let chunk_len = band_height * width;
        let frame = &mut self.frame;
        let actual_chunks = frame.len().div_ceil(chunk_len);
        std::thread::scope(|scope| {
            let mut index = 0usize;
            for chunk in frame.chunks_mut(chunk_len) {
                let band_h = chunk.len() / width;
                let band_top = index * band_height;
                index += 1;
                if index == actual_chunks {
                    paint_band(chunk, width, band_top, band_h, primitives, textures, clear);
                } else {
                    scope.spawn(move || {
                        paint_band(chunk, width, band_top, band_h, primitives, textures, clear);
                    });
                }
            }
        });
    }

    pub fn pixels(&self) -> &[u32] {
        &self.frame
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_band(
    frame: &mut [u32],
    width: usize,
    band_top: usize,
    band_height: usize,
    primitives: &[ClippedPrimitive],
    textures: &HashMap<TextureId, Texture>,
    clear: Color32,
) {
    frame.fill(pack(clear));
    let band_bottom = band_top + band_height;
    let shift = band_top as f32;
    for clipped in primitives {
        let Primitive::Mesh(mesh) = &clipped.primitive else {
            continue;
        };
        let Some(texture) = textures.get(&mesh.texture_id) else {
            continue;
        };
        let clip = clipped.clip_rect;
        if clip.max.y <= shift || clip.min.y >= band_bottom as f32 {
            continue;
        }
        if clip.max.x <= 0.0 || clip.min.x >= width as f32 {
            continue;
        }
        let local_clip = Rect::from_min_max(
            egui::pos2(clip.min.x, clip.min.y - shift),
            egui::pos2(clip.max.x, clip.max.y - shift),
        );
        if let Some(bounds) = rect_mesh_bounds(mesh)
            && let Some(paint) = flat_paint(mesh.vertices[0].color, texture, mesh.vertices[0].uv)
        {
            if bounds.3 <= shift || bounds.1 >= band_bottom as f32 {
                continue;
            }
            let local_bounds = (bounds.0, bounds.1 - shift, bounds.2, bounds.3 - shift);
            fill_rect(frame, width, band_height, local_bounds, local_clip, &paint);
            continue;
        }
        for triangle in mesh.indices.as_chunks::<3>().0 {
            let v0 = mesh.vertices[triangle[0] as usize];
            let v1 = mesh.vertices[triangle[1] as usize];
            let v2 = mesh.vertices[triangle[2] as usize];
            let min_y = v0.pos.y.min(v1.pos.y).min(v2.pos.y);
            let max_y = v0.pos.y.max(v1.pos.y).max(v2.pos.y);
            if max_y <= shift || min_y >= band_bottom as f32 {
                continue;
            }
            let mut a = v0;
            let mut b = v1;
            let mut c = v2;
            a.pos.y -= shift;
            b.pos.y -= shift;
            c.pos.y -= shift;
            raster_triangle(frame, width, band_height, texture, local_clip, &a, &b, &c);
        }
    }
}

fn pack(color: Color32) -> u32 {
    let [r, g, b, a] = color.to_array();
    ((a as u32) << 24) | ((r as u32) << 16) | ((g as u32) << 8) | b as u32
}

const EDGE_EPS: f32 = 1e-4;

#[derive(Clone, Copy)]
struct FlatPaint {
    opaque: bool,
    value: u32,
    src_r: u32,
    src_g: u32,
    src_b: u32,
    inv_alpha: u32,
}

fn flat_paint(color: Color32, texture: &Texture, uv: egui::Pos2) -> Option<FlatPaint> {
    let texel = sample_nearest(texture, uv.x, uv.y);
    let c = color.to_array();
    let alpha = (c[3] as f32 / 255.0) * texel[3];
    if alpha <= 0.001 {
        return None;
    }
    let alpha255 = (alpha * 255.0).round().clamp(0.0, 255.0) as u32;
    if alpha255 == 0 {
        return None;
    }
    let src_r = (c[0] as f32 * texel[0] * texel[3])
        .round()
        .clamp(0.0, 255.0) as u32;
    let src_g = (c[1] as f32 * texel[1] * texel[3])
        .round()
        .clamp(0.0, 255.0) as u32;
    let src_b = (c[2] as f32 * texel[2] * texel[3])
        .round()
        .clamp(0.0, 255.0) as u32;
    Some(FlatPaint {
        opaque: alpha255 >= 255,
        value: (0xff << 24) | (src_r << 16) | (src_g << 8) | src_b,
        src_r,
        src_g,
        src_b,
        inv_alpha: 255 - alpha255,
    })
}

fn div255(value: u32) -> u32 {
    let t = value + 128;
    (t + (t >> 8)) >> 8
}

fn fill_span(frame: &mut [u32], row: usize, x0: usize, x1: usize, paint: &FlatPaint) {
    if x1 <= x0 {
        return;
    }
    if paint.opaque {
        let span = &mut frame[row + x0..row + x1];
        if span.len() <= 8 {
            for px in span {
                *px = paint.value;
            }
        } else {
            span.fill(paint.value);
        }
        return;
    }
    for px in &mut frame[row + x0..row + x1] {
        let dst = *px;
        let dr = (dst >> 16) & 0xff;
        let dg = (dst >> 8) & 0xff;
        let db = dst & 0xff;
        let r = (paint.src_r + div255(dr * paint.inv_alpha)).min(255);
        let g = (paint.src_g + div255(dg * paint.inv_alpha)).min(255);
        let b = (paint.src_b + div255(db * paint.inv_alpha)).min(255);
        *px = (0xff << 24) | (r << 16) | (g << 8) | b;
    }
}

/// Returns the bounds of a flat-coloured, axis-aligned quad mesh.
fn rect_mesh_bounds(mesh: &egui::epaint::Mesh) -> Option<(f32, f32, f32, f32)> {
    if mesh.vertices.len() != 4 || mesh.indices.len() != 6 {
        return None;
    }
    let first = mesh.vertices[0];
    if mesh
        .vertices
        .iter()
        .any(|vertex| vertex.color != first.color || vertex.uv != first.uv)
    {
        return None;
    }
    let mut min_x = f32::INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    for vertex in &mesh.vertices {
        min_x = min_x.min(vertex.pos.x);
        min_y = min_y.min(vertex.pos.y);
        max_x = max_x.max(vertex.pos.x);
        max_y = max_y.max(vertex.pos.y);
    }
    if max_x - min_x < 0.5 || max_y - min_y < 0.5 {
        return None;
    }
    let mut corners = 0u8;
    for vertex in &mesh.vertices {
        let right = (vertex.pos.x - max_x).abs() < 1e-3;
        let left = (vertex.pos.x - min_x).abs() < 1e-3;
        let bottom = (vertex.pos.y - max_y).abs() < 1e-3;
        let top = (vertex.pos.y - min_y).abs() < 1e-3;
        if (!left && !right) || (!top && !bottom) {
            return None;
        }
        let bit = u8::from(right) | (u8::from(bottom) << 1);
        corners |= 1 << bit;
    }
    (corners == 0x0f).then_some((min_x, min_y, max_x, max_y))
}

fn fill_rect(
    frame: &mut [u32],
    width: usize,
    height: usize,
    bounds: (f32, f32, f32, f32),
    clip: Rect,
    paint: &FlatPaint,
) {
    let min_x = bounds.0.max(clip.min.x).max(0.0);
    let max_x = bounds.2.min(clip.max.x).min(width as f32);
    let min_y = bounds.1.max(clip.min.y).max(0.0);
    let max_y = bounds.3.min(clip.max.y).min(height as f32);
    if min_x >= max_x || min_y >= max_y {
        return;
    }
    let x0 = (min_x - 0.5).ceil().clamp(0.0, width as f32) as usize;
    let x1 = ((max_x - 0.5).floor() + 1.0).clamp(0.0, width as f32) as usize;
    let y0 = (min_y - 0.5).ceil().clamp(0.0, height as f32) as usize;
    let y1 = ((max_y - 0.5).floor() + 1.0).clamp(0.0, height as f32) as usize;
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    for y in y0..y1 {
        fill_span(frame, y * width, x0, x1, paint);
    }
}

/// One triangle edge evaluated row by row. Non-vertical edges move their
/// x-bound by a constant step per scanline, avoiding a division per row.
struct EdgeRow {
    a: f32,
    x: f32,
    dx: f32,
    vertical: bool,
    k: f32,
    dk: f32,
}

impl EdgeRow {
    fn new(a: f32, b: f32, c: f32, y_first: f32) -> Self {
        if a.abs() < 1e-9 {
            Self {
                a,
                x: 0.0,
                dx: 0.0,
                vertical: true,
                k: b * y_first + c,
                dk: b,
            }
        } else {
            Self {
                a,
                x: (-EDGE_EPS - b * y_first - c) / a,
                dx: -b / a,
                vertical: false,
                k: 0.0,
                dk: 0.0,
            }
        }
    }

    fn step(&mut self, lo: &mut f32, hi: &mut f32) -> bool {
        if self.vertical {
            let inside = self.k >= -EDGE_EPS;
            self.k += self.dk;
            return inside;
        }
        if self.a > 0.0 {
            *lo = lo.max(self.x);
        } else {
            *hi = hi.min(self.x);
        }
        self.x += self.dx;
        true
    }
}

fn row_span(edges: &mut [EdgeRow; 3], lo: f32, hi: f32, width: usize) -> Option<(usize, usize)> {
    let mut lo = lo;
    let mut hi = hi;
    let mut inside = true;
    for edge in edges.iter_mut() {
        if !edge.step(&mut lo, &mut hi) {
            inside = false;
        }
    }
    if !inside || lo >= hi {
        return None;
    }
    let x0 = (lo - 0.5).ceil().clamp(0.0, width as f32) as usize;
    let x1 = ((hi - 0.5).floor() + 1.0).clamp(0.0, width as f32) as usize;
    (x0 < x1).then_some((x0, x1))
}

#[allow(clippy::too_many_arguments)]
fn raster_triangle(
    frame: &mut [u32],
    width: usize,
    height: usize,
    texture: &Texture,
    clip: Rect,
    v0: &Vertex,
    v1: &Vertex,
    v2: &Vertex,
) {
    let p0 = v0.pos;
    let p1 = v1.pos;
    let p2 = v2.pos;

    let denom = (p1.y - p2.y) * (p0.x - p2.x) + (p2.x - p1.x) * (p0.y - p2.y);
    if denom.abs() < 1e-6 {
        return;
    }
    let inv = 1.0 / denom;
    let min_x = p0.x.min(p1.x).min(p2.x).max(clip.min.x).max(0.0);
    let max_x = p0.x.max(p1.x).max(p2.x).min(clip.max.x).min(width as f32);
    let min_y = p0.y.min(p1.y).min(p2.y).max(clip.min.y).max(0.0);
    let max_y = p0.y.max(p1.y).max(p2.y).min(clip.max.y).min(height as f32);
    if min_x >= max_x || min_y >= max_y {
        return;
    }
    let y0 = (min_y - 0.5).ceil().clamp(0.0, height as f32) as usize;
    let y1 = ((max_y - 0.5).floor() + 1.0).clamp(0.0, height as f32) as usize;
    if y0 >= y1 {
        return;
    }

    // Barycentric weights as linear functions of (x, y).
    let a0 = (p1.y - p2.y) * inv;
    let b0 = (p2.x - p1.x) * inv;
    let c0 = -(a0 * p2.x + b0 * p2.y);
    let a1 = (p2.y - p0.y) * inv;
    let b1 = (p0.x - p2.x) * inv;
    let c1 = -(a1 * p2.x + b1 * p2.y);
    let y_first = y0 as f32 + 0.5;
    let fresh_scan = || {
        [
            EdgeRow::new(a0, b0, c0, y_first),
            EdgeRow::new(a1, b1, c1, y_first),
            EdgeRow::new(-(a0 + a1), -(b0 + b1), 1.0 - c0 - c1, y_first),
        ]
    };

    // Flat-coloured surfaces (panels, lines, rounded rectangles) fill one
    // contiguous span per row without any per-pixel barycentric test.
    if v0.color == v1.color && v1.color == v2.color && v0.uv == v1.uv && v1.uv == v2.uv {
        let Some(paint) = flat_paint(v0.color, texture, v0.uv) else {
            return;
        };
        let mut scan = fresh_scan();
        for y in y0..y1 {
            let Some((xa, xb)) = row_span(&mut scan, min_x, max_x, width) else {
                continue;
            };
            fill_span(frame, y * width, xa, xb, &paint);
        }
        return;
    }

    let col0 = v0.color.to_array();
    let col1 = v1.color.to_array();
    let col2 = v2.color.to_array();

    // Anti-aliased shape edges share one white texel but have different
    // corner alphas; sample the texture once and only interpolate colours.
    if v0.uv == v1.uv && v1.uv == v2.uv {
        let texel = sample_nearest(texture, v0.uv.x, v0.uv.y);
        let tk = texel[3];
        if tk <= 0.001 {
            return;
        }
        let prepare = |c: [u8; 4]| {
            [
                c[0] as f32 * texel[0] * tk,
                c[1] as f32 * texel[1] * tk,
                c[2] as f32 * texel[2] * tk,
                c[3] as f32 * tk / 255.0,
            ]
        };
        let s0 = prepare(col0);
        let s1 = prepare(col1);
        let s2 = prepare(col2);
        let mut d = [0.0f32; 4];
        for k in 0..4 {
            d[k] = a0 * (s0[k] - s2[k]) + a1 * (s1[k] - s2[k]);
        }
        let mut scan = fresh_scan();
        for y in y0..y1 {
            let yf = y as f32 + 0.5;
            let Some((xa, xb)) = row_span(&mut scan, min_x, max_x, width) else {
                continue;
            };
            let xf = xa as f32 + 0.5;
            let w0 = a0 * xf + b0 * yf + c0;
            let w1 = a1 * xf + b1 * yf + c1;
            let w2 = 1.0 - w0 - w1;
            let mut sr = w0 * s0[0] + w1 * s1[0] + w2 * s2[0];
            let mut sg = w0 * s0[1] + w1 * s1[1] + w2 * s2[1];
            let mut sb = w0 * s0[2] + w1 * s1[2] + w2 * s2[2];
            let mut sa = w0 * s0[3] + w1 * s1[3] + w2 * s2[3];
            let row = y * width;
            for x in xa..xb {
                if sa > 0.001 {
                    let idx = row + x;
                    let dst = frame[idx];
                    let inv_a = 1.0 - sa;
                    let r = (sr + ((dst >> 16) & 0xff) as f32 * inv_a).min(255.0) as u32;
                    let g = (sg + ((dst >> 8) & 0xff) as f32 * inv_a).min(255.0) as u32;
                    let b = (sb + (dst & 0xff) as f32 * inv_a).min(255.0) as u32;
                    frame[idx] = (0xff << 24) | (r << 16) | (g << 8) | b;
                }
                sr += d[0];
                sg += d[1];
                sb += d[2];
                sa += d[3];
            }
        }
        return;
    }

    let c0f = [
        col0[0] as f32 / 255.0,
        col0[1] as f32 / 255.0,
        col0[2] as f32 / 255.0,
        col0[3] as f32 / 255.0,
    ];
    let c1f = [
        col1[0] as f32 / 255.0,
        col1[1] as f32 / 255.0,
        col1[2] as f32 / 255.0,
        col1[3] as f32 / 255.0,
    ];
    let c2f = [
        col2[0] as f32 / 255.0,
        col2[1] as f32 / 255.0,
        col2[2] as f32 / 255.0,
        col2[3] as f32 / 255.0,
    ];
    let du = a0 * (v0.uv.x - v2.uv.x) + a1 * (v1.uv.x - v2.uv.x);
    let dv = a0 * (v0.uv.y - v2.uv.y) + a1 * (v1.uv.y - v2.uv.y);
    let mut dc = [0.0f32; 4];
    for k in 0..4 {
        dc[k] = a0 * (c0f[k] - c2f[k]) + a1 * (c1f[k] - c2f[k]);
    }
    let mut scan = fresh_scan();
    for y in y0..y1 {
        let yf = y as f32 + 0.5;
        let Some((xa, xb)) = row_span(&mut scan, min_x, max_x, width) else {
            continue;
        };
        let xf = xa as f32 + 0.5;
        let w0 = a0 * xf + b0 * yf + c0;
        let w1 = a1 * xf + b1 * yf + c1;
        let w2 = 1.0 - w0 - w1;
        let mut u = w0 * v0.uv.x + w1 * v1.uv.x + w2 * v2.uv.x;
        let mut v = w0 * v0.uv.y + w1 * v1.uv.y + w2 * v2.uv.y;
        let mut cr = w0 * c0f[0] + w1 * c1f[0] + w2 * c2f[0];
        let mut cg = w0 * c0f[1] + w1 * c1f[1] + w2 * c2f[1];
        let mut cb = w0 * c0f[2] + w1 * c1f[2] + w2 * c2f[2];
        let mut ca = w0 * c0f[3] + w1 * c1f[3] + w2 * c2f[3];
        let row = y * width;
        for x in xa..xb {
            let texel = sample_bilinear(texture, u, v);
            // Vertex colors are premultiplied; multiply by the texture
            // (which stores coverage in alpha) and blend over the frame.
            let alpha = ca * texel[3];
            if alpha > 0.001 {
                let src_r = cr * texel[0] * texel[3] * 255.0;
                let src_g = cg * texel[1] * texel[3] * 255.0;
                let src_b = cb * texel[2] * texel[3] * 255.0;

                let idx = row + x;
                let dst = frame[idx];
                let inv_a = 1.0 - alpha;
                let r = (src_r + ((dst >> 16) & 0xff) as f32 * inv_a).min(255.0) as u32;
                let g = (src_g + ((dst >> 8) & 0xff) as f32 * inv_a).min(255.0) as u32;
                let b = (src_b + (dst & 0xff) as f32 * inv_a).min(255.0) as u32;
                frame[idx] = (0xff << 24) | (r << 16) | (g << 8) | b;
            }
            u += du;
            v += dv;
            cr += dc[0];
            cg += dc[1];
            cb += dc[2];
            ca += dc[3];
        }
    }
}

fn sample_nearest(texture: &Texture, u: f32, v: f32) -> [f32; 4] {
    let tw = texture.width.max(1);
    let th = texture.height.max(1);
    // Texture coordinates span [0, 1] across the whole image, so a UV of
    // (x + 0.5) / width addresses pixel x exactly like GL's texture().
    let x = ((u.clamp(0.0, 1.0) * tw as f32).floor() as usize).min(tw - 1);
    let y = ((v.clamp(0.0, 1.0) * th as f32).floor() as usize).min(th - 1);
    let pixel = texture.pixels[y * texture.width + x].to_array();
    [
        pixel[0] as f32 / 255.0,
        pixel[1] as f32 / 255.0,
        pixel[2] as f32 / 255.0,
        pixel[3] as f32 / 255.0,
    ]
}

fn sample_bilinear(texture: &Texture, u: f32, v: f32) -> [f32; 4] {
    let tw = texture.width.max(1) as f32;
    let th = texture.height.max(1) as f32;
    // Map to texel space with the half-texel offset used by GPU samplers.
    // Sampling font atlas quads at integer pixel positions then lands on the
    // glyph texel centres and stays sharp instead of blending neighbours.
    let x = (u * tw - 0.5).clamp(0.0, tw - 1.0);
    let y = (v * th - 0.5).clamp(0.0, th - 1.0);
    let x0 = x.floor() as usize;
    let y0 = y.floor() as usize;
    let x1 = (x0 + 1).min(texture.width.saturating_sub(1));
    let y1 = (y0 + 1).min(texture.height.saturating_sub(1));
    let fx = x - x0 as f32;
    let fy = y - y0 as f32;

    let p00 = texture.pixels[y0 * texture.width + x0].to_array();
    let p10 = texture.pixels[y0 * texture.width + x1].to_array();
    let p01 = texture.pixels[y1 * texture.width + x0].to_array();
    let p11 = texture.pixels[y1 * texture.width + x1].to_array();

    let mut out = [0.0f32; 4];
    for i in 0..4 {
        let top = p00[i] as f32 * (1.0 - fx) + p10[i] as f32 * fx;
        let bottom = p01[i] as f32 * (1.0 - fx) + p11[i] as f32 * fx;
        out[i] = (top * (1.0 - fy) + bottom * fy) / 255.0;
    }
    out
}
