//! Persisted desktop preferences.
//!
//! Stored as flat `key=value` lines in `~/.config/blackk-ui/settings.conf`,
//! written whenever the settings panel changes something.

use std::collections::BTreeMap;
use std::path::PathBuf;

/// One edge of the screen that can host a status bar.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum BarEdge {
    Top,
    Bottom,
    Left,
    Right,
}

impl BarEdge {
    /// Persisted token used in the comma separated `bars` setting.
    pub fn key(self) -> &'static str {
        match self {
            BarEdge::Top => "top",
            BarEdge::Bottom => "bottom",
            BarEdge::Left => "left",
            BarEdge::Right => "right",
        }
    }

    /// Canonical ordering used when persisting the enabled edges.
    fn order(self) -> u8 {
        match self {
            BarEdge::Top => 0,
            BarEdge::Bottom => 1,
            BarEdge::Left => 2,
            BarEdge::Right => 3,
        }
    }
}

fn parse_edge(value: &str) -> Option<BarEdge> {
    match value.trim() {
        "top" => Some(BarEdge::Top),
        "bottom" => Some(BarEdge::Bottom),
        "left" => Some(BarEdge::Left),
        "right" => Some(BarEdge::Right),
        _ => None,
    }
}

#[derive(Clone)]
pub struct Settings {
    /// Frame rate while something animates (menus, dragging, app windows).
    pub fps_cap: u32,
    /// Frame rate for the idle desktop.
    pub idle_fps: u32,
    /// Enabled status bars, comma separated: `top,bottom,left,right`.
    pub bars: String,
    /// Cursor scale: 1.0 normal, 1.3 large, 1.6 extra large.
    pub cursor_scale: f32,
    /// Cursor palette: `默认`, `白色` or `实心`.
    pub cursor_style: String,
    /// Animate the bitmap cursor frames (pulse glow / directional motion).
    pub cursor_animation: bool,
    /// Names of the applications pinned to the status bar (`;` separated).
    /// Empty means "fall back to the first launcher entries".
    pub pinned: String,
    /// Shortcuts in the bottom-left dock (`;` separated): `app:<name>`,
    /// `trash` or `home`. Empty means "use the built-in defaults".
    pub dock: String,
    /// Show the login/lock screen when the HUD starts.
    pub lock_on_start: bool,
    /// Last application window geometry: `(x, y, width, height)`.
    pub window: Option<(f32, f32, f32, f32)>,
    /// Whether the last application window was maximised.
    pub window_maximized: bool,
    /// Accent name from `theme::ACCENTS` (e.g. `绿色`).
    pub accent: String,
    /// Absolute path of the desktop wallpaper PNG.
    pub wallpaper: Option<String>,
    /// Whether the on-screen keyboard is drawn.
    pub keyboard: bool,
    /// Press animation for the on-screen keyboard: `标准`, `脉冲`, `流光` or `关闭`.
    pub key_effect: String,
    /// Whether generated UI sound effects are played.
    pub sound: bool,
    /// Sound style: `合成`, `复古`, `柔和` or `自定义`.
    pub sound_pack: String,
    /// Interface scale: `自动`, `100%`, `125%`, `150%` or `200%`.
    pub ui_scale: String,
    /// Run console applications in an external terminal instead of the
    /// built-in shell.
    pub terminal_external: bool,
    /// Built-in terminal background: `默认`, `纯黑`, `磨砂` or `壁纸`.
    pub terminal_bg: String,
    /// How visible the wallpaper is behind the built-in terminal, in percent
    /// (5–100, only used by the `磨砂` and `壁纸` backgrounds).
    pub terminal_alpha: u8,
    /// Compositor effects for application windows: rounded corners, drop
    /// shadows and open animations.
    pub window_effects: bool,
    /// Do-not-disturb: record messages silently without unread badges or toasts.
    pub dnd: bool,
    /// Show the approximate local position on the globe widget.
    pub globe_location: bool,
    /// Lock the session after this many idle minutes (0 disables auto-lock).
    pub auto_lock: u32,
    /// Active virtual desktop, persisted between sessions.
    pub workspace: u8,
    /// Relative pointer speed multiplier (0.5x–2.0x).
    pub pointer_speed: f32,
    /// Enable two-finger scrolling on touchpads.
    pub touchpad_scroll: bool,
    /// Invert touchpad scroll direction (natural scrolling).
    pub touchpad_natural: bool,
    /// Tap a touchpad once to click.
    pub touchpad_tap: bool,
    /// Custom component icons: slot name -> image path (`icon.<slot>=<path>`).
    pub icons: BTreeMap<String, String>,
}

