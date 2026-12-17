pub mod boot;
pub mod i18n;
pub mod theme;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::Duration;

use egui::{
    Align2, Color32, FontId, Painter, Pos2, Rect, Shape, Stroke, StrokeKind, TextureHandle, pos2,
    vec2,
};

use crate::core::metrics::{MetricsSnapshot, human_bytes, human_rate};
use crate::modules::files::{FileEntry, draw_files, home_dir, open_path, scan};
use crate::modules::globe::draw_globe;
use crate::modules::keyboard::{KeyEffect, draw_keyboard};
use crate::modules::network::draw_network;
use crate::modules::system::{draw_cpu, draw_memory, draw_sysinfo, draw_tasks};
use crate::modules::terminal::Terminal;
use crate::modules::threatmap::{MapHits, draw_threat_map};
use crate::services::apps::{
    AppEntry, AppGroup, discover, discover_groups, ensure_session_bus, is_wallpaper_image,
    load_icon, load_thumbnail, load_wallpaper, spawn_in_terminal,
};
use crate::services::auth;
use crate::services::input::{Input, InputEvent};
use crate::services::location::Location;
use crate::services::netmon::NetMon;
use crate::services::settings::{BarEdge, Settings};
use crate::services::sound::{Sound, SoundKind, SoundPack};
use crate::services::telemetry::Telemetry;
use crate::services::threats::ThreatFeed;
use crate::services::wayland::{Wayland, WindowInfo, WindowLayout, WlInput};
use crate::services::wifi::Wifi;
use crate::ui::components::graph::line_graph;
use crate::ui::components::panel::{clamp_text, panel};

use i18n::{pick, tr};
use theme::THEME;

const KALI_LOGO_W: usize = 40;
const KALI_LOGO_H: usize = 40;
const KALI_LOGO: &[u8] = include_bytes!("../assets/kali_logo.rgba");
const SETTINGS_TABS: [&str; 4] = ["性能", "界面", "会话", "外观"];

#[derive(Clone, Copy, PartialEq)]
enum CursorKind {
    Arrow,
    Hand,
    Move,
    /// Diagonal (corner) resize.
    Resize,
    /// Horizontal resize (left/right edges).
    ResizeH,
    /// Vertical resize (top/bottom edges).
    ResizeV,
    Text,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SettingAction {
    Tab(usize),
    Fps(u32),
    Idle(u32),
    /// Toggle one status bar edge: 0 top, 1 bottom, 2 left, 3 right.
    Bar(u8),
    CursorSize(u8),
    CursorStyle(u8),
    /// Toggle the pinned state of an application by launcher index.
    Pin(usize),
    LockStart(bool),
    LockNow,
    Accent(usize),
    Wallpaper(usize),
    WallpaperNone,
    /// Opens the wallpaper file picker.
    WallpaperPick,
    Keyboard(bool),
    /// Keyboard press animation index: 0 standard, 1 pulse, 2 sweep, 3 off.
    KeyEffect(u8),
    Sound(bool),
    /// Sound style: 0 synth, 1 retro, 2 soft, 3 custom files.
    SoundPack(u8),
    /// Interface scale: 0 auto, 1..=4 fixed percentages.
    UiScale(u8),
    /// Run console applications in an external terminal.
    TerminalExternal(bool),
    /// Terminal background: 0 default, 1 black, 2 frosted, 3 wallpaper.
    TerminalBg(u8),
    /// Built-in terminal wallpaper transparency in percent (5–100).
    TerminalAlpha(u8),
    /// Toggle window compositor effects (rounded corners, shadows, animations).
    WindowEffects(bool),
    Close,
}

/// Session actions offered by the status bar power button.
#[derive(Clone, Copy, PartialEq, Eq)]
enum PowerAction {
    Suspend,
    Reboot,
    Shutdown,
    Logout,
    Confirm,
    Cancel,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum LockField {
    User,
    Password,
}

struct LockScreen {
    active: bool,
    /// True when the login screen is the initial system login.
    login: bool,
    focus: LockField,
    username: String,
    password: String,
    error: Option<String>,
    pending: Option<Receiver<Result<String, String>>>,
    attempts: u32,
}

impl LockScreen {
    fn new(active: bool, username: String) -> Self {
        Self {
            active,
            login: active,
            focus: LockField::Password,
            username,
            password: String::new(),
            error: None,
            pending: None,
            attempts: 0,
        }
    }
}

/// Screen edge a status bar is drawn on.
#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum BarPos {
    Top,
    #[default]
    Bottom,
    Left,
    Right,
}

impl BarPos {
    fn horizontal(self) -> bool {
        matches!(self, BarPos::Top | BarPos::Bottom)
    }
}

/// Cursor palette preset, persisted as `cursor_style`.
#[derive(Clone, Copy, PartialEq, Eq)]
enum CursorStyle {
    /// Accent coloured outline with a black fill (default).
    Accent,
    /// White outline with a black fill.
    White,
    /// High-contrast white fill with a black outline.
    Solid,
}

#[derive(Clone, Default)]
struct WinState {
    pos: Option<Pos2>,
    size: Option<egui::Vec2>,
    maximized: bool,
    minimized: bool,
    aspect: f32,
    /// Open animation progress (0 → 1).
    open: f32,
}

/// Geometry remembered from the last application window so that newly
/// launched apps reopen exactly where they were left.
#[derive(Clone, Default)]
struct WindowMemory {
    pos: Option<Pos2>,
    size: Option<egui::Vec2>,
    maximized: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum WinButton {
    Minimize,
    Maximize,
    Close,
}

#[derive(Clone)]
struct WinFrame {
    id: u64,
    frame: Rect,
    titlebar: Rect,
    buttons: [(Rect, WinButton); 3],
    buf: egui::Vec2,
}

#[derive(Clone, Copy, PartialEq)]
enum DragMode {
    Move,
    Resize,
}

#[derive(Clone)]
struct DragState {
    id: u64,
    offset: egui::Vec2,
    mode: DragMode,
    /// Rect of the window when the drag started (used by edge resizing).
    start: Rect,
    /// Resize edges: bit 0 left, 1 right, 2 top, 3 bottom.
    edge: u8,
}

const EDGE_LEFT: u8 = 1;
const EDGE_RIGHT: u8 = 2;
const EDGE_TOP: u8 = 4;
const EDGE_BOTTOM: u8 = 8;

/// Which window edges the pointer is close to (within `margin` pixels).
fn window_edges(frame: Rect, cursor: Pos2, margin: f32) -> u8 {
    let mut edges = 0;
    if (cursor.x - frame.min.x).abs() <= margin {
        edges |= EDGE_LEFT;
    }
    if (cursor.x - frame.max.x).abs() <= margin {
        edges |= EDGE_RIGHT;
    }
    if (cursor.y - frame.min.y).abs() <= margin {
        edges |= EDGE_TOP;
    }
    if (cursor.y - frame.max.y).abs() <= margin {
        edges |= EDGE_BOTTOM;
    }
    if edges & (EDGE_LEFT | EDGE_RIGHT) == 0 && edges & (EDGE_TOP | EDGE_BOTTOM) == 0 {
        return 0;
    }
    // The top edge is the titlebar (move), not a resize edge.
    edges & !EDGE_TOP
}

/// Picks the resize cursor matching the dragged/hovered edges.
fn resize_cursor_for(edges: u8) -> CursorKind {
    let horizontal = edges & (EDGE_LEFT | EDGE_RIGHT) != 0;
    let vertical = edges & (EDGE_TOP | EDGE_BOTTOM) != 0;
    match (horizontal, vertical) {
        (true, true) => CursorKind::Resize,
        (true, false) => CursorKind::ResizeH,
        _ => CursorKind::ResizeV,
    }
}

/// One drawn status bar and the clickable rectangles inside it.
#[derive(Clone)]
struct StatusBarHits {
    pos: BarPos,
    rect: Rect,
    start: Rect,
    pinned: Vec<(usize, Rect)>,
    tasks: Vec<(u64, Rect)>,
    show_desktop: Rect,
    settings: Rect,
    lock: Rect,
    /// Session power button (shutdown / reboot / lock).
    power: Rect,
    /// WiFi / volume / battery glyph group; `Rect::NOTHING` on vertical bars.
    tray: Rect,
    /// Network glyph; clicking it opens the Wi-Fi panel.
    wifi: Rect,
    /// Notification bell; clicking it opens the message centre.
    bell: Rect,
    /// Icons of running tray applications, keyed by window id.
    tray_apps: Vec<(u64, Rect)>,
}

impl Default for StatusBarHits {
    fn default() -> Self {
        Self {
            pos: BarPos::default(),
            rect: Rect::NOTHING,
            start: Rect::NOTHING,
            pinned: Vec::new(),
            tasks: Vec::new(),
            show_desktop: Rect::NOTHING,
            settings: Rect::NOTHING,
            lock: Rect::NOTHING,
            power: Rect::NOTHING,
            tray: Rect::NOTHING,
            wifi: Rect::NOTHING,
            bell: Rect::NOTHING,
            tray_apps: Vec::new(),
        }
    }
}

/// One shortcut in the bottom-left application dock.
#[derive(Clone, PartialEq, Eq)]
enum DockItem {
    /// Application discovered from the XDG menus, stored by display name.
    App(String),
    /// The per-user trash folder (`~/.local/share/Trash/files`).
    Trash,
    /// The user's home folder.
    Home,
}

impl DockItem {
    fn token(&self) -> String {
        match self {
            DockItem::App(name) => format!("app:{name}"),
            DockItem::Trash => "trash".to_string(),
            DockItem::Home => "home".to_string(),
        }
    }

    fn from_token(token: &str) -> Option<Self> {
        match token {
            "trash" => Some(DockItem::Trash),
            "home" => Some(DockItem::Home),
            _ => token
                .strip_prefix("app:")
                .map(str::trim)
                .filter(|name| !name.is_empty())
                .map(|name| DockItem::App(name.to_string())),
        }
    }

    fn label(&self) -> &str {
        match self {
            DockItem::App(name) => name,
            DockItem::Trash => "TRASH",
            DockItem::Home => "HOME",
        }
    }
}

/// Where an icon drag started.
#[derive(Clone, Copy)]
enum DragSource {
    /// Slot in the bottom-left dock.
    Dock(usize),
    /// Application index from a status-bar shortcut.
    App(usize),
    /// Window id of a status-bar task button.
    Task(u64),
}

/// Press-and-drag state for a dock icon or a status-bar icon.
struct IconDrag {
    source: DragSource,
    start: Pos2,
}

/// One entry in the message centre.
#[derive(Clone)]
struct Notification {
    time: String,
    title: String,
    body: String,
    tone: Color32,
}

/// A directory to descend into or an image that can be applied.
#[derive(Clone)]
struct PickerRow {
    label: String,
    path: PathBuf,
    is_dir: bool,
}

/// Modal wallpaper browser rooted at the home directory.
struct WallpaperPicker {
    dir: PathBuf,
    rows: Vec<PickerRow>,
    scroll: usize,
    /// Visible rows, recomputed while drawing so the wheel can clamp.
    rows_visible: usize,
    rect: Rect,
    list_rect: Rect,
    hits: Vec<(usize, Rect)>,
    close: Rect,
}

/// Lists the subdirectories and supported images of `dir`.
fn read_picker_rows(dir: &Path) -> Vec<PickerRow> {
    let mut dirs: Vec<PickerRow> = Vec::new();
    let mut images: Vec<PickerRow> = Vec::new();
    if let Some(parent) = dir.parent() {
        dirs.push(PickerRow {
            label: String::from(".."),
            path: parent.to_path_buf(),
            is_dir: true,
        });
    }
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            let path = entry.path();
            match entry.metadata() {
                Ok(meta) if meta.is_dir() => dirs.push(PickerRow {
                    label: name,
                    path,
                    is_dir: true,
                }),
                Ok(meta) if meta.is_file() && is_wallpaper_image(&path) => images.push(PickerRow {
                    label: name,
                    path,
                    is_dir: false,
                }),
                _ => {}
            }
        }
    }
    // Keep `..` on top, then sort both groups alphabetically.
    let mut up: Vec<PickerRow> = dirs
        .iter()
        .filter(|row| row.label == "..")
        .cloned()
        .collect();
    dirs.retain(|row| row.label != "..");
    dirs.sort_by(|a, b| a.label.cmp(&b.label));
    images.sort_by(|a, b| a.label.cmp(&b.label));
    up.append(&mut dirs);
    up.append(&mut images);
    up
}

impl WallpaperPicker {
    fn new(dir: PathBuf) -> Self {
        Self {
            rows: read_picker_rows(&dir),
            dir,
            scroll: 0,
            rows_visible: 8,
            rect: Rect::NOTHING,
            list_rect: Rect::NOTHING,
            hits: Vec::new(),
            close: Rect::NOTHING,
        }
    }

    fn enter(&mut self, dir: PathBuf) {
        self.rows = read_picker_rows(&dir);
        self.dir = dir;
        self.scroll = 0;
    }
}

pub struct Hud {
    last_time: f32,
    fps: f32,
    telemetry: Telemetry,
    metrics: MetricsSnapshot,
    terminal: Option<Terminal>,
    input: Input,
    pressed: HashSet<u16>,
    cursor: Option<Pos2>,
    screen_size: (f32, f32),
    /// Logical-to-physical interface scale (egui pixels per point).
    ui_scale: f32,
    vt_request: Option<u32>,
    files_dir: PathBuf,
    files: Vec<FileEntry>,
    files_at: f32,
    files_scroll: usize,
    files_rect: Rect,
    files_hit: Vec<(usize, Rect)>,
    location: Location,
    netmon: NetMon,
    wayland: Option<Wayland>,
    status_bars: Vec<StatusBarHits>,
    status_logo: Option<TextureHandle>,
    apps: Vec<AppEntry>,
    app_icons: Vec<Option<TextureHandle>>,
    app_icons_ready: bool,
    /// Shortcuts shown in the bottom-left dock (applications plus trash/home).
    dock: Vec<DockItem>,
    /// Dock slot of each drawn icon.
    dock_rects: Vec<(usize, Rect)>,
    /// Icon currently being dragged out of the dock or off a status bar.
    icon_drag: Option<IconDrag>,
    launcher_offset: usize,
    launcher_rect: Rect,
    /// Application index mapped to each live window, for status bar task icons.
    window_apps: HashMap<u64, usize>,
    /// Application that was just launched and should claim the next new window.
    pending_app: Option<usize>,
    start_open: bool,
    start_rect: Rect,
    start_query: String,
    start_category: usize,
    start_category_hits: Vec<(usize, Rect)>,
    /// Category sidebar built from the desktop environment's menu.
    app_groups: Vec<AppGroup>,
    start_category_scroll: usize,
    /// Visible category rows and the sidebar bounds, for wheel scrolling.
    start_cat_rows: usize,
    start_cat_rect: Rect,
    start_item_hits: Vec<(usize, Rect)>,
    start_scroll: usize,
    start_rows: usize,
    context_open: bool,
    context_pos: Pos2,
    context_hits: Vec<(usize, Rect)>,
    /// System tray popup opened from the WiFi / volume / battery glyphs.
    tray_open: bool,
    /// Tray glyph rect of the bar the popup is anchored to.
    tray_anchor: Rect,
    tray_rect: Rect,
    /// Application rows inside the popup, keyed by window id.
    tray_app_hits: Vec<(u64, Rect)>,
    /// Globe panel bounds; clicking it opens the global threat map.
    globe_rect: Rect,
    /// CPU panel bounds; clicking it opens the task manager.
    cpu_rect: Rect,
    map_open: bool,
    map_hits: MapHits,
    /// Full-screen process viewer opened from the CPU panel.
    tm_open: bool,
    tm_rect: Rect,
    tm_scroll: usize,
    tm_selected: Option<u32>,
    tm_hits: Vec<(u32, Rect)>,
    tm_kill: Rect,
    tm_close: Rect,
    /// Wi-Fi access point panel anchored to the network glyph.
    wifi: Wifi,
    wifi_open: bool,
    wifi_anchor: Rect,
    wifi_rect: Rect,
    wifi_hits: Vec<(usize, Rect)>,
    wifi_scroll: usize,
    wifi_refresh: Rect,
    wifi_disconnect: Rect,
    wifi_close: Rect,
    wifi_target: Option<String>,
    wifi_password: String,
    wifi_connect: Rect,
    wifi_cancel: Rect,
    wifi_at: f32,
    wifi_seen: String,
    /// Message centre entries, newest last.
    notifications: Vec<Notification>,
    notif_unread: usize,
    notif_open: bool,
    notif_anchor: Rect,
    notif_rect: Rect,
    notif_close: Rect,
    notif_clear: Rect,
    notif_scroll: usize,
    /// Session power menu opened from the status bar.
    power_open: bool,
    /// Set while a shutdown/reboot waits for confirmation.
    power_confirm: Option<PowerAction>,
    power_anchor: Rect,
    power_rect: Rect,
    power_hits: Vec<(PowerAction, Rect)>,
    sound: Sound,
    threats: ThreatFeed,
    keyboard_hits: Vec<(String, Rect)>,
    key_flash: Vec<(u16, f32)>,
    task_scroll: usize,
    tasks_rect: Rect,
    wl_textures: HashMap<u64, (u64, f32, TextureHandle)>,
    wl_focus: Option<u64>,
    wl_mods: u32,
    wl_rects: Vec<(u64, Rect)>,
    wl_layout: Vec<(u64, f32, f32, f32, f32)>,
    win_states: HashMap<u64, WinState>,
    win_frames: Vec<WinFrame>,
    win_memory: WindowMemory,
    synced_windows: HashSet<u64>,
    client_sync_at: f32,
    minimized_strip: Vec<(u64, Rect)>,
    drag: Option<DragState>,
    ui_capture: bool,
    settings: Settings,
    settings_open: bool,
    settings_tab: usize,
    settings_rect: Rect,
    settings_hits: Vec<(SettingAction, Rect)>,
    /// Scroll offset (in rows) and visible row count of the pinned-app grid.
    pin_scroll: usize,
    pin_rows: usize,
    pin_rect: Rect,
    wallpaper: Option<TextureHandle>,
    wallpaper_path: Option<String>,
    wallpapers: Vec<PathBuf>,
    /// Modal wallpaper browser opened from Settings → Appearance.
    wallpaper_picker: Option<WallpaperPicker>,
    /// Small preview textures keyed by wallpaper path (`None` = unreadable).
    wallpaper_thumbs: HashMap<PathBuf, Option<(TextureHandle, egui::Vec2)>>,
    /// How many thumbnails may still be decoded during the current frame.
    thumb_budget: u8,
    lock: LockScreen,
    lock_user_field: Rect,
    lock_field: Rect,
    lock_unlock: Rect,
    lock_since: f32,
    center_rect: Rect,
    super_down: bool,
    super_used: bool,
    cursor_kind: CursorKind,
    cursor_style: CursorStyle,
    /// True while the main loop is recording; draws the REC badge.
    recording: bool,
    record_since: f32,
    /// Set by SUPER+R: the main loop toggles the recorder.
    record_toggle: bool,
    /// Set by PrintScreen: the main loop saves a PNG.
    screenshot_requested: bool,
    /// Timestamp of the previous window animation step.
    anim_at: f32,
}

impl Hud {
    pub fn new(skip_login: bool) -> Self {
        // Start Wayland first so the terminal shell inherits
        // XDG_RUNTIME_DIR / WAYLAND_DISPLAY.
        let wayland = Wayland::start();
        ensure_session_bus();
        let mut apps = discover();
        let app_groups = discover_groups(&mut apps, i18n::lang() == i18n::Lang::Zh);
        let app_icons = vec![None; apps.len()];
        let settings = Settings::load();
        theme::set_accent(theme::accent_rgb(&settings.accent));
        let wallpaper_path = settings.wallpaper.clone();
        let win_memory = match settings.window {
            Some((x, y, width, height)) => WindowMemory {
                pos: Some(pos2(x, y)),
                size: Some(vec2(width, height)),
                maximized: settings.window_maximized,
            },
            None => WindowMemory {
                pos: None,
                size: None,
                maximized: true,
            },
        };
        let cursor_style = match settings.cursor_style.as_str() {
            "白色" => CursorStyle::White,
            "实心" => CursorStyle::Solid,
            _ => CursorStyle::Accent,
        };
        let dock = dock_from_settings(&settings.dock, &apps).unwrap_or_else(|| default_dock(&apps));
        // Root starts as a greeter: an account must authenticate before the
        // desktop is shown (unless `--no-login` is passed for debugging).
        let require_login = settings.lock_on_start || (auth::is_root() && !skip_login);
        let login_user = if require_login {
            auth::default_login_user()
        } else {
            auth::current_user()
        };
        let mut hud = Self {
            last_time: 0.0,
            fps: 0.0,
            telemetry: Telemetry::start(),
            metrics: MetricsSnapshot::default(),
            terminal: Terminal::spawn(80, 24),
            input: Input::start(),
            pressed: HashSet::new(),
            cursor: None,
            screen_size: (0.0, 0.0),
            ui_scale: 1.0,
            vt_request: None,
            files_dir: home_dir(),
            files: Vec::new(),
            files_at: -10.0,
            files_scroll: 0,
            files_rect: Rect::NOTHING,
            files_hit: Vec::new(),
            location: Location::start(),
            netmon: NetMon::start(),
            wayland,
            status_bars: Vec::new(),
            status_logo: None,
            apps,
            app_icons,
            app_icons_ready: false,
            dock,
            dock_rects: Vec::new(),
            icon_drag: None,
            launcher_offset: 0,
            launcher_rect: Rect::NOTHING,
            window_apps: HashMap::new(),
            pending_app: None,
            start_open: false,
            start_rect: Rect::NOTHING,
            start_query: String::new(),
            start_category: 0,
            start_category_hits: Vec::new(),
            app_groups,
            start_category_scroll: 0,
            start_cat_rows: 8,
            start_cat_rect: Rect::NOTHING,
            start_item_hits: Vec::new(),
            start_scroll: 0,
            start_rows: 8,
            context_open: false,
            context_pos: pos2(0.0, 0.0),
            context_hits: Vec::new(),
            tray_open: false,
            tray_anchor: Rect::NOTHING,
            tray_rect: Rect::NOTHING,
            tray_app_hits: Vec::new(),
            globe_rect: Rect::NOTHING,
            cpu_rect: Rect::NOTHING,
            map_open: false,
            map_hits: MapHits::default(),
            tm_open: false,
            tm_rect: Rect::NOTHING,
            tm_scroll: 0,
            tm_selected: None,
            tm_hits: Vec::new(),
            tm_kill: Rect::NOTHING,
            tm_close: Rect::NOTHING,
            wifi: Wifi::start(),
            wifi_open: false,
            wifi_anchor: Rect::NOTHING,
            wifi_rect: Rect::NOTHING,
            wifi_hits: Vec::new(),
            wifi_scroll: 0,
            wifi_refresh: Rect::NOTHING,
            wifi_disconnect: Rect::NOTHING,
            wifi_close: Rect::NOTHING,
            wifi_target: None,
            wifi_password: String::new(),
            wifi_connect: Rect::NOTHING,
            wifi_cancel: Rect::NOTHING,
            wifi_at: -100.0,
            wifi_seen: String::new(),
            notifications: Vec::new(),
            notif_unread: 0,
            notif_open: false,
            notif_anchor: Rect::NOTHING,
            notif_rect: Rect::NOTHING,
            notif_close: Rect::NOTHING,
            notif_clear: Rect::NOTHING,
            notif_scroll: 0,
            power_open: false,
            power_confirm: None,
            power_anchor: Rect::NOTHING,
            power_rect: Rect::NOTHING,
            power_hits: Vec::new(),
            sound: Sound::new(
                settings.sound,
                SoundPack::from_settings(&settings.sound_pack),
            ),
            threats: ThreatFeed::start(),
            keyboard_hits: Vec::new(),
            key_flash: Vec::new(),
            task_scroll: 0,
            tasks_rect: Rect::NOTHING,
            wl_textures: HashMap::new(),
            wl_focus: None,
            wl_mods: 0,
            wl_rects: Vec::new(),
            wl_layout: Vec::new(),
            win_states: HashMap::new(),
            win_frames: Vec::new(),
            win_memory,
            synced_windows: HashSet::new(),
            client_sync_at: -1.0,
            minimized_strip: Vec::new(),
            drag: None,
            ui_capture: false,
            lock: LockScreen::new(require_login, login_user),
            settings,
            settings_open: false,
            settings_tab: 0,
            settings_rect: Rect::NOTHING,
            settings_hits: Vec::new(),
            pin_scroll: 0,
            pin_rows: 4,
            pin_rect: Rect::NOTHING,
            wallpaper: None,
            wallpaper_path,
            wallpapers: Vec::new(),
            wallpaper_picker: None,
            wallpaper_thumbs: HashMap::new(),
            thumb_budget: 3,
            lock_user_field: Rect::NOTHING,
            lock_field: Rect::NOTHING,
            lock_unlock: Rect::NOTHING,
            lock_since: -10.0,
            center_rect: Rect::NOTHING,
            super_down: false,
            super_used: false,
            cursor_kind: CursorKind::Arrow,
            cursor_style,
            recording: false,
            record_since: 0.0,
            record_toggle: false,
            screenshot_requested: false,
            anim_at: 0.0,
        };
        hud.refresh_wallpapers();
        hud
    }

