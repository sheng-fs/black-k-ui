//! GPU (EGL + GLES3) renderer for egui meshes.
//!
//! egui still does layout and tessellation; this backend uploads the resulting
//! meshes and textures to GLES and draws them into an offscreen framebuffer,
//! which is read back into the same `u32` frame layout the KMS presenter and
//! the capture pipeline expect. Keeping the readback here means every display,
//! screenshot and recording path works identically for both backends.

use std::collections::HashMap;
use std::ffi::{CStr, CString, c_char, c_int, c_uint, c_void};
use std::ptr::null;

use anyhow::{Result, bail};
use egui::epaint::{ClippedPrimitive, Primitive};
use egui::{Color32, Rect, TextureFilter, TextureId, TexturesDelta};

use crate::services::gl::{GlContext, GlInfo};

const GL_TEXTURE_2D: c_uint = 0x0DE1;
const GL_TEXTURE_MIN_FILTER: c_uint = 0x2801;
const GL_TEXTURE_MAG_FILTER: c_uint = 0x2800;
const GL_TEXTURE_WRAP_S: c_uint = 0x2802;
const GL_TEXTURE_WRAP_T: c_uint = 0x2803;
const GL_LINEAR: c_int = 0x2601;
const GL_NEAREST: c_int = 0x2600;
const GL_CLAMP_TO_EDGE: c_int = 0x812F;
const GL_RGBA: c_uint = 0x1908;
const GL_RGBA8: c_int = 0x8058;
const GL_UNSIGNED_BYTE: c_uint = 0x1401;
const GL_UNSIGNED_INT: c_uint = 0x1405;
const GL_FLOAT: c_uint = 0x1406;
const GL_TEXTURE0: c_uint = 0x84C0;
const GL_FRAMEBUFFER: c_uint = 0x8D40;
const GL_COLOR_ATTACHMENT0: c_uint = 0x8CE0;
const GL_FRAMEBUFFER_COMPLETE: c_uint = 0x8CD5;
const GL_VERTEX_SHADER: c_uint = 0x8B31;
const GL_FRAGMENT_SHADER: c_uint = 0x8B30;
const GL_COMPILE_STATUS: c_uint = 0x8B81;
const GL_LINK_STATUS: c_uint = 0x8B82;
const GL_ARRAY_BUFFER: c_uint = 0x8892;
const GL_ELEMENT_ARRAY_BUFFER: c_uint = 0x8893;
const GL_STREAM_DRAW: c_uint = 0x88E0;
const GL_BLEND: c_uint = 0x0BE2;
const GL_SCISSOR_TEST: c_uint = 0x0C11;
const GL_DEPTH_TEST: c_uint = 0x0B71;
const GL_CULL_FACE: c_uint = 0x0B44;
const GL_ONE: c_uint = 1;
const GL_ONE_MINUS_SRC_ALPHA: c_uint = 0x0303;
const GL_COLOR_BUFFER_BIT: c_uint = 0x0000_4000;
const GL_PACK_ALIGNMENT: c_uint = 0x0D05;
const GL_TRIANGLES: c_uint = 0x0004;

const VERTEX_SHADER: &str = "\
#version 300 es
precision highp float;
layout(location = 0) in vec2 a_pos;
layout(location = 1) in vec2 a_uv;
layout(location = 2) in vec4 a_color;
uniform vec2 u_size;
out vec2 v_uv;
out vec4 v_color;
void main() {
    vec2 p = a_pos / u_size;
    gl_Position = vec4(p.x * 2.0 - 1.0, 1.0 - p.y * 2.0, 0.0, 1.0);
    v_uv = a_uv;
    v_color = a_color;
}
";

const FRAGMENT_SHADER: &str = "\
#version 300 es
precision highp float;
uniform sampler2D u_tex;
in vec2 v_uv;
in vec4 v_color;
out vec4 out_color;
void main() {
    out_color = v_color * texture(u_tex, v_uv);
}
";