impl Default for Settings {
    fn default() -> Self {
        let bars = match std::env::var("BLACKK_STATUSBAR").as_deref() {
            Ok("top") => "top",
            Ok("left") => "left",
            Ok("right") => "right",
            _ => "bottom",
        };
        Self {
            fps_cap: 60,
            idle_fps: 20,
            bars: bars.to_string(),
            cursor_scale: 1.0,
            cursor_style: String::from("默认"),
            cursor_animation: true,
            pinned: String::new(),
            dock: String::new(),
            lock_on_start: false,
            window: None,
            window_maximized: false,
            accent: String::from("绿色"),
            wallpaper: None,
            keyboard: true,
            key_effect: String::from("标准"),
            sound: true,
            sound_pack: String::from("合成"),
            ui_scale: String::from("自动"),
            terminal_external: false,
            terminal_bg: String::from("默认"),
            terminal_alpha: 40,
            window_effects: true,
            dnd: false,
            globe_location: true,
            auto_lock: 0,
            workspace: 0,
            pointer_speed: 1.0,
            touchpad_scroll: true,
            touchpad_natural: false,
            touchpad_tap: true,
            icons: BTreeMap::new(),
        }
    }
}

fn config_path() -> PathBuf {
    let home = std::env::var("HOME").unwrap_or_else(|_| String::from("/tmp"));
    PathBuf::from(home).join(".config/blackk-ui/settings.conf")
}

