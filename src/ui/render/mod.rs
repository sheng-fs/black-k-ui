pub mod gpu;
pub mod software;

pub use gpu::GpuRenderer;
pub use software::SoftwareRenderer;

use egui::epaint::ClippedPrimitive;
use egui::{Color32, TexturesDelta};

/// Output backend selected at startup.
pub enum Renderer {
    Software(SoftwareRenderer),
    Gpu(Box<GpuRenderer>),
}

impl Renderer {
    pub fn backend(&self) -> &'static str {
        match self {
            Renderer::Software(_) => "software",
            Renderer::Gpu(renderer) => {
                if renderer.info().is_software() {
                    "gpu (software GL)"
                } else {
                    "gpu"
                }
            }
        }
    }

    pub fn set_pixels_per_point(&mut self, scale: f32) {
        match self {
            Renderer::Software(renderer) => renderer.set_pixels_per_point(scale),
            Renderer::Gpu(renderer) => renderer.set_pixels_per_point(scale),
        }
    }

    pub fn resize(&mut self, width: usize, height: usize) {
        match self {
            Renderer::Software(renderer) => renderer.resize(width, height),
            Renderer::Gpu(renderer) => renderer.resize(width, height),
        }
    }

    pub fn update_textures(&mut self, delta: &TexturesDelta) {
        match self {
            Renderer::Software(renderer) => renderer.update_textures(delta),
            Renderer::Gpu(renderer) => renderer.update_textures(delta),
        }
    }

    pub fn paint(&mut self, primitives: &mut [ClippedPrimitive], clear: Color32) {
        match self {
            Renderer::Software(renderer) => renderer.paint(primitives, clear),
            Renderer::Gpu(renderer) => renderer.paint(primitives, clear),
        }
    }

    /// Finished frame in `0xAARRGGBB` pixel order. The GPU backend reads its
    /// framebuffer back here, so callers see the same layout for both.
    pub fn pixels(&mut self) -> &[u32] {
        match self {
            Renderer::Software(renderer) => renderer.pixels(),
            Renderer::Gpu(renderer) => renderer.pixels(),
        }
    }
}