    /// Lists up to six images from the usual picture folders.
    fn refresh_wallpapers(&mut self) {
        let home = home_dir();
        let mut found: Vec<PathBuf> = Vec::new();
        for folder in ["Pictures", "图片", "Downloads", "下载", "Desktop", "桌面"] {
            let Ok(entries) = std::fs::read_dir(home.join(folder)) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_file() && is_wallpaper_image(&path) && !found.contains(&path) {
                    found.push(path);
                }
            }
        }
        found.sort();
        found.truncate(5);
        // Keep the active wallpaper in the grid so it renders as selected even
        // when it lives elsewhere.
        if let Some(active) = self.settings.wallpaper.as_ref().map(PathBuf::from)
            && !found.contains(&active)
        {
            found.insert(0, active);
        }
        found.truncate(6);
        self.wallpapers = found;
    }

    /// Decodes the configured wallpaper once and uploads it as a texture.
    fn ensure_wallpaper(&mut self, ctx: &egui::Context) {
        if self.wallpaper.is_some() {
            return;
        }
        let Some(path) = self.wallpaper_path.clone() else {
            return;
        };
        let Some((width, height, pixels)) = load_wallpaper(Path::new(&path)) else {
            // Unreadable or unsupported: drop it so we do not retry every frame.
            self.wallpaper_path = None;
            self.notify(tr("壁纸加载失败", "WALLPAPER FAILED"), &path, THEME.danger);
            return;
        };
        let image = egui::ColorImage::from_rgba_unmultiplied([width, height], &pixels);
        self.wallpaper = Some(ctx.load_texture("wallpaper", image, egui::TextureOptions::LINEAR));
    }

    /// Validates a wallpaper chosen in the picker, applies it and persists it.
    fn apply_wallpaper(&mut self, path: PathBuf) {
        if load_wallpaper(&path).is_none() {
            let name = path.to_string_lossy().to_string();
            self.notify(tr("无法读取图片", "CANNOT READ IMAGE"), &name, THEME.danger);
            return;
        }
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        let path = path.to_string_lossy().to_string();
        self.settings.wallpaper = Some(path.clone());
        self.wallpaper_path = Some(path);
        self.wallpaper = None;
        self.wallpaper_picker = None;
        self.settings.save();
        self.refresh_wallpapers();
        self.notify(tr("壁纸已应用", "WALLPAPER APPLIED"), &name, THEME.accent);
    }

    /// Cached preview texture for a wallpaper, decoded lazily on demand.
    fn wallpaper_thumb(
        &mut self,
        ctx: &egui::Context,
        path: &Path,
    ) -> Option<(egui::TextureId, egui::Vec2)> {
        if let Some(cached) = self.wallpaper_thumbs.get(path) {
            return cached.as_ref().map(|(tex, size)| (tex.id(), *size));
        }
        if self.thumb_budget == 0 {
            return None;
        }
        if self.wallpaper_thumbs.len() > 96 {
            self.wallpaper_thumbs.clear();
        }
        self.thumb_budget -= 1;
        let texture = load_thumbnail(path, 160, 100).map(|(width, height, pixels)| {
            let image = egui::ColorImage::from_rgba_unmultiplied([width, height], &pixels);
            let handle = ctx.load_texture("wallpaper-thumb", image, egui::TextureOptions::LINEAR);
            (handle, vec2(width as f32, height as f32))
        });
        let result = texture.as_ref().map(|(tex, size)| (tex.id(), *size));
        self.wallpaper_thumbs.insert(path.to_path_buf(), texture);
        result
    }

    fn refresh_files(&mut self) {
        let mut entries = Vec::new();
        if self.files_dir.parent().is_some() {
            entries.push(FileEntry {
                name: "..".to_string(),
                is_dir: true,
                path: self
                    .files_dir
                    .parent()
                    .map(PathBuf::from)
                    .unwrap_or_default(),
            });
        }
        entries.extend(scan(&self.files_dir, 40));
        self.files = entries;
        self.files_scroll = self.files_scroll.min(self.files.len().saturating_sub(1));
    }

    pub fn draw(&mut self, ui: &mut egui::Ui, time: f32, width: u32, height: u32, scale: f32) {
        self.ui_scale = scale.max(0.5);
        let dt = time - self.last_time;
        if dt > 0.0 {
            let instant = 1.0 / dt;
            self.fps = if self.fps == 0.0 {
                instant
            } else {
                self.fps * 0.9 + instant * 0.1
            };
        }
        self.last_time = time;

        if self.telemetry.poll() {
            self.metrics = self.telemetry.latest().clone();
        }
        self.poll_wifi();
        if time - self.files_at > 3.0 {
            self.refresh_files();
            self.files_at = time;
        }
        self.poll_unlock();

        let wl_active = self
            .wayland
            .as_ref()
            .is_some_and(|wayland| wayland.has_windows());

        for event in self.input.poll() {
            match event {
                InputEvent::Bytes(bytes) => {
                    if self.lock.active {
                        // Ignore keystrokes still in flight from the shortcut
                        // that locked the session (e.g. the L in SUPER+L).
                        if time - self.lock_since < 0.1 {
                            continue;
                        }
                        for byte in bytes {
                            match self.lock.focus {
                                LockField::User => {
                                    if self.lock.username.len() < 32
                                        && (byte.is_ascii_alphanumeric()
                                            || matches!(byte, b'_' | b'-' | b'.'))
                                    {
                                        self.lock.username.push(byte as char);
                                        self.lock.error = None;
                                    }
                                }
                                LockField::Password => {
                                    if (byte.is_ascii_graphic() || byte == b' ')
                                        && self.lock.password.len() < 64
                                    {
                                        self.lock.password.push(byte as char);
                                        self.lock.error = None;
                                    }
                                }
                            }
                        }
                        continue;
                    }
                    if self.wifi_open && self.wifi_target.is_some() {
                        for byte in bytes {
                            if (byte.is_ascii_graphic() || byte == b' ')
                                && self.wifi_password.len() < 63
                            {
                                self.wifi_password.push(byte as char);
                            }
                        }
                        continue;
                    }
                    if self.start_open {
                        for byte in bytes {
                            if (byte.is_ascii_graphic() || byte == b' ')
                                && self.start_query.len() < 32
                            {
                                self.start_query.push(byte as char);
                            }
                        }
                        self.start_scroll = 0;
                        continue;
                    }
                    if !wl_active && let Some(terminal) = self.terminal.as_mut() {
                        terminal.write(&bytes);
                    }
                }
                InputEvent::Key { code, pressed } => {
                    if pressed {
                        self.sound.play(SoundKind::Tick);
                    }
                    if self.lock.active {
                        if pressed {
                            match code {
                                1 => match self.lock.focus {
                                    LockField::User => {
                                        self.lock.username.clear();
                                        self.lock.error = None;
                                    }
                                    LockField::Password => {
                                        self.lock.password.clear();
                                        self.lock.error = None;
                                    }
                                },
                                14 => match self.lock.focus {
                                    LockField::User => {
                                        self.lock.username.pop();
                                        self.lock.error = None;
                                    }
                                    LockField::Password => {
                                        self.lock.password.pop();
                                        self.lock.error = None;
                                    }
                                },
                                15 => {
                                    self.lock.focus = match self.lock.focus {
                                        LockField::User => LockField::Password,
                                        LockField::Password => LockField::User,
                                    };
                                }
                                28 => {
                                    if self.lock.focus == LockField::User
                                        && !self.lock.username.trim().is_empty()
                                    {
                                        self.lock.focus = LockField::Password;
                                    } else {
                                        self.submit_unlock();
                                    }
                                }
                                _ => {}
                            }
                        }
                        continue;
                    }
                    // PrintScreen captures the composited frame as a PNG.
                    if pressed && code == 99 {
                        self.screenshot_requested = true;
                        continue;
                    }
                    if self.tm_open {
                        if pressed && code == 1 {
                            self.tm_open = false;
                        }
                        continue;
                    }
                    if self.notif_open && pressed && code == 1 {
                        self.notif_open = false;
                        continue;
                    }
                    if self.wifi_open {
                        if pressed {
                            match code {
                                1 => {
                                    if self.wifi_target.is_some() {
                                        self.wifi_target = None;
                                        self.wifi_password.clear();
                                    } else {
                                        self.wifi_open = false;
                                    }
                                }
                                14 => {
                                    self.wifi_password.pop();
                                }
                                28 => self.submit_wifi(),
                                _ => {}
                            }
                        }
                        continue;
                    }
                    if self.wallpaper_picker.is_some() {
                        if pressed && code == 1 {
                            self.wallpaper_picker = None;
                        }
                        continue;
                    }
                    // Super is a modifier: the start menu opens when it is
                    // released on its own, so SUPER+L / SUPER+K still work.
                    if code == 125 || code == 126 {
                        if pressed {
                            self.super_down = true;
                            self.super_used = false;
                        } else {
                            self.super_down = false;
                            if !self.super_used {
                                self.start_open = !self.start_open;
                                if self.start_open {
                                    self.start_scroll = 0;
                                    self.tray_open = false;
                                    self.power_open = false;
                                    self.wifi_open = false;
                                    self.notif_open = false;
                                }
                            }
                        }
                        continue;
                    }
                    if pressed && self.super_down {
                        self.super_used = true;
                        if code == 38 {
                            self.lock_session();
                            continue;
                        }
                        if code == 37 {
                            self.settings_open = !self.settings_open;
                            self.start_open = false;
                            self.context_open = false;
                            self.tray_open = false;
                            self.power_open = false;
                            self.map_open = false;
                            if self.settings_open {
                                self.refresh_wallpapers();
                            }
                            continue;
                        }
                        if code == 19 {
                            self.record_toggle = true;
                            continue;
                        }
                    }
                    if self.map_open && pressed && code == 1 {
                        self.map_open = false;
                        continue;
                    }
                    if self.power_open && pressed && code == 1 {
                        self.power_open = false;
                        self.power_confirm = None;
                        continue;
                    }
                    if self.tray_open && pressed && code == 1 {
                        self.tray_open = false;
                        continue;
                    }
                    if self.start_open && pressed && code == 1 {
                        self.start_open = false;
                        continue;
                    }
                    if self.start_open {
                        if pressed {
                            match code {
                                14 => {
                                    self.start_query.pop();
                                    self.start_scroll = 0;
                                }
                                28 => {
                                    if let Some(index) = self.filtered_apps().first().copied() {
                                        self.launch_app(index);
                                    }
                                    self.start_open = false;
                                }
                                _ => {}
                            }
                        }
                        continue;
                    }
                    if pressed {
                        self.pressed.insert(code);
                    } else {
                        self.pressed.remove(&code);
                    }
                    if wl_active && let Some(wayland) = self.wayland.as_ref() {
                        wayland.submit(WlInput::Key {
                            code: code as u32,
                            pressed,
                            time: (time * 1000.0) as u32,
                        });
                    }
                }
                InputEvent::Pointer { dx, dy } => {
                    if let Some(cursor) = self.cursor.as_mut() {
                        let (width, height) = self.screen_size;
                        cursor.x = (cursor.x + dx as f32).clamp(0.0, width);
                        cursor.y = (cursor.y + dy as f32).clamp(0.0, height);
                    }
                    if wl_active
                        && let (Some(wayland), Some(cursor)) = (self.wayland.as_ref(), self.cursor)
                    {
                        wayland.submit(WlInput::PointerMotion {
                            x: cursor.x,
                            y: cursor.y,
                        });
                    }
                }
                InputEvent::PointerAbs { x, y } => {
                    let (width, height) = self.screen_size;
                    self.cursor = Some(pos2(x * width, y * height));
                    if wl_active
                        && let (Some(wayland), Some(cursor)) = (self.wayland.as_ref(), self.cursor)
                    {
                        wayland.submit(WlInput::PointerMotion {
                            x: cursor.x,
                            y: cursor.y,
                        });
                    }
                }
                InputEvent::Button { button, pressed } => {
                    if self.lock.active {
                        if button == 272
                            && pressed
                            && let Some(cursor) = self.cursor
                        {
                            if self.lock_user_field.contains(cursor) {
                                self.lock.focus = LockField::User;
                            } else if self.lock_field.contains(cursor) {
                                self.lock.focus = LockField::Password;
                            } else if self.lock_unlock.contains(cursor) {
                                self.submit_unlock();
                            }
                        }
                        continue;
                    }
                    if button == 273 {
                        if self.map_open || self.power_open {
                            continue;
                        }
                        if pressed
                            && let Some(cursor) = self.cursor
                            && !self.status_bars.iter().any(|bar| bar.rect.contains(cursor))
                        {
                            if self.start_open {
                                self.start_open = false;
                            }
                            self.tray_open = false;
                            self.context_open = true;
                            self.context_pos = cursor;
                        }
                        continue;
                    }
                    if button != 272 {
                        if !wl_active {
                            continue;
                        }
                        if let Some(wayland) = self.wayland.as_ref() {
                            wayland.submit(WlInput::PointerButton {
                                button: button as u32,
                                pressed,
                            });
                        }
                        continue;
                    }
                    let Some(cursor) = self.cursor else {
                        continue;
                    };
                    if pressed {
                        if self.handle_hud_click(cursor) {
                            self.ui_capture = true;
                            self.sound.play(SoundKind::Click);
                            continue;
                        }
                    } else {
                        let captured = self.ui_capture;
                        self.ui_capture = false;
                        if let Some(drag) = self.drag.take() {
                            self.remember_window(drag.id);
                            self.synced_windows.remove(&drag.id);
                        }
                        if let Some(drag) = self.icon_drag.take() {
                            self.finish_icon_drag(drag, cursor);
                            continue;
                        }
                        if captured {
                            continue;
                        }
                    }
                    if !wl_active {
                        continue;
                    }
                    if pressed
                        && let Some((id, _)) =
                            self.wl_rects.iter().find(|(_, rect)| rect.contains(cursor))
                    {
                        self.wl_focus = Some(*id);
                    }
                    if let Some(wayland) = self.wayland.as_ref() {
                        if pressed && let Some(focus) = self.wl_focus {
                            wayland.submit(WlInput::Focus(Some(focus)));
                        }
                        wayland.submit(WlInput::PointerButton {
                            button: button as u32,
                            pressed,
                        });
                    }
                }
                InputEvent::Wheel { delta } => {
                    // The wallpaper picker is the topmost surface while open.
                    if let Some(picker) = self.wallpaper_picker.as_mut()
                        && let Some(cursor) = self.cursor
                        && picker.rect.contains(cursor)
                    {
                        let max = picker.rows.len().saturating_sub(picker.rows_visible);
                        let next = picker.scroll as i64 - delta as i64;
                        picker.scroll = next.clamp(0, max as i64) as usize;
                        continue;
                    }
                    // Overlays own the whole screen while they are open.
                    if self.map_open || self.power_open {
                        continue;
                    }
                    if self.tm_open {
                        let max = self.metrics.process_rows.len().saturating_sub(1);
                        let next = self.tm_scroll as i64 - delta as i64 * 2;
                        self.tm_scroll = next.clamp(0, max as i64) as usize;
                        continue;
                    }
                    if self.notif_open {
                        let max = self.notifications.len().saturating_sub(1);
                        let next = self.notif_scroll as i64 - delta as i64;
                        self.notif_scroll = next.clamp(0, max as i64) as usize;
                        continue;
                    }
                    if self.wifi_open
                        && let Some(cursor) = self.cursor
                        && self.wifi_rect.contains(cursor)
                    {
                        let max = self.wifi.snapshot().networks.len().saturating_sub(1);
                        let next = self.wifi_scroll as i64 - delta as i64;
                        self.wifi_scroll = next.clamp(0, max as i64) as usize;
                        continue;
                    }
                    // The pinned-app grid floats above every window, so it
                    // consumes the wheel before the client does.
                    if self.settings_open
                        && self.settings_tab == 1
                        && let Some(cursor) = self.cursor
                        && self.pin_rect.contains(cursor)
                    {
                        let total = self.apps.len().div_ceil(3);
                        let max = total.saturating_sub(self.pin_rows);
                        let next = self.pin_scroll as i64 - delta as i64;
                        self.pin_scroll = next.clamp(0, max as i64) as usize;
                        continue;
                    }
                    // The tray popup ignores the wheel entirely.
                    if self.tray_open
                        && let Some(cursor) = self.cursor
                        && self.tray_rect.contains(cursor)
                    {
                        continue;
                    }
                    // Scroll inside an application window goes to the client,
                    // even when a HUD panel happens to be underneath it.
                    if let Some(cursor) = self.cursor
                        && let Some((id, rect)) = self
                            .wl_rects
                            .iter()
                            .find(|(_, rect)| rect.contains(cursor))
                            .copied()
                    {
                        let is_x11 = self
                            .wayland
                            .as_ref()
                            .map(|wayland| {
                                wayland
                                    .window_infos()
                                    .iter()
                                    .any(|info| info.id == id && info.title == "x11-window")
                            })
                            .unwrap_or(false);
                        if is_x11 {
                            // Xwayland clients do not pick up wl_pointer axis
                            // here, so drive the X server wheel directly.
                            wheel_x11_client(
                                (cursor.x - rect.min.x).max(0.0) as i32,
                                (cursor.y - rect.min.y).max(0.0) as i32,
                                delta,
                            );
                        } else if let Some(wayland) = self.wayland.as_ref() {
                            wayland.submit(WlInput::PointerAxis {
                                value: -(delta as f32) * 10.0,
                            });
                        }
                        continue;
                    }
                    if let Some(cursor) = self.cursor {
                        if self.start_open && self.start_rect.contains(cursor) {
                            if self.start_cat_rect.contains(cursor) {
                                let total = self.app_groups.len() + 1;
                                let max = total.saturating_sub(self.start_cat_rows);
                                let next = self.start_category_scroll as i64 - delta as i64;
                                self.start_category_scroll = next.clamp(0, max as i64) as usize;
                                continue;
                            }
                            let total = self.filtered_apps().len();
                            let max = total.saturating_sub(self.start_rows);
                            let next = self.start_scroll as i64 - delta as i64 * 2;
                            self.start_scroll = next.clamp(0, max as i64) as usize;
                            continue;
                        }
                        if self.tasks_rect.contains(cursor) {
                            let max = self.metrics.process_rows.len().saturating_sub(1);
                            let next = self.task_scroll as i64 - delta as i64 * 2;
                            self.task_scroll = next.clamp(0, max as i64) as usize;
                            continue;
                        }
                        if self.files_rect.contains(cursor) {
                            let max = self.files.len().saturating_sub(1);
                            let next = self.files_scroll as i64 - delta as i64 * 2;
                            self.files_scroll = next.clamp(0, max as i64) as usize;
                            continue;
                        }
                        if self.launcher_rect.contains(cursor) {
                            let max = self.apps.len().saturating_sub(1) / 3;
                            let next = self.launcher_offset as i64 - delta as i64 * 2;
                            self.launcher_offset = next.clamp(0, max as i64) as usize;
                            continue;
                        }
                    }
                    if wl_active && let Some(wayland) = self.wayland.as_ref() {
                        wayland.submit(WlInput::PointerAxis {
                            value: -(delta as f32) * 10.0,
                        });
                    } else if let Some(terminal) = self.terminal.as_mut() {
                        terminal.scroll(delta * 3);
                    }
                }
                InputEvent::SwitchVt(index) => {
                    self.vt_request = Some(index);
                }
            }
        }
        if wl_active && self.wl_focus.is_none() {
            self.wl_focus = visible_windows(
                self.wayland
                    .as_ref()
                    .map(|wayland| wayland.window_infos())
                    .unwrap_or_default(),
            )
            .first()
            .map(|info| info.id);
            if let Some(focus) = self.wl_focus
                && let Some(wayland) = self.wayland.as_ref()
            {
                wayland.submit(WlInput::Focus(Some(focus)));
            }
        } else if !wl_active {
            self.wl_focus = None;
            self.wl_mods = 0;
        }
        if wl_active && let Some(wayland) = self.wayland.as_ref() {
            let mask = modifier_mask(&self.pressed);
            if mask != self.wl_mods {
                self.wl_mods = mask;
                wayland.submit(WlInput::Modifiers { mask });
            }
        }
        if let Some(terminal) = self.terminal.as_mut() {
            terminal.poll();
        }

        let painter = ui.painter();
        let w = width as f32;
        let h = height as f32;
        self.screen_size = (w, h);
        if self.cursor.is_none() {
            self.cursor = Some(pos2(w / 2.0, h / 2.0));
        }
        if self.lock.active {
            self.draw_lock_screen(painter, w, h, time);
            if let Some(cursor) = self.cursor {
                draw_cursor(
                    painter,
                    cursor,
                    self.cursor_kind,
                    self.settings.cursor_scale,
                    self.cursor_style,
                );
            }
            return;
        }
        let metrics = self.metrics.clone();
        let ctx = ui.ctx().clone();
        self.ensure_app_icons(&ctx);
        self.ensure_wallpaper(&ctx);
        self.thumb_budget = 3;

        // Desktop wallpaper sits under every HUD panel; a black veil keeps the
        // panel text readable on bright images.
        if let Some(texture) = self.wallpaper.as_ref() {
            let screen_rect = Rect::from_min_size(Pos2::ZERO, vec2(w, h));
            painter.image(
                texture.id(),
                screen_rect,
                Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                Color32::WHITE,
            );
            painter.rect_filled(
                screen_rect,
                0.0,
                Color32::from_rgba_unmultiplied(0, 0, 0, 120),
            );
        }

        draw_topbar(painter, w, &metrics, self.fps);
        if self.recording {
            draw_recording_badge(
                painter,
                w,
                (self.last_time - self.record_since).max(0.0),
                self.last_time,
            );
        }

        // Status bars can be enabled on any combination of edges. Their rects
        // are computed first so the HUD panels shrink around them.
        const BAR: f32 = 32.0;
        const BAR_MARGIN: f32 = 5.0;
        let gap = 10.0;
        let edges = self.settings.bar_edges();
        let has_top = edges.contains(&BarEdge::Top);
        let has_bottom = edges.contains(&BarEdge::Bottom);
        let has_left = edges.contains(&BarEdge::Left);
        let has_right = edges.contains(&BarEdge::Right);
        let top_bar =
            has_top.then(|| Rect::from_min_max(pos2(6.0, 57.0), pos2(w - 6.0, 57.0 + BAR)));
        let bottom_bar = has_bottom.then(|| {
            Rect::from_min_max(
                pos2(6.0, h - BAR_MARGIN - BAR),
                pos2(w - 6.0, h - BAR_MARGIN),
            )
        });
        let v_top = 57.0
            + if top_bar.is_some() {
                BAR + BAR_MARGIN
            } else {
                0.0
            };
        let v_bottom = h
            - BAR_MARGIN
            - if bottom_bar.is_some() {
                BAR + BAR_MARGIN
            } else {
                0.0
            };
        let vertical_room = v_bottom - v_top > 120.0;
        let left_bar = (has_left && vertical_room)
            .then(|| Rect::from_min_max(pos2(6.0, v_top), pos2(6.0 + BAR, v_bottom)));
        let right_bar = (has_right && vertical_room)
            .then(|| Rect::from_min_max(pos2(w - 6.0 - BAR, v_top), pos2(w - 6.0, v_bottom)));
        self.status_bars = [BarPos::Top, BarPos::Bottom, BarPos::Left, BarPos::Right]
            .into_iter()
            .filter_map(|pos| {
                let rect = match pos {
                    BarPos::Top => top_bar,
                    BarPos::Bottom => bottom_bar,
                    BarPos::Left => left_bar,
                    BarPos::Right => right_bar,
                }?;
                Some(StatusBarHits {
                    pos,
                    rect,
                    ..Default::default()
                })
            })
            .collect();
        // The start menu opens above the bottom bar when there is one.
        let menu_bottom = bottom_bar.map(|rect| rect.min.y - 8.0).unwrap_or(h - 14.0);

        let top_inset = if top_bar.is_some() {
            BAR + BAR_MARGIN
        } else {
            0.0
        };
        let bottom_inset = if bottom_bar.is_some() {
            BAR + BAR_MARGIN
        } else {
            0.0
        };
        let left_inset = if left_bar.is_some() { 6.0 + BAR } else { 0.0 };
        let right_inset = if right_bar.is_some() { 6.0 + BAR } else { 0.0 };
        let menu_left = left_inset + 12.0;

        let top = 56.0 + top_inset;
        let dock_height = (h * 0.20).clamp(140.0, 170.0);
        let dock_bottom = h - gap - bottom_inset;
        let content_top = top + gap;
        let content_bottom = dock_bottom - dock_height;
        let usable_width = (w - left_inset - right_inset).max(420.0);
        let left_width = (usable_width * 0.19).clamp(200.0, 300.0);
        let right_width = (usable_width * 0.225).clamp(240.0, 330.0);

        let left = Rect::from_min_max(
            pos2(left_inset + gap, content_top),
            pos2(left_inset + gap + left_width, content_bottom),
        );
        let right = Rect::from_min_max(
            pos2(w - right_inset - gap - right_width, content_top),
            pos2(w - right_inset - gap, content_bottom),
        );
        let center = Rect::from_min_max(
            pos2(left.max.x + gap, content_top),
            pos2(right.min.x - gap, content_bottom),
        );
        self.center_rect = center;

        // Left column: system information, file browser, memory strip.
        let sys_height = (left.height() * 0.40).clamp(180.0, 235.0);
        let mem_height = 84.0;
        let sys_rect = Rect::from_min_max(left.min, pos2(left.max.x, left.min.y + sys_height));
        let mem_rect = Rect::from_min_max(pos2(left.min.x, left.max.y - mem_height), left.max);
        let files_rect = Rect::from_min_max(
            pos2(left.min.x, sys_rect.max.y + gap),
            pos2(left.max.x, mem_rect.min.y - gap),
        );
        draw_sysinfo(painter, sys_rect, &metrics);
        self.files_rect = files_rect;
        self.files_hit = draw_files(
            painter,
            files_rect,
            &self.files_dir,
            &self.files,
            self.files_scroll,
        );
        let files_max = self.files.len().saturating_sub(1);
        self.files_scroll = self.files_scroll.min(files_max);
        draw_memory(painter, mem_rect, &metrics);

        // Center column: the live shell; application windows float above the
        // whole workspace (drawn later, after every HUD panel).
        let (terminal_bg, terminal_image) = self.terminal_background();
        if let Some(terminal) = self.terminal.as_mut() {
            terminal.draw(painter, center, time, terminal_bg, terminal_image);
        } else {
            painter.text(
                center.center(),
                Align2::CENTER_CENTER,
                "SHELL // PTY UNAVAILABLE",
                FontId::monospace(12.0),
                THEME.danger,
            );
        }

        // Right column: globe pinned to the top right, then the CPU graph and
        // the scrollable task manager, with network peers at the bottom.
        let avail = (right.height() - 3.0 * gap).max(200.0);
        let globe_height = avail * 0.35;
        let cpu_height = avail * 0.17;
        let tasks_height = avail * 0.29;
        let globe_rect =
            Rect::from_min_max(right.min, pos2(right.max.x, right.min.y + globe_height));
        let cpu_rect = Rect::from_min_max(
            pos2(right.min.x, globe_rect.max.y + gap),
            pos2(right.max.x, globe_rect.max.y + gap + cpu_height),
        );
        let tasks_rect = Rect::from_min_max(
            pos2(right.min.x, cpu_rect.max.y + gap),
            pos2(right.max.x, cpu_rect.max.y + gap + tasks_height),
        );
        let net_rect = Rect::from_min_max(pos2(right.min.x, tasks_rect.max.y + gap), right.max);

        let net = self.netmon.snapshot();
        draw_globe(
            painter,
            globe_rect,
            time,
            self.location.latest().as_ref(),
            &net.peers,
            self.cursor,
        );
        self.globe_rect = globe_rect;
        draw_cpu(painter, cpu_rect, &metrics);
        self.cpu_rect = cpu_rect;
        self.tasks_rect = tasks_rect;
        draw_tasks(painter, tasks_rect, &metrics, self.task_scroll);
        self.task_scroll = self
            .task_scroll
            .min(metrics.process_rows.len().saturating_sub(1));
        draw_network(painter, net_rect, &metrics, &net.peers);

        let dock_top = dock_bottom - dock_height;
        let keyboard_rect = Rect::from_min_max(
            pos2(left_inset + gap + left_width + gap, dock_top),
            pos2(w - right_inset - gap, dock_bottom),
        );
        self.key_flash.retain(|(_, until)| *until > time);
        if self.settings.keyboard {
            let mut levels: HashMap<u16, f32> = HashMap::new();
            for code in &self.pressed {
                levels.insert(*code, 1.0);
            }
            for (code, until) in &self.key_flash {
                let remaining = ((until - time) / 0.3).clamp(0.0, 1.0) * 0.9;
                let entry = levels.entry(*code).or_insert(0.0);
                *entry = entry.max(remaining);
            }
            self.keyboard_hits = draw_keyboard(
                painter,
                keyboard_rect,
                &levels,
                time,
                KeyEffect::from_index(self.settings.key_effect_index()),
            );
        } else {
            self.keyboard_hits.clear();
        }

        let launcher_rect = Rect::from_min_max(
            pos2(left_inset + gap, dock_top),
            pos2(left_inset + gap + left_width, dock_bottom),
        );
        self.launcher_rect = launcher_rect;
        self.draw_launcher(painter, launcher_rect);

        // Application windows cover the whole screen; the HUD bars are drawn
        // on top of them so the status bars stay available when an app is
        // maximised.
        let window_area = Rect::from_min_size(Pos2::ZERO, vec2(w, h));
        self.draw_windows(ui, painter, window_area);

        if !self.status_bars.is_empty() && self.status_logo.is_none() {
            let image =
                egui::ColorImage::from_rgba_unmultiplied([KALI_LOGO_W, KALI_LOGO_H], KALI_LOGO);
            self.status_logo = Some(ui.ctx().load_texture(
                "kali-logo",
                image,
                egui::TextureOptions::LINEAR,
            ));
        }
        let windows = self
            .wayland
            .as_ref()
            .map(|wayland| visible_windows(wayland.window_infos()))
            .unwrap_or_default();
        let pinned = self.pinned_indices();
        let unread = self.notif_unread;
        let mut drawn = Vec::with_capacity(self.status_bars.len());
        for slot in &self.status_bars {
            let mut hits = if slot.pos.horizontal() {
                draw_statusbar_h(
                    painter,
                    slot.rect,
                    &metrics,
                    self.status_logo.as_ref(),
                    &self.apps,
                    &self.app_icons,
                    &pinned,
                    self.cursor,
                    &windows,
                    &self.win_states,
                    self.wl_focus,
                    &self.window_apps,
                    unread,
                )
            } else {
                draw_statusbar_v(
                    painter,
                    slot.rect,
                    self.status_logo.as_ref(),
                    &self.apps,
                    &self.app_icons,
                    &pinned,
                    self.cursor,
                    &windows,
                    &self.win_states,
                    self.wl_focus,
                    &self.window_apps,
                    unread,
                )
            };
            hits.pos = slot.pos;
            hits.rect = slot.rect;
            drawn.push(hits);
        }
        self.status_bars = drawn;

        draw_window_frame(painter, w, h);
        boot::draw(painter, w, h, time);
        self.draw_start_menu(painter, w, h, menu_bottom, menu_left);
        self.draw_context_menu(painter);
        self.draw_settings(painter, w, h);
        self.draw_wallpaper_picker(painter, w, h);
        self.draw_tray(painter, window_area);
        self.draw_wifi_panel(painter, window_area, time);
        self.draw_notif_panel(painter, window_area);
        self.draw_power(painter, window_area);
        self.draw_task_manager(painter, window_area);
        if self.map_open {
            self.map_hits = draw_threat_map(
                painter,
                window_area,
                time,
                &self.threats,
                self.location.latest().as_ref(),
                self.cursor,
            );
        } else {
            self.map_hits = MapHits::default();
        }

        self.draw_drag_ghost(painter);
        self.cursor_kind = self.hover_cursor();
        if let Some(cursor) = self.cursor {
            draw_cursor(
                painter,
                cursor,
                self.cursor_kind,
                self.settings.cursor_scale,
                self.cursor_style,
            );
        }
    }

    /// Loads launcher/status-bar icons once.
    fn ensure_app_icons(&mut self, ctx: &egui::Context) {
        if self.app_icons_ready {
            return;
        }
        self.app_icons_ready = true;
        for (index, app) in self.apps.iter().enumerate() {
            let Some(path) = app.icon.as_ref() else {
                continue;
            };
            let Some((width, height, pixels)) = load_icon(path) else {
                continue;
            };
            let image = egui::ColorImage::from_rgba_unmultiplied([width, height], &pixels);
            self.app_icons[index] = Some(ctx.load_texture(
                format!("app-icon-{index}"),
                image,
                egui::TextureOptions::LINEAR,
            ));
        }
    }

    /// Window chrome hit-testing. `Some(true)` means the HUD consumed the
    /// click, `Some(false)` means it belongs to the client, `None` means the
    /// pointer is not over any window.
    fn handle_window_click(&mut self, cursor: Pos2) -> Option<bool> {
        let frames = self.win_frames.clone();
        for frame in frames.iter().rev() {
            for (rect, button) in frame.buttons {
                if !rect.contains(cursor) {
                    continue;
                }
                match button {
                    WinButton::Close => {
                        self.remember_window(frame.id);
                        self.win_states.remove(&frame.id);
                        if let Some(wayland) = self.wayland.as_ref() {
                            wayland.close_window(frame.id);
                        }
                        if self.wl_focus == Some(frame.id) {
                            self.wl_focus = None;
                        }
                    }
                    WinButton::Minimize => {
                        if let Some(state) = self.win_states.get_mut(&frame.id) {
                            state.minimized = true;
                        }
                        if self.wl_focus == Some(frame.id) {
                            self.wl_focus = None;
                        }
                    }
                    WinButton::Maximize => {
                        let (width, height) = self.screen_size;
                        let memory = self.win_memory.clone();
                        if let Some(state) = self.win_states.get_mut(&frame.id) {
                            state.maximized = !state.maximized;
                            state.minimized = false;
                            if !state.maximized && state.pos.is_none() {
                                let size = memory.size.unwrap_or(vec2(width * 0.7, height * 0.58));
                                let pos = memory.pos.unwrap_or(pos2(
                                    (width - size.x) * 0.5,
                                    (height - size.y) * 0.5,
                                ));
                                state.pos = Some(pos);
                                state.size = Some(size);
                            }
                        }
                        self.wl_focus = Some(frame.id);
                        self.remember_window(frame.id);
                        // Re-sync the client on the next draw, when the new
                        // (maximised) frame geometry is known.
                        self.synced_windows.remove(&frame.id);
                    }
                }
                return Some(true);
            }
            // The titlebar always moves the window; edges below it resize.
            if frame.titlebar.contains(cursor) {
                let state = self.win_states.entry(frame.id).or_default();
                state.aspect = frame.buf.y / frame.buf.x.max(1.0);
                if state.size.is_none() {
                    state.size = Some(frame.frame.size());
                }
                if state.pos.is_none() {
                    state.pos = Some(frame.frame.min);
                }
                self.drag = Some(DragState {
                    id: frame.id,
                    offset: vec2(cursor.x - frame.frame.min.x, cursor.y - frame.frame.min.y),
                    mode: DragMode::Move,
                    start: frame.frame,
                    edge: 0,
                });
                return Some(true);
            }
            // Edges and corners resize the window.
            let edges = window_edges(frame.frame, cursor, 12.0);
            if edges != 0 {
                let state = self.win_states.entry(frame.id).or_default();
                state.maximized = false;
                state.aspect = 0.0;
                if state.size.is_none() {
                    state.size = Some(frame.frame.size());
                }
                state.pos = Some(frame.frame.min);
                self.drag = Some(DragState {
                    id: frame.id,
                    offset: egui::Vec2::ZERO,
                    mode: DragMode::Resize,
                    start: frame.frame,
                    edge: edges,
                });
                return Some(true);
            }
            if frame.frame.contains(cursor) {
                self.wl_focus = Some(frame.id);
                return Some(false);
            }
        }
        None
    }

    /// Stores the window geometry so the next launch reopens it the same way.
    fn remember_window(&mut self, id: u64) {
        let Some(state) = self.win_states.get(&id) else {
            return;
        };
        self.win_memory = WindowMemory {
            pos: state.pos,
            size: state.size,
            maximized: state.maximized,
        };
        self.settings.window = state
            .pos
            .zip(state.size)
            .map(|(pos, size)| (pos.x, pos.y, size.x, size.y));
        self.settings.window_maximized = state.maximized;
        self.settings.save();
    }

    /// Types the given on-screen keyboard key into the focused application or
    /// into the HUD terminal when no app window is open.
    fn press_virtual_key(&mut self, label: &str) {
        // Flash the clicked key like a physical keypress.
        if let Some(code) = crate::modules::keyboard::label_code(label) {
            self.key_flash.retain(|(c, _)| *c != code);
            self.key_flash.push((code, self.last_time + 0.3));
        }
        let (text, key) = match label {
            "SHIFT" | "CTRL" | "ALT" | "CAPS" | "TAB" | "ESC" => return,
            "BACKSPACE" => (None, Some("BackSpace")),
            "ENTER" => (None, Some("Return")),
            "SPACE" => (Some(" ".to_string()), None),
            other => {
                let ch = other.chars().next().unwrap_or(' ');
                let ch = if ch.is_ascii_uppercase() {
                    ch.to_ascii_lowercase()
                } else {
                    ch
                };
                (Some(ch.to_string()), None)
            }
        };
        let app_active = self
            .wayland
            .as_ref()
            .is_some_and(|wayland| wayland.has_windows());
        if app_active {
            std::thread::spawn(move || {
                let mut command = std::process::Command::new("xdotool");
                match (&text, key) {
                    (_, Some(key)) => {
                        command.args(["key", key]);
                    }
                    (Some(text), None) => {
                        command.args(["type", "--delay", "20", text]);
                    }
                    _ => return,
                }
                let _ = command.env("DISPLAY", ":0").output();
            });
        } else if let Some(terminal) = self.terminal.as_mut() {
            match (text, key) {
                (Some(text), _) => terminal.write(text.as_bytes()),
                (_, Some("BackSpace")) => terminal.write(&[0x7f]),
                (_, Some("Return")) => terminal.write(b"\r"),
                _ => {}
            }
        }
    }

    /// Returns true when the click was consumed by HUD chrome.
    fn handle_hud_click(&mut self, cursor: Pos2) -> bool {
        // The wallpaper picker is modal and floats above the settings window.
        if self.wallpaper_picker.is_some() {
            if let Some(mut picker) = self.wallpaper_picker.take() {
                if picker.close.contains(cursor) || !picker.rect.contains(cursor) {
                    return true;
                }
                let hit = picker
                    .hits
                    .iter()
                    .find(|(_, rect)| rect.contains(cursor))
                    .and_then(|(index, _)| {
                        picker
                            .rows
                            .get(*index)
                            .map(|row| (row.path.clone(), row.is_dir))
                    });
                if let Some((path, is_dir)) = hit {
                    if is_dir {
                        picker.enter(path);
                        self.wallpaper_picker = Some(picker);
                    } else {
                        self.apply_wallpaper(path);
                    }
                } else {
                    self.wallpaper_picker = Some(picker);
                }
            }
            return true;
        }
        // The task manager is modal: it swallows every click while open.
        if self.tm_open {
            if self.tm_close.contains(cursor) {
                self.tm_open = false;
                return true;
            }
            if self.tm_kill.contains(cursor) {
                self.kill_selected();
                return true;
            }
            for (pid, rect) in self.tm_hits.clone() {
                if rect.contains(cursor) {
                    self.tm_selected = (self.tm_selected != Some(pid)).then_some(pid);
                    return true;
                }
            }
            return true;
        }
        // The threat map and the power menu float above every other surface.
        if self.map_open {
            if self.map_hits.close.contains(cursor) {
                self.map_open = false;
            }
            return true;
        }
        if self.power_open {
            for (action, rect) in self.power_hits.clone() {
                if rect.contains(cursor) {
                    match action {
                        PowerAction::Shutdown | PowerAction::Reboot => {
                            self.power_confirm = Some(action);
                        }
                        PowerAction::Confirm => {
                            match self.power_confirm.take() {
                                Some(PowerAction::Shutdown) => spawn_system("systemctl poweroff"),
                                Some(PowerAction::Reboot) => spawn_system("systemctl reboot"),
                                _ => {}
                            }
                            self.power_open = false;
                        }
                        PowerAction::Suspend => {
                            spawn_system("systemctl suspend");
                            self.power_open = false;
                            self.power_confirm = None;
                        }
                        PowerAction::Logout => {
                            spawn_system("loginctl terminate-user \"$USER\"");
                            self.power_open = false;
                            self.power_confirm = None;
                        }
                        PowerAction::Cancel => {
                            self.power_open = false;
                            self.power_confirm = None;
                        }
                    }
                    return true;
                }
            }
            if self.power_rect.contains(cursor) {
                return true;
            }
            self.power_open = false;
            self.power_confirm = None;
            return true;
        }
        // The settings window floats above everything else.
        if self.settings_open {
            for (action, rect) in self.settings_hits.clone() {
                if rect.contains(cursor) {
                    self.apply_setting(action);
                    return true;
                }
            }
            if self.settings_rect.contains(cursor) {
                return true;
            }
            self.settings_open = false;
            return true;
        }
        // Wi-Fi access point panel.
        if self.wifi_open {
            for (index, rect) in self.wifi_hits.clone() {
                if rect.contains(cursor) {
                    self.pick_wifi(index);
                    return true;
                }
            }
            if self.wifi_refresh.contains(cursor) {
                self.wifi.refresh();
                self.wifi_at = self.last_time;
                return true;
            }
            if self.wifi_disconnect.contains(cursor) {
                self.wifi.disconnect();
                return true;
            }
            if self.wifi_connect.contains(cursor) {
                self.submit_wifi();
                return true;
            }
            if self.wifi_cancel.contains(cursor) {
                self.wifi_target = None;
                self.wifi_password.clear();
                return true;
            }
            if self.wifi_close.contains(cursor) {
                self.wifi_open = false;
                return true;
            }
            if self.wifi_rect.contains(cursor) {
                return true;
            }
            self.wifi_open = false;
            return true;
        }
        // Notification centre.
        if self.notif_open {
            if self.notif_close.contains(cursor) {
                self.notif_open = false;
                return true;
            }
            if self.notif_clear.contains(cursor) {
                self.notifications.clear();
                self.notif_unread = 0;
                self.notif_scroll = 0;
                return true;
            }
            if self.notif_rect.contains(cursor) {
                return true;
            }
            self.notif_open = false;
            return true;
        }
        // Desktop context menu floats above windows.
        if self.context_open {
            for (index, rect) in self.context_hits.clone() {
                if rect.contains(cursor) {
                    match index {
                        0 => {
                            self.launch_named("terminal");
                        }
                        1 => {
                            if !self.launch_named("thunar") {
                                self.launch_named("file");
                            }
                        }
                        2 => {
                            self.start_open = true;
                            self.start_query.clear();
                            self.start_scroll = 0;
                            self.start_category_scroll = 0;
                            self.tray_open = false;
                        }
                        3 => {
                            self.settings_open = true;
                            self.tray_open = false;
                            self.refresh_wallpapers();
                        }
                        _ => {
                            self.lock_session();
                        }
                    }
                    self.context_open = false;
                    return true;
                }
            }
            self.context_open = false;
            return true;
        }
        // Whisker-style start menu.
        if self.start_open {
            for (index, rect) in self.start_category_hits.clone() {
                if rect.contains(cursor) {
                    self.start_category = index;
                    self.start_scroll = 0;
                    return true;
                }
            }
            for (index, rect) in self.start_item_hits.clone() {
                if rect.contains(cursor) {
                    // Close the menu so the dock is visible, then resolve the
                    // click on release: a tap launches, a drag adds to the dock.
                    self.start_open = false;
                    self.icon_drag = Some(IconDrag {
                        source: DragSource::App(index),
                        start: cursor,
                    });
                    return true;
                }
            }
            if self.start_rect.contains(cursor) {
                return true;
            }
            self.start_open = false;
            return true;
        }
        // System tray popup: it floats above the bars and the windows.
        if self.tray_open {
            for (id, rect) in self.tray_app_hits.clone() {
                if !rect.contains(cursor) {
                    continue;
                }
                if let Some(state) = self.win_states.get_mut(&id) {
                    state.minimized = false;
                }
                self.wl_focus = Some(id);
                if let Some(wayland) = self.wayland.as_ref() {
                    wayland.submit(WlInput::Focus(Some(id)));
                }
                self.tray_open = false;
                return true;
            }
            if self.tray_rect.contains(cursor) {
                return true;
            }
            // Clicking the same glyphs closes the popup; clicking another
            // bar's tray re-anchors it there.
            let tray_hit = self
                .status_bars
                .iter()
                .map(|bar| bar.tray)
                .find(|tray| tray.contains(cursor));
            if let Some(tray) = tray_hit {
                if tray == self.tray_anchor {
                    self.tray_open = false;
                } else {
                    self.tray_anchor = tray;
                }
                return true;
            }
            self.tray_open = false;
        }
        // Windows are hit-tested after the HUD bars, which sit on top of them.
        let bars = self.status_bars.clone();
        for bar in &bars {
            if bar.wifi.contains(cursor) {
                let anchor = bar.wifi;
                if self.wifi_open && self.wifi_anchor == anchor {
                    self.wifi_open = false;
                } else {
                    self.wifi_open = true;
                    self.wifi_anchor = anchor;
                    self.wifi_target = None;
                    self.wifi_password.clear();
                    self.wifi_scroll = 0;
                    self.wifi.refresh();
                    self.wifi_at = self.last_time;
                }
                self.start_open = false;
                self.tray_open = false;
                self.power_open = false;
                self.notif_open = false;
                return true;
            }
            if bar.bell.contains(cursor) {
                self.notif_open = !self.notif_open;
                self.notif_anchor = bar.bell;
                self.notif_scroll = 0;
                if self.notif_open {
                    self.notif_unread = 0;
                }
                self.start_open = false;
                self.tray_open = false;
                self.power_open = false;
                self.wifi_open = false;
                return true;
            }
            for (id, rect) in &bar.tray_apps {
                if !rect.contains(cursor) {
                    continue;
                }
                let id = *id;
                if let Some(state) = self.win_states.get_mut(&id) {
                    state.minimized = false;
                }
                self.wl_focus = Some(id);
                if let Some(wayland) = self.wayland.as_ref() {
                    wayland.submit(WlInput::Focus(Some(id)));
                }
                return true;
            }
            if bar.tray.contains(cursor) {
                self.tray_open = true;
                self.tray_anchor = bar.tray;
                self.start_open = false;
                self.power_open = false;
                self.wifi_open = false;
                self.notif_open = false;
                return true;
            }
            if bar.power.contains(cursor) {
                self.power_open = true;
                self.power_confirm = None;
                self.power_anchor = bar.power;
                self.start_open = false;
                self.tray_open = false;
                self.wifi_open = false;
                self.notif_open = false;
                return true;
            }
            if bar.start.contains(cursor) {
                self.start_open = true;
                self.start_query.clear();
                self.start_scroll = 0;
                self.start_category_scroll = 0;
                self.tray_open = false;
                self.power_open = false;
                self.wifi_open = false;
                self.notif_open = false;
                return true;
            }
            if bar.settings.contains(cursor) {
                self.settings_open = true;
                self.start_open = false;
                self.tray_open = false;
                self.power_open = false;
                self.wifi_open = false;
                self.notif_open = false;
                self.refresh_wallpapers();
                return true;
            }
            if bar.lock.contains(cursor) {
                self.lock_session();
                return true;
            }
            // Task list buttons: a click restores the window, a drag can drop
            // the application into the dock.
            for (id, rect) in &bar.tasks {
                if rect.contains(cursor) {
                    self.icon_drag = Some(IconDrag {
                        source: DragSource::Task(*id),
                        start: cursor,
                    });
                    return true;
                }
            }
            if bar.show_desktop.contains(cursor) {
                let any_visible = self.win_states.values().any(|state| !state.minimized);
                for state in self.win_states.values_mut() {
                    state.minimized = any_visible;
                }
                if any_visible {
                    self.wl_focus = None;
                }
                if let Some(wayland) = self.wayland.as_ref() {
                    wayland.submit(WlInput::Focus(self.wl_focus));
                }
                return true;
            }
            for (index, rect) in &bar.pinned {
                if rect.contains(cursor) {
                    self.icon_drag = Some(IconDrag {
                        source: DragSource::App(*index),
                        start: cursor,
                    });
                    return true;
                }
            }
            // Blank bar space still belongs to the HUD, not the window below.
            if bar.rect.contains(cursor) {
                return true;
            }
        }

        // The HUD bars are painted above the windows, so clicks that miss the
        // bar fall through to the application window underneath.
        if let Some(consumed) = self.handle_window_click(cursor) {
            return consumed;
        }

        // The CPU panel prefers the system process viewer (xfce4-taskmanager
        // etc.) and only falls back to the built-in panel when none exists.
        if self.cpu_rect.contains(cursor) {
            self.start_open = false;
            self.tray_open = false;
            self.power_open = false;
            self.wifi_open = false;
            self.notif_open = false;
            if !launch_system_monitor() {
                self.tm_open = true;
                self.tm_scroll = 0;
                self.tm_selected = None;
            }
            return true;
        }

        // The globe panel doubles as the entry point for the threat map.
        if self.globe_rect.contains(cursor) {
            self.map_open = true;
            self.map_hits = MapHits::default();
            self.start_open = false;
            self.tray_open = false;
            self.power_open = false;
            self.wifi_open = false;
            self.notif_open = false;
            return true;
        }

        // On-screen keyboard: clicking a key types the character.
        if let Some(label) = self
            .keyboard_hits
            .iter()
            .find(|(_, rect)| rect.contains(cursor))
            .map(|(label, _)| label.clone())
        {
            self.press_virtual_key(&label);
            return true;
        }

        let strip = self.minimized_strip.clone();
        for (id, rect) in strip {
            if rect.contains(cursor) {
                if let Some(state) = self.win_states.get_mut(&id) {
                    state.minimized = false;
                }
                self.wl_focus = Some(id);
                return true;
            }
        }

        if let Some(slot) = self
            .dock_rects
            .iter()
            .find(|(_, rect)| rect.contains(cursor))
            .map(|(slot, _)| *slot)
        {
            self.icon_drag = Some(IconDrag {
                source: DragSource::Dock(slot),
                start: cursor,
            });
            return true;
        }
        for (index, rect) in self.files_hit.clone() {
            if rect.contains(cursor) {
                if let Some(entry) = self.files.get(index) {
                    if entry.is_dir {
                        self.files_dir = entry.path.clone();
                        self.files_scroll = 0;
                        self.refresh_files();
                    } else {
                        open_path(&entry.path);
                    }
                }
                return true;
            }
        }
        false
    }

    /// Background for the built-in terminal: a colour veil plus the wallpaper
    /// texture for the frosted presets. The veil opacity follows
    /// `terminal_alpha`, so 100% shows the raw wallpaper.
    fn terminal_background(&self) -> (Color32, Option<egui::TextureId>) {
        let wallpaper = self.wallpaper.as_ref().map(|texture| texture.id());
        let alpha = self.settings.terminal_alpha.clamp(5, 100) as f32 / 100.0;
        // `frost` damps the wallpaper a little more than the plain preset.
        let veil = |scale: f32| {
            let amount = (1.0 - alpha * scale).clamp(0.0, 1.0);
            Color32::from_rgba_unmultiplied(5, 9, 12, (255.0 * amount).round() as u8)
        };
        match self.settings.terminal_bg.as_str() {
            "纯黑" => (Color32::from_rgb(0, 0, 0), None),
            "磨砂" => (veil(0.6), wallpaper),
            "壁纸" => (veil(1.0), wallpaper),
            _ => (Color32::from_rgb(5, 9, 12), None),
        }
    }

    /// Launches a launcher entry and remembers it for the next new window.
    fn launch_app(&mut self, index: usize) {
        let Some(app) = self.apps.get(index) else {
            return;
        };
        let name = app.name.clone();
        // Console tools run inside a terminal; the settings choose between the
        // built-in shell and a GUI terminal window.
        if app.terminal {
            if self.settings.terminal_external {
                let argv = app.argv().to_vec();
                if spawn_in_terminal(&argv) {
                    self.notify(
                        tr("已在外部终端打开", "OPENED IN EXTERNAL TERMINAL"),
                        &name,
                        THEME.accent,
                    );
                    return;
                }
            }
            let command = app.command_line();
            match self.terminal.as_mut() {
                Some(terminal) => {
                    terminal.write(b"\x03");
                    terminal.write(format!("{command}\n").as_bytes());
                    self.wl_focus = None;
                    if let Some(wayland) = self.wayland.as_ref() {
                        wayland.submit(WlInput::Focus(None));
                    }
                    self.notify(
                        tr("已在终端运行", "RUNNING IN TERMINAL"),
                        &name,
                        THEME.accent,
                    );
                }
                None => self.notify(tr("终端不可用", "TERMINAL UNAVAILABLE"), &name, THEME.warn),
            }
            return;
        }
        app.launch();
        self.pending_app = Some(index);
        self.notify("APP LAUNCHED", &name, THEME.accent);
    }

    /// Launches the first discovered app whose name contains `needle`.
    fn launch_named(&mut self, needle: &str) -> bool {
        let needle = needle.to_lowercase();
        match self
            .apps
            .iter()
            .position(|app| app.name.to_lowercase().contains(&needle))
        {
            Some(index) => {
                self.launch_app(index);
                true
            }
            None => false,
        }
    }

    /// App indices shown as pinned launchers, falling back to the first three.
    fn pinned_indices(&self) -> Vec<usize> {
        let names = self.settings.pinned_names();
        if names.is_empty() {
            return (0..self.apps.len()).take(3).collect();
        }
        let mut indices = Vec::new();
        for name in names {
            if let Some(index) = self.apps.iter().position(|app| app.name == name) {
                indices.push(index);
            }
            if indices.len() >= 8 {
                break;
            }
        }
        indices
    }

    /// Apps matching the start menu's category and search query.
    fn filtered_apps(&self) -> Vec<usize> {
        let query = self.start_query.to_lowercase();
        let matches = |index: &usize| {
            self.apps
                .get(*index)
                .is_some_and(|app| query.is_empty() || app.name.to_lowercase().contains(&query))
        };
        match self
            .start_category
            .checked_sub(1)
            .and_then(|index| self.app_groups.get(index))
        {
            Some(group) => group.members.iter().copied().filter(matches).collect(),
            None => (0..self.apps.len()).filter(matches).collect(),
        }
    }

    /// Bottom-left application dock: draggable shortcuts to apps, trash and home.
    fn draw_launcher(&mut self, painter: &Painter, rect: Rect) {
        let inner = panel(painter, rect, "APPS // DOCK");
        self.dock_rects.clear();
        if self.dock.is_empty() || inner.height() < 34.0 {
            return;
        }
        let columns = 3usize;
        let rows = ((inner.height() / 52.0).floor() as usize).clamp(1, 3);
        let cell_width = inner.width() / columns as f32;
        let cell_height = inner.height() / rows as f32;
        let icon_size = (cell_height - 15.0).clamp(16.0, 34.0).min(cell_width - 8.0);
        let pages = self.dock.len().div_ceil(columns);
        let max_offset = pages.saturating_sub(rows);
        self.launcher_offset = self.launcher_offset.min(max_offset);
        let start = self.launcher_offset * columns;
        let dragging = self.icon_drag.as_ref().and_then(|drag| match drag.source {
            DragSource::Dock(slot) => Some(slot),
            _ => None,
        });
        let drop_slot = self.dock_drop_slot(self.cursor.unwrap_or(Pos2::ZERO));
        let items = self.dock.clone();

        for (slot, item) in items.iter().enumerate().skip(start).take(columns * rows) {
            let cell = Rect::from_min_size(
                pos2(
                    inner.min.x + (slot - start) as f32 % columns as f32 * cell_width,
                    inner.min.y + ((slot - start) / columns) as f32 * cell_height,
                ),
                vec2(cell_width, cell_height),
            );
            let hovered = self.cursor.is_some_and(|cursor| cell.contains(cursor));
            let hidden = dragging == Some(slot);
            if hovered && !hidden {
                painter.rect_filled(cell.shrink(2.0), 2.0, THEME.panel_alt);
            }
            if Some(slot) == drop_slot && dragging.is_some_and(|from| from != slot) {
                painter.rect_stroke(
                    cell.shrink(2.0),
                    2.0,
                    Stroke::new(1.0, THEME.accent),
                    StrokeKind::Inside,
                );
            }
            let icon_rect = Rect::from_center_size(
                pos2(cell.center().x, cell.min.y + icon_size * 0.5 + 2.0),
                vec2(icon_size, icon_size),
            );
            if !hidden {
                self.draw_dock_icon(painter, icon_rect, item);
            }
            painter.text(
                pos2(cell.center().x, icon_rect.max.y + 7.0),
                Align2::CENTER_CENTER,
                clamp_text(item.label(), 13),
                FontId::monospace(8.0),
                if hovered { THEME.text } else { THEME.muted },
            );
            self.dock_rects.push((slot, cell));
        }

        if max_offset > 0 {
            painter.text(
                pos2(inner.max.x, inner.max.y),
                Align2::RIGHT_BOTTOM,
                format!("{}/{}", self.launcher_offset + 1, max_offset + 1),
                FontId::monospace(7.5),
                THEME.muted,
            );
        }
    }

    /// Ghost icon following the pointer while a shortcut is dragged.
    fn draw_drag_ghost(&self, painter: &Painter) {
        let (Some(drag), Some(cursor)) = (self.icon_drag.as_ref(), self.cursor) else {
            return;
        };
        if (cursor - drag.start).length() <= 8.0 {
            return;
        }
        match drag.source {
            DragSource::Dock(slot) => {
                if let Some(item) = self.dock.get(slot) {
                    self.draw_dock_ghost(painter, cursor, Some(item.label()), None);
                }
            }
            DragSource::App(index) => self.draw_dock_ghost(painter, cursor, None, Some(index)),
            DragSource::Task(id) => {
                if let Some(index) = self.window_apps.get(&id).copied() {
                    self.draw_dock_ghost(painter, cursor, None, Some(index));
                }
            }
        }
    }

    /// Draws one dock shortcut icon, falling back to a letter or a glyph.
    fn draw_dock_icon(&self, painter: &Painter, area: Rect, item: &DockItem) {
        match item {
            DockItem::App(name) => match self.apps.iter().position(|app| app.name == *name) {
                Some(index) => draw_app_icon(painter, area, index, &self.apps, &self.app_icons),
                None => {
                    painter.rect_stroke(
                        area,
                        3.0,
                        Stroke::new(1.0, THEME.line),
                        StrokeKind::Inside,
                    );
                    painter.text(
                        area.center(),
                        Align2::CENTER_CENTER,
                        "?",
                        FontId::monospace(area.width() * 0.5),
                        THEME.muted,
                    );
                }
            },
            DockItem::Trash => draw_trash_glyph(painter, area),
            DockItem::Home => draw_home_glyph(painter, area),
        }
    }

    /// Icon following the pointer while dragging, with the drop frame.
    fn draw_dock_ghost(
        &self,
        painter: &Painter,
        cursor: Pos2,
        label: Option<&str>,
        app: Option<usize>,
    ) {
        let ghost = Rect::from_center_size(cursor, vec2(28.0, 28.0));
        painter.rect_filled(ghost.expand(3.0), 4.0, THEME.panel_alt);
        painter.rect_stroke(
            ghost.expand(3.0),
            4.0,
            Stroke::new(1.0, THEME.accent),
            StrokeKind::Inside,
        );
        match (label, app) {
            (_, Some(index)) => draw_app_icon(painter, ghost, index, &self.apps, &self.app_icons),
            (Some(name), None) => {
                painter.text(
                    ghost.center(),
                    Align2::CENTER_CENTER,
                    clamp_text(name, 4),
                    FontId::monospace(6.5),
                    THEME.text,
                );
            }
            (None, None) => {}
        }
    }

    /// Nearest dock slot for the pointer, or `None` when it is outside.
    fn dock_drop_slot(&self, cursor: Pos2) -> Option<usize> {
        if self.dock_rects.is_empty() || !self.launcher_rect.contains(cursor) {
            return None;
        }
        self.dock_rects
            .iter()
            .min_by(|(_, a), (_, b)| {
                let da = (a.center() - cursor).length_sq();
                let db = (b.center() - cursor).length_sq();
                da.total_cmp(&db)
            })
            .map(|(slot, _)| *slot)
    }

    /// Runs the click or drop when a dock/status-bar icon is released.
    fn finish_icon_drag(&mut self, drag: IconDrag, cursor: Pos2) {
        let moved = (cursor - drag.start).length() > 8.0;
        let over_dock = self.launcher_rect.contains(cursor);
        match drag.source {
            DragSource::Dock(slot) => {
                if !moved {
                    self.activate_dock(slot);
                } else if over_dock {
                    if let Some(target) = self.dock_drop_slot(cursor) {
                        self.move_dock_item(slot, target);
                    }
                } else {
                    self.remove_dock_item(slot);
                }
            }
            DragSource::App(index) => {
                if moved {
                    if over_dock {
                        self.add_to_dock(index);
                    }
                } else if !self.focus_running_app(index) {
                    self.launch_app(index);
                }
            }
            DragSource::Task(id) => {
                if moved {
                    if over_dock && let Some(index) = self.window_apps.get(&id).copied() {
                        self.add_to_dock(index);
                    }
                } else {
                    self.activate_task(id);
                }
            }
        }
    }

    /// Launches the shortcut stored in one dock slot.
    fn activate_dock(&mut self, slot: usize) {
        let Some(item) = self.dock.get(slot).cloned() else {
            return;
        };
        match item {
            DockItem::App(name) => {
                if let Some(index) = self.apps.iter().position(|app| app.name == name) {
                    if !self.focus_running_app(index) {
                        self.launch_app(index);
                    }
                } else {
                    self.notify(tr("应用不存在", "APP MISSING"), &name, THEME.accent_dim);
                }
            }
            DockItem::Home => {
                self.files_dir = home_dir();
                self.files_scroll = 0;
                self.refresh_files();
                let label = self.files_dir.to_string_lossy().into_owned();
                self.notify("FILES", &label, THEME.accent);
            }
            DockItem::Trash => {
                let trash = home_dir().join(".local/share/Trash/files");
                if trash.is_dir() {
                    self.files_dir = trash;
                    self.files_scroll = 0;
                    self.refresh_files();
                    self.notify("FILES", tr("回收站", "Trash"), THEME.accent);
                } else {
                    self.notify(
                        tr("回收站为空", "TRASH EMPTY"),
                        tr("没有可显示的文件", "Nothing to show"),
                        THEME.accent_dim,
                    );
                }
            }
        }
    }

    /// Focuses an existing window of `index`; `false` when the app is closed.
    fn focus_running_app(&mut self, index: usize) -> bool {
        let id = self
            .window_apps
            .iter()
            .find(|(_, app)| **app == index)
            .map(|(id, _)| *id);
        match id {
            Some(id) => {
                self.activate_task(id);
                true
            }
            None => false,
        }
    }

    /// Focuses / minimizes a running window from its status-bar task button.
    fn activate_task(&mut self, id: u64) {
        let focused = self.wl_focus == Some(id);
        let state = self.win_states.entry(id).or_default();
        if state.minimized {
            state.minimized = false;
            self.wl_focus = Some(id);
        } else if focused {
            state.minimized = true;
            self.wl_focus = None;
        } else {
            state.minimized = false;
            self.wl_focus = Some(id);
        }
        if let Some(wayland) = self.wayland.as_ref() {
            wayland.submit(WlInput::Focus(self.wl_focus));
        }
    }

    /// Adds an application to the end of the dock (dropped from a status bar).
    fn add_to_dock(&mut self, index: usize) {
        let Some(app) = self.apps.get(index) else {
            return;
        };
        let name = app.name.clone();
        if self
            .dock
            .iter()
            .any(|item| matches!(item, DockItem::App(existing) if *existing == name))
        {
            self.notify(
                "DOCK",
                tr("该应用已在应用栏中", "Already in the dock"),
                THEME.accent_dim,
            );
            return;
        }
        self.dock.push(DockItem::App(name.clone()));
        self.persist_dock();
        self.notify(tr("已添加到应用栏", "ADDED TO DOCK"), &name, THEME.accent);
    }

    /// Reorders the dock after a drag.
    fn move_dock_item(&mut self, from: usize, to: usize) {
        if from == to || from >= self.dock.len() {
            return;
        }
        let item = self.dock.remove(from);
        let target = to.min(self.dock.len());
        self.dock.insert(target, item);
        self.persist_dock();
    }

    /// Drops a dragged shortcut outside the dock; folders stay put.
    fn remove_dock_item(&mut self, slot: usize) {
        if !matches!(self.dock.get(slot), Some(DockItem::App(_))) {
            return;
        }
        if let Some(DockItem::App(name)) = self.dock.get(slot).cloned() {
            self.dock.remove(slot);
            self.persist_dock();
            self.notify(
                tr("已从应用栏移除", "REMOVED FROM DOCK"),
                &name,
                THEME.accent_dim,
            );
        }
    }

    fn persist_dock(&mut self) {
        let tokens: Vec<String> = self.dock.iter().map(DockItem::token).collect();
        self.settings.dock = tokens.join(";");
        self.settings.save();
    }

    /// Windows-key start menu: icon grid floating above the status bar.
    fn draw_start_menu(&mut self, painter: &Painter, w: f32, h: f32, bottom: f32, left: f32) {
        self.start_category_hits.clear();
        self.start_item_hits.clear();
        if !self.start_open {
            self.start_rect = Rect::NOTHING;
            return;
        }
        let width = (w * 0.46).clamp(420.0, 600.0);
        let height = (h * 0.56).clamp(320.0, 470.0);
        let rect = Rect::from_min_max(pos2(left, bottom - height), pos2(left + width, bottom));
        self.start_rect = rect;

        painter.rect_filled(rect, 8.0, Color32::from_rgba_unmultiplied(4, 12, 8, 250));
        painter.rect_stroke(
            rect,
            8.0,
            Stroke::new(1.0, THEME.accent),
            egui::StrokeKind::Inside,
        );
        painter.rect_stroke(
            rect.shrink(2.0),
            7.0,
            Stroke::new(1.0, THEME.line),
            egui::StrokeKind::Inside,
        );

        // Search box, like the Whisker menu header.
        let search = Rect::from_min_max(
            pos2(rect.min.x + 10.0, rect.min.y + 10.0),
            pos2(rect.max.x - 10.0, rect.min.y + 34.0),
        );
        painter.rect_filled(search, 5.0, Color32::BLACK);
        painter.rect_stroke(
            search,
            5.0,
            Stroke::new(1.0, THEME.accent_dim),
            egui::StrokeKind::Inside,
        );
        painter.text(
            pos2(search.min.x + 8.0, search.center().y),
            Align2::LEFT_CENTER,
            ">",
            FontId::monospace(10.0),
            THEME.accent,
        );
        let query = if self.start_query.is_empty() {
            tr("搜索应用...", "Search apps...").to_string()
        } else {
            self.start_query.clone()
        };
        painter.text(
            pos2(search.min.x + 20.0, search.center().y),
            Align2::LEFT_CENTER,
            &query,
            FontId::monospace(9.5),
            if self.start_query.is_empty() {
                THEME.muted
            } else {
                THEME.text
            },
        );

        let body = Rect::from_min_max(
            pos2(rect.min.x + 10.0, search.max.y + 8.0),
            pos2(rect.max.x - 10.0, rect.max.y - 22.0),
        );
        let cat_width = 104.0f32.min(body.width() * 0.3);
        let list = Rect::from_min_max(pos2(body.min.x + cat_width + 8.0, body.min.y), body.max);
        painter.line_segment(
            [
                pos2(body.min.x + cat_width + 3.0, body.min.y),
                pos2(body.min.x + cat_width + 3.0, body.max.y),
            ],
            Stroke::new(1.0, THEME.line),
        );

        let category_row = 23.0;
        let visible_rows = ((body.height() / category_row).floor() as usize).max(1);
        self.start_cat_rows = visible_rows;
        self.start_cat_rect = Rect::from_min_size(body.min, vec2(cat_width, body.height()));
        let total = self.app_groups.len() + 1;
        self.start_category = self.start_category.min(total - 1);
        let max_category_scroll = total.saturating_sub(visible_rows);
        self.start_category_scroll = self.start_category_scroll.min(max_category_scroll);
        for row in 0..visible_rows {
            let index = self.start_category_scroll + row;
            if index >= total {
                break;
            }
            let cell = Rect::from_min_size(
                pos2(body.min.x, body.min.y + row as f32 * category_row),
                vec2(cat_width, category_row),
            );
            let selected = self.start_category == index;
            let hovered = self.cursor.is_some_and(|cursor| cell.contains(cursor));
            if selected {
                painter.rect_filled(cell.shrink(1.0), 3.0, THEME.panel_alt);
                painter.rect_filled(
                    Rect::from_min_max(
                        pos2(cell.min.x, cell.min.y + 4.0),
                        pos2(cell.min.x + 2.0, cell.max.y - 4.0),
                    ),
                    0.0,
                    THEME.accent,
                );
            } else if hovered {
                painter.rect_filled(cell.shrink(1.0), 3.0, THEME.panel);
            }
            let label = if index == 0 {
                tr("全部", "ALL").to_string()
            } else {
                self.app_groups[index - 1].label.clone()
            };
            painter.text(
                pos2(cell.min.x + 10.0, cell.center().y),
                Align2::LEFT_CENTER,
                clamp_text(&label, 18),
                FontId::monospace(8.5),
                if selected { THEME.accent } else { THEME.text },
            );
            self.start_category_hits.push((index, cell));
        }
        if max_category_scroll > 0 {
            painter.text(
                pos2(body.min.x + cat_width, body.max.y - 8.0),
                Align2::RIGHT_BOTTOM,
                format!(
                    "{}/{}",
                    self.start_category_scroll + 1,
                    max_category_scroll + 1
                ),
                FontId::monospace(7.0),
                THEME.muted,
            );
        }

        let filtered = self.filtered_apps();
        let row_height = 26.0;
        let rows = ((list.height() / row_height).floor() as usize).max(1);
        self.start_rows = rows;
        let max_scroll = filtered.len().saturating_sub(rows);
        self.start_scroll = self.start_scroll.min(max_scroll);
        if filtered.is_empty() {
            painter.text(
                list.center(),
                Align2::CENTER_CENTER,
                "NO MATCH",
                FontId::monospace(9.0),
                THEME.muted,
            );
        }
        for (slot, index) in filtered
            .iter()
            .enumerate()
            .skip(self.start_scroll)
            .take(rows)
        {
            let app = &self.apps[*index];
            let cell = Rect::from_min_size(
                pos2(
                    list.min.x,
                    list.min.y + (slot - self.start_scroll) as f32 * row_height,
                ),
                vec2(list.width(), row_height),
            );
            let hovered = self.cursor.is_some_and(|cursor| cell.contains(cursor));
            if hovered {
                painter.rect_filled(cell.shrink(1.0), 3.0, THEME.panel_alt);
            }
            let icon = Rect::from_min_size(
                pos2(cell.min.x + 4.0, cell.center().y - 8.0),
                vec2(16.0, 16.0),
            );
            match self.app_icons.get(*index).and_then(|icon| icon.as_ref()) {
                Some(texture) => {
                    painter.image(
                        texture.id(),
                        icon,
                        Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                        Color32::WHITE,
                    );
                }
                None => {
                    painter.text(
                        icon.center(),
                        Align2::CENTER_CENTER,
                        app.name.chars().next().unwrap_or('?').to_string(),
                        FontId::monospace(10.0),
                        THEME.accent,
                    );
                }
            }
            painter.text(
                pos2(cell.min.x + 26.0, cell.center().y),
                Align2::LEFT_CENTER,
                clamp_text(&app.name, 24),
                FontId::monospace(9.0),
                if hovered { THEME.accent } else { THEME.text },
            );
            painter.text(
                pos2(cell.max.x - 6.0, cell.center().y),
                Align2::RIGHT_CENTER,
                clamp_text(&app.category, 14),
                FontId::monospace(7.0),
                THEME.muted,
            );
            self.start_item_hits.push((*index, cell));
        }

        painter.text(
            pos2(rect.min.x + 12.0, rect.max.y - 6.0),
            Align2::LEFT_BOTTOM,
            pick(
                format!("{} APPS  ·  WIN 切换  ·  ESC 关闭", filtered.len()),
                format!("{} APPS  ·  WIN SWITCH  ·  ESC CLOSE", filtered.len()),
            ),
            FontId::monospace(7.5),
            THEME.muted,
        );
    }

    /// Desktop right-click menu.
    fn draw_context_menu(&mut self, painter: &Painter) {
        self.context_hits.clear();
        if !self.context_open {
            return;
        }
        let items = [
            tr("打开终端", "Open terminal"),
            tr("文件管理器", "File manager"),
            tr("开始菜单", "Start menu"),
            tr("设置", "Settings"),
            tr("锁定屏幕", "Lock screen"),
        ];
        let width = 150.0;
        let height = items.len() as f32 * 24.0 + 8.0;
        let (screen_w, screen_h) = self.screen_size;
        let mut pos = self.context_pos;
        pos.x = pos.x.min(screen_w - width - 4.0).max(4.0);
        pos.y = pos.y.min(screen_h - height - 4.0).max(4.0);
        let rect = Rect::from_min_size(pos, vec2(width, height));
        painter.rect_filled(rect, 5.0, Color32::from_rgba_unmultiplied(4, 12, 8, 250));
        painter.rect_stroke(
            rect,
            5.0,
            Stroke::new(1.0, THEME.accent),
            egui::StrokeKind::Inside,
        );
        for (index, label) in items.iter().enumerate() {
            let cell = Rect::from_min_size(
                pos2(rect.min.x + 4.0, rect.min.y + 4.0 + index as f32 * 24.0),
                vec2(width - 8.0, 24.0),
            );
            if self.cursor.is_some_and(|cursor| cell.contains(cursor)) {
                painter.rect_filled(cell, 3.0, THEME.panel_alt);
            }
            painter.text(
                pos2(cell.min.x + 8.0, cell.center().y),
                Align2::LEFT_CENTER,
                *label,
                FontId::monospace(9.0),
                THEME.text,
            );
            self.context_hits.push((index, cell));
        }
    }

    /// Modal browser for picking any supported image as the wallpaper.
    fn draw_wallpaper_picker(&mut self, painter: &Painter, w: f32, h: f32) {
        let Some(mut picker) = self.wallpaper_picker.take() else {
            return;
        };
        let width = (w * 0.52).clamp(500.0, 660.0);
        let height = (h * 0.62).clamp(340.0, 460.0);
        let rect = Rect::from_center_size(pos2(w * 0.5, h * 0.5), vec2(width, height));
        picker.rect = rect;

        painter.rect_filled(
            Rect::from_min_max(pos2(0.0, 0.0), pos2(w, h)),
            0.0,
            Color32::from_rgba_unmultiplied(0, 0, 0, 120),
        );
        painter.rect_filled(
            rect.translate(vec2(5.0, 6.0)),
            8.0,
            Color32::from_rgba_unmultiplied(0, 0, 0, 170),
        );
        painter.rect_filled(rect, 8.0, Color32::from_rgb(3, 9, 7));
        painter.rect_stroke(
            rect,
            8.0,
            Stroke::new(1.0, THEME.accent),
            StrokeKind::Inside,
        );
        painter.rect_stroke(
            rect.shrink(2.0),
            7.0,
            Stroke::new(1.0, THEME.line),
            StrokeKind::Inside,
        );
        painter.rect_filled(
            Rect::from_min_max(rect.min, pos2(rect.max.x, rect.min.y + 1.0)),
            0.0,
            THEME.accent.linear_multiply(0.5),
        );

        painter.text(
            pos2(rect.min.x + 18.0, rect.min.y + 19.0),
            Align2::LEFT_CENTER,
            tr("选择壁纸", "SELECT WALLPAPER"),
            FontId::monospace(11.0),
            THEME.accent,
        );
        painter.text(
            pos2(rect.min.x + 150.0, rect.min.y + 19.0),
            Align2::LEFT_CENTER,
            "// FILE SYSTEM",
            FontId::monospace(8.5),
            THEME.muted,
        );

        let close =
            Rect::from_center_size(pos2(rect.max.x - 22.0, rect.min.y + 19.0), vec2(16.0, 16.0));
        picker.close = close;
        if self.cursor.is_some_and(|cursor| close.contains(cursor)) {
            painter.rect_filled(close, 3.0, THEME.panel_alt);
        }
        let cross = close.shrink(4.0);
        let stroke = Stroke::new(1.5, THEME.accent);
        painter.line_segment([cross.left_top(), cross.right_bottom()], stroke);
        painter.line_segment([cross.right_top(), cross.left_bottom()], stroke);

        painter.text(
            pos2(rect.min.x + 18.0, rect.min.y + 38.0),
            Align2::LEFT_TOP,
            clamp_text(
                &picker.dir.to_string_lossy(),
                ((rect.width() / 5.2) as usize).max(24),
            ),
            FontId::monospace(8.5),
            THEME.cyan,
        );
        painter.line_segment(
            [
                pos2(rect.min.x + 12.0, rect.min.y + 56.0),
                pos2(rect.max.x - 12.0, rect.min.y + 56.0),
            ],
            Stroke::new(1.0, THEME.line_soft),
        );

        let list = Rect::from_min_max(
            pos2(rect.min.x + 12.0, rect.min.y + 62.0),
            pos2(rect.max.x - 12.0, rect.max.y - 34.0),
        );
        picker.list_rect = list;
        let ctx = painter.ctx().clone();
        let row_h = 32.0;
        picker.rows_visible = ((list.height() / row_h).floor() as usize).max(1);
        let max = picker.rows.len().saturating_sub(picker.rows_visible);
        picker.scroll = picker.scroll.min(max);
        picker.hits.clear();

        if picker.rows.is_empty() {
            painter.text(
                list.center(),
                Align2::CENTER_CENTER,
                tr("这个文件夹里没有图片", "NO IMAGES IN THIS FOLDER"),
                FontId::monospace(9.0),
                THEME.muted,
            );
        }

        for (index, row) in picker
            .rows
            .iter()
            .enumerate()
            .skip(picker.scroll)
            .take(picker.rows_visible)
        {
            let cell = Rect::from_min_size(
                pos2(
                    list.min.x,
                    list.min.y + (index - picker.scroll) as f32 * row_h,
                ),
                vec2(list.width() - 6.0, row_h - 2.0),
            );
            let hovered = self.cursor.is_some_and(|cursor| cell.contains(cursor));
            if hovered {
                painter.rect_filled(cell, 3.0, THEME.panel_alt);
            }
            let active = !row.is_dir
                && self.wallpaper_path.as_deref() == Some(row.path.to_string_lossy().as_ref());
            if active || hovered {
                painter.rect_filled(
                    Rect::from_min_max(
                        pos2(cell.min.x, cell.min.y + 3.0),
                        pos2(cell.min.x + 2.0, cell.max.y - 3.0),
                    ),
                    0.0,
                    if active {
                        THEME.accent
                    } else {
                        THEME.accent_dim
                    },
                );
            }
            // Rows show a cropped preview when one is already decoded; the
            // thumbnail budget keeps huge folders responsive.
            let preview = Rect::from_min_size(
                pos2(cell.min.x + 7.0, cell.min.y + 3.0),
                vec2(44.0, cell.height() - 6.0),
            );
            if row.is_dir {
                painter.rect_stroke(
                    preview,
                    2.0,
                    Stroke::new(1.0, THEME.line),
                    StrokeKind::Inside,
                );
                painter.text(
                    preview.center(),
                    Align2::CENTER_CENTER,
                    "DIR",
                    FontId::monospace(7.0),
                    THEME.cyan,
                );
            } else if let Some((texture, size)) = self.wallpaper_thumb(&ctx, &row.path) {
                painter.image(texture, preview, cover_uv(size, preview), Color32::WHITE);
                painter.rect_stroke(
                    preview,
                    2.0,
                    Stroke::new(1.0, if active { THEME.accent } else { THEME.line }),
                    StrokeKind::Inside,
                );
            } else {
                painter.rect_filled(preview, 2.0, THEME.panel);
                painter.rect_stroke(
                    preview,
                    2.0,
                    Stroke::new(1.0, THEME.line),
                    StrokeKind::Inside,
                );
                painter.text(
                    preview.center(),
                    Align2::CENTER_CENTER,
                    "IMG",
                    FontId::monospace(7.0),
                    THEME.accent_dim,
                );
            }
            painter.text(
                pos2(cell.min.x + 60.0, cell.center().y),
                Align2::LEFT_CENTER,
                clamp_text(&row.label, ((cell.width() / 5.2) as usize).max(12)),
                FontId::monospace(9.5),
                if active { THEME.accent } else { THEME.text },
            );
            if active {
                painter.text(
                    pos2(cell.max.x - 6.0, cell.center().y),
                    Align2::RIGHT_CENTER,
                    tr("当前", "ACTIVE"),
                    FontId::monospace(8.0),
                    THEME.accent,
                );
            }
            picker.hits.push((index, cell));
        }

        if picker.rows.len() > picker.rows_visible {
            let track = Rect::from_min_max(
                pos2(list.max.x - 2.0, list.min.y),
                pos2(list.max.x, list.max.y),
            );
            painter.rect_filled(track, 1.0, THEME.line_soft);
            let span = (picker.rows_visible as f32 / picker.rows.len() as f32).clamp(0.08, 1.0);
            let offset = (picker.scroll as f32 / picker.rows.len() as f32).clamp(0.0, 1.0 - span);
            let thumb = Rect::from_min_size(
                pos2(track.min.x, track.min.y + track.height() * offset),
                vec2(track.width(), (track.height() * span).max(10.0)),
            );
            painter.rect_filled(thumb, 1.0, THEME.accent_dim);
        }

        painter.text(
            pos2(rect.min.x + 18.0, rect.max.y - 18.0),
            Align2::LEFT_CENTER,
            tr(
                "点击图片立即应用 · ESC 关闭",
                "CLICK AN IMAGE TO APPLY · ESC CLOSES",
            ),
            FontId::monospace(8.0),
            THEME.muted,
        );

        self.wallpaper_picker = Some(picker);
    }

    /// KDE-style settings window: category nav on the left, option rows on
    /// the right. Every change is applied live and persisted to disk.
    fn draw_settings(&mut self, painter: &Painter, w: f32, h: f32) {
        self.settings_hits.clear();
        if !self.settings_open {
            self.settings_rect = Rect::NOTHING;
            return;
        }
        let width = (w * 0.56).clamp(540.0, 720.0);
        let height = (h * 0.62).clamp(348.0, 440.0);
        let rect = Rect::from_center_size(pos2(w * 0.5, h * 0.47), vec2(width, height));
        self.settings_rect = rect;

        painter.rect_filled(
            rect.translate(vec2(4.0, 5.0)),
            10.0,
            Color32::from_rgba_unmultiplied(0, 0, 0, 150),
        );
        painter.rect_filled(rect, 10.0, Color32::from_rgb(3, 9, 7));
        painter.rect_stroke(
            rect,
            10.0,
            Stroke::new(1.0, THEME.accent),
            StrokeKind::Inside,
        );
        painter.rect_stroke(
            rect.shrink(2.0),
            9.0,
            Stroke::new(1.0, THEME.line),
            StrokeKind::Inside,
        );

        painter.text(
            pos2(rect.min.x + 18.0, rect.min.y + 19.0),
            Align2::LEFT_CENTER,
            "SYSTEM // SETTINGS",
            FontId::monospace(11.0),
            THEME.accent,
        );
        painter.text(
            pos2(rect.min.x + 190.0, rect.min.y + 19.0),
            Align2::LEFT_CENTER,
            tr("桌面环境设置", "DESKTOP ENVIRONMENT"),
            FontId::monospace(9.0),
            THEME.muted,
        );

        let close =
            Rect::from_center_size(pos2(rect.max.x - 22.0, rect.min.y + 19.0), vec2(16.0, 16.0));
        if self.cursor.is_some_and(|cursor| close.contains(cursor)) {
            painter.rect_filled(close, 3.0, THEME.panel_alt);
        }
        let inner = close.shrink(4.0);
        let stroke = Stroke::new(1.5, THEME.accent);
        painter.line_segment([inner.left_top(), inner.right_bottom()], stroke);
        painter.line_segment([inner.right_top(), inner.left_bottom()], stroke);
        self.settings_hits.push((SettingAction::Close, close));

        painter.line_segment(
            [
                pos2(rect.min.x + 12.0, rect.min.y + 36.0),
                pos2(rect.max.x - 12.0, rect.min.y + 36.0),
            ],
            Stroke::new(1.0, THEME.line),
        );

        // Sidebar categories.
        let side = Rect::from_min_max(
            pos2(rect.min.x + 12.0, rect.min.y + 44.0),
            pos2(rect.min.x + 142.0, rect.max.y - 36.0),
        );
        painter.rect_filled(side, 6.0, THEME.panel_alt);
        for (index, name) in SETTINGS_TABS.iter().enumerate() {
            let cell = Rect::from_min_size(
                pos2(side.min.x + 4.0, side.min.y + 6.0 + index as f32 * 34.0),
                vec2(side.width() - 8.0, 28.0),
            );
            let selected = self.settings_tab == index;
            let hovered = self.cursor.is_some_and(|cursor| cell.contains(cursor));
            if selected {
                painter.rect_filled(cell, 4.0, THEME.panel);
                painter.rect_filled(
                    Rect::from_min_max(
                        pos2(cell.min.x, cell.min.y + 4.0),
                        pos2(cell.min.x + 2.0, cell.max.y - 4.0),
                    ),
                    0.0,
                    THEME.accent,
                );
            } else if hovered {
                painter.rect_filled(cell, 4.0, THEME.panel);
            }
            painter.text(
                pos2(cell.min.x + 12.0, cell.center().y),
                Align2::LEFT_CENTER,
                settings_tab_name(name),
                FontId::monospace(10.0),
                if selected { THEME.accent } else { THEME.text },
            );
            self.settings_hits.push((SettingAction::Tab(index), cell));
        }

        let content = Rect::from_min_max(
            pos2(side.max.x + 22.0, side.min.y + 6.0),
            pos2(rect.max.x - 22.0, rect.max.y - 42.0),
        );
        match self.settings_tab {
            0 => {
                self.setting_row(
                    painter,
                    content,
                    0,
                    tr("帧率上限", "FPS LIMIT"),
                    &[
                        ("30", self.settings.fps_cap == 30, SettingAction::Fps(30)),
                        ("45", self.settings.fps_cap == 45, SettingAction::Fps(45)),
                        ("60", self.settings.fps_cap == 60, SettingAction::Fps(60)),
                        ("120", self.settings.fps_cap == 120, SettingAction::Fps(120)),
                        ("144", self.settings.fps_cap == 144, SettingAction::Fps(144)),
                        ("240", self.settings.fps_cap == 240, SettingAction::Fps(240)),
                    ],
                );
                self.setting_row(
                    painter,
                    content,
                    1,
                    tr("空闲帧率", "IDLE FPS"),
                    &[
                        ("15", self.settings.idle_fps == 15, SettingAction::Idle(15)),
                        ("20", self.settings.idle_fps == 20, SettingAction::Idle(20)),
                        ("30", self.settings.idle_fps == 30, SettingAction::Idle(30)),
                    ],
                );
                self.setting_row(
                    painter,
                    content,
                    2,
                    tr("窗口特效", "WINDOW EFFECTS"),
                    &[
                        (
                            tr("开", "ON"),
                            self.settings.window_effects,
                            SettingAction::WindowEffects(true),
                        ),
                        (
                            tr("关", "OFF"),
                            !self.settings.window_effects,
                            SettingAction::WindowEffects(false),
                        ),
                    ],
                );
                painter.text(
                    pos2(content.min.x, content.min.y + 124.0),
                    Align2::LEFT_TOP,
                    tr(
                        "帧率越高动画越顺滑，CPU 占用也越高；窗口特效包含圆角、投影和开启动画。",
                        "Higher frame rates use more CPU; window effects add rounded corners, shadows and open animations.",
                    ),
                    FontId::monospace(8.5),
                    THEME.muted,
                );
            }
            1 => {
                // Status bars can be enabled on several edges at once.
                self.setting_row(
                    painter,
                    content,
                    0,
                    tr("状态栏", "STATUS BARS"),
                    &[
                        (
                            tr("上", "TOP"),
                            self.settings.has_bar(BarEdge::Top),
                            SettingAction::Bar(0),
                        ),
                        (
                            tr("下", "BOTTOM"),
                            self.settings.has_bar(BarEdge::Bottom),
                            SettingAction::Bar(1),
                        ),
                        (
                            tr("左", "LEFT"),
                            self.settings.has_bar(BarEdge::Left),
                            SettingAction::Bar(2),
                        ),
                        (
                            tr("右", "RIGHT"),
                            self.settings.has_bar(BarEdge::Right),
                            SettingAction::Bar(3),
                        ),
                    ],
                );
                self.setting_row(
                    painter,
                    content,
                    1,
                    tr("光标大小", "CURSOR SIZE"),
                    &[
                        (
                            tr("小", "SMALL"),
                            self.settings.cursor_scale < 1.1,
                            SettingAction::CursorSize(0),
                        ),
                        (
                            tr("中", "MEDIUM"),
                            (1.1..1.45).contains(&self.settings.cursor_scale),
                            SettingAction::CursorSize(1),
                        ),
                        (
                            tr("大", "LARGE"),
                            self.settings.cursor_scale >= 1.45,
                            SettingAction::CursorSize(2),
                        ),
                    ],
                );
                let grid =
                    Rect::from_min_max(pos2(content.min.x, content.min.y + 84.0), content.max);
                self.draw_pinned_grid(painter, grid);
            }
            2 => {
                self.setting_row(
                    painter,
                    content,
                    0,
                    tr("启动时锁定", "LOCK ON STARTUP"),
                    &[
                        (
                            tr("开", "ON"),
                            self.settings.lock_on_start,
                            SettingAction::LockStart(true),
                        ),
                        (
                            tr("关", "OFF"),
                            !self.settings.lock_on_start,
                            SettingAction::LockStart(false),
                        ),
                    ],
                );
                self.setting_row(
                    painter,
                    content,
                    1,
                    tr("终端应用", "CONSOLE APPS"),
                    &[
                        (
                            tr("内置", "BUILT-IN"),
                            !self.settings.terminal_external,
                            SettingAction::TerminalExternal(false),
                        ),
                        (
                            tr("外部", "EXTERNAL"),
                            self.settings.terminal_external,
                            SettingAction::TerminalExternal(true),
                        ),
                    ],
                );
                self.setting_row(
                    painter,
                    content,
                    2,
                    tr("终端背景", "TERM BACKGROUND"),
                    &[
                        (
                            tr("默认", "DEFAULT"),
                            self.settings.terminal_bg_index() == 0,
                            SettingAction::TerminalBg(0),
                        ),
                        (
                            tr("纯黑", "BLACK"),
                            self.settings.terminal_bg_index() == 1,
                            SettingAction::TerminalBg(1),
                        ),
                        (
                            tr("磨砂", "FROST"),
                            self.settings.terminal_bg_index() == 2,
                            SettingAction::TerminalBg(2),
                        ),
                        (
                            tr("壁纸", "WALLPAPER"),
                            self.settings.terminal_bg_index() == 3,
                            SettingAction::TerminalBg(3),
                        ),
                    ],
                );
                self.setting_terminal_alpha(painter, content, 3);
                self.setting_row(
                    painter,
                    content,
                    4,
                    tr("音效风格", "SOUND STYLE"),
                    &[
                        (
                            tr("合成", "SYNTH"),
                            self.settings.sound_pack_index() == 0,
                            SettingAction::SoundPack(0),
                        ),
                        (
                            tr("复古", "RETRO"),
                            self.settings.sound_pack_index() == 1,
                            SettingAction::SoundPack(1),
                        ),
                        (
                            tr("柔和", "SOFT"),
                            self.settings.sound_pack_index() == 2,
                            SettingAction::SoundPack(2),
                        ),
                        (
                            tr("自定义", "CUSTOM"),
                            self.settings.sound_pack_index() == 3,
                            SettingAction::SoundPack(3),
                        ),
                    ],
                );
                let button = Rect::from_min_size(
                    pos2(content.min.x, content.min.y + 210.0),
                    vec2(150.0, 30.0),
                );
                let hovered = self.cursor.is_some_and(|cursor| button.contains(cursor));
                painter.rect_filled(
                    button,
                    4.0,
                    if hovered {
                        THEME.accent_dim
                    } else {
                        THEME.panel_alt
                    },
                );
                painter.rect_stroke(
                    button,
                    4.0,
                    Stroke::new(1.0, THEME.accent),
                    StrokeKind::Inside,
                );
                painter.text(
                    button.center(),
                    Align2::CENTER_CENTER,
                    tr("立即锁定", "LOCK NOW"),
                    FontId::monospace(10.0),
                    THEME.accent,
                );
                self.settings_hits.push((SettingAction::LockNow, button));
                painter.text(
                    pos2(content.min.x, content.min.y + 250.0),
                    Align2::LEFT_TOP,
                    tr(
                        "锁定后输入系统账号和密码（PAM）即可登录，支持 root 或普通用户切换。",
                        "Sign in with any system account password (PAM), including root.",
                    ),
                    FontId::monospace(8.5),
                    THEME.muted,
                );
            }
            _ => {
                // Accent colour swatches; clicking one repaints the HUD.
                painter.text(
                    pos2(content.min.x, content.min.y + 3.0),
                    Align2::LEFT_TOP,
                    tr("强调色", "ACCENT"),
                    FontId::monospace(10.0),
                    THEME.text,
                );
                let swatch = 24.0;
                for (index, (name, rgb)) in theme::ACCENTS.iter().enumerate() {
                    let cell = Rect::from_min_size(
                        pos2(
                            content.min.x + 66.0 + index as f32 * (swatch + 8.0),
                            content.min.y,
                        ),
                        vec2(swatch, swatch),
                    );
                    let selected = self.settings.accent == *name;
                    let hovered = self.cursor.is_some_and(|cursor| cell.contains(cursor));
                    painter.rect_filled(cell, 4.0, Color32::from_rgb(rgb[0], rgb[1], rgb[2]));
                    painter.rect_stroke(
                        cell,
                        4.0,
                        Stroke::new(
                            if selected { 2.0 } else { 1.0 },
                            if selected {
                                THEME.text
                            } else if hovered {
                                THEME.accent
                            } else {
                                THEME.line
                            },
                        ),
                        StrokeKind::Inside,
                    );
                    self.settings_hits
                        .push((SettingAction::Accent(index), cell));
                }

                // Wallpaper: thumbnail tiles for `无`, the images found on
                // disk, and a bracketed tile that opens the picker.
                let ctx = painter.ctx().clone();
                painter.text(
                    pos2(content.min.x, content.min.y + 42.0),
                    Align2::LEFT_TOP,
                    tr("壁纸", "WALLPAPER"),
                    FontId::monospace(10.0),
                    THEME.text,
                );
                painter.text(
                    pos2(content.max.x, content.min.y + 44.0),
                    Align2::RIGHT_TOP,
                    "PNG · JPG · WEBP · BMP · GIF",
                    FontId::monospace(7.5),
                    THEME.muted,
                );
                let options = self.wallpapers.clone();
                let current = self.wallpaper_path.clone();
                let tile = vec2(92.0, 30.0);
                let grid_x = content.min.x + 66.0;
                let grid_top = content.min.y + 36.0;
                let per_row = 3usize;
                let total = options.len() + 2;
                for index in 0..total {
                    let cell = Rect::from_min_size(
                        pos2(
                            grid_x + (index % per_row) as f32 * (tile.x + 6.0),
                            grid_top + (index / per_row) as f32 * (tile.y + 6.0),
                        ),
                        tile,
                    );
                    let hovered = self.cursor.is_some_and(|cursor| cell.contains(cursor));
                    if index == 0 {
                        let selected = current.is_none();
                        painter.rect_filled(
                            cell,
                            4.0,
                            if selected {
                                THEME.accent_dim
                            } else if hovered {
                                THEME.panel_alt
                            } else {
                                THEME.panel
                            },
                        );
                        painter.rect_stroke(
                            cell,
                            4.0,
                            Stroke::new(
                                if selected { 1.5 } else { 1.0 },
                                if selected {
                                    THEME.accent
                                } else if hovered {
                                    THEME.accent_dim
                                } else {
                                    THEME.line
                                },
                            ),
                            StrokeKind::Inside,
                        );
                        painter.text(
                            cell.center(),
                            Align2::CENTER_CENTER,
                            tr("无壁纸", "NONE"),
                            FontId::monospace(9.0),
                            if selected { THEME.accent } else { THEME.muted },
                        );
                        self.settings_hits
                            .push((SettingAction::WallpaperNone, cell));
                    } else if index > options.len() {
                        painter.rect_filled(
                            cell,
                            4.0,
                            if hovered {
                                THEME.panel_alt
                            } else {
                                THEME.panel
                            },
                        );
                        bracket_frame(
                            painter,
                            cell,
                            if hovered {
                                THEME.accent
                            } else {
                                THEME.accent_dim
                            },
                        );
                        painter.text(
                            pos2(cell.center().x - 28.0, cell.center().y),
                            Align2::CENTER_CENTER,
                            "+",
                            FontId::monospace(13.0),
                            THEME.accent,
                        );
                        painter.text(
                            pos2(cell.center().x + 10.0, cell.center().y),
                            Align2::CENTER_CENTER,
                            tr("添加壁纸", "ADD"),
                            FontId::monospace(8.5),
                            if hovered { THEME.accent } else { THEME.text },
                        );
                        self.settings_hits
                            .push((SettingAction::WallpaperPick, cell));
                    } else {
                        let path = &options[index - 1];
                        let selected = current.as_deref() == Some(path.to_string_lossy().as_ref());
                        let name = path
                            .file_stem()
                            .and_then(|name| name.to_str())
                            .unwrap_or("image");
                        painter.rect_filled(
                            cell,
                            4.0,
                            if hovered {
                                THEME.panel_alt
                            } else {
                                THEME.panel
                            },
                        );
                        if let Some((texture, size)) = self.wallpaper_thumb(&ctx, path) {
                            painter.image(texture, cell, cover_uv(size, cell), Color32::WHITE);
                            // Scrims keep the caption readable on bright photos.
                            painter.rect_filled(
                                cell,
                                4.0,
                                Color32::from_rgba_unmultiplied(0, 0, 0, 40),
                            );
                            painter.rect_filled(
                                Rect::from_min_max(pos2(cell.min.x, cell.max.y - 12.0), cell.max),
                                0.0,
                                Color32::from_rgba_unmultiplied(0, 0, 0, 170),
                            );
                        }
                        painter.text(
                            pos2(cell.center().x, cell.max.y - 6.0),
                            Align2::CENTER_CENTER,
                            clamp_text(name, 11),
                            FontId::monospace(7.5),
                            if selected { THEME.accent } else { THEME.text },
                        );
                        if selected {
                            painter.rect_stroke(
                                cell.expand(1.0),
                                5.0,
                                Stroke::new(1.0, THEME.accent.linear_multiply(0.45)),
                                StrokeKind::Outside,
                            );
                        }
                        painter.rect_stroke(
                            cell,
                            4.0,
                            Stroke::new(
                                if selected { 1.5 } else { 1.0 },
                                if selected {
                                    THEME.accent
                                } else if hovered {
                                    THEME.accent_dim
                                } else {
                                    THEME.line
                                },
                            ),
                            StrokeKind::Inside,
                        );
                        self.settings_hits
                            .push((SettingAction::Wallpaper(index - 1), cell));
                    }
                }

                let keyboard_y = grid_top + total.div_ceil(per_row) as f32 * (tile.y + 6.0) + 14.0;
                self.setting_row(
                    painter,
                    Rect::from_min_size(pos2(content.min.x, keyboard_y - 3.0), content.size()),
                    0,
                    tr("虚拟键盘", "KEYBOARD"),
                    &[
                        (
                            tr("开", "ON"),
                            self.settings.keyboard,
                            SettingAction::Keyboard(true),
                        ),
                        (
                            tr("关", "OFF"),
                            !self.settings.keyboard,
                            SettingAction::Keyboard(false),
                        ),
                    ],
                );
                let style_y = keyboard_y + 40.0;
                self.setting_row(
                    painter,
                    Rect::from_min_size(pos2(content.min.x, style_y - 3.0), content.size()),
                    0,
                    tr("光标样式", "CURSOR STYLE"),
                    &[
                        (
                            tr("默认", "DEFAULT"),
                            self.settings.cursor_style_index() == 0,
                            SettingAction::CursorStyle(0),
                        ),
                        (
                            tr("白色", "WHITE"),
                            self.settings.cursor_style_index() == 1,
                            SettingAction::CursorStyle(1),
                        ),
                        (
                            tr("实心", "SOLID"),
                            self.settings.cursor_style_index() == 2,
                            SettingAction::CursorStyle(2),
                        ),
                    ],
                );
                let effect_y = style_y + 40.0;
                self.setting_row(
                    painter,
                    Rect::from_min_size(pos2(content.min.x, effect_y - 3.0), content.size()),
                    0,
                    tr("按键动效", "KEY EFFECT"),
                    &[
                        (
                            tr("标准", "STANDARD"),
                            self.settings.key_effect_index() == 0,
                            SettingAction::KeyEffect(0),
                        ),
                        (
                            tr("脉冲", "PULSE"),
                            self.settings.key_effect_index() == 1,
                            SettingAction::KeyEffect(1),
                        ),
                        (
                            tr("流光", "SWEEP"),
                            self.settings.key_effect_index() == 2,
                            SettingAction::KeyEffect(2),
                        ),
                        (
                            tr("关闭", "OFF"),
                            self.settings.key_effect_index() == 3,
                            SettingAction::KeyEffect(3),
                        ),
                    ],
                );
                let sound_y = effect_y + 40.0;
                self.setting_row(
                    painter,
                    Rect::from_min_size(pos2(content.min.x, sound_y - 3.0), content.size()),
                    0,
                    tr("音效", "SOUND"),
                    &[
                        (
                            tr("开", "ON"),
                            self.settings.sound,
                            SettingAction::Sound(true),
                        ),
                        (
                            tr("关", "OFF"),
                            !self.settings.sound,
                            SettingAction::Sound(false),
                        ),
                    ],
                );
                let scale_y = sound_y + 40.0;
                self.setting_row(
                    painter,
                    Rect::from_min_size(pos2(content.min.x, scale_y - 3.0), content.size()),
                    0,
                    tr("界面缩放", "UI SCALE"),
                    &[
                        (
                            tr("自动", "AUTO"),
                            self.settings.ui_scale_index() == 0,
                            SettingAction::UiScale(0),
                        ),
                        (
                            "100%",
                            self.settings.ui_scale_index() == 1,
                            SettingAction::UiScale(1),
                        ),
                        (
                            "125%",
                            self.settings.ui_scale_index() == 2,
                            SettingAction::UiScale(2),
                        ),
                        (
                            "150%",
                            self.settings.ui_scale_index() == 3,
                            SettingAction::UiScale(3),
                        ),
                        (
                            "200%",
                            self.settings.ui_scale_index() == 4,
                            SettingAction::UiScale(4),
                        ),
                    ],
                );
            }
        }

        painter.text(
            pos2(rect.min.x + 16.0, rect.max.y - 1.0),
            Align2::LEFT_BOTTOM,
            "~/.config/blackk-ui/settings.conf",
            FontId::monospace(7.5),
            THEME.muted,
        );
        painter.text(
            pos2(rect.max.x - 16.0, rect.max.y - 1.0),
            Align2::RIGHT_BOTTOM,
            tr("SUPER+K 切换", "SUPER+K TOGGLE"),
            FontId::monospace(7.5),
            THEME.muted,
        );
    }

    /// System tray popup: network, power/volume and the running windows.
    fn draw_tray(&mut self, painter: &Painter, screen: Rect) {
        self.tray_app_hits.clear();
        if !self.tray_open {
            self.tray_rect = Rect::NOTHING;
            return;
        }
        let windows = visible_windows(
            self.wayland
                .as_ref()
                .map(|wayland| wayland.window_infos())
                .unwrap_or_default(),
        );
        let shown = windows.len().min(8);
        let list_height = if shown == 0 {
            16.0
        } else {
            shown as f32 * 20.0
        };
        let width = 280.0;
        let height = (42.0 + 10.0 + 90.0 + list_height).min(380.0);
        let right = self.tray_anchor.max.x.min(screen.max.x - 6.0);
        let above = self.tray_anchor.center().y > screen.center().y;
        let top = if above {
            self.tray_anchor.min.y - 6.0 - height
        } else {
            self.tray_anchor.max.y + 6.0
        };
        let top = top.clamp(
            screen.min.y + 6.0,
            (screen.max.y - 6.0 - height).max(screen.min.y + 6.0),
        );
        let rect = Rect::from_min_size(pos2(right - width, top), vec2(width, height));
        self.tray_rect = rect;

        painter.rect_filled(
            rect.translate(vec2(4.0, 5.0)),
            6.0,
            Color32::from_rgba_unmultiplied(0, 0, 0, 150),
        );
        let inner = panel(painter, rect, "SYSTEM // TRAY");
        let left = inner.min.x;
        let right = inner.max.x;
        let top = inner.min.y;
        let metrics = self.metrics.clone();
        let cursor = self.cursor;

        // NETWORK: interface name (once the sampler reports one) and rates.
        painter.text(
            pos2(left, top),
            Align2::LEFT_TOP,
            "NETWORK",
            FontId::monospace(8.0),
            THEME.muted,
        );
        painter.text(
            pos2(right, top),
            Align2::RIGHT_TOP,
            "IF --",
            FontId::monospace(8.0),
            THEME.muted,
        );
        painter.text(
            pos2(left, top + 13.0),
            Align2::LEFT_TOP,
            format!("↓ {}", human_rate(metrics.net_rx)),
            FontId::monospace(10.0),
            THEME.accent,
        );
        painter.text(
            pos2(right, top + 13.0),
            Align2::RIGHT_TOP,
            format!("↑ {}", human_rate(metrics.net_tx)),
            FontId::monospace(10.0),
            THEME.cyan,
        );
        painter.line_segment(
            [pos2(left, top + 30.0), pos2(right, top + 30.0)],
            Stroke::new(1.0, THEME.line),
        );

        // POWER / VOLUME: the desktop has no battery or mixer feed yet.
        painter.text(
            pos2(left, top + 38.0),
            Align2::LEFT_TOP,
            "POWER",
            FontId::monospace(8.0),
            THEME.muted,
        );
        painter.text(
            pos2(right, top + 38.0),
            Align2::RIGHT_TOP,
            "VOL 100%",
            FontId::monospace(9.0),
            THEME.text,
        );
        draw_battery(painter, pos2(left + 7.0, top + 54.0), 8.0);
        painter.text(
            pos2(left + 20.0, top + 54.0),
            Align2::LEFT_CENTER,
            "AC",
            FontId::monospace(9.5),
            THEME.accent,
        );
        painter.line_segment(
            [pos2(left, top + 68.0), pos2(right, top + 68.0)],
            Stroke::new(1.0, THEME.line),
        );

        painter.text(
            pos2(left, top + 76.0),
            Align2::LEFT_TOP,
            format!("RUNNING // {shown}"),
            FontId::monospace(8.0),
            THEME.muted,
        );

        let list_top = top + 90.0;
        if shown == 0 {
            painter.text(
                pos2(left, list_top),
                Align2::LEFT_TOP,
                "NO RUNNING APPS",
                FontId::monospace(9.0),
                THEME.muted,
            );
        }
        let mut hits = Vec::new();
        for (index, info) in windows.iter().take(8).enumerate() {
            let row = Rect::from_min_size(
                pos2(left, list_top + index as f32 * 20.0),
                vec2(right - left, 20.0),
            );
            if cursor.is_some_and(|cursor| row.contains(cursor)) {
                painter.rect_filled(row, 2.0, THEME.panel_alt);
                painter.rect_stroke(
                    row,
                    2.0,
                    Stroke::new(1.0, THEME.accent_dim),
                    StrokeKind::Inside,
                );
            } else if index % 2 == 1 {
                painter.rect_filled(row, 0.0, THEME.panel_alt);
            }
            let icon = Rect::from_min_size(
                pos2(row.min.x + 3.0, row.center().y - 7.0),
                vec2(14.0, 14.0),
            );
            let mapped = self.window_apps.get(&info.id).copied();
            let icon_app = mapped.filter(|index| {
                self.app_icons
                    .get(*index)
                    .is_some_and(|icon| icon.is_some())
            });
            match icon_app {
                Some(index) => {
                    draw_app_icon(painter, icon, index, &self.apps, &self.app_icons);
                }
                None => {
                    painter.rect_stroke(
                        icon,
                        2.0,
                        Stroke::new(1.0, THEME.accent_dim),
                        StrokeKind::Inside,
                    );
                    painter.rect_filled(icon.shrink(4.0), 1.0, THEME.accent_dim);
                }
            }
            let label = match mapped.and_then(|index| self.apps.get(index)) {
                Some(app) => clamp_text(&app.name, 18),
                None => {
                    let title = if info.title.is_empty() {
                        "WINDOW"
                    } else {
                        &info.title
                    };
                    clamp_text(title, 18)
                }
            };
            let minimized = self
                .win_states
                .get(&info.id)
                .is_some_and(|state| state.minimized);
            painter.text(
                pos2(icon.max.x + 5.0, row.center().y),
                Align2::LEFT_CENTER,
                label,
                FontId::monospace(9.0),
                if minimized { THEME.muted } else { THEME.text },
            );
            if minimized {
                painter.text(
                    pos2(row.max.x - 4.0, row.center().y),
                    Align2::RIGHT_CENTER,
                    "MIN",
                    FontId::monospace(7.5),
                    THEME.muted,
                );
            }
            hits.push((info.id, row));
        }
        self.tray_app_hits = hits;
    }

    /// Session power menu: shutdown, reboot, lock or cancel.
    fn draw_power(&mut self, painter: &Painter, screen: Rect) {
        self.power_hits.clear();
        if !self.power_open {
            self.power_rect = Rect::NOTHING;
            return;
        }
        let confirm = self.power_confirm;
        let actions: Vec<(PowerAction, &str, &str, Color32)> = if let Some(action) = confirm {
            let label = match action {
                PowerAction::Shutdown => tr("确认关机？", "SHUT DOWN?"),
                PowerAction::Reboot => tr("确认重启？", "RESTART?"),
                _ => tr("确认操作？", "CONFIRM?"),
            };
            vec![
                (PowerAction::Confirm, label, "CONFIRM", THEME.danger),
                (
                    PowerAction::Cancel,
                    tr("取消", "Cancel"),
                    "CANCEL",
                    THEME.muted,
                ),
            ]
        } else {
            vec![
                (
                    PowerAction::Suspend,
                    tr("挂起", "Suspend"),
                    "SUSPEND",
                    THEME.cyan,
                ),
                (
                    PowerAction::Reboot,
                    tr("重启", "Restart"),
                    "REBOOT",
                    THEME.warn,
                ),
                (
                    PowerAction::Shutdown,
                    tr("关机", "Shut down"),
                    "SHUTDOWN",
                    THEME.danger,
                ),
                (
                    PowerAction::Logout,
                    tr("注销", "Log out"),
                    "LOGOUT",
                    THEME.accent,
                ),
                (
                    PowerAction::Cancel,
                    tr("取消", "Cancel"),
                    "CANCEL",
                    THEME.muted,
                ),
            ]
        };
        let width = 196.0;
        let row_height = 30.0;
        let height = 40.0 + actions.len() as f32 * row_height + 6.0;
        let right = self.power_anchor.max.x.min(screen.max.x - 6.0);
        let above = self.power_anchor.center().y > screen.center().y;
        let top = if above {
            self.power_anchor.min.y - 6.0 - height
        } else {
            self.power_anchor.max.y + 6.0
        };
        let top = top.clamp(
            screen.min.y + 6.0,
            (screen.max.y - 6.0 - height).max(screen.min.y + 6.0),
        );
        let rect = Rect::from_min_size(pos2(right - width, top), vec2(width, height));
        self.power_rect = rect;

        painter.rect_filled(
            rect.translate(vec2(4.0, 5.0)),
            6.0,
            Color32::from_rgba_unmultiplied(0, 0, 0, 150),
        );
        let inner = panel(
            painter,
            rect,
            if confirm.is_some() {
                "POWER // CONFIRM"
            } else {
                "POWER // SESSION"
            },
        );
        let left = inner.min.x;
        let right = inner.max.x;
        let mut y = inner.min.y;
        for (action, zh, en, tone) in actions {
            let row = Rect::from_min_size(pos2(left, y), vec2(right - left, row_height));
            let hovered = self.cursor.is_some_and(|cursor| row.contains(cursor));
            if hovered {
                painter.rect_filled(row, 2.0, THEME.panel_alt);
                painter.rect_filled(
                    Rect::from_min_max(
                        pos2(row.min.x, row.min.y + 4.0),
                        pos2(row.min.x + 2.0, row.max.y - 4.0),
                    ),
                    0.0,
                    tone,
                );
            }
            painter.text(
                pos2(row.min.x + 10.0, row.center().y),
                Align2::LEFT_CENTER,
                zh,
                FontId::monospace(10.0),
                THEME.text,
            );
            painter.text(
                pos2(row.max.x - 8.0, row.center().y),
                Align2::RIGHT_CENTER,
                en,
                FontId::monospace(7.0),
                if hovered { tone } else { THEME.muted },
            );
            self.power_hits.push((action, row));
            y += row_height;
        }
    }

    /// Mirrors new Wi-Fi messages into the notification centre.
    fn poll_wifi(&mut self) {
        let state = self.wifi.snapshot();
        if let Some(message) = state.message
            && message != self.wifi_seen
        {
            self.wifi_seen = message.clone();
            let tone = if state.message_ok {
                THEME.accent
            } else {
                THEME.danger
            };
            self.notify("WIFI", &message, tone);
        }
    }

    /// Appends one entry to the message centre.
    pub fn notify(&mut self, title: &str, body: &str, tone: Color32) {
        self.notifications.push(Notification {
            time: clock_string(),
            title: title.to_string(),
            body: body.to_string(),
            tone,
        });
        if self.notifications.len() > 40 {
            self.notifications.remove(0);
        }
        if !self.notif_open {
            self.notif_unread = self.notif_unread.saturating_add(1);
        }
    }

    /// Selects an access point; secure networks ask for the passphrase first.
    fn pick_wifi(&mut self, index: usize) {
        let Some(net) = self.wifi.snapshot().networks.get(index).cloned() else {
            return;
        };
        if net.active {
            return;
        }
        let secure = !net.security.is_empty() && net.security != "--";
        if secure {
            self.wifi_target = Some(net.ssid);
            self.wifi_password.clear();
        } else {
            self.wifi.connect(net.ssid, None);
        }
    }

    fn submit_wifi(&mut self) {
        let Some(ssid) = self.wifi_target.clone() else {
            return;
        };
        let password = std::mem::take(&mut self.wifi_password);
        self.wifi_target = None;
        self.wifi.connect(ssid, Some(password));
    }

    fn kill_selected(&mut self) {
        let Some(pid) = self.tm_selected else {
            return;
        };
        if pid <= 1 {
            return;
        }
        let name = self
            .metrics
            .process_rows
            .iter()
            .find(|row| row.pid == pid)
            .map(|row| row.name.clone())
            .unwrap_or_else(|| String::from("process"));
        let _ = std::process::Command::new("kill")
            .arg("-9")
            .arg(pid.to_string())
            .spawn();
        self.notify(
            tr("进程已结束", "PROCESS KILLED"),
            &format!("{name} (PID {pid})"),
            THEME.warn,
        );
        self.tm_selected = None;
    }

    /// Full-screen process viewer opened from the CPU panel.
    fn draw_task_manager(&mut self, painter: &Painter, screen: Rect) {
        self.tm_hits.clear();
        self.tm_kill = Rect::NOTHING;
        self.tm_close = Rect::NOTHING;
        if !self.tm_open {
            self.tm_rect = Rect::NOTHING;
            return;
        }
        painter.rect_filled(screen, 0.0, Color32::from_rgba_unmultiplied(0, 0, 0, 170));
        let metrics = self.metrics.clone();
        let width = (screen.width() * 0.68).clamp(560.0, 920.0);
        let height = (screen.height() * 0.68).clamp(340.0, 620.0);
        let rect = Rect::from_center_size(screen.center(), vec2(width, height));
        self.tm_rect = rect;
        painter.rect_filled(
            rect.translate(vec2(4.0, 5.0)),
            6.0,
            Color32::from_rgba_unmultiplied(0, 0, 0, 150),
        );
        let inner = panel(painter, rect, "SYSTEM // TASK MANAGER");
        let left = inner.min.x;
        let right = inner.max.x;

        let mut rows = metrics.process_rows.clone();
        rows.sort_by(|a, b| {
            b.cpu
                .partial_cmp(&a.cpu)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.pid.cmp(&b.pid))
        });

        painter.text(
            pos2(left, inner.min.y),
            Align2::LEFT_TOP,
            pick(
                format!(
                    "{} 个进程 · CPU {:.0}% · 内存 {:.1}/{:.1} GB · {}",
                    rows.len(),
                    metrics.cpu_avg,
                    metrics.mem_used as f64 / 1024.0 / 1024.0 / 1024.0,
                    metrics.mem_total as f64 / 1024.0 / 1024.0 / 1024.0,
                    clock_string()
                ),
                format!(
                    "{} PROCESSES · CPU {:.0}% · MEMORY {:.1}/{:.1} GB · {}",
                    rows.len(),
                    metrics.cpu_avg,
                    metrics.mem_used as f64 / 1024.0 / 1024.0 / 1024.0,
                    metrics.mem_total as f64 / 1024.0 / 1024.0 / 1024.0,
                    clock_string()
                ),
            ),
            FontId::monospace(9.0),
            THEME.muted,
        );
        let close =
            Rect::from_center_size(pos2(rect.max.x - 18.0, rect.min.y + 17.0), vec2(18.0, 18.0));
        let close_hovered = self.cursor.is_some_and(|cursor| close.contains(cursor));
        painter.text(
            close.center(),
            Align2::CENTER_CENTER,
            "X",
            FontId::monospace(11.0),
            if close_hovered {
                THEME.danger
            } else {
                THEME.muted
            },
        );
        self.tm_close = close;

        let header_y = inner.min.y + 17.0;
        painter.text(
            pos2(left, header_y),
            Align2::LEFT_TOP,
            "PID",
            FontId::monospace(8.0),
            THEME.muted,
        );
        painter.text(
            pos2(left + 64.0, header_y),
            Align2::LEFT_TOP,
            "NAME",
            FontId::monospace(8.0),
            THEME.muted,
        );
        painter.text(
            pos2(right - 108.0, header_y),
            Align2::RIGHT_TOP,
            "CPU%",
            FontId::monospace(8.0),
            THEME.muted,
        );
        painter.text(
            pos2(right, header_y),
            Align2::RIGHT_TOP,
            "MEM",
            FontId::monospace(8.0),
            THEME.muted,
        );

        let list = Rect::from_min_max(
            pos2(left, inner.min.y + 32.0),
            pos2(right, inner.max.y - 32.0),
        );
        let row_height = 22.0;
        let visible = ((list.height() / row_height).floor() as usize).max(1);
        let max = rows.len().saturating_sub(visible);
        self.tm_scroll = self.tm_scroll.min(max);
        let clip = painter.with_clip_rect(list);
        for (slot, process) in rows.iter().skip(self.tm_scroll).take(visible).enumerate() {
            let row = Rect::from_min_size(
                pos2(list.min.x, list.min.y + slot as f32 * row_height),
                vec2(list.width(), row_height - 1.0),
            );
            let selected = self.tm_selected == Some(process.pid);
            let hovered = self.cursor.is_some_and(|cursor| row.contains(cursor));
            if selected {
                painter.rect_filled(row, 2.0, THEME.panel_alt);
                painter.rect_filled(
                    Rect::from_min_size(row.min, vec2(2.0, row.height())),
                    0.0,
                    THEME.accent,
                );
            } else if hovered {
                painter.rect_filled(row, 2.0, THEME.panel);
            } else if slot % 2 == 1 {
                painter.rect_filled(row, 0.0, Color32::from_rgb(4, 12, 9));
            }
            let text_color = if selected { THEME.accent } else { THEME.text };
            clip.text(
                pos2(row.min.x + 8.0, row.center().y),
                Align2::LEFT_CENTER,
                process.pid.to_string(),
                FontId::monospace(9.0),
                THEME.muted,
            );
            clip.text(
                pos2(row.min.x + 64.0, row.center().y),
                Align2::LEFT_CENTER,
                clamp_text(&process.name, 34),
                FontId::monospace(9.5),
                text_color,
            );
            let cpu_color = if process.cpu > 50.0 {
                THEME.danger
            } else if process.cpu > 15.0 {
                THEME.warn
            } else {
                THEME.accent
            };
            clip.text(
                pos2(row.max.x - 108.0, row.center().y),
                Align2::RIGHT_CENTER,
                format!("{:.1}", process.cpu),
                FontId::monospace(9.0),
                cpu_color,
            );
            clip.text(
                pos2(row.max.x, row.center().y),
                Align2::RIGHT_CENTER,
                human_bytes(process.mem),
                FontId::monospace(8.5),
                THEME.muted,
            );
            self.tm_hits.push((process.pid, row));
        }
        if rows.is_empty() {
            painter.text(
                list.center(),
                Align2::CENTER_CENTER,
                "NO PROCESS DATA",
                FontId::monospace(10.0),
                THEME.muted,
            );
        }
        if rows.len() > visible {
            let track = Rect::from_min_max(
                pos2(rect.max.x - 3.0, list.min.y),
                pos2(rect.max.x - 1.0, list.max.y),
            );
            let fraction = visible as f32 / rows.len() as f32;
            let thumb = (track.height() * fraction).max(12.0);
            let travel = track.height() - thumb;
            let offset = self.tm_scroll as f32 / (rows.len() - visible) as f32;
            painter.rect_filled(
                Rect::from_min_size(
                    pos2(track.min.x, track.min.y + travel * offset),
                    vec2(track.width(), thumb),
                ),
                0.0,
                THEME.accent_dim,
            );
        }

        let kill = Rect::from_min_size(pos2(right - 96.0, inner.max.y - 26.0), vec2(96.0, 20.0));
        let enabled = self.tm_selected.is_some();
        let hovered = self.cursor.is_some_and(|cursor| kill.contains(cursor));
        painter.rect_filled(
            kill,
            2.0,
            if hovered && enabled {
                THEME.panel_alt
            } else {
                THEME.panel
            },
        );
        painter.rect_stroke(
            kill,
            2.0,
            Stroke::new(1.0, if enabled { THEME.danger } else { THEME.line }),
            StrokeKind::Inside,
        );
        painter.text(
            kill.center(),
            Align2::CENTER_CENTER,
            tr("结束进程", "END PROCESS"),
            FontId::monospace(9.0),
            if enabled { THEME.danger } else { THEME.muted },
        );
        if enabled {
            self.tm_kill = kill;
        }
        painter.text(
            pos2(left, kill.center().y),
            Align2::LEFT_CENTER,
            tr(
                "点击选择进程 · KILL -9 · ESC 关闭",
                "CLICK TO SELECT · KILL -9 · ESC CLOSE",
            ),
            FontId::monospace(8.0),
            THEME.muted,
        );
    }

    /// Wi-Fi access point list, anchored to the network glyph.
    fn draw_wifi_panel(&mut self, painter: &Painter, screen: Rect, time: f32) {
        self.wifi_hits.clear();
        self.wifi_refresh = Rect::NOTHING;
        self.wifi_disconnect = Rect::NOTHING;
        self.wifi_close = Rect::NOTHING;
        self.wifi_connect = Rect::NOTHING;
        self.wifi_cancel = Rect::NOTHING;
        if !self.wifi_open {
            self.wifi_rect = Rect::NOTHING;
            return;
        }
        if time - self.wifi_at > 12.0 {
            self.wifi.refresh();
            self.wifi_at = time;
        }
        let width = 320.0;
        let password_mode = self.wifi_target.is_some();
        let height = if password_mode { 250.0 } else { 400.0 };
        let rect = popup_rect(self.wifi_anchor, screen, width, height);
        self.wifi_rect = rect;
        painter.rect_filled(
            rect.translate(vec2(4.0, 5.0)),
            6.0,
            Color32::from_rgba_unmultiplied(0, 0, 0, 150),
        );
        let title = if password_mode {
            "WIFI // PASSWORD"
        } else {
            "WIFI // NETWORKS"
        };
        let inner = panel(painter, rect, title);
        let left = inner.min.x;
        let right = inner.max.x;
        let cursor = self.cursor;
        let state = self.wifi.snapshot();

        if let Some(target) = self.wifi_target.clone() {
            painter.text(
                pos2(left, inner.min.y),
                Align2::LEFT_TOP,
                format!("{} {}", tr("连接到", "Connect to"), clamp_text(&target, 24)),
                FontId::monospace(10.0),
                THEME.text,
            );
            let hint = if state.connecting.is_some() {
                tr("正在连接…", "Connecting…").to_string()
            } else {
                tr(
                    "输入 WiFi 密码后按 Enter",
                    "Enter the Wi-Fi password and press Enter",
                )
                .to_string()
            };
            painter.text(
                pos2(left, inner.min.y + 18.0),
                Align2::LEFT_TOP,
                hint,
                FontId::monospace(8.0),
                THEME.muted,
            );
            let field =
                Rect::from_min_size(pos2(left, inner.min.y + 34.0), vec2(right - left, 26.0));
            painter.rect_filled(field, 2.0, THEME.panel_alt);
            painter.rect_stroke(
                field,
                2.0,
                Stroke::new(1.0, THEME.accent),
                StrokeKind::Inside,
            );
            let masked: String = "•".repeat(self.wifi_password.chars().count().min(28));
            painter.text(
                pos2(field.min.x + 8.0, field.center().y),
                Align2::LEFT_CENTER,
                if masked.is_empty() {
                    "PASSWORD"
                } else {
                    &masked
                },
                FontId::monospace(10.0),
                if masked.is_empty() {
                    THEME.muted
                } else {
                    THEME.text
                },
            );
            if self.wifi_password.is_empty() || (time * 2.0).fract() < 0.5 {
                painter.rect_filled(
                    Rect::from_min_size(
                        pos2(field.min.x + 9.0, field.center().y - 7.0),
                        vec2(1.2, 14.0),
                    ),
                    0.0,
                    THEME.accent,
                );
            }
            let connect = Rect::from_min_size(pos2(left, inner.min.y + 72.0), vec2(130.0, 24.0));
            let cancel =
                Rect::from_min_size(pos2(right - 100.0, inner.min.y + 72.0), vec2(100.0, 24.0));
            popup_button(
                painter,
                connect,
                tr("连接 CONNECT", "CONNECT"),
                cursor.is_some_and(|cursor| connect.contains(cursor)),
                THEME.accent,
            );
            popup_button(
                painter,
                cancel,
                tr("取消 CANCEL", "CANCEL"),
                cursor.is_some_and(|cursor| cancel.contains(cursor)),
                THEME.muted,
            );
            self.wifi_connect = connect;
            self.wifi_cancel = cancel;
            if let Some(message) = state.message.as_ref() {
                painter.text(
                    pos2(left, inner.min.y + 108.0),
                    Align2::LEFT_TOP,
                    clamp_text(message, 40),
                    FontId::monospace(8.0),
                    if state.message_ok {
                        THEME.accent
                    } else {
                        THEME.danger
                    },
                );
            }
            return;
        }

        let active = state.networks.iter().find(|net| net.active);
        let status = match (state.connecting.as_ref(), active) {
            (Some(ssid), _) => pick(
                format!("正在连接 {ssid}…"),
                format!("Connecting to {ssid}…"),
            ),
            (None, Some(net)) => pick(
                format!("已连接: {}", net.ssid),
                format!("Connected: {}", net.ssid),
            ),
            (None, None) if state.scanning => tr("正在扫描…", "Scanning…").to_string(),
            (None, None) => tr("未连接", "Disconnected").to_string(),
        };
        painter.text(
            pos2(left, inner.min.y),
            Align2::LEFT_TOP,
            status,
            FontId::monospace(9.0),
            if active.is_some() {
                THEME.accent
            } else {
                THEME.muted
            },
        );
        painter.text(
            pos2(right, inner.min.y),
            Align2::RIGHT_TOP,
            pick(
                format!("{} 个网络", state.networks.len()),
                format!("{} NETWORKS", state.networks.len()),
            ),
            FontId::monospace(8.0),
            THEME.muted,
        );

        let list = Rect::from_min_max(
            pos2(left, inner.min.y + 18.0),
            pos2(right, inner.max.y - 48.0),
        );
        let row_height = 28.0;
        let visible = ((list.height() / row_height).floor() as usize).max(1);
        let max = state.networks.len().saturating_sub(visible);
        self.wifi_scroll = self.wifi_scroll.min(max);
        let clip = painter.with_clip_rect(list);
        for (index, net) in state
            .networks
            .iter()
            .enumerate()
            .skip(self.wifi_scroll)
            .take(visible)
        {
            let slot = index - self.wifi_scroll;
            let row = Rect::from_min_size(
                pos2(list.min.x, list.min.y + slot as f32 * row_height),
                vec2(list.width(), row_height - 2.0),
            );
            let hovered = cursor.is_some_and(|cursor| row.contains(cursor));
            if hovered {
                painter.rect_filled(row, 2.0, THEME.panel_alt);
            } else if slot % 2 == 1 {
                painter.rect_filled(row, 0.0, Color32::from_rgb(4, 12, 9));
            }
            if net.active {
                painter.rect_filled(
                    Rect::from_min_size(row.min, vec2(2.0, row.height())),
                    0.0,
                    THEME.accent,
                );
            }
            clip.text(
                pos2(row.min.x + 8.0, row.min.y + 4.0),
                Align2::LEFT_TOP,
                clamp_text(&net.ssid, 24),
                FontId::monospace(9.5),
                if hovered || net.active {
                    THEME.accent
                } else {
                    THEME.text
                },
            );
            let security = if net.security.is_empty() || net.security == "--" {
                tr("开放网络", "OPEN NETWORK")
            } else {
                net.security.as_str()
            };
            clip.text(
                pos2(row.min.x + 8.0, row.min.y + 16.0),
                Align2::LEFT_TOP,
                clamp_text(security, 18),
                FontId::monospace(7.0),
                THEME.muted,
            );
            draw_signal(
                &clip,
                Rect::from_min_size(
                    pos2(row.max.x - 34.0, row.center().y - 5.0),
                    vec2(18.0, 12.0),
                ),
                net.signal,
                net.active,
            );
            clip.text(
                pos2(row.max.x - 2.0, row.center().y),
                Align2::RIGHT_CENTER,
                format!("{}%", net.signal),
                FontId::monospace(8.0),
                THEME.muted,
            );
            self.wifi_hits.push((index, row));
        }
        if state.networks.is_empty() {
            let message = state.message.as_deref().unwrap_or(if state.scanning {
                "SCANNING..."
            } else {
                "WIFI UNAVAILABLE"
            });
            painter.text(
                pos2(list.center().x, list.min.y + 18.0),
                Align2::CENTER_TOP,
                clamp_text(message, 34),
                FontId::monospace(9.0),
                THEME.muted,
            );
        }

        if !state.networks.is_empty()
            && let Some(message) = state.message.as_ref()
        {
            painter.text(
                pos2(left, inner.max.y - 40.0),
                Align2::LEFT_BOTTOM,
                clamp_text(message, 44),
                FontId::monospace(8.0),
                if state.message_ok {
                    THEME.accent
                } else {
                    THEME.danger
                },
            );
        }

        let footer_y = inner.max.y - 22.0;
        let refresh = Rect::from_min_size(pos2(left, footer_y), vec2(88.0, 20.0));
        let disconnect = Rect::from_min_size(pos2(left + 94.0, footer_y), vec2(88.0, 20.0));
        let close = Rect::from_min_size(pos2(right - 60.0, footer_y), vec2(60.0, 20.0));
        popup_button(
            painter,
            refresh,
            tr("刷新", "REFRESH"),
            cursor.is_some_and(|cursor| refresh.contains(cursor)),
            THEME.accent,
        );
        let has_active = active.is_some();
        popup_button(
            painter,
            disconnect,
            tr("断开", "DISCONNECT"),
            has_active && cursor.is_some_and(|cursor| disconnect.contains(cursor)),
            THEME.warn,
        );
        popup_button(
            painter,
            close,
            tr("关闭", "CLOSE"),
            cursor.is_some_and(|cursor| close.contains(cursor)),
            THEME.muted,
        );
        self.wifi_refresh = refresh;
        if has_active {
            self.wifi_disconnect = disconnect;
        }
        self.wifi_close = close;
    }

    /// Notification centre anchored to the bell glyph.
    fn draw_notif_panel(&mut self, painter: &Painter, screen: Rect) {
        self.notif_close = Rect::NOTHING;
        self.notif_clear = Rect::NOTHING;
        if !self.notif_open {
            self.notif_rect = Rect::NOTHING;
            return;
        }
        let width = 320.0;
        let height = 340.0;
        let rect = popup_rect(self.notif_anchor, screen, width, height);
        self.notif_rect = rect;
        painter.rect_filled(
            rect.translate(vec2(4.0, 5.0)),
            6.0,
            Color32::from_rgba_unmultiplied(0, 0, 0, 150),
        );
        let inner = panel(painter, rect, "MESSAGES // NOTIFY");
        let left = inner.min.x;
        let right = inner.max.x;
        let cursor = self.cursor;
        painter.text(
            pos2(left, inner.min.y),
            Align2::LEFT_TOP,
            pick(
                format!("今天 {}", clock_parts().0),
                format!("TODAY {}", clock_parts().0),
            ),
            FontId::monospace(8.0),
            THEME.muted,
        );
        painter.text(
            pos2(right, inner.min.y),
            Align2::RIGHT_TOP,
            pick(
                format!("{} 条", self.notifications.len()),
                format!("{} ITEMS", self.notifications.len()),
            ),
            FontId::monospace(8.0),
            THEME.muted,
        );

        let list = Rect::from_min_max(
            pos2(left, inner.min.y + 16.0),
            pos2(right, inner.max.y - 28.0),
        );
        let row_height = 38.0;
        let visible = ((list.height() / row_height).floor() as usize).max(1);
        let total = self.notifications.len();
        let max = total.saturating_sub(visible);
        self.notif_scroll = self.notif_scroll.min(max);
        if total == 0 {
            painter.text(
                pos2(list.center().x, list.min.y + 24.0),
                Align2::CENTER_TOP,
                tr("暂无通知", "NO MESSAGES"),
                FontId::monospace(9.0),
                THEME.muted,
            );
        }
        let clip = painter.with_clip_rect(list);
        for slot in 0..visible {
            let skipped = self.notif_scroll + slot;
            if skipped >= total {
                break;
            }
            let index = total - 1 - skipped;
            let notification = &self.notifications[index];
            let row = Rect::from_min_size(
                pos2(list.min.x, list.min.y + slot as f32 * row_height),
                vec2(list.width(), row_height - 2.0),
            );
            if slot % 2 == 1 {
                painter.rect_filled(row, 0.0, Color32::from_rgb(4, 12, 9));
            }
            painter.rect_filled(
                Rect::from_min_size(row.min, vec2(2.0, row.height())),
                0.0,
                notification.tone,
            );
            clip.text(
                pos2(row.min.x + 9.0, row.min.y + 4.0),
                Align2::LEFT_TOP,
                clamp_text(&notification.title, 22),
                FontId::monospace(9.0),
                notification.tone,
            );
            clip.text(
                pos2(row.max.x - 4.0, row.min.y + 4.0),
                Align2::RIGHT_TOP,
                &notification.time,
                FontId::monospace(7.0),
                THEME.muted,
            );
            clip.text(
                pos2(row.min.x + 9.0, row.min.y + 18.0),
                Align2::LEFT_TOP,
                clamp_text(&notification.body, 40),
                FontId::monospace(8.5),
                THEME.text,
            );
            painter.line_segment(
                [pos2(row.min.x, row.max.y), pos2(row.max.x, row.max.y)],
                Stroke::new(1.0, THEME.line_soft),
            );
        }

        let footer_y = inner.max.y - 22.0;
        let clear = Rect::from_min_size(pos2(left, footer_y), vec2(80.0, 20.0));
        let close = Rect::from_min_size(pos2(right - 60.0, footer_y), vec2(60.0, 20.0));
        popup_button(
            painter,
            clear,
            tr("清空 CLEAR", "CLEAR"),
            cursor.is_some_and(|cursor| clear.contains(cursor)),
            THEME.warn,
        );
        popup_button(
            painter,
            close,
            tr("关闭", "CLOSE"),
            cursor.is_some_and(|cursor| close.contains(cursor)),
            THEME.muted,
        );
        self.notif_clear = clear;
        self.notif_close = close;
    }

    /// Stepper row for the terminal wallpaper transparency (5–100%, 5% steps).
    fn setting_terminal_alpha(&mut self, painter: &Painter, inner: Rect, row: usize) {
        let y = inner.min.y + row as f32 * 38.0;
        let value = self.settings.terminal_alpha.clamp(5, 100);
        let enabled = self.settings.terminal_bg_index() >= 2;
        painter.text(
            pos2(inner.min.x, y + 15.0),
            Align2::LEFT_CENTER,
            tr("壁纸透明度", "WALLPAPER ALPHA"),
            FontId::monospace(10.0),
            if enabled { THEME.text } else { THEME.muted },
        );
        painter.text(
            pos2(inner.min.x + 106.0, y + 15.0),
            Align2::LEFT_CENTER,
            tr("磨砂 / 壁纸", "FROST / WALLPAPER"),
            FontId::monospace(7.5),
            THEME.muted,
        );
        let minus = Rect::from_min_size(pos2(inner.max.x - 154.0, y + 3.0), vec2(24.0, 24.0));
        let bar = Rect::from_min_size(pos2(minus.max.x + 5.0, y + 3.0), vec2(96.0, 24.0));
        let plus = Rect::from_min_size(pos2(bar.max.x + 5.0, y + 3.0), vec2(24.0, 24.0));
        let down = value.saturating_sub(5).max(5);
        let up = (value + 5).min(100);
        for (rect, glyph, target, usable) in [
            (minus, "-", down, down != value),
            (plus, "+", up, up != value),
        ] {
            let hovered = self.cursor.is_some_and(|cursor| rect.contains(cursor));
            painter.rect_filled(
                rect,
                4.0,
                if hovered && usable {
                    THEME.accent_dim
                } else {
                    THEME.panel
                },
            );
            painter.rect_stroke(
                rect,
                4.0,
                Stroke::new(
                    1.0,
                    if hovered && usable {
                        THEME.accent
                    } else {
                        THEME.line
                    },
                ),
                StrokeKind::Inside,
            );
            painter.text(
                rect.center(),
                Align2::CENTER_CENTER,
                glyph,
                FontId::monospace(11.0),
                if usable { THEME.accent } else { THEME.muted },
            );
            if usable {
                self.settings_hits
                    .push((SettingAction::TerminalAlpha(target), rect));
            }
        }
        painter.rect_filled(bar, 4.0, THEME.panel);
        let fill = Rect::from_min_max(
            pos2(bar.min.x + 2.0, bar.min.y + 2.0),
            pos2(
                bar.min.x + 2.0 + (bar.width() - 4.0) * value as f32 / 100.0,
                bar.max.y - 2.0,
            ),
        );
        painter.rect_filled(fill, 2.0, THEME.accent_dim);
        painter.rect_stroke(bar, 4.0, Stroke::new(1.0, THEME.line), StrokeKind::Inside);
        painter.text(
            bar.center(),
            Align2::CENTER_CENTER,
            format!("{value}%"),
            FontId::monospace(9.0),
            if enabled { THEME.accent } else { THEME.muted },
        );
    }

    fn setting_row(
        &mut self,
        painter: &Painter,
        inner: Rect,
        row: usize,
        label: &str,
        options: &[(&str, bool, SettingAction)],
    ) {
        let y = inner.min.y + row as f32 * 38.0;
        painter.text(
            pos2(inner.min.x, y + 15.0),
            Align2::LEFT_CENTER,
            label,
            FontId::monospace(10.0),
            THEME.text,
        );
        let widths: Vec<f32> = options
            .iter()
            .map(|(text, _, _)| (text.chars().count() as f32 * 9.0 + 20.0).max(48.0))
            .collect();
        let total = widths.iter().sum::<f32>() + options.len().saturating_sub(1) as f32 * 6.0;
        let mut x = (inner.max.x - total).max(inner.min.x + 110.0);
        for ((text, selected, action), width) in options.iter().zip(widths.iter()) {
            let cell = Rect::from_min_size(pos2(x, y + 3.0), vec2(*width, 24.0));
            let hovered = self.cursor.is_some_and(|cursor| cell.contains(cursor));
            painter.rect_filled(
                cell,
                4.0,
                if *selected {
                    THEME.accent_dim
                } else if hovered {
                    THEME.panel_alt
                } else {
                    THEME.panel
                },
            );
            painter.rect_stroke(
                cell,
                4.0,
                Stroke::new(1.0, if *selected { THEME.accent } else { THEME.line }),
                StrokeKind::Inside,
            );
            painter.text(
                cell.center(),
                Align2::CENTER_CENTER,
                *text,
                FontId::monospace(9.0),
                if *selected { THEME.accent } else { THEME.text },
            );
            self.settings_hits.push((*action, cell));
            x += width + 6.0;
        }
    }

    /// Scrollable grid of every application; clicking a cell pins/unpins it.
    fn draw_pinned_grid(&mut self, painter: &Painter, area: Rect) {
        painter.text(
            pos2(area.min.x, area.min.y + 6.0),
            Align2::LEFT_TOP,
            tr("固定应用（点击切换）", "PINNED APPS (CLICK TO TOGGLE)"),
            FontId::monospace(10.0),
            THEME.text,
        );
        let grid_top = area.min.y + 22.0;
        let columns = 3usize;
        let row_height = 22.0;
        let gap = 4.0;
        let rows = (((area.max.y - grid_top + gap) / (row_height + gap)).floor() as usize).max(1);
        self.pin_rows = rows;
        self.pin_rect = Rect::from_min_max(pos2(area.min.x, grid_top), area.max);
        let total_rows = self.apps.len().div_ceil(columns);
        let max_scroll = total_rows.saturating_sub(rows);
        self.pin_scroll = self.pin_scroll.min(max_scroll);
        if max_scroll > 0 {
            painter.text(
                pos2(area.max.x, area.min.y + 6.0),
                Align2::RIGHT_TOP,
                format!("{}/{}", self.pin_scroll + 1, max_scroll + 1),
                FontId::monospace(7.5),
                THEME.muted,
            );
        }
        let width = (area.width() - gap * (columns - 1) as f32) / columns as f32;
        let start = self.pin_scroll * columns;
        for (slot, index) in (start..self.apps.len()).take(rows * columns).enumerate() {
            let Some(app) = self.apps.get(index) else {
                continue;
            };
            let name = clamp_text(&app.name, if width > 110.0 { 16 } else { 12 });
            let cell = Rect::from_min_size(
                pos2(
                    area.min.x + (slot % columns) as f32 * (width + gap),
                    grid_top + (slot / columns) as f32 * (row_height + gap),
                ),
                vec2(width, row_height),
            );
            let selected = self.settings.is_pinned(&app.name);
            let hovered = self.cursor.is_some_and(|cursor| cell.contains(cursor));
            painter.rect_filled(
                cell,
                3.0,
                if selected {
                    THEME.accent_dim
                } else if hovered {
                    THEME.panel_alt
                } else {
                    THEME.panel
                },
            );
            painter.rect_stroke(
                cell,
                3.0,
                Stroke::new(1.0, if selected { THEME.accent } else { THEME.line }),
                StrokeKind::Inside,
            );
            if selected {
                painter.rect_filled(
                    Rect::from_min_max(
                        pos2(cell.min.x + 2.0, cell.min.y + 2.0),
                        pos2(cell.min.x + 5.0, cell.max.y - 2.0),
                    ),
                    0.0,
                    THEME.accent,
                );
            }
            painter.text(
                pos2(cell.min.x + 8.0, cell.center().y),
                Align2::LEFT_CENTER,
                name,
                FontId::monospace(8.5),
                if selected { THEME.accent } else { THEME.text },
            );
            self.settings_hits.push((SettingAction::Pin(index), cell));
        }
    }

    /// Full-screen lock/login prompt; the HUD underneath is not drawn.
    fn draw_lock_screen(&mut self, painter: &Painter, w: f32, h: f32, time: f32) {
        self.cursor_kind = CursorKind::Arrow;
        let screen = Rect::from_min_size(Pos2::ZERO, vec2(w, h));
        painter.rect_filled(screen, 0.0, Color32::from_rgb(1, 4, 3));

        let step = 80.0;
        let mut x = 0.0;
        while x < w {
            painter.line_segment(
                [pos2(x, 0.0), pos2(x, h)],
                Stroke::new(1.0, THEME.line_soft),
            );
            x += step;
        }
        let mut y = 0.0;
        while y < h {
            painter.line_segment(
                [pos2(0.0, y), pos2(w, y)],
                Stroke::new(1.0, THEME.line_soft),
            );
            y += step;
        }

        let tick = 26.0;
        for (corner, dx, dy) in [
            (pos2(6.0, 6.0), 1.0, 1.0),
            (pos2(w - 6.0, 6.0), -1.0, 1.0),
            (pos2(6.0, h - 6.0), 1.0, -1.0),
            (pos2(w - 6.0, h - 6.0), -1.0, -1.0),
        ] {
            let stroke = Stroke::new(1.0, THEME.accent_dim);
            painter.line_segment([corner, corner + vec2(tick * dx, 0.0)], stroke);
            painter.line_segment([corner, corner + vec2(0.0, tick * dy)], stroke);
        }

        painter.text(
            pos2(28.0, 30.0),
            Align2::LEFT_CENTER,
            "BLACK//K",
            FontId::monospace(18.0),
            THEME.accent,
        );
        painter.text(
            pos2(28.0, 50.0),
            Align2::LEFT_CENTER,
            "SECURE SESSION // DRM/KMS",
            FontId::monospace(8.0),
            THEME.muted,
        );
        let (time_str, date) = clock_parts();
        painter.text(
            pos2(w - 28.0, 32.0),
            Align2::RIGHT_CENTER,
            time_str,
            FontId::monospace(24.0),
            THEME.accent,
        );
        painter.text(
            pos2(w - 28.0, 56.0),
            Align2::RIGHT_CENTER,
            date,
            FontId::monospace(9.0),
            THEME.muted,
        );

        let width = 460.0f32.min(w - 80.0);
        let height = 306.0f32.min(h - 150.0);
        let rect = Rect::from_center_size(pos2(w * 0.5, h * 0.53), vec2(width, height));
        painter.rect_filled(rect, 10.0, Color32::BLACK);
        painter.rect_stroke(
            rect,
            10.0,
            Stroke::new(1.0, THEME.accent_dim),
            StrokeKind::Inside,
        );
        painter.rect_stroke(
            rect.shrink(3.0),
            8.0,
            Stroke::new(1.0, THEME.line),
            StrokeKind::Inside,
        );
        painter.rect_filled(
            Rect::from_min_max(rect.min, pos2(rect.max.x, rect.min.y + 1.0)),
            0.0,
            THEME.accent.linear_multiply(0.4),
        );

        let dot = pos2(rect.center().x, rect.min.y + 28.0);
        let pulse = (time * 1.6).sin() * 0.5 + 0.5;
        painter.circle_stroke(
            dot,
            8.0 + pulse * 4.0,
            Stroke::new(1.0, Color32::from_rgba_unmultiplied(47, 163, 107, 50)),
        );
        painter.circle_filled(dot, 4.0, THEME.accent);

        painter.text(
            pos2(rect.center().x, rect.min.y + 54.0),
            Align2::CENTER_CENTER,
            if self.lock.login {
                tr("系 统 登 录 // LOGIN", "SYSTEM LOGIN")
            } else {
                tr("会 话 已 锁 定 // LOCKED", "SESSION LOCKED")
            },
            FontId::monospace(12.0),
            THEME.accent,
        );
        painter.text(
            pos2(rect.center().x, rect.min.y + 76.0),
            Align2::CENTER_CENTER,
            match auth::session_user() {
                Some(user) => format!(
                    "{}@blackk · {}",
                    user.name,
                    tr("输入任意系统账号可切换用户", "SIGN IN TO SWITCH USER")
                ),
                None => tr(
                    "输入系统账号和密码（支持 root / 普通用户）",
                    "ENTER A SYSTEM ACCOUNT (ROOT OR REGULAR USER)",
                )
                .to_string(),
            },
            FontId::monospace(8.5),
            THEME.muted,
        );

        // Username field.
        let user_field = Rect::from_min_size(
            pos2(rect.min.x + 26.0, rect.min.y + 94.0),
            vec2(rect.width() - 52.0, 32.0),
        );
        let user_hovered = self
            .cursor
            .is_some_and(|cursor| user_field.contains(cursor));
        let user_focused = self.lock.focus == LockField::User;
        painter.rect_filled(user_field, 5.0, Color32::from_rgb(3, 10, 8));
        painter.rect_stroke(
            user_field,
            5.0,
            Stroke::new(
                if user_focused { 1.5 } else { 1.0 },
                if user_focused || user_hovered {
                    THEME.accent
                } else {
                    THEME.line
                },
            ),
            StrokeKind::Inside,
        );
        painter.text(
            pos2(user_field.min.x + 10.0, user_field.center().y),
            Align2::LEFT_CENTER,
            "USR",
            FontId::monospace(8.0),
            THEME.muted,
        );
        if self.lock.username.is_empty() {
            painter.text(
                pos2(user_field.min.x + 42.0, user_field.center().y),
                Align2::LEFT_CENTER,
                tr("用户名…", "USERNAME…"),
                FontId::monospace(10.0),
                THEME.muted,
            );
        } else {
            painter.text(
                pos2(user_field.min.x + 42.0, user_field.center().y),
                Align2::LEFT_CENTER,
                &self.lock.username,
                FontId::monospace(10.5),
                THEME.text,
            );
        }
        if user_focused && self.lock.pending.is_none() && (time * 2.0) % 1.0 < 0.55 {
            let caret_x = user_field.min.x + 44.0 + self.lock.username.chars().count() as f32 * 7.0;
            painter.line_segment(
                [
                    pos2(caret_x, user_field.center().y - 8.0),
                    pos2(caret_x, user_field.center().y + 8.0),
                ],
                Stroke::new(1.5, THEME.accent),
            );
        }
        self.lock_user_field = user_field;

        // Password field.
        let field = Rect::from_min_size(
            pos2(rect.min.x + 26.0, rect.min.y + 136.0),
            vec2(rect.width() - 52.0, 32.0),
        );
        let field_hovered = self.cursor.is_some_and(|cursor| field.contains(cursor));
        let field_focused = self.lock.focus == LockField::Password;
        painter.rect_filled(field, 5.0, Color32::from_rgb(3, 10, 8));
        painter.rect_stroke(
            field,
            5.0,
            Stroke::new(
                if field_focused { 1.5 } else { 1.0 },
                if field_focused || field_hovered {
                    THEME.accent
                } else {
                    THEME.line
                },
            ),
            StrokeKind::Inside,
        );
        painter.text(
            pos2(field.min.x + 10.0, field.center().y),
            Align2::LEFT_CENTER,
            "PWD",
            FontId::monospace(8.0),
            THEME.muted,
        );
        let dots_x = field.min.x + 42.0;
        if self.lock.password.is_empty() {
            painter.text(
                pos2(dots_x, field.center().y),
                Align2::LEFT_CENTER,
                if self.lock.pending.is_some() {
                    tr("验证中…", "VERIFYING…")
                } else {
                    tr("密码…", "PASSWORD…")
                },
                FontId::monospace(10.0),
                THEME.muted,
            );
        } else {
            let count = self.lock.password.chars().count().min(26);
            for index in 0..count {
                painter.circle_filled(
                    pos2(dots_x + index as f32 * 11.0 + 4.0, field.center().y),
                    3.0,
                    THEME.text,
                );
            }
        }
        if field_focused && self.lock.pending.is_none() && (time * 2.0) % 1.0 < 0.55 {
            let caret_x = dots_x + self.lock.password.chars().count().min(26) as f32 * 11.0;
            painter.line_segment(
                [
                    pos2(caret_x, field.center().y - 8.0),
                    pos2(caret_x, field.center().y + 8.0),
                ],
                Stroke::new(1.5, THEME.accent),
            );
        }
        self.lock_field = field;

        let status_y = field.max.y + 20.0;
        if let Some(error) = &self.lock.error {
            painter.text(
                pos2(rect.center().x, status_y),
                Align2::CENTER_CENTER,
                error,
                FontId::monospace(9.5),
                THEME.danger,
            );
        } else if self.lock.pending.is_some() {
            painter.text(
                pos2(rect.center().x, status_y),
                Align2::CENTER_CENTER,
                "VERIFYING // PAM",
                FontId::monospace(9.5),
                THEME.warn,
            );
        } else if self.lock.attempts > 0 {
            painter.text(
                pos2(rect.center().x, status_y),
                Align2::CENTER_CENTER,
                pick(
                    format!("失败 {} 次", self.lock.attempts),
                    format!("FAILED {} TIMES", self.lock.attempts),
                ),
                FontId::monospace(8.5),
                THEME.muted,
            );
        }

        let button =
            Rect::from_center_size(pos2(rect.center().x, status_y + 30.0), vec2(210.0, 32.0));
        let button_hovered = self.cursor.is_some_and(|cursor| button.contains(cursor));
        painter.rect_filled(
            button,
            5.0,
            if button_hovered {
                THEME.accent_dim
            } else {
                Color32::from_rgb(4, 16, 11)
            },
        );
        painter.rect_stroke(
            button,
            5.0,
            Stroke::new(1.0, THEME.accent),
            StrokeKind::Inside,
        );
        painter.text(
            button.center(),
            Align2::CENTER_CENTER,
            tr("登 录  [ENTER]", "SIGN IN  [ENTER]"),
            FontId::monospace(10.0),
            THEME.accent,
        );
        self.lock_unlock = button;

        painter.text(
            pos2(rect.center().x, rect.max.y - 14.0),
            Align2::CENTER_CENTER,
            tr(
                "TAB 切换 用户名/密码 · ENTER 登录 · SUPER+L 锁定",
                "TAB FIELD · ENTER SIGN IN · SUPER+L LOCK",
            ),
            FontId::monospace(8.0),
            THEME.muted,
        );

        if user_hovered || field_hovered {
            self.cursor_kind = CursorKind::Text;
        } else if button_hovered {
            self.cursor_kind = CursorKind::Hand;
        }
    }

    fn draw_windows(&mut self, ui: &egui::Ui, painter: &Painter, center: Rect) {
        let infos = visible_windows(
            self.wayland
                .as_ref()
                .map(|wayland| wayland.window_infos())
                .unwrap_or_default(),
        );
        let tiles: Vec<_> = infos
            .iter()
            .filter(|info| info.overlay.is_none())
            .cloned()
            .collect();
        if tiles.is_empty() {
            self.wl_rects.clear();
            self.wl_layout.clear();
            self.win_frames.clear();
            self.minimized_strip.clear();
            self.drag = None;
            return;
        }

        let area = center;
        let memory = self.win_memory.clone();
        for info in &tiles {
            // The first window after a launch claims the pending application,
            // so the status bar can show its icon instead of the raw title.
            if !self.win_states.contains_key(&info.id) {
                let pending = self.pending_app.take();
                if let Some(app) = pending
                    && self.app_icons.get(app).is_some_and(|icon| icon.is_some())
                {
                    self.window_apps.insert(info.id, app);
                }
            }
            // New windows reopen with the geometry remembered from the last
            // session (maximised the very first time), clamped to the current
            // workspace so a different interface scale cannot push them off
            // screen.
            self.win_states.entry(info.id).or_insert_with(|| {
                let bounds = center;
                let mut pos = memory.pos;
                let mut size = memory.size;
                if let Some(size) = size.as_mut() {
                    size.x = size.x.clamp(280.0, bounds.width());
                    size.y = size.y.clamp(160.0, (bounds.height() - 20.0).max(160.0));
                }
                if let (Some(pos), Some(size)) = (pos.as_mut(), size) {
                    pos.x = pos
                        .x
                        .clamp(bounds.min.x, (bounds.max.x - size.x).max(bounds.min.x));
                    pos.y = pos
                        .y
                        .clamp(bounds.min.y, (bounds.max.y - size.y).max(bounds.min.y));
                }
                WinState {
                    pos,
                    size,
                    maximized: memory.maximized,
                    minimized: false,
                    aspect: 0.0,
                    open: 0.0,
                }
            });
        }

        let effects = self.settings.window_effects;
        let dt = (self.last_time - self.anim_at).clamp(0.0, 0.1);
        self.anim_at = self.last_time;
        for state in self.win_states.values_mut() {
            if effects {
                state.open = (state.open + dt * 4.5).min(1.0);
            } else {
                state.open = 1.0;
            }
        }

        let mut minimized = Vec::new();
        let mut visible = Vec::new();
        for info in &tiles {
            let minimized_flag = self
                .win_states
                .get(&info.id)
                .map(|state| state.minimized)
                .unwrap_or(false);
            if minimized_flag {
                minimized.push(info.clone());
            } else {
                visible.push(info.clone());
            }
        }

        let strip_height = if minimized.is_empty() { 0.0 } else { 22.0 };
        let work = Rect::from_min_max(area.min, pos2(area.max.x, area.max.y - strip_height));

        // Free movement and resizing across the whole screen, keeping the
        // frame fully inside it so the client never collapses at the edges.
        if let Some(drag) = self.drag.clone()
            && let Some(cursor) = self.cursor
            && let Some(state) = self.win_states.get_mut(&drag.id)
        {
            state.maximized = false;
            let mut size = state
                .size
                .unwrap_or_else(|| vec2(work.width() * 0.7, work.height() * 0.58));
            // A window that fills the screen in either axis is shrunk so it
            // can be dragged in both directions, like un-maximising on drag.
            let full_width = size.x >= work.width() * 0.95;
            let full_height = size.y >= work.height() * 0.92;
            if full_width || full_height {
                let width = if full_width {
                    work.width() * 0.68
                } else {
                    size.x
                };
                let height = if full_height {
                    work.height() * 0.72
                } else {
                    size.y
                };
                size = vec2(width, height);
            }
            match drag.mode {
                DragMode::Move => {
                    let mut position = cursor - drag.offset;
                    position.x = position
                        .x
                        .clamp(work.min.x, (work.max.x - size.x).max(work.min.x));
                    position.y = position
                        .y
                        .clamp(work.min.y, (work.max.y - size.y).max(work.min.y));
                    state.pos = Some(position);
                    state.size = Some(size);
                }
                DragMode::Resize => {
                    let start = drag.start;
                    let mut min = start.min;
                    let mut max = start.max;
                    if drag.edge & EDGE_LEFT != 0 {
                        min.x = cursor.x;
                    }
                    if drag.edge & EDGE_RIGHT != 0 {
                        max.x = cursor.x;
                    }
                    if drag.edge & EDGE_BOTTOM != 0 {
                        max.y = cursor.y;
                    }
                    if max.x - min.x < 280.0 {
                        if drag.edge & EDGE_LEFT != 0 {
                            min.x = max.x - 280.0;
                        } else {
                            max.x = min.x + 280.0;
                        }
                    }
                    if max.y - min.y < 160.0 {
                        if drag.edge & EDGE_BOTTOM != 0 {
                            min.y = max.y - 160.0;
                        } else {
                            max.y = min.y + 160.0;
                        }
                    }
                    min.x = min
                        .x
                        .clamp(work.min.x, (work.max.x - 280.0).max(work.min.x));
                    max.x = max.x.clamp((min.x + 280.0).min(work.max.x), work.max.x);
                    min.y = min
                        .y
                        .clamp(work.min.y, (work.max.y - 160.0).max(work.min.y));
                    max.y = max.y.clamp((min.y + 160.0).min(work.max.y), work.max.y);
                    state.pos = Some(min);
                    state.size = Some(vec2(max.x - min.x, max.y - min.y));
                }
            }
        }

        // Live client resize while dragging: re-render the app as the frame
        // changes instead of waiting for the mouse release.
        if let Some(drag) = self.drag.as_ref()
            && drag.mode == DragMode::Resize
            && self.last_time - self.client_sync_at > 0.12
            && let Some(size) = self.win_states.get(&drag.id).and_then(|state| state.size)
        {
            self.client_sync_at = self.last_time;
            let scale = self.ui_scale;
            let width = (size.x * scale).round().max(200.0) as u32;
            let height = ((size.y - 20.0) * scale).round().max(150.0) as u32;
            resize_x11_client(width, height);
        }

        let total_height: f32 = visible
            .iter()
            .filter(|info| {
                self.win_states
                    .get(&info.id)
                    .is_some_and(|state| !state.maximized && state.pos.is_none())
            })
            .map(|info| info.height.max(1) as f32)
            .sum::<f32>()
            .max(1.0);
        let focused = self
            .wl_focus
            .or_else(|| visible.first().map(|info| info.id));

        let mut rects = Vec::new();
        let mut tile_layout = Vec::new();
        let mut frames = Vec::new();
        let mut top = work.min.y;

        for info in &visible {
            let state = self.win_states.get(&info.id).cloned().unwrap_or_default();
            let frame = if state.maximized {
                work
            } else if let Some(position) = state.pos {
                Rect::from_min_size(
                    position,
                    state
                        .size
                        .unwrap_or_else(|| vec2(work.width() * 0.7, work.height() * 0.58)),
                )
            } else {
                let row_height = work.height() * info.height.max(1) as f32 / total_height;
                let rect = Rect::from_min_max(
                    pos2(work.min.x, top),
                    pos2(work.max.x, top + row_height - 4.0),
                );
                top += row_height;
                rect
            };
            // Open animation: scale up and slide into place.
            let frame = if effects && state.open < 1.0 {
                let ease = 1.0 - (1.0 - state.open).powi(3);
                let center = frame.center();
                Rect::from_center_size(
                    center + vec2(0.0, (1.0 - ease) * 18.0),
                    frame.size() * (0.9 + 0.1 * ease),
                )
            } else {
                frame
            };
            let radius = if effects { 8.0 } else { 0.0 };
            if effects {
                for (spread, offset, alpha) in [(14.0, 9.0, 24u8), (8.0, 5.0, 42), (3.0, 2.0, 70)] {
                    let shadow = Rect::from_min_max(
                        pos2(frame.min.x - spread, frame.min.y - spread + offset),
                        pos2(frame.max.x + spread, frame.max.y + spread + offset),
                    );
                    painter.rect_filled(
                        shadow,
                        radius + spread * 0.6,
                        Color32::from_rgba_unmultiplied(0, 0, 0, alpha),
                    );
                }
            }
            // Pure-black chrome with green window controls.
            painter.rect_filled(frame, radius, Color32::BLACK);
            let title_height = 20.0f32.min((frame.height() - 8.0).max(0.0));
            let titlebar =
                Rect::from_min_max(frame.min, pos2(frame.max.x, frame.min.y + title_height));
            painter.line_segment(
                [
                    pos2(frame.min.x, titlebar.max.y),
                    pos2(frame.max.x, titlebar.max.y),
                ],
                Stroke::new(1.0, THEME.line),
            );
            painter.rect_stroke(
                frame,
                radius,
                Stroke::new(2.0, Color32::BLACK),
                egui::StrokeKind::Inside,
            );
            painter.rect_stroke(
                frame.shrink(1.0),
                (radius - 1.0).max(0.0),
                Stroke::new(
                    1.0,
                    if Some(info.id) == focused {
                        THEME.accent_dim
                    } else {
                        Color32::from_rgb(6, 14, 10)
                    },
                ),
                egui::StrokeKind::Inside,
            );
            if !state.maximized && frame.height() > 40.0 {
                for step in 0..3 {
                    let d = 4.0 + step as f32 * 3.0;
                    painter.line_segment(
                        [
                            pos2(frame.max.x - d, frame.max.y - 4.0),
                            pos2(frame.max.x - 4.0, frame.max.y - d),
                        ],
                        Stroke::new(1.0, THEME.accent_dim),
                    );
                }
            }
            painter.text(
                pos2(frame.min.x + 8.0, titlebar.center().y),
                Align2::LEFT_CENTER,
                format!(
                    "{} // {}x{}",
                    clamp_text(&info.title, 34),
                    info.width,
                    info.height
                ),
                FontId::monospace(9.0),
                THEME.muted,
            );

            let button_y = titlebar.center().y;
            let close_rect =
                Rect::from_center_size(pos2(frame.max.x - 12.0, button_y), vec2(15.0, 15.0));
            let max_rect =
                Rect::from_center_size(pos2(frame.max.x - 31.0, button_y), vec2(15.0, 15.0));
            let min_rect =
                Rect::from_center_size(pos2(frame.max.x - 50.0, button_y), vec2(15.0, 15.0));
            let buttons = [
                (min_rect, WinButton::Minimize),
                (max_rect, WinButton::Maximize),
                (close_rect, WinButton::Close),
            ];
            for (rect, kind) in buttons {
                let hovered = self.cursor.is_some_and(|cursor| rect.contains(cursor));
                draw_win_glyph(painter, rect, kind, hovered);
            }

            let slot = Rect::from_min_max(
                pos2(frame.min.x + 1.0, titlebar.max.y + 1.0),
                pos2(frame.max.x - 1.0, frame.max.y - 1.0),
            );
            let image_rect = if info.width > 0 && info.height > 0 && slot.height() > 0.0 {
                let scale =
                    (slot.width() / info.width as f32).min(slot.height() / info.height as f32);
                Rect::from_center_size(
                    slot.center(),
                    vec2(info.width as f32 * scale, info.height as f32 * scale),
                )
            } else {
                slot
            };
            let corner_px = if effects && radius > 0.0 && info.width > 0 && image_rect.width() > 1.0
            {
                (radius - 1.0) * info.width as f32 / image_rect.width()
            } else {
                0.0
            };
            if let Some(texture) = self.wl_texture(ui, info, corner_px) {
                painter.image(
                    texture.id(),
                    image_rect,
                    Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                    Color32::WHITE,
                );
            }

            rects.push((info.id, image_rect));
            tile_layout.push((
                info.id,
                image_rect.min.x,
                image_rect.min.y,
                image_rect.width(),
                image_rect.height(),
            ));
            frames.push(WinFrame {
                id: info.id,
                frame,
                titlebar,
                buttons,
                buf: vec2(info.width as f32, info.height as f32),
            });
        }

        // Popups are composited over their parent surface.
        let mut drawn = rects.clone();
        let mut overlay_layout = Vec::new();
        for info in infos.iter().filter(|info| info.overlay.is_some()) {
            let Some(overlay) = info.overlay else {
                continue;
            };
            let Some((_, parent_rect)) = drawn.iter().find(|(id, _)| *id == overlay.parent) else {
                continue;
            };
            let Some(parent) = infos.iter().find(|entry| entry.id == overlay.parent) else {
                continue;
            };
            if parent.width == 0 || parent.height == 0 {
                continue;
            }
            let sx = parent_rect.width() / parent.width as f32;
            let sy = parent_rect.height() / parent.height as f32;
            let rect = Rect::from_min_size(
                pos2(
                    parent_rect.min.x + overlay.dx as f32 * sx,
                    parent_rect.min.y + overlay.dy as f32 * sy,
                ),
                vec2(info.width as f32 * sx, info.height as f32 * sy),
            );
            if let Some(texture) = self.wl_texture(ui, info, 0.0) {
                painter.image(
                    texture.id(),
                    rect,
                    Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                    Color32::WHITE,
                );
            }
            painter.rect_stroke(
                rect,
                0.0,
                Stroke::new(1.0, THEME.line),
                egui::StrokeKind::Inside,
            );
            drawn.push((info.id, rect));
            overlay_layout.push((info.id, rect.min.x, rect.min.y, rect.width(), rect.height()));
        }

        // Minimized windows collapse into a strip at the bottom of the centre.
        self.minimized_strip.clear();
        if !minimized.is_empty() {
            let strip = Rect::from_min_max(
                pos2(area.min.x, area.max.y - 19.0),
                pos2(area.max.x, area.max.y),
            );
            painter.rect_filled(strip, 2.0, Color32::BLACK);
            painter.rect_stroke(
                strip,
                2.0,
                Stroke::new(1.0, THEME.line),
                egui::StrokeKind::Inside,
            );
            let mut x = strip.min.x + 4.0;
            for info in &minimized {
                let width = (frame_label_width(&info.title) + 20.0).min(150.0);
                if x + width > strip.max.x {
                    break;
                }
                let chip = Rect::from_min_size(pos2(x, strip.min.y + 2.0), vec2(width, 15.0));
                let hovered = self.cursor.is_some_and(|cursor| chip.contains(cursor));
                painter.rect_filled(
                    chip,
                    2.0,
                    if hovered {
                        THEME.panel_alt
                    } else {
                        Color32::BLACK
                    },
                );
                painter.rect_stroke(
                    chip,
                    2.0,
                    Stroke::new(1.0, THEME.accent_dim),
                    egui::StrokeKind::Inside,
                );
                painter.text(
                    pos2(chip.min.x + 6.0, chip.center().y),
                    Align2::LEFT_CENTER,
                    clamp_text(&info.title, 18),
                    FontId::monospace(8.0),
                    THEME.accent,
                );
                self.minimized_strip.push((info.id, chip));
                x += width + 4.0;
            }
        }

        self.wl_rects = drawn;
        self.win_frames = frames;
        // First frame for a new window: tell the X11 client the size we are
        // going to present so it renders 1:1 instead of being stretched.
        if self.drag.is_none() {
            let scale = self.ui_scale;
            let fresh: Vec<(u64, u32, u32)> = self
                .win_frames
                .iter()
                .filter(|frame| !self.synced_windows.contains(&frame.id))
                .map(|frame| {
                    (
                        frame.id,
                        (frame.frame.width() * scale).round().max(200.0) as u32,
                        ((frame.frame.height() - 20.0) * scale).round().max(150.0) as u32,
                    )
                })
                .collect();
            for (id, width, height) in fresh {
                self.synced_windows.insert(id);
                resize_x11_client(width, height);
            }
        }
        let live_ids: Vec<u64> = infos.iter().map(|info| info.id).collect();
        self.wl_textures.retain(|id, _| live_ids.contains(id));
        self.win_states.retain(|id, _| live_ids.contains(id));
        self.window_apps.retain(|id, _| live_ids.contains(id));
        self.synced_windows.retain(|id| live_ids.contains(id));
        if self
            .wl_focus
            .is_some_and(|focus| !live_ids.contains(&focus))
        {
            self.wl_focus = None;
        }
        if self
            .drag
            .as_ref()
            .is_some_and(|drag| !live_ids.contains(&drag.id))
        {
            self.drag = None;
        }
        // Overlays come first so pointer hit-testing prefers them.
        let mut layout = overlay_layout;
        layout.extend(tile_layout);
        if layout != self.wl_layout {
            if let Some(wayland) = self.wayland.as_ref() {
                wayland.set_layout(
                    layout
                        .iter()
                        .map(|(id, x, y, width, height)| WindowLayout {
                            id: *id,
                            x: *x,
                            y: *y,
                            width: *width,
                            height: *height,
                            pixel_ratio: self.ui_scale,
                        })
                        .collect(),
                );
            }
            self.wl_layout = layout;
        }
    }

    /// Window texture for `info`, rounded at the bottom corners by `corner`
    /// texture pixels (0 disables the mask for popups/overlays).
    fn wl_texture(
        &mut self,
        ui: &egui::Ui,
        info: &WindowInfo,
        corner: f32,
    ) -> Option<TextureHandle> {
        let stale = self
            .wl_textures
            .get(&info.id)
            .map(|(version, radius, _)| *version != info.version || (*radius - corner).abs() > 0.5)
            .unwrap_or(true);
        if stale
            && let Some((width, height, mut pixels)) = self
                .wayland
                .as_ref()
                .and_then(|wayland| wayland.copy_pixels(info.id))
            && width > 0
            && height > 0
        {
            if corner > 0.5 {
                mask_bottom_corners(&mut pixels, width, height, corner);
            }
            let image = egui::ColorImage::from_rgba_unmultiplied(
                [width as usize, height as usize],
                &pixels,
            );
            let texture = ui.ctx().load_texture(
                format!("wl-window-{}", info.id),
                image,
                egui::TextureOptions::NEAREST,
            );
            self.wl_textures
                .insert(info.id, (info.version, corner, texture));
        }
        self.wl_textures
            .get(&info.id)
            .map(|(_, _, texture)| texture.clone())
    }

    pub fn take_vt_request(&mut self) -> Option<u32> {
        self.vt_request.take()
    }

    /// True once after SUPER+R was pressed.
    pub fn take_record_toggle(&mut self) -> bool {
        std::mem::take(&mut self.record_toggle)
    }

    /// True once after PrintScreen was pressed.
    pub fn take_screenshot_request(&mut self) -> bool {
        std::mem::take(&mut self.screenshot_requested)
    }

    /// Reflects the recorder state in the top-bar REC badge.
    pub fn set_recording(&mut self, active: bool) {
        if active && !self.recording {
            self.record_since = self.last_time;
        }
        self.recording = active;
    }

    pub fn set_input_grabbed(&mut self, grabbed: bool) {
        self.input.set_grabbed(grabbed);
    }

    pub fn flush_input(&mut self) {
        let _ = self.input.poll();
    }

    /// Frame budget for the current state, driven by the settings panel.
    pub fn frame_budget(&self) -> Duration {
        self.settings.frame_budget(self.busy())
    }

    /// Effective interface scale for a physical framebuffer size.
    pub fn ui_scale_factor(&self, width: f32, height: f32) -> f32 {
        self.settings.ui_scale_factor(width, height)
    }

    /// True while something on screen needs a fast refresh (menus, dragging,
    /// or live application windows). The idle desktop can drop to a lower rate.
    pub fn busy(&self) -> bool {
        self.start_open
            || self.context_open
            || self.settings_open
            || self.drag.is_some()
            || self.icon_drag.is_some()
            || !self.pressed.is_empty()
            || self
                .wayland
                .as_ref()
                .is_some_and(|wayland| wayland.has_windows())
    }

    fn lock_session(&mut self) {
        self.start_open = false;
        self.context_open = false;
        self.settings_open = false;
        self.tray_open = false;
        self.power_open = false;
        self.power_confirm = None;
        self.map_open = false;
        self.tm_open = false;
        self.wifi_open = false;
        self.wifi_target = None;
        self.wifi_password.clear();
        self.notif_open = false;
        self.drag = None;
        self.pressed.clear();
        self.lock.active = true;
        self.lock.login = false;
        self.lock.focus = LockField::Password;
        self.lock.username = auth::session_user()
            .map(|user| user.name)
            .unwrap_or_else(auth::current_user);
        self.lock.password.clear();
        self.lock.error = None;
        self.lock.pending = None;
        self.lock_since = self.last_time;
        self.flush_input();
        self.notify("SESSION", tr("桌面已锁定", "Desktop locked"), THEME.cyan);
    }

    fn unlock_session(&mut self) {
        self.lock.active = false;
        self.lock.login = false;
        self.lock.focus = LockField::Password;
        self.lock.password.clear();
        self.lock.error = None;
        self.lock.attempts = 0;
        self.flush_input();
    }

    fn submit_unlock(&mut self) {
        if self.lock.pending.is_some() {
            return;
        }
        let user = if self.lock.username.trim().is_empty() {
            auth::default_login_user()
        } else {
            self.lock.username.trim().to_string()
        };
        if self.lock.password.is_empty() {
            self.lock.error = Some(tr("请输入密码", "Password required").to_string());
            return;
        }
        if auth::lookup_user(&user).is_none() {
            self.lock.error = Some(pick(
                format!("用户不存在: {user}"),
                format!("No such user: {user}"),
            ));
            return;
        }
        let password = std::mem::take(&mut self.lock.password);
        let (tx, rx) = mpsc::channel();
        let account = user.clone();
        std::thread::spawn(move || {
            let _ = tx.send(auth::verify(&account, &password).map(|()| account));
        });
        self.lock.pending = Some(rx);
        self.lock.error = None;
    }

    fn poll_unlock(&mut self) {
        let Some(rx) = self.lock.pending.as_ref() else {
            return;
        };
        match rx.try_recv() {
            Ok(Ok(user)) => {
                self.lock.pending = None;
                let same = auth::session_user()
                    .map(|current| current.name == user)
                    .unwrap_or(false);
                if same {
                    self.unlock_session();
                } else {
                    match auth::switch_session(&user) {
                        Ok(record) => {
                            auth::set_session_user(Some(record.clone()));
                            self.apply_session_user(&record);
                            self.unlock_session();
                            self.notify(
                                "SESSION",
                                &pick(
                                    format!("已登录为 {}", record.name),
                                    format!("Signed in as {}", record.name),
                                ),
                                THEME.accent,
                            );
                        }
                        Err(message) => {
                            self.lock.error = Some(message);
                            self.lock.attempts += 1;
                        }
                    }
                }
            }
            Ok(Err(message)) => {
                self.lock.pending = None;
                self.lock.error = Some(message);
                self.lock.attempts += 1;
            }
            Err(TryRecvError::Disconnected) => {
                self.lock.pending = None;
                self.lock.error =
                    Some(tr("认证线程异常", "Authentication thread failed").to_string());
            }
            Err(TryRecvError::Empty) => {}
        }
    }

    /// Switches the desktop UI, preferences and child credentials to `user`.
    fn apply_session_user(&mut self, user: &auth::UserRecord) {
        // Settings, app discovery, home folders and spawned shells all read
        // these variables, so point the process environment at the account.
        unsafe {
            std::env::set_var("HOME", &user.home);
            std::env::set_var("USER", &user.name);
            std::env::set_var("LOGNAME", &user.name);
            std::env::set_var("SHELL", &user.shell);
        }
        self.settings = Settings::load();
        theme::set_accent(theme::accent_rgb(&self.settings.accent));
        self.cursor_style = match self.settings.cursor_style.as_str() {
            "白色" => CursorStyle::White,
            "实心" => CursorStyle::Solid,
            _ => CursorStyle::Accent,
        };
        self.sound = Sound::new(
            self.settings.sound,
            SoundPack::from_settings(&self.settings.sound_pack),
        );
        self.wallpaper_path = self.settings.wallpaper.clone();
        self.wallpaper = None;
        self.wallpaper_thumbs.clear();
        self.refresh_wallpapers();
        self.files_dir = home_dir();
        self.files.clear();
        self.files_scroll = 0;
        self.files_at = -10.0;
        let mut apps = discover();
        self.app_groups = discover_groups(&mut apps, i18n::lang() == i18n::Lang::Zh);
        self.app_icons = vec![None; apps.len()];
        self.app_icons_ready = false;
        self.apps = apps;
        self.dock = dock_from_settings(&self.settings.dock, &self.apps)
            .unwrap_or_else(|| default_dock(&self.apps));
        self.launcher_offset = 0;
        self.terminal = Terminal::spawn(80, 24);
        self.lock.username = user.name.clone();
    }

    fn apply_setting(&mut self, action: SettingAction) {
        match action {
            SettingAction::Tab(index) => {
                self.settings_tab = index.min(SETTINGS_TABS.len() - 1);
                if self.settings_tab == SETTINGS_TABS.len() - 1 {
                    self.refresh_wallpapers();
                }
                return;
            }
            SettingAction::Fps(fps) => self.settings.fps_cap = fps,
            SettingAction::Idle(fps) => self.settings.idle_fps = fps,
            SettingAction::Bar(index) => {
                let edge = match index {
                    0 => BarEdge::Top,
                    1 => BarEdge::Bottom,
                    2 => BarEdge::Left,
                    _ => BarEdge::Right,
                };
                self.settings.toggle_bar(edge);
            }
            SettingAction::CursorSize(index) => {
                self.settings.cursor_scale = match index {
                    1 => 1.3,
                    2 => 1.6,
                    _ => 1.0,
                };
            }
            SettingAction::CursorStyle(index) => {
                self.settings.set_cursor_style_index(index);
                self.cursor_style = match index {
                    1 => CursorStyle::White,
                    2 => CursorStyle::Solid,
                    _ => CursorStyle::Accent,
                };
            }
            SettingAction::Pin(index) => {
                if let Some(app) = self.apps.get(index) {
                    let name = app.name.clone();
                    self.settings.toggle_pinned(&name);
                }
            }
            SettingAction::LockStart(on) => self.settings.lock_on_start = on,
            SettingAction::Accent(index) => {
                if let Some((name, rgb)) = theme::ACCENTS.get(index) {
                    self.settings.accent = name.to_string();
                    theme::set_accent(*rgb);
                }
            }
            SettingAction::Wallpaper(index) => {
                if let Some(path) = self.wallpapers.get(index) {
                    let path = path.to_string_lossy().to_string();
                    self.settings.wallpaper = Some(path.clone());
                    self.wallpaper_path = Some(path);
                    self.wallpaper = None;
                }
            }
            SettingAction::WallpaperNone => {
                self.settings.wallpaper = None;
                self.wallpaper_path = None;
                self.wallpaper = None;
                self.wallpaper_picker = None;
            }
            SettingAction::WallpaperPick => {
                self.wallpaper_picker = Some(WallpaperPicker::new(home_dir()));
            }
            SettingAction::Keyboard(on) => {
                self.settings.keyboard = on;
                if !on {
                    self.keyboard_hits.clear();
                }
            }
            SettingAction::LockNow => {
                self.settings_open = false;
                self.lock_session();
                return;
            }
            SettingAction::KeyEffect(index) => self.settings.set_key_effect_index(index),
            SettingAction::UiScale(index) => self.settings.set_ui_scale_index(index),
            SettingAction::Sound(on) => {
                self.settings.sound = on;
                self.sound.set_enabled(on);
                if on {
                    self.sound.play(SoundKind::Toggle);
                }
            }
            SettingAction::Close => {
                self.settings_open = false;
                return;
            }
            SettingAction::TerminalExternal(on) => self.settings.terminal_external = on,
            SettingAction::TerminalBg(index) => self.settings.set_terminal_bg_index(index),
            SettingAction::TerminalAlpha(value) => {
                self.settings.terminal_alpha = value.clamp(5, 100);
            }
            SettingAction::WindowEffects(on) => self.settings.window_effects = on,
            SettingAction::SoundPack(index) => {
                self.settings.set_sound_pack_index(index);
                self.sound
                    .set_pack(SoundPack::from_settings(&self.settings.sound_pack));
            }
        }
        self.settings.save();
    }

    /// Picks the mouse cursor shape for whatever is under the pointer.
    fn hover_cursor(&self) -> CursorKind {
        let Some(cursor) = self.cursor else {
            return CursorKind::Arrow;
        };
        if let Some(drag) = &self.drag {
            return match drag.mode {
                DragMode::Move => CursorKind::Move,
                DragMode::Resize => resize_cursor_for(drag.edge),
            };
        }
        if self
            .icon_drag
            .as_ref()
            .is_some_and(|drag| (cursor - drag.start).length() > 8.0)
        {
            return CursorKind::Move;
        }
        if let Some(picker) = self.wallpaper_picker.as_ref() {
            let over = picker.close.contains(cursor)
                || picker.hits.iter().any(|(_, rect)| rect.contains(cursor));
            return if over {
                CursorKind::Hand
            } else {
                CursorKind::Arrow
            };
        }
        if self.tm_open {
            let over = self.tm_close.contains(cursor)
                || self.tm_kill.contains(cursor)
                || self.tm_hits.iter().any(|(_, rect)| rect.contains(cursor));
            return if over {
                CursorKind::Hand
            } else {
                CursorKind::Arrow
            };
        }
        if self.map_open {
            return if self.map_hits.close.contains(cursor) {
                CursorKind::Hand
            } else {
                CursorKind::Arrow
            };
        }
        if self.wifi_open {
            let over = self.wifi_refresh.contains(cursor)
                || self.wifi_disconnect.contains(cursor)
                || self.wifi_close.contains(cursor)
                || self.wifi_connect.contains(cursor)
                || self.wifi_cancel.contains(cursor)
                || self.wifi_hits.iter().any(|(_, rect)| rect.contains(cursor));
            return if over {
                CursorKind::Hand
            } else {
                CursorKind::Arrow
            };
        }
        if self.notif_open {
            let over = self.notif_close.contains(cursor) || self.notif_clear.contains(cursor);
            return if over {
                CursorKind::Hand
            } else {
                CursorKind::Arrow
            };
        }
        if self.power_open {
            return if self
                .power_hits
                .iter()
                .any(|(_, rect)| rect.contains(cursor))
            {
                CursorKind::Hand
            } else {
                CursorKind::Arrow
            };
        }
        if self.settings_open {
            return if self
                .settings_hits
                .iter()
                .any(|(_, rect)| rect.contains(cursor))
            {
                CursorKind::Hand
            } else {
                CursorKind::Arrow
            };
        }
        if self.context_open {
            return if self
                .context_hits
                .iter()
                .any(|(_, rect)| rect.contains(cursor))
            {
                CursorKind::Hand
            } else {
                CursorKind::Arrow
            };
        }
        if self.start_open {
            let over_item = self
                .start_item_hits
                .iter()
                .any(|(_, rect)| rect.contains(cursor))
                || self
                    .start_category_hits
                    .iter()
                    .any(|(_, rect)| rect.contains(cursor));
            return if over_item {
                CursorKind::Hand
            } else {
                CursorKind::Arrow
            };
        }
        if self.tray_open {
            if self
                .tray_app_hits
                .iter()
                .any(|(_, rect)| rect.contains(cursor))
            {
                return CursorKind::Hand;
            }
            if self.tray_rect.contains(cursor) {
                return CursorKind::Arrow;
            }
        }
        for bar in &self.status_bars {
            if !bar.rect.contains(cursor) {
                continue;
            }
            let over_button = bar.start.contains(cursor)
                || bar.show_desktop.contains(cursor)
                || bar.settings.contains(cursor)
                || bar.lock.contains(cursor)
                || bar.tray.contains(cursor)
                || bar.wifi.contains(cursor)
                || bar.bell.contains(cursor)
                || bar.pinned.iter().any(|(_, rect)| rect.contains(cursor))
                || bar.tasks.iter().any(|(_, rect)| rect.contains(cursor))
                || bar.tray_apps.iter().any(|(_, rect)| rect.contains(cursor));
            return if over_button {
                CursorKind::Hand
            } else {
                CursorKind::Arrow
            };
        }
        if self
            .minimized_strip
            .iter()
            .any(|(_, rect)| rect.contains(cursor))
        {
            return CursorKind::Hand;
        }
        for frame in &self.win_frames {
            if frame.buttons.iter().any(|(rect, _)| rect.contains(cursor)) {
                return CursorKind::Hand;
            }
            if frame.titlebar.contains(cursor) {
                return CursorKind::Move;
            }
            if window_edges(frame.frame, cursor, 12.0) != 0 {
                return resize_cursor_for(window_edges(frame.frame, cursor, 12.0));
            }
        }
        if self
            .win_frames
            .iter()
            .any(|frame| frame.frame.contains(cursor))
        {
            return CursorKind::Arrow;
        }
        if self.cpu_rect.contains(cursor) {
            return CursorKind::Hand;
        }
        if self.globe_rect.contains(cursor) {
            return CursorKind::Hand;
        }
        if self
            .keyboard_hits
            .iter()
            .any(|(_, rect)| rect.contains(cursor))
        {
            return CursorKind::Hand;
        }
        if self
            .dock_rects
            .iter()
            .any(|(_, rect)| rect.contains(cursor))
            || self.files_hit.iter().any(|(_, rect)| rect.contains(cursor))
        {
            return CursorKind::Hand;
        }
        if self.terminal.is_some() && self.center_rect.contains(cursor) {
            return CursorKind::Text;
        }
        CursorKind::Arrow
    }
}