impl Settings {
    pub fn load() -> Self {
        let mut settings = Self::default();
        let Ok(text) = std::fs::read_to_string(config_path()) else {
            return settings;
        };
        let mut legacy_bar: Option<String> = None;
        let mut bars_seen = false;
        for line in text.lines() {
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let value = value.trim();
            match key.trim() {
                "fps_cap" => {
                    if let Ok(v) = value.parse::<u32>() {
                        settings.fps_cap = v.clamp(15, 240);
                    }
                }
                "idle_fps" => {
                    if let Ok(v) = value.parse::<u32>() {
                        settings.idle_fps = v.clamp(5, 60);
                    }
                }
                "bars" => {
                    let mut edges: Vec<BarEdge> = value.split(',').filter_map(parse_edge).collect();
                    edges.sort_by_key(|edge| edge.order());
                    edges.dedup();
                    if !edges.is_empty() {
                        settings.bars = edges
                            .iter()
                            .map(|edge| edge.key())
                            .collect::<Vec<_>>()
                            .join(",");
                        bars_seen = true;
                    }
                }
                // Legacy single-position key, migrated when `bars` is absent.
                "statusbar" => legacy_bar = Some(value.to_string()),
                "cursor_scale" => {
                    if let Ok(v) = value.parse::<f32>() {
                        settings.cursor_scale = v.clamp(0.8, 2.5);
                    }
                }
                "cursor_style" => {
                    if matches!(value, "默认" | "白色" | "实心") {
                        settings.cursor_style = value.to_string();
                    }
                }
                "pinned" => {
                    let names: Vec<String> = value
                        .split(';')
                        .map(str::trim)
                        .filter(|name| !name.is_empty())
                        .map(str::to_string)
                        .collect();
                    settings.pinned = names.join(";");
                }
                "dock" => {
                    let items: Vec<String> = value
                        .split(';')
                        .map(str::trim)
                        .filter(|token| !token.is_empty())
                        .map(str::to_string)
                        .collect();
                    settings.dock = items.join(";");
                }
                "lock_on_start" => settings.lock_on_start = value == "true" || value == "1",
                "window" => {
                    let parts: Vec<f32> = value
                        .split(',')
                        .filter_map(|part| part.trim().parse().ok())
                        .collect();
                    if parts.len() == 4 {
                        settings.window = Some((parts[0], parts[1], parts[2], parts[3]));
                    }
                }
                "window_maximized" => {
                    settings.window_maximized = value == "true" || value == "1";
                }
                "accent" => {
                    if !value.is_empty() {
                        settings.accent = value.to_string();
                    }
                }
                "wallpaper" => {
                    if !value.is_empty() {
                        settings.wallpaper = Some(value.to_string());
                    }
                }
                "keyboard" => settings.keyboard = value == "true" || value == "1",
                "ui_scale" => {
                    if matches!(value, "自动" | "100%" | "125%" | "150%" | "200%") {
                        settings.ui_scale = value.to_string();
                    }
                }
                "key_effect" => {
                    if matches!(value, "标准" | "脉冲" | "流光" | "关闭") {
                        settings.key_effect = value.to_string();
                    }
                }
                "sound" => settings.sound = value == "true" || value == "1",
                "sound_pack" => {
                    if matches!(value, "合成" | "复古" | "柔和" | "自定义") {
                        settings.sound_pack = value.to_string();
                    }
                }
                "terminal_external" => {
                    settings.terminal_external = value == "true" || value == "1";
                }
                "terminal_bg" => {
                    if matches!(value, "默认" | "纯黑" | "磨砂" | "壁纸") {
                        settings.terminal_bg = value.to_string();
                    }
                }
                "terminal_alpha" => {
                    if let Ok(v) = value.parse::<u8>() {
                        settings.terminal_alpha = v.clamp(5, 100);
                    }
                }
                "window_effects" => {
                    settings.window_effects = value == "true" || value == "1";
                }
                "globe_location" => {
                    settings.globe_location = value == "true" || value == "1";
                }
                "cursor_animation" => {
                    settings.cursor_animation = value == "true" || value == "1";
                }
                "dnd" => settings.dnd = value == "true" || value == "1",
                "auto_lock" => {
                    if let Ok(v) = value.parse::<u32>() {
                        settings.auto_lock = v.min(60);
                    }
                }
                "workspace" => {
                    if let Ok(v) = value.parse::<u8>() {
                        settings.workspace = v.min(3);
                    }
                }
                "pointer_speed" => {
                    if let Ok(v) = value.parse::<f32>() {
                        settings.pointer_speed = v.clamp(0.4, 2.5);
                    }
                }
                "touchpad_scroll" => {
                    settings.touchpad_scroll = value == "true" || value == "1";
                }
                "touchpad_natural" => {
                    settings.touchpad_natural = value == "true" || value == "1";
                }
                "touchpad_tap" => {
                    settings.touchpad_tap = value == "true" || value == "1";
                }
                other => {
                    if let Some(slot) = other.strip_prefix("icon.")
                        && crate::services::icons::is_slot(slot)
                        && !value.is_empty()
                    {
                        settings.icons.insert(slot.to_string(), value.to_string());
                    }
                }
            }
        }
        if !bars_seen && let Some(legacy) = legacy_bar {
            settings.bars = match legacy.as_str() {
                "top" => "top",
                "left" => "left",
                "right" => "right",
                _ => "bottom",
            }
            .to_string();
        }
        settings
    }

    pub fn save(&self) {
        let path = config_path();
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::write(path, self.render());
    }

    /// Path of the settings file.
    pub fn path() -> PathBuf {
        config_path()
    }