/// Matches egui's `Vertex` layout: position, UV, premultiplied sRGB colour.
#[repr(C)]
#[derive(Clone, Copy)]
struct GpuVertex {
    pos: [f32; 2],
    uv: [f32; 2],
    color: [u8; 4],
}

const VERTEX_STRIDE: c_int = std::mem::size_of::<GpuVertex>() as c_int;

pub struct GpuRenderer {
    width: usize,
    height: usize,
    pixels_per_point: f32,
    textures: HashMap<TextureId, u32>,
    fbo: u32,
    color: u32,
    program: u32,
    uniform_size: c_int,
    uniform_tex: c_int,
    vao: u32,
    vbo: u32,
    ibo: u32,
    verts: Vec<GpuVertex>,
    raw: Vec<u8>,
    frame: Vec<u32>,
    // Declared last so GL objects are released before the context goes away.
    ctx: GlContext,
}

impl GpuRenderer {
    pub fn new(card_path: &str, width: usize, height: usize) -> Result<Self> {
        let ctx = GlContext::new(card_path)?;
        ctx.make_current();
        let gl = ctx.gl;

        let vertex = unsafe { compile_shader(&ctx, GL_VERTEX_SHADER, VERTEX_SHADER)? };
        let fragment = unsafe { compile_shader(&ctx, GL_FRAGMENT_SHADER, FRAGMENT_SHADER)? };
        let program = unsafe { link_program(&ctx, vertex, fragment)? };
        unsafe {
            (gl.glDeleteShader)(vertex);
            (gl.glDeleteShader)(fragment);
        }

        let uniform_size = unsafe { (gl.glGetUniformLocation)(program, c"u_size".as_ptr()) };
        let uniform_tex = unsafe { (gl.glGetUniformLocation)(program, c"u_tex".as_ptr()) };

        let mut color = 0;
        unsafe { (gl.glGenTextures)(1, &mut color) };
        if color == 0 {
            bail!("glGenTextures failed");
        }
        unsafe {
            (gl.glBindTexture)(GL_TEXTURE_2D, color);
            (gl.glTexParameteri)(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_LINEAR);
            (gl.glTexParameteri)(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_LINEAR);
            (gl.glTexParameteri)(GL_TEXTURE_2D, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE);
            (gl.glTexParameteri)(GL_TEXTURE_2D, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE);
            (gl.glTexImage2D)(
                GL_TEXTURE_2D,
                0,
                GL_RGBA8,
                width as c_int,
                height as c_int,
                0,
                GL_RGBA,
                GL_UNSIGNED_BYTE,
                null(),
            );
        }

        let mut fbo = 0;
        unsafe { (gl.glGenFramebuffers)(1, &mut fbo) };
        if fbo == 0 {
            bail!("glGenFramebuffers failed");
        }
        unsafe {
            (gl.glBindFramebuffer)(GL_FRAMEBUFFER, fbo);
            (gl.glFramebufferTexture2D)(
                GL_FRAMEBUFFER,
                GL_COLOR_ATTACHMENT0,
                GL_TEXTURE_2D,
                color,
                0,
            );
            let status = (gl.glCheckFramebufferStatus)(GL_FRAMEBUFFER);
            (gl.glBindFramebuffer)(GL_FRAMEBUFFER, 0);
            if status != GL_FRAMEBUFFER_COMPLETE {
                bail!("offscreen framebuffer incomplete (0x{status:04x})");
            }
        }

        let mut vao = 0;
        let mut vbo = 0;
        let mut ibo = 0;
        unsafe {
            (gl.glGenVertexArrays)(1, &mut vao);
            (gl.glGenBuffers)(1, &mut vbo);
            (gl.glGenBuffers)(1, &mut ibo);
        }

        Ok(Self {
            width,
            height,
            pixels_per_point: 1.0,
            textures: HashMap::new(),
            fbo,
            color,
            program,
            uniform_size,
            uniform_tex,
            vao,
            vbo,
            ibo,
            verts: Vec::new(),
            raw: vec![0; width * height * 4],
            frame: vec![0; width * height],
            ctx,
        })
    }

    pub fn info(&self) -> &GlInfo {
        &self.ctx.info
    }