/// Asks Xwayland to resize the focused X11 client so the app re-renders and
/// reflows at the HUD window's content size instead of being stretched.
///
/// `xdotool windowsize` needs an explicit window id: the chained form
/// `getactivewindow windowsize W H` mistakes the width for a window and is a
/// silent no-op, which used to leave every client at its initial size.
fn resize_x11_client(width: u32, height: u32) {
    std::thread::spawn(move || {
        let Some(id) = x11_client_id() else {
            return;
        };
        let _ = std::process::Command::new("xdotool")
            .args(["windowsize", &id, &width.to_string(), &height.to_string()])
            .env("DISPLAY", ":0")
            .output();
    });
}

/// Finds the X11 toplevel managed by the HUD, falling back to the active one.
fn x11_client_id() -> Option<String> {
    let search = std::process::Command::new("xdotool")
        .args(["search", "--onlyvisible", "--name", "^x11-window$"])
        .env("DISPLAY", ":0")
        .output()
        .ok()?;
    if let Ok(text) = String::from_utf8(search.stdout)
        && let Some(line) = text.lines().find(|line| !line.trim().is_empty())
    {
        return Some(line.trim().to_string());
    }
    let active = std::process::Command::new("xdotool")
        .args(["getactivewindow"])
        .env("DISPLAY", ":0")
        .output()
        .ok()?;
    String::from_utf8(active.stdout)
        .ok()
        .and_then(|text| text.lines().next().map(|line| line.trim().to_string()))
        .filter(|line| !line.is_empty())
}