    /// Settings file contents, as written by [`Settings::save`].
    pub fn render(&self) -> String {
        let mut text = format!(
            "fps_cap={}\nidle_fps={}\nbars={}\ncursor_scale={}\ncursor_style={}\nlock_on_start={}\n",
            self.fps_cap,
            self.idle_fps,
            self.bars,
            self.cursor_scale,
            self.cursor_style,
            self.lock_on_start
        );
        text.push_str(&format!("pinned={}\n", self.pinned));
        text.push_str(&format!("dock={}\n", self.dock));
        if let Some((x, y, w, h)) = self.window {
            text.push_str(&format!("window={x:.0},{y:.0},{w:.0},{h:.0}\n"));
        }
        text.push_str(&format!("window_maximized={}\n", self.window_maximized));
        text.push_str(&format!("accent={}\n", self.accent));
        if let Some(wallpaper) = &self.wallpaper {
            text.push_str(&format!("wallpaper={wallpaper}\n"));
        }
        text.push_str(&format!("keyboard={}\n", self.keyboard));
        text.push_str(&format!("ui_scale={}\n", self.ui_scale));
        text.push_str(&format!("key_effect={}\n", self.key_effect));
        text.push_str(&format!("sound={}\n", self.sound));
        text.push_str(&format!("sound_pack={}\n", self.sound_pack));
        text.push_str(&format!("terminal_external={}\n", self.terminal_external));
        text.push_str(&format!("terminal_bg={}\n", self.terminal_bg));
        text.push_str(&format!("terminal_alpha={}\n", self.terminal_alpha));
        text.push_str(&format!("cursor_animation={}\n", self.cursor_animation));
        text.push_str(&format!("window_effects={}\n", self.window_effects));
        text.push_str(&format!("globe_location={}\n", self.globe_location));
        text.push_str(&format!("dnd={}\n", self.dnd));
        text.push_str(&format!("auto_lock={}\n", self.auto_lock));
        text.push_str(&format!("workspace={}\n", self.workspace));
        text.push_str(&format!("pointer_speed={:.2}\n", self.pointer_speed));
        text.push_str(&format!("touchpad_scroll={}\n", self.touchpad_scroll));
        text.push_str(&format!("touchpad_natural={}\n", self.touchpad_natural));
        text.push_str(&format!("touchpad_tap={}\n", self.touchpad_tap));
        for (slot, path) in &self.icons {
            text.push_str(&format!("icon.{slot}={path}\n"));
        }
        text
    }

