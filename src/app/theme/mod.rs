use std::cell::UnsafeCell;
use std::ops::Deref;

use egui::Color32;

/// Central palette for the whole HUD.
pub struct Theme {
    pub bg: Color32,
    pub panel: Color32,
    pub panel_alt: Color32,
    pub accent: Color32,
    pub accent_dim: Color32,
    pub cyan: Color32,
    pub muted: Color32,
    pub text: Color32,
    pub warn: Color32,
    pub danger: Color32,
    pub line: Color32,
    pub line_soft: Color32,
}

impl Theme {
    const fn initial() -> Self {
        Self {
            bg: Color32::from_rgb(1, 3, 2),
            panel: Color32::from_rgb(0, 0, 0),
            panel_alt: Color32::from_rgb(6, 20, 16),
            accent: Color32::from_rgb(47, 163, 107),
            accent_dim: Color32::from_rgb(27, 92, 62),
            cyan: Color32::from_rgb(60, 143, 132),
            muted: Color32::from_rgb(94, 122, 108),
            text: Color32::from_rgb(191, 214, 201),
            warn: Color32::from_rgb(255, 200, 87),
            danger: Color32::from_rgb(255, 93, 115),
            line: Color32::from_rgba_premultiplied(13, 45, 29, 70),
            line_soft: Color32::from_rgba_premultiplied(5, 17, 11, 26),
        }
    }
}

/// Global palette handle. The HUD renders on a single thread, and the accent
/// is only ever written from the main thread when the settings change, so a
/// plain cell plus deref keeps every `THEME.accent` call site unchanged.
pub struct ThemeHandle {
    inner: UnsafeCell<Theme>,
}

// Rendering and mutation both happen on the HUD main thread.
unsafe impl Sync for ThemeHandle {}

impl Deref for ThemeHandle {
    type Target = Theme;

    fn deref(&self) -> &Theme {
        // Only the main thread mutates the cell, and never while it is read.
        unsafe { &*self.inner.get() }
    }
}

pub static THEME: ThemeHandle = ThemeHandle {
    inner: UnsafeCell::new(Theme::initial()),
};

/// Selectable accents: label (also persisted in the settings file) and colour.
pub const ACCENTS: [(&str, [u8; 3]); 5] = [
    ("绿色", [47, 163, 107]),
    ("青色", [60, 143, 132]),
    ("蓝色", [80, 130, 190]),
    ("琥珀", [255, 200, 87]),
    ("品红", [180, 120, 200]),
];

/// Switches the runtime accent, deriving a darker variant for filled cells.
pub fn set_accent(rgb: [u8; 3]) {
    let dim = [
        (rgb[0] as u16 * 40 / 100) as u8,
        (rgb[1] as u16 * 40 / 100) as u8,
        (rgb[2] as u16 * 40 / 100) as u8,
    ];
    // Single-threaded renderer: the cell is only written between frames.
    let theme = unsafe { &mut *THEME.inner.get() };
    theme.accent = Color32::from_rgb(rgb[0], rgb[1], rgb[2]);
    theme.accent_dim = Color32::from_rgb(dim[0], dim[1], dim[2]);
}

/// Resolves a persisted accent name, falling back to the first entry.
pub fn accent_rgb(name: &str) -> [u8; 3] {
    ACCENTS
        .iter()
        .find(|(label, _)| *label == name)
        .map(|(_, rgb)| *rgb)
        .unwrap_or(ACCENTS[0].1)
}