/// Runs a session command (shutdown/reboot) detached from the render loop.
fn spawn_system(command: &str) {
    let _ = std::process::Command::new("sh")
        .args(["-c", command])
        .spawn();
}

/// Sends wheel clicks to the focused X11 window at app-local coordinates,
/// which is what Xwayland applications actually scroll on.
fn wheel_x11_client(x: i32, y: i32, delta: i32) {
    let button = if delta > 0 { "4" } else { "5" };
    let repeat = delta.unsigned_abs().clamp(1, 8).to_string();
    std::thread::spawn(move || {
        let _ = std::process::Command::new("xdotool")
            .args([
                "getactivewindow",
                "mousemove",
                "--window",
                "%1",
                &x.to_string(),
                &y.to_string(),
                "click",
                "--repeat",
                &repeat,
                "--delay",
                "30",
                button,
            ])
            .env("DISPLAY", ":0")
            .output();
    });
}

fn modifier_mask(pressed: &HashSet<u16>) -> u32 {
    let has = |codes: &[u16]| codes.iter().any(|code| pressed.contains(code));
    let mut mask = 0;
    if has(&[42, 54]) {
        mask |= 1; // shift
    }
    if has(&[29, 97]) {
        mask |= 4; // control
    }
    if has(&[56, 100]) {
        mask |= 8; // alt
    }
    if has(&[125, 126]) {
        mask |= 64; // super
    }
    mask
}