    pub fn set_pixels_per_point(&mut self, scale: f32) {
        self.pixels_per_point = scale.max(0.1);
    }

    pub fn resize(&mut self, width: usize, height: usize) {
        if width == self.width && height == self.height {
            return;
        }
        self.ctx.make_current();
        let gl = self.ctx.gl;
        unsafe {
            (gl.glBindTexture)(GL_TEXTURE_2D, self.color);
            (gl.glTexImage2D)(
                GL_TEXTURE_2D,
                0,
                GL_RGBA8,
                width as c_int,
                height as c_int,
                0,
                GL_RGBA,
                GL_UNSIGNED_BYTE,
                null(),
            );
            (gl.glBindTexture)(GL_TEXTURE_2D, 0);
        }
        self.width = width;
        self.height = height;
        self.raw.resize(width * height * 4, 0);
        self.frame.resize(width * height, 0);
    }

    pub fn update_textures(&mut self, delta: &TexturesDelta) {
        self.ctx.make_current();
        let gl = self.ctx.gl;
        for id in &delta.free {
            if let Some(texture) = self.textures.remove(id) {
                unsafe { (gl.glDeleteTextures)(1, &texture) };
            }
        }
        for (id, patches) in &delta.set {
            for patch in patches {
                let egui::ImageData::Color(image) = &patch.image;
                let width = image.width() as c_int;
                let height = image.height() as c_int;
                let pixels = image.pixels().as_ptr() as *const c_void;
                match patch.pos {
                    None => {
                        let mut texture = 0;
                        unsafe {
                            (gl.glGenTextures)(1, &mut texture);
                            (gl.glBindTexture)(GL_TEXTURE_2D, texture);
                            let filter = |filter: TextureFilter| match filter {
                                TextureFilter::Nearest => GL_NEAREST,
                                TextureFilter::Linear => GL_LINEAR,
                            };
                            (gl.glTexParameteri)(
                                GL_TEXTURE_2D,
                                GL_TEXTURE_MIN_FILTER,
                                filter(patch.options.minification),
                            );
                            (gl.glTexParameteri)(
                                GL_TEXTURE_2D,
                                GL_TEXTURE_MAG_FILTER,
                                filter(patch.options.magnification),
                            );
                            (gl.glTexParameteri)(
                                GL_TEXTURE_2D,
                                GL_TEXTURE_WRAP_S,
                                GL_CLAMP_TO_EDGE,
                            );
                            (gl.glTexParameteri)(
                                GL_TEXTURE_2D,
                                GL_TEXTURE_WRAP_T,
                                GL_CLAMP_TO_EDGE,
                            );
                            (gl.glTexImage2D)(
                                GL_TEXTURE_2D,
                                0,
                                GL_RGBA8,
                                width,
                                height,
                                0,
                                GL_RGBA,
                                GL_UNSIGNED_BYTE,
                                pixels,
                            );
                        }
                        if let Some(old) = self.textures.insert(*id, texture) {
                            unsafe { (gl.glDeleteTextures)(1, &old) };
                        }
                    }
                    Some([x, y]) => {
                        if let Some(&texture) = self.textures.get(id) {
                            unsafe {
                                (gl.glBindTexture)(GL_TEXTURE_2D, texture);
                                (gl.glTexSubImage2D)(
                                    GL_TEXTURE_2D,
                                    0,
                                    x as c_int,
                                    y as c_int,
                                    width,
                                    height,
                                    GL_RGBA,
                                    GL_UNSIGNED_BYTE,
                                    pixels,
                                );
                            }
                        }
                    }
                }
            }
        }
    }

