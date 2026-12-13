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
        self.frame.fill(pack(clear));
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

        for clipped in primitives.iter() {
            let Primitive::Mesh(mesh) = &clipped.primitive else {
                continue;
            };
            let Some(texture) = self.textures.get(&mesh.texture_id) else {
                continue;
            };
            for triangle in mesh.indices.as_chunks::<3>().0 {
                let v0 = mesh.vertices[triangle[0] as usize];
                let v1 = mesh.vertices[triangle[1] as usize];
                let v2 = mesh.vertices[triangle[2] as usize];
                raster_triangle(
                    &mut self.frame,
                    width,
                    height,
                    texture,
                    clipped.clip_rect,
                    &v0,
                    &v1,
                    &v2,
                );
            }
        }
    }

    pub fn pixels(&self) -> &[u32] {
        &self.frame
    }
}

fn pack(color: Color32) -> u32 {
    let [r, g, b, a] = color.to_array();
    ((a as u32) << 24) | ((r as u32) << 16) | ((g as u32) << 8) | b as u32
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

    let min_x = p0.x.min(p1.x).min(p2.x).max(clip.min.x).max(0.0).floor() as i32;
    let max_x =
        p0.x.max(p1.x)
            .max(p2.x)
            .min(clip.max.x)
            .min(width as f32)
            .ceil() as i32;
    let min_y = p0.y.min(p1.y).min(p2.y).max(clip.min.y).max(0.0).floor() as i32;
    let max_y =
        p0.y.max(p1.y)
            .max(p2.y)
            .min(clip.max.y)
            .min(height as f32)
            .ceil() as i32;
    if min_x >= max_x || min_y >= max_y {
        return;
    }

    let c0 = v0.color.to_array();
    let c1 = v1.color.to_array();
    let c2 = v2.color.to_array();

    let inv = 1.0 / denom;
    // Incremental barycentric weights remove two divisions per pixel.
    let dw0_dx = (p1.y - p2.y) * inv;
    let dw1_dx = (p2.y - p0.y) * inv;
    let base_x = min_x as f32 + 0.5;

    // Most HUD pixels come from flat-coloured panels/lines: one texture
    // sample and one blend factor are enough, which avoids per-pixel
    // bilinear sampling and float colour interpolation.
    if v0.color == v1.color && v1.color == v2.color && v0.uv == v1.uv && v1.uv == v2.uv {
        let texel = sample_nearest(texture, v0.uv.x, v0.uv.y);
        let alpha = (c0[3] as f32 / 255.0) * texel[3];
        if alpha <= 0.001 {
            return;
        }
        let alpha255 = (alpha * 255.0).round().clamp(0.0, 255.0) as u32;
        let inv_alpha = 255 - alpha255;
        let src_r = (c0[0] as f32 * texel[0] * texel[3])
            .round()
            .clamp(0.0, 255.0) as u32;
        let src_g = (c0[1] as f32 * texel[1] * texel[3])
            .round()
            .clamp(0.0, 255.0) as u32;
        let src_b = (c0[2] as f32 * texel[2] * texel[3])
            .round()
            .clamp(0.0, 255.0) as u32;

        // Opaque fills (panel bodies, window frames) need no blending at all.
        if alpha255 >= 255 {
            let value = (0xff << 24) | (src_r << 16) | (src_g << 8) | src_b;
            for y in min_y..max_y {
                let py = y as f32 + 0.5;
                let mut w0 = ((p1.y - p2.y) * (base_x - p2.x) + (p2.x - p1.x) * (py - p2.y)) * inv;
                let mut w1 = ((p2.y - p0.y) * (base_x - p2.x) + (p0.x - p2.x) * (py - p2.y)) * inv;
                let row = y as usize * width;
                for x in min_x..max_x {
                    if w0 >= -1e-4 && w1 >= -1e-4 && 1.0 - w0 - w1 >= -1e-4 {
                        frame[row + x as usize] = value;
                    }
                    w0 += dw0_dx;
                    w1 += dw1_dx;
                }
            }
            return;
        }

        for y in min_y..max_y {
            let py = y as f32 + 0.5;
            let mut w0 = ((p1.y - p2.y) * (base_x - p2.x) + (p2.x - p1.x) * (py - p2.y)) * inv;
            let mut w1 = ((p2.y - p0.y) * (base_x - p2.x) + (p0.x - p2.x) * (py - p2.y)) * inv;
            let row = y as usize * width;
            for x in min_x..max_x {
                if w0 >= -1e-4 && w1 >= -1e-4 && 1.0 - w0 - w1 >= -1e-4 {
                    let idx = row + x as usize;
                    let dst = frame[idx];
                    let dr = (dst >> 16) & 0xff;
                    let dg = (dst >> 8) & 0xff;
                    let db = dst & 0xff;
                    let r = (src_r + (dr * inv_alpha + 127) / 255).min(255);
                    let g = (src_g + (dg * inv_alpha + 127) / 255).min(255);
                    let b = (src_b + (db * inv_alpha + 127) / 255).min(255);
                    frame[idx] = (0xff << 24) | (r << 16) | (g << 8) | b;
                }
                w0 += dw0_dx;
                w1 += dw1_dx;
            }
        }
        return;
    }

    for y in min_y..max_y {
        let py = y as f32 + 0.5;
        let mut w0 = ((p1.y - p2.y) * (base_x - p2.x) + (p2.x - p1.x) * (py - p2.y)) * inv;
        let mut w1 = ((p2.y - p0.y) * (base_x - p2.x) + (p0.x - p2.x) * (py - p2.y)) * inv;
        let row = y as usize * width;
        for x in min_x..max_x {
            let w2 = 1.0 - w0 - w1;
            if w0 >= -1e-4 && w1 >= -1e-4 && w2 >= -1e-4 {
                let u = w0 * v0.uv.x + w1 * v1.uv.x + w2 * v2.uv.x;
                let v = w0 * v0.uv.y + w1 * v1.uv.y + w2 * v2.uv.y;
                let texel = sample_bilinear(texture, u, v);

                let cr = (w0 * c0[0] as f32 + w1 * c1[0] as f32 + w2 * c2[0] as f32) / 255.0;
                let cg = (w0 * c0[1] as f32 + w1 * c1[1] as f32 + w2 * c2[1] as f32) / 255.0;
                let cb = (w0 * c0[2] as f32 + w1 * c1[2] as f32 + w2 * c2[2] as f32) / 255.0;
                let ca = (w0 * c0[3] as f32 + w1 * c1[3] as f32 + w2 * c2[3] as f32) / 255.0;

                // Vertex colors are premultiplied; multiply by the texture
                // (which stores coverage in alpha) and blend over the frame.
                let alpha = ca * texel[3];
                if alpha > 0.001 {
                    let src_r = cr * texel[0] * texel[3] * 255.0;
                    let src_g = cg * texel[1] * texel[3] * 255.0;
                    let src_b = cb * texel[2] * texel[3] * 255.0;

                    let idx = row + x as usize;
                    let dst = frame[idx];
                    let dr = ((dst >> 16) & 0xff) as f32;
                    let dg = ((dst >> 8) & 0xff) as f32;
                    let db = (dst & 0xff) as f32;
                    let inv_a = 1.0 - alpha;

                    let r = (src_r + dr * inv_a).min(255.0) as u32;
                    let g = (src_g + dg * inv_a).min(255.0) as u32;
                    let b = (src_b + db * inv_a).min(255.0) as u32;
                    frame[idx] = (0xff << 24) | (r << 16) | (g << 8) | b;
                }
            }
            w0 += dw0_dx;
            w1 += dw1_dx;
        }
    }
}

fn sample_nearest(texture: &Texture, u: f32, v: f32) -> [f32; 4] {
    let tw = texture.width.max(1);
    let th = texture.height.max(1);
    let x = ((u.clamp(0.0, 1.0) * (tw - 1) as f32) as usize).min(tw - 1);
    let y = ((v.clamp(0.0, 1.0) * (th - 1) as f32) as usize).min(th - 1);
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
    let x = (u.clamp(0.0, 1.0) * (tw - 1.0)).max(0.0);
    let y = (v.clamp(0.0, 1.0) * (th - 1.0)).max(0.0);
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