/// Colours used to paint the software cursor for the selected preset.
#[derive(Clone, Copy)]
struct CursorPaint {
    stroke: Color32,
    fill: Color32,
}

fn cursor_paint(style: CursorStyle) -> CursorPaint {
    match style {
        CursorStyle::Accent => CursorPaint {
            stroke: THEME.accent,
            fill: Color32::BLACK,
        },
        CursorStyle::White => CursorPaint {
            stroke: Color32::WHITE,
            fill: Color32::BLACK,
        },
        CursorStyle::Solid => CursorPaint {
            stroke: Color32::BLACK,
            fill: Color32::WHITE,
        },
    }
}

/// Rounds the bottom corners of a straight-alpha RGBA window texture in place.
fn mask_bottom_corners(pixels: &mut [u8], width: u32, height: u32, corner: f32) {
    let w = width as usize;
    let h = height as usize;
    if w < 4 || h < 4 || pixels.len() < w * h * 4 {
        return;
    }
    let r = corner.min(w as f32 * 0.5).min(h as f32 * 0.5);
    if r <= 0.5 {
        return;
    }
    let (wf, hf) = (w as f32, h as f32);
    let top = ((hf - r).floor() as usize).min(h);
    for y in top..h {
        let dy = hf - (y as f32 + 0.5);
        for x in 0..w {
            let px = x as f32 + 0.5;
            let dx = if px < r {
                r - px
            } else if px > wf - r {
                px - (wf - r)
            } else {
                continue;
            };
            let dist = (dx * dx + dy * dy).sqrt();
            let alpha = if dist <= r - 0.5 {
                1.0
            } else if dist >= r + 0.5 {
                0.0
            } else {
                r + 0.5 - dist
            };
            if alpha < 1.0 {
                let index = (y * w + x) * 4 + 3;
                pixels[index] = ((pixels[index] as f32) * alpha).round() as u8;
            }
        }
    }
}