    pub fn paint(&mut self, primitives: &mut [ClippedPrimitive], clear: Color32) {
        self.ctx.make_current();
        let gl = self.ctx.gl;
        let width = self.width as c_int;
        let height = self.height as c_int;
        let scale = self.pixels_per_point;

        // egui hands us logical points; scale meshes and clip rects to pixels
        // exactly like the software rasterizer does.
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

        let [r, g, b, a] = clear.to_array();
        unsafe {
            (gl.glBindFramebuffer)(GL_FRAMEBUFFER, self.fbo);
            (gl.glViewport)(0, 0, width, height);
            (gl.glDisable)(GL_DEPTH_TEST);
            (gl.glDisable)(GL_CULL_FACE);
            (gl.glEnable)(GL_BLEND);
            (gl.glBlendFunc)(GL_ONE, GL_ONE_MINUS_SRC_ALPHA);
            (gl.glEnable)(GL_SCISSOR_TEST);
            (gl.glClearColor)(
                r as f32 / 255.0,
                g as f32 / 255.0,
                b as f32 / 255.0,
                a as f32 / 255.0,
            );
            (gl.glClear)(GL_COLOR_BUFFER_BIT);
            (gl.glUseProgram)(self.program);
            (gl.glUniform1i)(self.uniform_tex, 0);
            (gl.glUniform2f)(self.uniform_size, self.width as f32, self.height as f32);
            (gl.glActiveTexture)(GL_TEXTURE0);
            (gl.glBindVertexArray)(self.vao);
            (gl.glBindBuffer)(GL_ARRAY_BUFFER, self.vbo);
            (gl.glBindBuffer)(GL_ELEMENT_ARRAY_BUFFER, self.ibo);
        }

        for clipped in primitives.iter() {
            let Primitive::Mesh(mesh) = &clipped.primitive else {
                continue;
            };
            let Some(&texture) = self.textures.get(&mesh.texture_id) else {
                continue;
            };
            let clip = clipped.clip_rect;
            let x0 = clip.min.x.floor().max(0.0) as c_int;
            let y0 = clip.min.y.floor().max(0.0) as c_int;
            let x1 = clip.max.x.ceil().min(self.width as f32) as c_int;
            let y1 = clip.max.y.ceil().min(self.height as f32) as c_int;
            if x1 <= x0 || y1 <= y0 || mesh.indices.is_empty() {
                continue;
            }
            self.verts.clear();
            self.verts.reserve(mesh.vertices.len());
            for vertex in &mesh.vertices {
                self.verts.push(GpuVertex {
                    pos: [vertex.pos.x, vertex.pos.y],
                    uv: [vertex.uv.x, vertex.uv.y],
                    color: vertex.color.to_array(),
                });
            }
            let vertex_bytes = self.verts.len() * std::mem::size_of::<GpuVertex>();
            let index_bytes = mesh.indices.len() * std::mem::size_of::<u32>();
            unsafe {
                (gl.glScissor)(x0, height - y1, x1 - x0, y1 - y0);
                (gl.glBindTexture)(GL_TEXTURE_2D, texture);
                (gl.glBufferData)(
                    GL_ARRAY_BUFFER,
                    vertex_bytes as isize,
                    self.verts.as_ptr() as *const c_void,
                    GL_STREAM_DRAW,
                );
                (gl.glBufferData)(
                    GL_ELEMENT_ARRAY_BUFFER,
                    index_bytes as isize,
                    mesh.indices.as_ptr() as *const c_void,
                    GL_STREAM_DRAW,
                );
                (gl.glEnableVertexAttribArray)(0);
                (gl.glEnableVertexAttribArray)(1);
                (gl.glEnableVertexAttribArray)(2);
                (gl.glVertexAttribPointer)(0, 2, GL_FLOAT, 0, VERTEX_STRIDE, null());
                (gl.glVertexAttribPointer)(1, 2, GL_FLOAT, 0, VERTEX_STRIDE, 8 as *const c_void);
                (gl.glVertexAttribPointer)(
                    2,
                    4,
                    GL_UNSIGNED_BYTE,
                    1,
                    VERTEX_STRIDE,
                    16 as *const c_void,
                );
                (gl.glDrawElements)(
                    GL_TRIANGLES,
                    mesh.indices.len() as c_int,
                    GL_UNSIGNED_INT,
                    null(),
                );
            }
        }
    }