    /// Applies one `key=value` pair from the command line.
    ///
    /// Returns `false` for unknown keys or invalid values so
    /// `blackk-ui --set` can report them.
    pub fn set_key(&mut self, key: &str, value: &str) -> bool {
        let flag = matches!(value, "true" | "1" | "on" | "yes");
        match key {
            "fps_cap" => {
                let Ok(v) = value.parse::<u32>() else {
                    return false;
                };
                self.fps_cap = v.clamp(15, 240);
            }
            "idle_fps" => {
                let Ok(v) = value.parse::<u32>() else {
                    return false;
                };
                self.idle_fps = v.clamp(5, 60);
            }
            "sound" => self.sound = flag,
            "sound_pack" => {
                if !matches!(value, "合成" | "复古" | "柔和" | "自定义") {
                    return false;
                }
                self.sound_pack = value.to_string();
            }
            "terminal_bg" => {
                if !matches!(value, "默认" | "纯黑" | "磨砂" | "壁纸") {
                    return false;
                }
                self.terminal_bg = value.to_string();
            }
            "terminal_external" => self.terminal_external = flag,
            "wallpaper" => {
                if value.is_empty() || matches!(value, "none" | "无") {
                    self.wallpaper = None;
                } else {
                    self.wallpaper = Some(value.to_string());
                }
            }
            "terminal_alpha" => {
                let Ok(v) = value.parse::<u8>() else {
                    return false;
                };
                self.terminal_alpha = v.clamp(5, 100);
            }
            "cursor_scale" => {
                let Ok(v) = value.parse::<f32>() else {
                    return false;
                };
                self.cursor_scale = v.clamp(0.8, 2.5);
            }
            "cursor_style" => {
                if !matches!(value, "默认" | "白色" | "实心") {
                    return false;
                }
                self.cursor_style = value.to_string();
            }
            "cursor_animation" => self.cursor_animation = flag,
            "window_effects" => self.window_effects = flag,
            "globe_location" => self.globe_location = flag,
            "dnd" => self.dnd = flag,
            "auto_lock" => {
                let Ok(v) = value.parse::<u32>() else {
                    return false;
                };
                self.auto_lock = v.min(60);
            }
            "workspace" => {
                let Ok(v) = value.parse::<u8>() else {
                    return false;
                };
                self.workspace = v.min(3);
            }
            "lock_on_start" => self.lock_on_start = flag,
            "keyboard" => self.keyboard = flag,
            "ui_scale" => self.ui_scale = value.to_string(),
            "accent" => self.accent = value.to_string(),
            "dock" => self.dock = value.to_string(),
            "pinned" => self.pinned = value.to_string(),
            "pointer_speed" => {
                let Ok(v) = value.parse::<f32>() else {
                    return false;
                };
                self.pointer_speed = v.clamp(0.4, 2.5);
            }
            "touchpad_scroll" => self.touchpad_scroll = flag,
            "touchpad_natural" => self.touchpad_natural = flag,
            "touchpad_tap" => self.touchpad_tap = flag,
            other => {
                let Some(slot) = other.strip_prefix("icon.") else {
                    return false;
                };
                if !crate::services::icons::is_slot(slot) {
                    return false;
                }
                if value.is_empty() || matches!(value, "none" | "默认" | "default") {
                    self.icons.remove(slot);
                } else {
                    self.icons.insert(slot.to_string(), value.to_string());
                }
            }
        }
        true
    }

    /// Effective interface scale for the given framebuffer size.
    ///
    /// `自动` follows the physical resolution relative to the 1280×800 design
    /// canvas, so high-DPI panels keep the same visual density.
    pub fn ui_scale_factor(&self, width: f32, height: f32) -> f32 {
        match self.ui_scale_index() {
            1 => 1.0,
            2 => 1.25,
            3 => 1.5,
            4 => 2.0,
            // Auto scales the whole interface — panels and their contents —
            // relative to the 1280×800 design canvas, so enlarging the display
            // never leaves small content inside oversized frames.
            _ => (height / 800.0).min(width / 1280.0).clamp(1.0, 3.0),
        }
    }

    pub fn ui_scale_index(&self) -> u8 {
        match self.ui_scale.as_str() {
            "100%" => 1,
            "125%" => 2,
            "150%" => 3,
            "200%" => 4,
            _ => 0,
        }
    }

    pub fn set_ui_scale_index(&mut self, index: u8) {
        self.ui_scale = match index {
            1 => "100%",
            2 => "125%",
            3 => "150%",
            4 => "200%",
            _ => "自动",
        }
        .to_string();
    }

    /// Enabled status bar edges in canonical order, never empty.
    pub fn bar_edges(&self) -> Vec<BarEdge> {
        let mut edges: Vec<BarEdge> = self.bars.split(',').filter_map(parse_edge).collect();
        edges.sort_by_key(|edge| edge.order());
        edges.dedup();
        if edges.is_empty() {
            edges.push(BarEdge::Bottom);
        }
        edges
    }

    pub fn has_bar(&self, edge: BarEdge) -> bool {
        self.bar_edges().contains(&edge)
    }

    /// Toggles one edge on/off, keeping at least one bar visible.
    pub fn toggle_bar(&mut self, edge: BarEdge) {
        let mut edges = self.bar_edges();
        if let Some(index) = edges.iter().position(|entry| *entry == edge) {
            if edges.len() > 1 {
                edges.remove(index);
            }
        } else {
            edges.push(edge);
        }
        edges.sort_by_key(|entry| entry.order());
        self.bars = edges
            .iter()
            .map(|entry| entry.key())
            .collect::<Vec<_>>()
            .join(",");
    }