/// UV rectangle that crops an image of `size` to fill `target` without
/// stretching it (`object-fit: cover`).
fn cover_uv(size: egui::Vec2, target: Rect) -> Rect {
    let target_aspect = target.width() / target.height();
    let image_aspect = size.x / size.y;
    if image_aspect > target_aspect {
        let width = target_aspect / image_aspect;
        Rect::from_min_max(
            pos2((1.0 - width) / 2.0, 0.0),
            pos2((1.0 + width) / 2.0, 1.0),
        )
    } else {
        let height = image_aspect / target_aspect;
        Rect::from_min_max(
            pos2(0.0, (1.0 - height) / 2.0),
            pos2(1.0, (1.0 + height) / 2.0),
        )
    }
}

/// Bracket corners plus a faint outline, used for "add" tiles.
fn bracket_frame(painter: &Painter, rect: Rect, color: Color32) {
    let len = 7.0;
    let stroke = Stroke::new(1.0, color);
    for (corner, dx, dy) in [
        (rect.left_top(), vec2(len, 0.0), vec2(0.0, len)),
        (rect.right_top(), vec2(-len, 0.0), vec2(0.0, len)),
        (rect.left_bottom(), vec2(len, 0.0), vec2(0.0, -len)),
        (rect.right_bottom(), vec2(-len, 0.0), vec2(0.0, -len)),
    ] {
        painter.line_segment([corner, corner + dx], stroke);
        painter.line_segment([corner, corner + dy], stroke);
    }
    painter.rect_stroke(rect, 4.0, Stroke::new(1.0, THEME.line), StrokeKind::Inside);
}