    /// Reads the framebuffer back into the shared ARGB/BGRA-in-memory layout.
    pub fn pixels(&mut self) -> &[u32] {
        self.ctx.make_current();
        let gl = self.ctx.gl;
        unsafe {
            (gl.glBindFramebuffer)(GL_FRAMEBUFFER, self.fbo);
            (gl.glPixelStorei)(GL_PACK_ALIGNMENT, 1);
            (gl.glFinish)();
            (gl.glReadPixels)(
                0,
                0,
                self.width as c_int,
                self.height as c_int,
                GL_RGBA,
                GL_UNSIGNED_BYTE,
                self.raw.as_mut_ptr() as *mut c_void,
            );
            (gl.glBindFramebuffer)(GL_FRAMEBUFFER, 0);
        }
        let width = self.width;
        let height = self.height;
        let stride = width * 4;
        for y in 0..height {
            // GL origin is bottom-left; the frame buffer is top-down.
            let src = &self.raw[(height - 1 - y) * stride..(height - y) * stride];
            let row = &mut self.frame[y * width..(y + 1) * width];
            for (x, out) in row.iter_mut().enumerate() {
                let i = x * 4;
                *out = ((src[i + 3] as u32) << 24)
                    | ((src[i] as u32) << 16)
                    | ((src[i + 1] as u32) << 8)
                    | src[i + 2] as u32;
            }
        }
        &self.frame
    }
}

impl Drop for GpuRenderer {
    fn drop(&mut self) {
        self.ctx.make_current();
        let gl = self.ctx.gl;
        unsafe {
            for texture in self.textures.values() {
                (gl.glDeleteTextures)(1, texture);
            }
            (gl.glDeleteVertexArrays)(1, &self.vao);
            (gl.glDeleteBuffers)(1, &self.vbo);
            (gl.glDeleteBuffers)(1, &self.ibo);
            (gl.glDeleteFramebuffers)(1, &self.fbo);
            (gl.glDeleteTextures)(1, &self.color);
            (gl.glDeleteProgram)(self.program);
        }
    }
}

unsafe fn compile_shader(ctx: &GlContext, kind: c_uint, source: &str) -> Result<u32> {
    let gl = ctx.gl;
    let shader = unsafe { (gl.glCreateShader)(kind) };
    if shader == 0 {
        bail!("glCreateShader failed");
    }
    let source = CString::new(source)?;
    let pointer = source.as_ptr();
    unsafe {
        (gl.glShaderSource)(shader, 1, &pointer, null());
        (gl.glCompileShader)(shader);
    }
    let mut status: c_int = 0;
    unsafe { (gl.glGetShaderiv)(shader, GL_COMPILE_STATUS, &mut status) };
    if status == 0 {
        let mut log = [0 as c_char; 512];
        let mut len: c_int = 0;
        unsafe {
            (gl.glGetShaderInfoLog)(shader, 512, &mut len, log.as_mut_ptr());
            (gl.glDeleteShader)(shader);
        }
        let text = unsafe { CStr::from_ptr(log.as_ptr()) }.to_string_lossy();
        bail!("GL shader compilation failed: {text}");
    }
    Ok(shader)
}

unsafe fn link_program(ctx: &GlContext, vertex: u32, fragment: u32) -> Result<u32> {
    let gl = ctx.gl;
    let program = unsafe { (gl.glCreateProgram)() };
    if program == 0 {
        bail!("glCreateProgram failed");
    }
    unsafe {
        (gl.glAttachShader)(program, vertex);
        (gl.glAttachShader)(program, fragment);
        (gl.glLinkProgram)(program);
    }
    let mut status: c_int = 0;
    unsafe { (gl.glGetProgramiv)(program, GL_LINK_STATUS, &mut status) };
    if status == 0 {
        let mut log = [0 as c_char; 512];
        let mut len: c_int = 0;
        unsafe {
            (gl.glGetProgramInfoLog)(program, 512, &mut len, log.as_mut_ptr());
            (gl.glDeleteProgram)(program);
        }
        let text = unsafe { CStr::from_ptr(log.as_ptr()) }.to_string_lossy();
        bail!("GL program link failed: {text}");
    }
    Ok(program)
}