    /// Names of the applications explicitly pinned by the user.
    pub fn pinned_names(&self) -> Vec<String> {
        self.pinned
            .split(';')
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(str::to_string)
            .collect()
    }

    pub fn is_pinned(&self, name: &str) -> bool {
        self.pinned_names().iter().any(|entry| entry == name)
    }

    /// Adds/removes an application name from the pinned list.
    pub fn toggle_pinned(&mut self, name: &str) {
        let mut names = self.pinned_names();
        if let Some(index) = names.iter().position(|entry| entry == name) {
            names.remove(index);
        } else {
            names.push(name.to_string());
        }
        self.pinned = names.join(";");
    }

    pub fn cursor_style_index(&self) -> u8 {
        match self.cursor_style.as_str() {
            "白色" => 1,
            "实心" => 2,
            _ => 0,
        }
    }

    pub fn set_sound_pack_index(&mut self, index: u8) {
        self.sound_pack = match index {
            1 => "复古",
            2 => "柔和",
            3 => "自定义",
            _ => "合成",
        }
        .to_string();
    }

    pub fn sound_pack_index(&self) -> u8 {
        match self.sound_pack.as_str() {
            "复古" => 1,
            "柔和" => 2,
            "自定义" => 3,
            _ => 0,
        }
    }

    pub fn set_terminal_bg_index(&mut self, index: u8) {
        self.terminal_bg = match index {
            1 => "纯黑",
            2 => "磨砂",
            3 => "壁纸",
            _ => "默认",
        }
        .to_string();
    }

    pub fn terminal_bg_index(&self) -> u8 {
        match self.terminal_bg.as_str() {
            "纯黑" => 1,
            "磨砂" => 2,
            "壁纸" => 3,
            _ => 0,
        }
    }

    pub fn set_cursor_style_index(&mut self, index: u8) {
        self.cursor_style = match index {
            1 => "白色",
            2 => "实心",
            _ => "默认",
        }
        .to_string();
    }

    pub fn key_effect_index(&self) -> u8 {
        match self.key_effect.as_str() {
            "脉冲" => 1,
            "流光" => 2,
            "关闭" => 3,
            _ => 0,
        }
    }

    pub fn set_key_effect_index(&mut self, index: u8) {
        self.key_effect = match index {
            1 => "脉冲",
            2 => "流光",
            3 => "关闭",
            _ => "标准",
        }
        .to_string();
    }

    /// Index into the auto-lock presets: off, 1, 5, 10, 15, 30 minutes.
    pub fn auto_lock_index(&self) -> u8 {
        match self.auto_lock {
            0 => 0,
            1..=4 => 1,
            5..=9 => 2,
            10..=14 => 3,
            15..=29 => 4,
            _ => 5,
        }
    }

    pub fn set_auto_lock_index(&mut self, index: u8) {
        self.auto_lock = match index {
            1 => 1,
            2 => 5,
            3 => 10,
            4 => 15,
            5 => 30,
            _ => 0,
        };
    }

    /// Pointer speed presets: 0.5x, 0.75x, 1.0x, 1.25x, 1.5x, 2.0x.
    pub fn pointer_speed_index(&self) -> u8 {
        const PRESETS: [f32; 6] = [0.5, 0.75, 1.0, 1.25, 1.5, 2.0];
        PRESETS
            .iter()
            .enumerate()
            .min_by(|(_, a), (_, b)| {
                (self.pointer_speed - **a)
                    .abs()
                    .total_cmp(&(self.pointer_speed - **b).abs())
            })
            .map(|(index, _)| index as u8)
            .unwrap_or(2)
    }

    pub fn set_pointer_speed_index(&mut self, index: u8) {
        self.pointer_speed = match index {
            0 => 0.5,
            1 => 0.75,
            2 => 1.0,
            3 => 1.25,
            4 => 1.5,
            _ => 2.0,
        };
    }
}