fn draw_cursor(painter: &Painter, cursor: Pos2, kind: CursorKind, scale: f32, style: CursorStyle) {
    let s = scale.max(0.6);
    let paint = cursor_paint(style);
    match kind {
        CursorKind::Arrow => draw_arrow_cursor(painter, cursor, s, paint),
        CursorKind::Hand => draw_hand_cursor(painter, cursor, s, paint),
        CursorKind::Move => draw_move_cursor(painter, cursor, s, paint),
        CursorKind::Resize => draw_resize_cursor(painter, cursor, s, paint),
        CursorKind::ResizeH => draw_h_resize_cursor(painter, cursor, s, paint),
        CursorKind::ResizeV => draw_v_resize_cursor(painter, cursor, s, paint),
        CursorKind::Text => draw_text_cursor(painter, cursor, s, paint),
    }
}

fn draw_arrow_cursor(painter: &Painter, cursor: Pos2, s: f32, paint: CursorPaint) {
    let point = |x: f32, y: f32| cursor + vec2(x, y) * s;
    let head = vec![
        point(0.0, 0.0),
        point(0.0, 17.0),
        point(4.6, 12.4),
        point(7.4, 11.4),
        point(11.5, 11.8),
    ];
    let tail = vec![
        point(4.6, 12.4),
        point(6.9, 18.2),
        point(9.6, 17.1),
        point(7.4, 11.4),
    ];
    painter.add(Shape::convex_polygon(head, paint.fill, Stroke::NONE));
    painter.add(Shape::convex_polygon(tail, paint.fill, Stroke::NONE));

    let outline = [
        point(0.0, 0.0),
        point(0.0, 17.0),
        point(4.6, 12.4),
        point(6.9, 18.2),
        point(9.6, 17.1),
        point(7.4, 11.4),
        point(11.5, 11.8),
        point(0.0, 0.0),
    ];
    let stroke = Stroke::new((1.5 * s).min(2.6), paint.stroke);
    for pair in outline.windows(2) {
        painter.line_segment([pair[0], pair[1]], stroke);
    }
}

/// Pointing hand for buttons, launchers and menu items.
fn draw_hand_cursor(painter: &Painter, cursor: Pos2, s: f32, paint: CursorPaint) {
    let stroke = Stroke::new((1.3 * s).min(2.2), paint.stroke);
    let palm = Rect::from_min_size(cursor + vec2(2.5, 8.0) * s, vec2(11.5, 10.0) * s);
    painter.rect_filled(palm, 3.5 * s, paint.fill);
    painter.rect_stroke(palm, 3.5 * s, stroke, StrokeKind::Inside);
    let index = Rect::from_min_size(cursor + vec2(3.0, 0.0) * s, vec2(3.6, 10.0) * s);
    painter.rect_filled(index, 1.8 * s, paint.fill);
    painter.rect_stroke(index, 1.8 * s, stroke, StrokeKind::Inside);
    let middle = Rect::from_min_size(cursor + vec2(7.0, 3.0) * s, vec2(3.2, 7.0) * s);
    painter.rect_filled(middle, 1.6 * s, paint.fill);
    painter.rect_stroke(middle, 1.6 * s, stroke, StrokeKind::Inside);
    painter.add(Shape::convex_polygon(
        vec![
            cursor + vec2(2.5, 8.5) * s,
            cursor + vec2(0.0, 10.0) * s,
            cursor + vec2(1.0, 14.0) * s,
            cursor + vec2(4.0, 12.0) * s,
        ],
        paint.fill,
        stroke,
    ));
}

/// Four-way arrow shown while dragging a window.
fn draw_move_cursor(painter: &Painter, cursor: Pos2, s: f32, paint: CursorPaint) {
    let center = cursor + vec2(9.0, 9.0) * s;
    let arm = 10.0 * s;
    let wing = 3.4 * s;
    let stroke = Stroke::new(1.2, paint.stroke);
    for (dir, side) in [
        (vec2(0.0, -1.0), vec2(1.0, 0.0)),
        (vec2(0.0, 1.0), vec2(1.0, 0.0)),
        (vec2(-1.0, 0.0), vec2(0.0, 1.0)),
        (vec2(1.0, 0.0), vec2(0.0, 1.0)),
    ] {
        let tip = center + dir * arm;
        let base = center + dir * (arm - wing * 1.9);
        painter.add(Shape::convex_polygon(
            vec![tip, base + side * wing, base - side * wing],
            paint.fill,
            stroke,
        ));
    }
    painter.rect_filled(
        Rect::from_center_size(center, vec2(2.4, 2.4) * s),
        0.0,
        paint.stroke,
    );
}

/// Diagonal double arrow shown over the resize grip.
fn draw_resize_cursor(painter: &Painter, cursor: Pos2, s: f32, paint: CursorPaint) {
    let start = cursor + vec2(1.0, 1.0) * s;
    let end = cursor + vec2(13.0, 13.0) * s;
    let stroke = Stroke::new(1.5, paint.stroke);
    painter.line_segment([start, end], stroke);
    let head = 4.6 * s;
    let outline = Stroke::new(1.0, paint.stroke);
    painter.add(Shape::convex_polygon(
        vec![start, start + vec2(head, 0.0), start + vec2(0.0, head)],
        paint.fill,
        outline,
    ));
    painter.add(Shape::convex_polygon(
        vec![end, end - vec2(head, 0.0), end - vec2(0.0, head)],
        paint.fill,
        outline,
    ));
}

/// Horizontal double arrow shown over the left/right window edges.
fn draw_h_resize_cursor(painter: &Painter, cursor: Pos2, s: f32, paint: CursorPaint) {
    let half = 9.5 * s;
    let left = cursor - vec2(half, 0.0);
    let right = cursor + vec2(half, 0.0);
    let stroke = Stroke::new(1.5, paint.stroke);
    painter.line_segment([left, right], stroke);
    let head = 4.6 * s;
    let outline = Stroke::new(1.0, paint.stroke);
    painter.add(Shape::convex_polygon(
        vec![
            left,
            left + vec2(head, -head * 0.8),
            left + vec2(head, head * 0.8),
        ],
        paint.fill,
        outline,
    ));
    painter.add(Shape::convex_polygon(
        vec![
            right,
            right + vec2(-head, -head * 0.8),
            right + vec2(-head, head * 0.8),
        ],
        paint.fill,
        outline,
    ));
}

/// Vertical double arrow shown over the bottom window edge.
fn draw_v_resize_cursor(painter: &Painter, cursor: Pos2, s: f32, paint: CursorPaint) {
    let half = 9.5 * s;
    let top = cursor - vec2(0.0, half);
    let bottom = cursor + vec2(0.0, half);
    let stroke = Stroke::new(1.5, paint.stroke);
    painter.line_segment([top, bottom], stroke);
    let head = 4.6 * s;
    let outline = Stroke::new(1.0, paint.stroke);
    painter.add(Shape::convex_polygon(
        vec![
            top,
            top + vec2(-head * 0.8, head),
            top + vec2(head * 0.8, head),
        ],
        paint.fill,
        outline,
    ));
    painter.add(Shape::convex_polygon(
        vec![
            bottom,
            bottom + vec2(-head * 0.8, -head),
            bottom + vec2(head * 0.8, -head),
        ],
        paint.fill,
        outline,
    ));
}

/// I-beam shown over the terminal / password field.
fn draw_text_cursor(painter: &Painter, cursor: Pos2, s: f32, paint: CursorPaint) {
    let stroke = Stroke::new(1.5, paint.stroke);
    let x = cursor.x + 5.0 * s;
    let top = cursor.y + 1.0 * s;
    let bottom = cursor.y + 17.0 * s;
    painter.line_segment([pos2(x, top), pos2(x, bottom)], stroke);
    painter.line_segment([pos2(x - 3.0 * s, top), pos2(x + 3.0 * s, top)], stroke);
    painter.line_segment(
        [pos2(x - 3.0 * s, bottom), pos2(x + 3.0 * s, bottom)],
        stroke,
    );
}

fn draw_window_frame(painter: &Painter, width: f32, height: f32) {
    let rect = Rect::from_min_max(pos2(5.0, 5.0), pos2(width - 5.0, height - 5.0));
    painter.rect_stroke(
        rect,
        0.0,
        Stroke::new(1.0, THEME.line),
        egui::StrokeKind::Inside,
    );

    let tick = 18.0;
    let stroke = Stroke::new(1.0, THEME.accent_dim);
    let corners = [
        (rect.left_top(), vec2(tick, 0.0), vec2(0.0, tick)),
        (rect.right_top(), vec2(-tick, 0.0), vec2(0.0, tick)),
        (rect.left_bottom(), vec2(tick, 0.0), vec2(0.0, -tick)),
        (rect.right_bottom(), vec2(-tick, 0.0), vec2(0.0, -tick)),
    ];
    for (corner, dx, dy) in corners {
        painter.line_segment([corner, corner + dx], stroke);
        painter.line_segment([corner, corner + dy], stroke);
    }
}

fn draw_topbar(painter: &Painter, width: f32, metrics: &MetricsSnapshot, fps: f32) {
    let rect = Rect::from_min_size(pos2(0.0, 0.0), vec2(width, 56.0));
    painter.rect_filled(rect, 0.0, Color32::BLACK);
    painter.line_segment(
        [pos2(0.0, 56.0), pos2(width, 56.0)],
        Stroke::new(1.0, THEME.line),
    );

    painter.text(
        pos2(24.0, 28.0),
        Align2::LEFT_CENTER,
        "BLACK//K",
        FontId::monospace(18.0),
        THEME.accent,
    );
    painter.circle_filled(pos2(133.0, 28.0), 2.2, THEME.accent);
    painter.text(
        pos2(143.0, 28.0),
        Align2::LEFT_CENTER,
        "SESSION 01",
        FontId::monospace(10.0),
        THEME.muted,
    );
    let user = auth::session_user()
        .map(|user| user.name)
        .unwrap_or_else(auth::current_user);
    let initial = user.chars().next().unwrap_or('k').to_ascii_lowercase();
    painter.text(
        pos2(258.0, 28.0),
        Align2::LEFT_CENTER,
        format!("{initial}@{}   ·   DRM/KMS   ·   TTY1", metrics.host),
        FontId::monospace(9.5),
        THEME.muted,
    );

    painter.text(
        pos2(width - 70.0, 27.0),
        Align2::RIGHT_CENTER,
        clock_string(),
        FontId::monospace(16.0),
        THEME.accent,
    );

    let mut x = width - 162.0;
    painter.line_segment(
        [pos2(x, 16.0), pos2(x, 40.0)],
        Stroke::new(1.0, THEME.line_soft),
    );
    x -= 14.0;
    painter.text(
        pos2(x, 28.0),
        Align2::RIGHT_CENTER,
        format!("{fps:>4.0} FPS"),
        FontId::monospace(9.5),
        THEME.muted,
    );
    x -= 76.0;
    painter.text(
        pos2(x, 28.0),
        Align2::RIGHT_CENTER,
        format!("↓ {}", human_rate(metrics.net_rx)),
        FontId::monospace(9.5),
        THEME.accent_dim,
    );
    x -= 96.0;
    painter.text(
        pos2(x, 28.0),
        Align2::RIGHT_CENTER,
        format!("↑ {}", human_rate(metrics.net_tx)),
        FontId::monospace(9.5),
        THEME.cyan,
    );
}

/// Paints the show-desktop glyph used by both bar orientations.
fn draw_show_desktop_glyph(painter: &Painter, rect: Rect, cursor: Option<Pos2>) {
    if cursor.is_some_and(|cursor| rect.contains(cursor)) {
        painter.rect_filled(rect, 3.0, THEME.panel_alt);
    }
    let inner = rect.shrink(4.0);
    painter.rect_stroke(
        inner,
        1.0,
        Stroke::new(1.0, THEME.accent),
        StrokeKind::Inside,
    );
    painter.rect_filled(
        Rect::from_min_size(inner.min + vec2(2.0, 2.0), inner.size() * 0.55),
        0.0,
        THEME.accent_dim,
    );
}

/// Default dock shortcuts: the browser, then the trash and the home folder.
fn default_dock(apps: &[AppEntry]) -> Vec<DockItem> {
    let mut items = Vec::new();
    if let Some(browser) = apps.iter().find(|app| is_browser(&app.name)) {
        items.push(DockItem::App(browser.name.clone()));
    }
    items.push(DockItem::Trash);
    items.push(DockItem::Home);
    items
}

/// Restores the persisted dock, dropping shortcuts whose app disappeared.
fn dock_from_settings(raw: &str, apps: &[AppEntry]) -> Option<Vec<DockItem>> {
    if raw.trim().is_empty() {
        return None;
    }
    let items: Vec<DockItem> = raw
        .split(';')
        .filter_map(DockItem::from_token)
        .filter(|item| match item {
            DockItem::App(name) => apps.iter().any(|app| app.name == *name),
            _ => true,
        })
        .collect();
    (!items.is_empty()).then_some(items)
}

/// Whether an application looks like a web browser.
fn is_browser(name: &str) -> bool {
    let name = name.to_lowercase();
    [
        "firefox", "chromium", "chrome", "brave", "edge", "epiphany", "falkon", "midori", "opera",
        "vivaldi", "browser",
    ]
    .iter()
    .any(|needle| name.contains(needle))
}

/// Trash-can glyph used by the dock shortcut.
fn draw_trash_glyph(painter: &Painter, area: Rect) {
    let side = area.width().min(area.height());
    let body = Rect::from_center_size(
        area.center() + vec2(0.0, side * 0.08),
        vec2(side * 0.62, side * 0.68),
    );
    painter.rect_stroke(
        body,
        2.0,
        Stroke::new(1.0, THEME.accent),
        StrokeKind::Inside,
    );
    let lid = body.min.y;
    painter.line_segment(
        [
            pos2(body.min.x - side * 0.1, lid),
            pos2(body.max.x + side * 0.1, lid),
        ],
        Stroke::new(1.0, THEME.accent),
    );
    painter.line_segment(
        [
            pos2(area.center().x - side * 0.12, lid - side * 0.12),
            pos2(area.center().x + side * 0.12, lid - side * 0.12),
        ],
        Stroke::new(1.0, THEME.accent),
    );
    for offset in [-0.16, 0.0, 0.16] {
        let x = area.center().x + side * offset;
        painter.line_segment(
            [pos2(x, lid + side * 0.12), pos2(x, body.max.y - side * 0.1)],
            Stroke::new(1.0, THEME.accent_dim),
        );
    }
}

/// Folder glyph used by the home shortcut.
fn draw_home_glyph(painter: &Painter, area: Rect) {
    let side = area.width().min(area.height());
    let center = area.center();
    let roof = vec2(side * 0.5, side * 0.34);
    painter.add(Shape::closed_line(
        vec![
            pos2(center.x, center.y - roof.y),
            pos2(center.x + roof.x, center.y - roof.y + side * 0.2),
            pos2(center.x - roof.x, center.y - roof.y + side * 0.2),
        ],
        Stroke::new(1.0, THEME.accent),
    ));
    let body = Rect::from_center_size(
        center + vec2(0.0, side * 0.14),
        vec2(side * 0.72, side * 0.46),
    );
    painter.rect_stroke(
        body,
        2.0,
        Stroke::new(1.0, THEME.accent),
        StrokeKind::Inside,
    );
}

/// Square application icon centred in `area`; falls back to the initial.
fn draw_app_icon(
    painter: &Painter,
    area: Rect,
    index: usize,
    apps: &[AppEntry],
    icons: &[Option<TextureHandle>],
) {
    let side = area.width().min(area.height());
    let icon = Rect::from_center_size(area.center(), vec2(side, side));
    match icons.get(index).and_then(|icon| icon.as_ref()) {
        Some(texture) => {
            painter.image(
                texture.id(),
                icon,
                Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                Color32::WHITE,
            );
        }
        None => {
            let letter = apps
                .get(index)
                .and_then(|app| app.name.chars().next())
                .unwrap_or('?');
            painter.text(
                icon.center(),
                Align2::CENTER_CENTER,
                letter.to_string(),
                FontId::monospace(side * 0.5),
                THEME.accent,
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_statusbar_h(
    painter: &Painter,
    rect: Rect,
    metrics: &MetricsSnapshot,
    logo: Option<&TextureHandle>,
    apps: &[AppEntry],
    icons: &[Option<TextureHandle>],
    pinned: &[usize],
    cursor: Option<Pos2>,
    windows: &[WindowInfo],
    states: &HashMap<u64, WinState>,
    focused: Option<u64>,
    window_apps: &HashMap<u64, usize>,
    unread: usize,
) -> StatusBarHits {
    let mut hits = StatusBarHits::default();
    painter.rect_filled(rect, 9.0, Color32::BLACK);
    painter.rect_filled(
        Rect::from_min_max(rect.min, pos2(rect.max.x, rect.min.y + 1.0)),
        0.0,
        THEME.accent.linear_multiply(0.3),
    );
    painter.rect_stroke(
        rect,
        9.0,
        Stroke::new(1.0, THEME.accent_dim),
        egui::StrokeKind::Inside,
    );

    let mid_y = rect.center().y;
    let cell = (rect.height() - 12.0).max(10.0);
    let mut x = rect.min.x + 8.0;

    // Start button (logo); kept clickable even when the texture is missing.
    let start = Rect::from_min_size(pos2(x, mid_y - cell * 0.5), vec2(cell, cell));
    hits.start = start;
    if let Some(texture) = logo {
        painter.image(
            texture.id(),
            start,
            Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
            Color32::WHITE,
        );
    } else {
        painter.text(
            start.center(),
            Align2::CENTER_CENTER,
            "K",
            FontId::monospace(cell * 0.6),
            THEME.accent,
        );
    }
    if cursor.is_some_and(|cursor| start.expand(2.0).contains(cursor)) {
        painter.rect_stroke(
            start.expand(2.0),
            3.0,
            Stroke::new(1.0, THEME.accent),
            egui::StrokeKind::Inside,
        );
    }
    x = start.max.x + 5.0;

    // Show-desktop button.
    let show = Rect::from_min_size(pos2(x, mid_y - cell * 0.5), vec2(cell, cell));
    draw_show_desktop_glyph(painter, show, cursor);
    hits.show_desktop = show;
    x = show.max.x + 6.0;

    painter.line_segment(
        [pos2(x, mid_y - 7.0), pos2(x, mid_y + 7.0)],
        Stroke::new(1.0, THEME.line),
    );
    x += 7.0;

    // Pinned launchers chosen in the settings panel (up to eight).
    let pin_size = cell - 2.0;
    let pin_limit = rect.max.x - 330.0;
    let running: HashSet<usize> = window_apps.values().copied().collect();
    for &index in pinned.iter().take(8) {
        if x + pin_size > pin_limit {
            break;
        }
        if apps.get(index).is_none() {
            continue;
        }
        let icon = Rect::from_min_size(pos2(x, mid_y - pin_size * 0.5), vec2(pin_size, pin_size));
        if cursor.is_some_and(|cursor| icon.expand(1.0).contains(cursor)) {
            painter.rect_filled(icon.expand(1.0), 3.0, THEME.panel_alt);
        }
        draw_app_icon(painter, icon, index, apps, icons);
        // A running instance is shown by a bar under the pinned icon instead
        // of a second task button.
        if running.contains(&index) {
            painter.rect_filled(
                Rect::from_min_max(
                    pos2(icon.min.x + 3.0, icon.max.y + 1.0),
                    pos2(icon.max.x - 3.0, icon.max.y + 2.5),
                ),
                0.0,
                THEME.accent,
            );
        }
        hits.pinned.push((index, icon));
        x = icon.max.x + 4.0;
    }

    painter.line_segment(
        [pos2(x + 2.0, mid_y - 7.0), pos2(x + 2.0, mid_y + 7.0)],
        Stroke::new(1.0, THEME.line),
    );
    x += 9.0;

    // Running windows (XFCE-style task list); mapped apps show their icon.
    let right_limit = rect.max.x - 330.0;
    for info in windows.iter().take(8) {
        if x + 76.0 > right_limit {
            break;
        }
        // Pinned applications are already represented by their launcher icon.
        if let Some(index) = window_apps.get(&info.id)
            && pinned.contains(index)
        {
            continue;
        }
        let minimized = states.get(&info.id).is_some_and(|state| state.minimized);
        let mapped = window_apps
            .get(&info.id)
            .copied()
            .filter(|index| icons.get(*index).is_some_and(|icon| icon.is_some()));
        // Icon-only buttons keep the bar tidy; unmapped windows fall back to a
        // short slice of their title.
        let (label, width) = match mapped {
            Some(_) => (String::new(), 24.0),
            None => {
                let title = if info.title.is_empty() {
                    "WINDOW"
                } else {
                    &info.title
                };
                let label = clamp_text(title, 10).to_string();
                let width = (label.chars().count() as f32 * 5.4 + 14.0).clamp(56.0, 110.0);
                (label, width)
            }
        };
        let button = Rect::from_min_size(pos2(x, mid_y - 9.0), vec2(width, 18.0));
        let active = focused == Some(info.id) && !minimized;
        let hovered = cursor.is_some_and(|cursor| button.contains(cursor));
        if active {
            painter.rect_filled(button, 3.0, THEME.panel_alt);
        } else if hovered {
            painter.rect_filled(button, 3.0, THEME.panel);
        }
        if active {
            painter.rect_filled(
                Rect::from_min_max(
                    pos2(button.min.x + 3.0, button.max.y - 2.0),
                    pos2(button.max.x - 3.0, button.max.y),
                ),
                0.0,
                THEME.accent,
            );
        }
        let text_color = if minimized { THEME.muted } else { THEME.text };
        match mapped {
            Some(index) => {
                // Keep the icon square inside the 18px task button.
                let side = button.height() - 4.0;
                let icon = Rect::from_center_size(button.center(), vec2(side, side));
                draw_app_icon(painter, icon, index, apps, icons);
            }
            None => {
                painter.text(
                    button.center(),
                    Align2::CENTER_CENTER,
                    label,
                    FontId::monospace(8.0),
                    text_color,
                );
            }
        }
        hits.tasks.push((info.id, button));
        x = button.max.x + 3.0;
    }

    // Right side: the session power button owns the far right edge.
    let tool = 17.0;
    let power = Rect::from_center_size(pos2(rect.max.x - 16.0, mid_y), vec2(tool, tool));
    let power_hovered = cursor.is_some_and(|cursor| power.contains(cursor));
    if power_hovered {
        painter.rect_filled(power, 3.0, THEME.panel_alt);
    }
    draw_power_glyph(painter, power, power_hovered);
    hits.power = power.expand(2.0);

    // Clock sits just left of the power button.
    let clock_right = power.min.x - 6.0;
    let (time, date) = clock_parts();
    painter.text(
        pos2(clock_right, mid_y - 1.0),
        Align2::RIGHT_BOTTOM,
        time,
        FontId::monospace(10.5),
        THEME.accent,
    );
    painter.text(
        pos2(clock_right, mid_y + 2.0),
        Align2::RIGHT_BOTTOM,
        date,
        FontId::monospace(7.0),
        THEME.muted,
    );
    let mut rx = clock_right - 56.0;

    // Network glyph opens the Wi-Fi panel.
    hits.wifi = Rect::from_center_size(pos2(rx, mid_y), vec2(18.0, rect.height() - 8.0));
    if cursor.is_some_and(|cursor| hits.wifi.contains(cursor)) {
        painter.rect_filled(hits.wifi, 4.0, THEME.panel_alt);
    }
    draw_wifi(painter, pos2(rx, mid_y - 1.0), 8.0);
    rx -= 18.0;

    // Volume and battery share the tray popup target.
    let volume = Rect::from_center_size(pos2(rx, mid_y), vec2(18.0, rect.height() - 8.0));
    draw_volume(painter, pos2(rx, mid_y - 1.0), 8.0);
    rx -= 16.0;
    draw_battery(painter, pos2(rx, mid_y - 1.0), 9.0);
    hits.tray = Rect::from_min_max(
        pos2(rx - 9.0, rect.min.y + 4.0),
        pos2(volume.max.x, rect.max.y - 4.0),
    );
    if cursor.is_some_and(|cursor| hits.tray.contains(cursor)) {
        painter.rect_filled(hits.tray, 4.0, THEME.panel_alt);
    }
    rx -= 22.0;

    // Notification bell with an unread badge.
    hits.bell = Rect::from_center_size(pos2(rx, mid_y), vec2(18.0, rect.height() - 8.0));
    let bell_hovered = cursor.is_some_and(|cursor| hits.bell.contains(cursor));
    if bell_hovered {
        painter.rect_filled(hits.bell, 4.0, THEME.panel_alt);
    }
    draw_bell(painter, hits.bell, bell_hovered);
    if unread > 0 {
        painter.circle_filled(hits.bell.right_top() + vec2(-3.0, 4.0), 2.4, THEME.warn);
    }
    rx -= 20.0;

    // Settings gear and lock button left of the bell.
    let lock = Rect::from_center_size(pos2(rx - tool * 0.5, mid_y), vec2(tool, tool));
    rx -= tool + 4.0;
    let gear = Rect::from_center_size(pos2(rx - tool * 0.5, mid_y), vec2(tool, tool));
    rx -= tool + 6.0;
    for (button, kind) in [(gear, true), (lock, false)] {
        let hovered = cursor.is_some_and(|cursor| button.contains(cursor));
        if hovered {
            painter.rect_filled(button, 3.0, THEME.panel_alt);
        }
        if kind {
            draw_gear(painter, button, hovered);
        } else {
            draw_lock_glyph(painter, button);
        }
    }
    hits.settings = gear.expand(2.0);
    hits.lock = lock.expand(2.0);

    // System tray: icons of running applications; clicking one restores it.
    let mut tx = rx - 4.0;
    for info in windows.iter().rev().take(4) {
        let mapped = window_apps
            .get(&info.id)
            .copied()
            .filter(|index| icons.get(*index).is_some_and(|icon| icon.is_some()));
        let Some(index) = mapped else {
            continue;
        };
        let icon = Rect::from_center_size(pos2(tx - 8.0, mid_y), vec2(16.0, 16.0));
        if icon.min.x < x + 6.0 {
            break;
        }
        if cursor.is_some_and(|cursor| icon.expand(1.0).contains(cursor)) {
            painter.rect_filled(icon.expand(1.0), 2.0, THEME.panel_alt);
        }
        draw_app_icon(painter, icon, index, apps, icons);
        hits.tray_apps.push((info.id, icon));
        tx -= 18.0;
    }

    if tx - 64.0 > x + 6.0 {
        let graph = Rect::from_min_max(pos2(tx - 62.0, mid_y - 8.0), pos2(tx, mid_y + 8.0));
        line_graph(painter, graph, &[(&metrics.cpu_hist, THEME.accent)], 100.0);
        painter.text(
            pos2(graph.min.x, graph.max.y + 2.0),
            Align2::LEFT_TOP,
            format!("{:.0}%", metrics.cpu_avg),
            FontId::monospace(6.5),
            THEME.muted,
        );
    }

    hits
}

/// Narrow vertical bar for the left/right screen edges.
#[allow(clippy::too_many_arguments)]
fn draw_statusbar_v(
    painter: &Painter,
    rect: Rect,
    logo: Option<&TextureHandle>,
    apps: &[AppEntry],
    icons: &[Option<TextureHandle>],
    pinned: &[usize],
    cursor: Option<Pos2>,
    windows: &[WindowInfo],
    states: &HashMap<u64, WinState>,
    focused: Option<u64>,
    window_apps: &HashMap<u64, usize>,
    unread: usize,
) -> StatusBarHits {
    let mut hits = StatusBarHits::default();
    painter.rect_filled(rect, 9.0, Color32::BLACK);
    painter.rect_filled(
        Rect::from_min_max(rect.min, pos2(rect.max.x, rect.min.y + 1.0)),
        0.0,
        THEME.accent.linear_multiply(0.3),
    );
    painter.rect_stroke(
        rect,
        9.0,
        Stroke::new(1.0, THEME.accent_dim),
        StrokeKind::Inside,
    );
    let cx = rect.center().x;
    let cell = (rect.width() - 8.0).max(10.0);
    let mut y = rect.min.y + 6.0;
    // Bottom area reserved for the lock/settings glyphs and the clock.
    let bottom_top = rect.max.y - 148.0;

    // Start button (logo).
    let start = Rect::from_center_size(pos2(cx, y + cell * 0.5), vec2(cell, cell));
    hits.start = start;
    if let Some(texture) = logo {
        painter.image(
            texture.id(),
            start,
            Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
            Color32::WHITE,
        );
    } else {
        painter.text(
            start.center(),
            Align2::CENTER_CENTER,
            "K",
            FontId::monospace(cell * 0.6),
            THEME.accent,
        );
    }
    if cursor.is_some_and(|cursor| start.expand(2.0).contains(cursor)) {
        painter.rect_stroke(
            start.expand(2.0),
            3.0,
            Stroke::new(1.0, THEME.accent),
            StrokeKind::Inside,
        );
    }
    y = start.max.y + 4.0;

    // Show desktop.
    let show = Rect::from_center_size(pos2(cx, y + cell * 0.5), vec2(cell, cell));
    draw_show_desktop_glyph(painter, show, cursor);
    hits.show_desktop = show;
    y = show.max.y + 6.0;

    painter.line_segment(
        [pos2(rect.min.x + 6.0, y), pos2(rect.max.x - 6.0, y)],
        Stroke::new(1.0, THEME.line),
    );
    y += 6.0;

    // Pinned launchers.
    let running: HashSet<usize> = window_apps.values().copied().collect();
    for &index in pinned.iter().take(8) {
        if y + cell > bottom_top {
            break;
        }
        if apps.get(index).is_none() {
            continue;
        }
        let icon = Rect::from_center_size(pos2(cx, y + cell * 0.5), vec2(cell, cell));
        if cursor.is_some_and(|cursor| icon.contains(cursor)) {
            painter.rect_filled(icon, 3.0, THEME.panel_alt);
        }
        draw_app_icon(painter, icon, index, apps, icons);
        if running.contains(&index) {
            painter.rect_filled(
                Rect::from_min_max(
                    pos2(icon.min.x + 3.0, icon.max.y + 1.0),
                    pos2(icon.max.x - 3.0, icon.max.y + 2.0),
                ),
                0.0,
                THEME.accent,
            );
        }
        hits.pinned.push((index, icon));
        y += cell + 3.0;
    }

    if !hits.pinned.is_empty() {
        painter.line_segment(
            [pos2(rect.min.x + 6.0, y), pos2(rect.max.x - 6.0, y)],
            Stroke::new(1.0, THEME.line),
        );
        y += 6.0;
    }

    // Task icons for the running windows.
    for info in windows.iter().take(8) {
        if y + cell > bottom_top {
            break;
        }
        if let Some(index) = window_apps.get(&info.id)
            && pinned.contains(index)
        {
            continue;
        }
        let minimized = states.get(&info.id).is_some_and(|state| state.minimized);
        let mapped = window_apps
            .get(&info.id)
            .copied()
            .filter(|index| icons.get(*index).is_some_and(|icon| icon.is_some()));
        let button = Rect::from_center_size(pos2(cx, y + cell * 0.5), vec2(cell, cell));
        let active = focused == Some(info.id) && !minimized;
        let hovered = cursor.is_some_and(|cursor| button.contains(cursor));
        if active || hovered {
            painter.rect_filled(
                button,
                3.0,
                if active { THEME.panel_alt } else { THEME.panel },
            );
        }
        if active {
            painter.rect_filled(
                Rect::from_min_max(
                    pos2(button.min.x, button.min.y + 3.0),
                    pos2(button.min.x + 2.0, button.max.y - 3.0),
                ),
                0.0,
                THEME.accent,
            );
        }
        match mapped {
            Some(index) => draw_app_icon(painter, button, index, apps, icons),
            None => {
                let letter = info.title.chars().next().unwrap_or('?');
                painter.text(
                    button.center(),
                    Align2::CENTER_CENTER,
                    letter.to_string(),
                    FontId::monospace(cell * 0.5),
                    if minimized { THEME.muted } else { THEME.text },
                );
            }
        }
        hits.tasks.push((info.id, button));
        y += cell + 3.0;
    }

    // Bottom tools: lock + settings gear stacked above the vertical clock.
    let tool = 18.0;
    let mut by = rect.max.y - 6.0;
    let (time, _) = clock_parts();
    let chars: Vec<char> = time.chars().collect();
    let line = 10.0;
    let clock_height = chars.len() as f32 * line;
    let clock_top = by - clock_height;
    for (index, character) in chars.iter().enumerate() {
        painter.text(
            pos2(cx, clock_top + index as f32 * line + line * 0.5),
            Align2::CENTER_CENTER,
            character.to_string(),
            FontId::monospace(8.0),
            THEME.accent,
        );
    }
    by = clock_top - 6.0;
    let lock = Rect::from_center_size(pos2(cx, by - tool * 0.5), vec2(tool, tool));
    by -= tool + 3.0;
    let gear = Rect::from_center_size(pos2(cx, by - tool * 0.5), vec2(tool, tool));
    by -= tool + 3.0;
    let power = Rect::from_center_size(pos2(cx, by - tool * 0.5), vec2(tool, tool));
    by -= tool + 3.0;
    let bell = Rect::from_center_size(pos2(cx, by - tool * 0.5), vec2(tool, tool));
    by -= tool + 3.0;
    let wifi = Rect::from_center_size(pos2(cx, by - tool * 0.5), vec2(tool, tool));
    for (button, is_gear) in [(gear, true), (lock, false)] {
        let hovered = cursor.is_some_and(|cursor| button.contains(cursor));
        if hovered {
            painter.rect_filled(button, 3.0, THEME.panel_alt);
        }
        if is_gear {
            draw_gear(painter, button, hovered);
        } else {
            draw_lock_glyph(painter, button);
        }
    }
    let power_hovered = cursor.is_some_and(|cursor| power.contains(cursor));
    if power_hovered {
        painter.rect_filled(power, 3.0, THEME.panel_alt);
    }
    draw_power_glyph(painter, power, power_hovered);
    let bell_hovered = cursor.is_some_and(|cursor| bell.contains(cursor));
    if bell_hovered {
        painter.rect_filled(bell, 3.0, THEME.panel_alt);
    }
    draw_bell(painter, bell, bell_hovered);
    if unread > 0 {
        painter.circle_filled(bell.right_top() + vec2(-3.0, 4.0), 2.4, THEME.warn);
    }
    let wifi_hovered = cursor.is_some_and(|cursor| wifi.contains(cursor));
    if wifi_hovered {
        painter.rect_filled(wifi, 3.0, THEME.panel_alt);
    }
    draw_wifi(painter, wifi.center(), 7.0);
    hits.settings = gear.expand(2.0);
    hits.lock = lock.expand(2.0);
    hits.power = power.expand(2.0);
    hits.bell = bell.expand(2.0);
    hits.wifi = wifi.expand(2.0);
    hits
}

/// Anchors a popup next to a status bar button, clamped inside the screen.
fn popup_rect(anchor: Rect, screen: Rect, width: f32, height: f32) -> Rect {
    let right = anchor.max.x.min(screen.max.x - 6.0);
    let above = anchor.center().y > screen.center().y;
    let top = if above {
        anchor.min.y - 6.0 - height
    } else {
        anchor.max.y + 6.0
    };
    let top = top.clamp(
        screen.min.y + 6.0,
        (screen.max.y - 6.0 - height).max(screen.min.y + 6.0),
    );
    Rect::from_min_size(pos2(right - width, top), vec2(width, height))
}

fn popup_button(painter: &Painter, rect: Rect, label: &str, hovered: bool, tone: Color32) {
    painter.rect_filled(
        rect,
        2.0,
        if hovered {
            THEME.panel_alt
        } else {
            THEME.panel
        },
    );
    painter.rect_stroke(
        rect,
        2.0,
        Stroke::new(1.0, if hovered { tone } else { THEME.line }),
        StrokeKind::Inside,
    );
    painter.text(
        rect.center(),
        Align2::CENTER_CENTER,
        label,
        FontId::monospace(8.5),
        if hovered { tone } else { THEME.text },
    );
}

/// Notification bell glyph with a small clapper.
fn draw_bell(painter: &Painter, rect: Rect, hovered: bool) {
    let color = if hovered {
        THEME.accent
    } else {
        THEME.accent_dim
    };
    let center = rect.center();
    let w = rect.width() * 0.25;
    let mut points = vec![pos2(center.x - w, center.y + w * 0.7)];
    for step in 0..=12 {
        let angle = std::f32::consts::PI + step as f32 / 12.0 * std::f32::consts::PI;
        points.push(center + vec2(angle.cos() * w, angle.sin() * w * 0.9 + w * 0.25));
    }
    points.push(pos2(center.x + w, center.y + w * 0.7));
    painter.add(Shape::line(points, Stroke::new(1.1, color)));
    painter.line_segment(
        [
            pos2(center.x - w - 1.0, center.y + w * 0.7),
            pos2(center.x + w + 1.0, center.y + w * 0.7),
        ],
        Stroke::new(1.1, color),
    );
    painter.circle_filled(pos2(center.x, center.y + w * 1.1), 1.2, color);
}

/// Four-bar signal strength indicator for a Wi-Fi network row.
fn draw_signal(painter: &Painter, rect: Rect, signal: u8, active: bool) {
    let color = if active {
        THEME.accent
    } else {
        THEME.accent_dim
    };
    for step in 0..4 {
        let height = 3.0 + step as f32 * 2.6;
        let bar = Rect::from_min_size(
            pos2(rect.min.x + step as f32 * 4.5, rect.max.y - height),
            vec2(2.6, height),
        );
        let filled = signal as u32 > step as u32 * 22;
        painter.rect_filled(bar, 0.5, if filled { color } else { THEME.line });
    }
}

fn draw_gear(painter: &Painter, rect: Rect, hovered: bool) {
    let color = if hovered {
        THEME.accent
    } else {
        THEME.accent_dim
    };
    let center = rect.center();
    let radius = rect.width() * 0.24;
    painter.circle_stroke(center, radius, Stroke::new(1.2, color));
    painter.circle_filled(center, radius * 0.35, color);
    for step in 0..6 {
        let angle = step as f32 / 6.0 * std::f32::consts::TAU;
        let (sin, cos) = angle.sin_cos();
        painter.line_segment(
            [
                center + vec2(cos, sin) * (radius + 1.5),
                center + vec2(cos, sin) * (radius + 4.0),
            ],
            Stroke::new(1.4, color),
        );
    }
}

fn draw_lock_glyph(painter: &Painter, rect: Rect) {
    let body = Rect::from_center_size(rect.center() + vec2(0.0, 2.0), vec2(8.5, 6.5));
    painter.rect_stroke(
        body,
        1.0,
        Stroke::new(1.1, THEME.accent_dim),
        StrokeKind::Inside,
    );
    painter.circle_filled(pos2(body.center().x, body.center().y), 1.4, THEME.accent);
    let mut shackle = Vec::new();
    for step in 0..=8 {
        let angle = std::f32::consts::PI + step as f32 / 8.0 * std::f32::consts::PI;
        shackle.push(pos2(body.center().x, body.center().y) + vec2(angle.cos(), angle.sin()) * 3.4);
    }
    painter.add(Shape::line(shackle, Stroke::new(1.1, THEME.accent_dim)));
}

fn draw_wifi(painter: &Painter, center: Pos2, radius: f32) {
    let dot = center + vec2(0.0, radius * 0.55);
    painter.circle_filled(dot, 1.0, THEME.accent);
    for step in 1..=2 {
        let r = radius * (step as f32 * 0.5 + 0.25);
        let mut points = Vec::new();
        for index in 0..=8 {
            let angle = -2.35 + index as f32 / 8.0 * 1.6;
            points.push(dot + vec2(angle.cos(), angle.sin()) * r);
        }
        painter.add(Shape::line(points, Stroke::new(1.0, THEME.accent_dim)));
    }
}

fn draw_volume(painter: &Painter, center: Pos2, radius: f32) {
    painter.add(Shape::convex_polygon(
        vec![
            center + vec2(-radius, -2.0),
            center + vec2(-radius + 3.0, -2.0),
            center + vec2(-1.0, -radius * 0.7),
            center + vec2(-1.0, radius * 0.7),
            center + vec2(-radius + 3.0, 2.0),
            center + vec2(-radius, 2.0),
        ],
        THEME.accent_dim,
        Stroke::NONE,
    ));
    let mut arc = Vec::new();
    for index in 0..=6 {
        let angle = -0.9 + index as f32 / 6.0 * 1.8;
        arc.push(center + vec2(angle.cos(), angle.sin()) * (radius * 0.9));
    }
    painter.add(Shape::line(arc, Stroke::new(1.0, THEME.accent_dim)));
}

fn draw_battery(painter: &Painter, center: Pos2, radius: f32) {
    let body = Rect::from_center_size(center + vec2(-1.0, 0.0), vec2(radius * 1.6, radius));
    painter.rect_stroke(
        body,
        1.0,
        Stroke::new(1.0, THEME.accent_dim),
        egui::StrokeKind::Inside,
    );
    painter.rect_filled(
        Rect::from_min_size(
            body.min + vec2(1.0, 1.0),
            vec2(body.width() * 0.6, body.height() - 2.0),
        ),
        0.0,
        THEME.accent,
    );
    painter.rect_filled(
        Rect::from_min_size(pos2(body.max.x, body.center().y - 2.0), vec2(1.5, 4.0)),
        0.0,
        THEME.accent_dim,
    );
}

/// Power symbol: an open circle with a stem, like a hardware power button.
fn draw_power_glyph(painter: &Painter, rect: Rect, hovered: bool) {
    let color = if hovered {
        THEME.accent
    } else {
        THEME.accent_dim
    };
    let center = rect.center();
    let radius = rect.width() * 0.26;
    let mut arc = Vec::new();
    for step in 0..=18 {
        let angle = -1.2 + step as f32 / 18.0 * (std::f32::consts::TAU - 2.4);
        arc.push(center + vec2(angle.sin(), -angle.cos()) * radius);
    }
    painter.add(Shape::line(arc, Stroke::new(1.2, color)));
    painter.line_segment(
        [
            pos2(center.x, center.y - radius - 1.5),
            pos2(center.x, center.y - radius * 0.15),
        ],
        Stroke::new(1.4, color),
    );
}

/// Small green window controls: minus, box, cross.
fn draw_win_glyph(painter: &Painter, rect: Rect, kind: WinButton, hovered: bool) {
    if hovered {
        painter.rect_filled(rect, 2.0, Color32::from_rgba_unmultiplied(47, 163, 107, 34));
    }
    let inner = rect.shrink(4.0);
    let stroke = Stroke::new(1.5, THEME.accent);
    match kind {
        WinButton::Minimize => {
            let y = inner.center().y + 1.5;
            painter.line_segment([pos2(inner.min.x, y), pos2(inner.max.x, y)], stroke);
        }
        WinButton::Maximize => {
            painter.rect_stroke(inner, 0.0, stroke, egui::StrokeKind::Inside);
        }
        WinButton::Close => {
            painter.line_segment([inner.left_top(), inner.right_bottom()], stroke);
            painter.line_segment([inner.right_top(), inner.left_bottom()], stroke);
        }
    }
}

/// Drops tiny auxiliary top-levels (AT-SPI helpers, hidden scratch windows)
/// when a real application window is also mapped. Without this, a library
/// that opens a 154×45 helper window would get a full HUD frame and hide the
/// actual application.
fn visible_windows(windows: Vec<WindowInfo>) -> Vec<WindowInfo> {
    let has_large = windows
        .iter()
        .any(|info| info.width >= 400 && info.height >= 300);
    windows
        .into_iter()
        .filter(|info| !has_large || (info.width >= 200 && info.height >= 100))
        .collect()
}

/// Launches the distribution's own task manager when one is installed.
/// Some distributions ship an incomplete SVG icon theme, which makes GTK
/// abort inside the pixbuf loader when an app asks for `image-missing`.
/// Launch system apps with a minimal Adwaita-only GTK config instead.
fn ensure_gtk_fallback_config() -> &'static str {
    const DIR: &str = "/tmp/blackk-gtk";
    let _ = std::fs::create_dir_all(format!("{DIR}/gtk-3.0"));
    let _ = std::fs::write(
        format!("{DIR}/gtk-3.0/settings.ini"),
        "[Settings]\ngtk-icon-theme-name=Adwaita\ngtk-theme-name=Adwaita-dark\n",
    );
    DIR
}

fn launch_system_monitor() -> bool {
    let config = ensure_gtk_fallback_config();
    for candidate in [
        "xfce4-taskmanager",
        "gnome-system-monitor",
        "plasma-systemmonitor",
        "ksysguard",
        "lxtask",
    ] {
        let log = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open("/tmp/blackk-app.log")
            .ok();
        let mut command = std::process::Command::new(candidate);
        command
            .env("DISPLAY", ":0")
            .env("GDK_BACKEND", "x11")
            .env("QT_QPA_PLATFORM", "xcb")
            .env("XDG_CONFIG_HOME", config)
            .env("GTK_THEME", "Adwaita:dark")
            .stderr(
                log.map(std::process::Stdio::from)
                    .unwrap_or_else(std::process::Stdio::null),
            );
        crate::services::apps::prepare_child(&mut command);
        let spawned = command.spawn();
        if let Ok(mut child) = spawned {
            // Some candidates need a moment to map their window; only keep
            // the first one that survives startup, otherwise fall back.
            std::thread::sleep(Duration::from_millis(400));
            if child.try_wait().ok().flatten().is_none() {
                return true;
            }
        }
    }
    false
}

/// Localised label for one settings sidebar tab.
fn settings_tab_name(name: &str) -> &'static str {
    match name {
        "性能" => tr("性能", "PERFORMANCE"),
        "界面" => tr("界面", "INTERFACE"),
        "会话" => tr("会话", "SESSION"),
        _ => tr("外观", "APPEARANCE"),
    }
}

fn frame_label_width(title: &str) -> f32 {
    (title.chars().count().min(18) as f32 * 5.4).max(30.0)
}

/// Blinking REC indicator drawn in the middle of the top bar while recording.
fn draw_recording_badge(painter: &Painter, width: f32, elapsed: f32, time: f32) {
    let blink = ((time * 2.0) as i32) % 2 == 0;
    let center = pos2(width * 0.5 - 30.0, 18.0);
    painter.circle_filled(
        center,
        4.0,
        if blink {
            Color32::from_rgb(255, 70, 90)
        } else {
            Color32::from_rgb(110, 28, 38)
        },
    );
    let text = format!(
        "REC {:02}:{:02}",
        (elapsed / 60.0) as u32,
        (elapsed % 60.0) as u32
    );
    painter.text(
        pos2(center.x + 10.0, center.y),
        Align2::LEFT_CENTER,
        text,
        FontId::monospace(9.0),
        Color32::from_rgb(255, 110, 125),
    );
}

fn clock_string() -> String {
    unsafe {
        let now = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&now, &mut tm);
        format!("{:02}:{:02}:{:02}", tm.tm_hour, tm.tm_min, tm.tm_sec)
    }
}

fn clock_parts() -> (String, String) {
    const WEEKDAYS_ZH: [&str; 7] = ["周日", "周一", "周二", "周三", "周四", "周五", "周六"];
    const WEEKDAYS_EN: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
    unsafe {
        let now = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&now, &mut tm);
        let weekday = (tm.tm_wday.max(0) as usize) % 7;
        let day = if i18n::zh() {
            WEEKDAYS_ZH[weekday]
        } else {
            WEEKDAYS_EN[weekday]
        };
        (
            format!("{:02}:{:02}", tm.tm_hour, tm.tm_min),
            format!("{:02}/{:02} {}", tm.tm_mon + 1, tm.tm_mday, day),
        )
    }
}
