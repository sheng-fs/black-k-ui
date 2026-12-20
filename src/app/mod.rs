pub mod boot;
pub mod cursor;
pub mod i18n;
pub mod theme;

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, SystemTime};

use egui::{
    Align2, Color32, FontId, Painter, Pos2, Rect, Shape, Stroke, StrokeKind, TextureHandle, pos2,
    vec2,
};

use crate::app::cursor::CursorAtlas;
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
use crate::services::audio::{Audio, AudioState};
use crate::services::auth;
use crate::services::input::{Input, InputEvent};
use crate::services::location::Location;
use crate::services::netmon::{NetMon, NetState};
use crate::services::notify::{self, NotifyEvent};
use crate::services::power::{Battery, Power, PowerState};
use crate::services::settings::{BarEdge, Settings};
use crate::services::sound::{Sound, SoundKind, SoundPack};
use crate::services::telemetry::Telemetry;
use crate::services::threats::ThreatFeed;
use crate::services::tray::{Tray, TrayItem, TrayMenu};
use crate::services::wayland::{Wayland, WindowInfo, WindowLayout, WlInput};
use crate::services::wifi::Wifi;
use crate::ui::components::graph::line_graph;
use crate::ui::components::panel::{clamp_text, panel};

use i18n::{pick, tr};
use theme::THEME;

const KALI_LOGO_W: usize = 40;
const KALI_LOGO_H: usize = 40;
const KALI_LOGO: &[u8] = include_bytes!("../assets/kali_logo.rgba");
const SETTINGS_TABS: [&str; 6] = ["性能", "界面", "会话", "输入", "外观", "图标"];
/// Fixed geometry shared by settings cards (label + hint + control).
const SETTING_ROW_HEIGHT: f32 = 58.0;
const SETTING_ROW_GAP: f32 = 10.0;
const SETTING_ROW_STRIDE: f32 = SETTING_ROW_HEIGHT + SETTING_ROW_GAP;
const SETTINGS_CARD: Color32 = Color32::from_rgb(8, 22, 17);
const SETTINGS_CARD_HOVER: Color32 = Color32::from_rgb(12, 31, 24);
/// Loaded textures for user-supplied component icons, keyed by slot name.
type CustomIcons = HashMap<String, TextureHandle>;
/// Number of virtual desktops (workspaces) the window manager offers.
const WORKSPACES: usize = 4;
const STATUS_BAR_HEIGHT: f32 = 32.0;
const STATUS_BAR_MARGIN: f32 = 5.0;
const TOP_BAR_HEIGHT: f32 = 56.0;

/// One decoded app icon sent from the background loader.
type IconChunk = (usize, usize, usize, Vec<u8>);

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
    /// Animate the bitmap cursor frames.
    CursorAnimation(bool),
    /// Show the approximate local position on the globe widget.
    GlobeLocation(bool),
    /// Auto-lock timeout preset index (0 off, 1..=5 minutes).
    AutoLock(u8),
    /// Pointer speed preset index (0.5x .. 2.0x).
    PointerSpeed(u8),
    /// Two-finger touchpad scrolling.
    TouchpadScroll(bool),
    /// Invert touchpad scrolling direction.
    TouchpadNatural(bool),
    /// Tap-to-click on touchpads.
    TouchpadTap(bool),
    /// Pick a custom image for component icon slot `index` in [`icons::SLOTS`].
    IconPick(u8),
    /// Remove the custom override for icon slot `index`.
    IconClear(u8),
    /// Restore all preferences to their defaults (two-step confirm).
    ResetDefaults,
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
    /// Regular local accounts offered as quick-select chips.
    users: Vec<String>,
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
            users: auth::human_users(),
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
    /// Virtual desktop this window belongs to.
    workspace: usize,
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
    /// Session power button (shutdown / reboot / lock).
    power: Rect,
    /// WiFi / volume / battery glyph group; `Rect::NOTHING` on vertical bars.
    tray: Rect,
    /// Network glyph; clicking it opens the Wi-Fi panel.
    wifi: Rect,
    /// Notification bell; clicking it opens the message centre.
    bell: Rect,
    /// Clock readout; clicking it opens the calendar popup.
    clock: Rect,
    /// Virtual-desktop switcher buttons (workspace index, rect).
    workspaces: Vec<(usize, Rect)>,
    /// Icons of running tray applications, keyed by window id.
    tray_apps: Vec<(u64, Rect)>,
    /// Third-party StatusNotifierItem tray icons, keyed by item key.
    sni_items: Vec<(String, Rect)>,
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
            power: Rect::NOTHING,
            tray: Rect::NOTHING,
            wifi: Rect::NOTHING,
            bell: Rect::NOTHING,
            clock: Rect::NOTHING,
            workspaces: Vec::new(),
            tray_apps: Vec::new(),
            sni_items: Vec::new(),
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

/// Transient notification card shown in the top-right corner.
#[derive(Clone)]
struct Toast {
    id: u64,
    title: String,
    body: String,
    tone: Color32,
    started: f32,
    until: f32,
}

/// Which mixer slider the pointer is dragging inside the tray popup.
#[derive(Clone, Copy, PartialEq, Eq)]
enum SliderKind {
    Volume,
    Brightness,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum OsdKind {
    Volume,
    Mute,
    Brightness,
}

/// Short on-screen display shown after volume/brightness keys or drags.
#[derive(Clone, Copy)]
struct Osd {
    kind: OsdKind,
    value: u8,
    available: bool,
    until: f32,
}

/// Active Alt+Tab window switcher.
#[derive(Clone)]
struct SwitcherState {
    items: Vec<u64>,
    index: usize,
}

/// Snap target when a window is dragged (or pinned) against a screen edge.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SnapZone {
    Left,
    Right,
    Top,
    TopLeft,
    TopRight,
}

impl SnapZone {
    fn label(self) -> (&'static str, &'static str) {
        match self {
            SnapZone::Left => ("左半屏", "SNAP LEFT"),
            SnapZone::Right => ("右半屏", "SNAP RIGHT"),
            SnapZone::Top => ("最大化", "MAXIMIZE"),
            SnapZone::TopLeft => ("左上", "TOP LEFT"),
            SnapZone::TopRight => ("右上", "TOP RIGHT"),
        }
    }
}

/// Active Shift+PrintScreen region selection.
#[derive(Clone)]
struct RegionSelect {
    start: Option<Pos2>,
    current: Pos2,
}

/// A directory to descend into or an image that can be applied.
#[derive(Clone)]
struct PickerRow {
    label: String,
    path: PathBuf,
    is_dir: bool,
}

/// Modal image browser used for wallpapers and component icons.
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
    /// Set when choosing a component icon instead of a wallpaper.
    icon_slot: Option<String>,
}

/// Lists the subdirectories and supported images of `dir`.
fn read_picker_rows(dir: &Path, icon_mode: bool) -> Vec<PickerRow> {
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
                Ok(meta)
                    if meta.is_file()
                        && if icon_mode {
                            crate::services::icons::is_icon_image(&path)
                        } else {
                            is_wallpaper_image(&path)
                        } =>
                {
                    images.push(PickerRow {
                        label: name,
                        path,
                        is_dir: false,
                    });
                }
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
    fn new(dir: PathBuf, icon_slot: Option<String>) -> Self {
        let icon_mode = icon_slot.is_some();
        Self {
            rows: read_picker_rows(&dir, icon_mode),
            dir,
            scroll: 0,
            rows_visible: 8,
            rect: Rect::NOTHING,
            list_rect: Rect::NOTHING,
            hits: Vec::new(),
            close: Rect::NOTHING,
            icon_slot,
        }
    }

    fn enter(&mut self, dir: PathBuf) {
        self.rows = read_picker_rows(&dir, self.icon_slot.is_some());
        self.dir = dir;
        self.scroll = 0;
    }
}

pub struct Hud {
    last_time: f32,
    fps: f32,
    telemetry: Telemetry,
    metrics: Arc<MetricsSnapshot>,
    /// Latest Wayland window list, refreshed once per frame in `draw_windows`.
    windows_cache: Vec<WindowInfo>,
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
    /// User-supplied component icon textures keyed by slot name.
    custom_icons: CustomIcons,
    /// Icon overrides that produced `custom_icons`, so config edits reload them.
    custom_icon_source: BTreeMap<String, String>,
    apps: Vec<AppEntry>,
    app_icons: Vec<Option<TextureHandle>>,
    app_icons_ready: bool,
    /// Background icon rasteriser (PNG/SVG decoding runs off the render thread).
    app_icon_rx: Option<Receiver<IconChunk>>,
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
    pending_apps: VecDeque<usize>,
    /// Active virtual desktop (0..WORKSPACES).
    active_workspace: usize,
    /// Windows ordered by most recent focus, for Alt+Tab.
    recent_windows: VecDeque<u64>,
    /// Active Alt+Tab switcher overlay.
    switcher: Option<SwitcherState>,
    switcher_hits: Vec<(usize, Rect)>,
    alt_down: bool,
    mod_shift: bool,
    mod_ctrl: bool,
    mod_alt: bool,
    /// Last titlebar click for double-click maximize.
    titlebar_click: Option<(u64, f32)>,
    /// Shift+PrintScreen region-capture overlay and pending crop request.
    region_select: Option<RegionSelect>,
    screenshot_region_request: Option<(u32, u32, u32, u32)>,
    start_open: bool,
    start_rect: Rect,
    start_query: String,
    start_category: usize,
    start_selected: usize,
    start_run_hit: Rect,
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
    /// Third-party StatusNotifierItem host and cached render state.
    tray_service: Tray,
    tray_items: Vec<TrayItem>,
    tray_icon_textures: HashMap<String, (u64, Option<TextureHandle>)>,
    tray_menu_open: bool,
    tray_menu_owner: Option<String>,
    tray_menu_anchor: Rect,
    tray_menu_rect: Rect,
    tray_menu: Option<TrayMenu>,
    tray_menu_hits: Vec<(i32, Rect)>,
    /// Third-party tray rows inside the system tray popup.
    tray_item_hits: Vec<(String, Rect)>,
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
    notif_dnd: Rect,
    notif_scroll: usize,
    /// Audio mixer, battery/backlight and D-Bus notification feed.
    audio: Audio,
    power: Power,
    notify_rx: Receiver<NotifyEvent>,
    /// Transient top-right notification cards and their clickable rects.
    toasts: VecDeque<Toast>,
    toast_seq: u64,
    toast_hits: Vec<(u64, Rect)>,
    /// Volume/brightness on-screen display shown briefly after a change.
    osd: Option<Osd>,
    /// Offscreen renderer size, needed to convert capture regions.
    physical_size: (u32, u32),
    /// Tray slider rects and the slider currently dragged by the pointer.
    tray_volume_slider: Rect,
    tray_brightness_slider: Rect,
    tray_mute: Rect,
    tray_sink: Rect,
    tray_drag: Option<SliderKind>,
    tray_drag_value: Option<u8>,
    pointer_down: bool,
    /// True while dragging a mouse selection inside the built-in terminal.
    terminal_selecting: bool,
    /// True while a slide-in hint is armed after a system event.
    low_battery_warned: bool,
    /// Last input timestamp for the idle auto-lock timer.
    last_activity: f32,
    /// Clock popup state (month view, anchors, month navigation hits).
    calendar_open: bool,
    calendar_anchor: Rect,
    calendar_rect: Rect,
    calendar_prev: Rect,
    calendar_next: Rect,
    calendar_month: (i32, u32),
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
    /// Last time a Wayland window delivered a new frame.
    wl_frame_at: f32,
    /// Last time the built-in terminal received output.
    term_frame_at: f32,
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
    /// Set after the first click on "restore defaults" until confirmed.
    settings_reset_armed: bool,
    /// Last observed mtime of settings.conf for live icon reloads.
    settings_mtime: Option<SystemTime>,
    settings_poll_at: f32,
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
    lock_user_chips: Vec<(String, Rect)>,
    lock_since: f32,
    center_rect: Rect,
    super_down: bool,
    super_used: bool,
    cursor_kind: CursorKind,
    cursor_style: CursorStyle,
    /// Captured PNG cursor sprite sheets (outline / solid × kinds).
    cursor_atlas: CursorAtlas,
    /// Timestamp until which the cursor counts as moving (drives animation speed).
    cursor_moving_until: f32,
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
        let (notify_tx, notify_rx) = mpsc::channel();
        notify::start(notify_tx);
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
            metrics: Arc::new(MetricsSnapshot::default()),
            windows_cache: Vec::new(),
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
            custom_icons: HashMap::new(),
            custom_icon_source: BTreeMap::new(),
            apps,
            app_icons,
            app_icons_ready: false,
            app_icon_rx: None,
            dock,
            dock_rects: Vec::new(),
            icon_drag: None,
            launcher_offset: 0,
            launcher_rect: Rect::NOTHING,
            window_apps: HashMap::new(),
            pending_apps: VecDeque::new(),
            active_workspace: (settings.workspace as usize).min(WORKSPACES - 1),
            recent_windows: VecDeque::new(),
            switcher: None,
            switcher_hits: Vec::new(),
            alt_down: false,
            mod_shift: false,
            mod_ctrl: false,
            mod_alt: false,
            titlebar_click: None,
            region_select: None,
            screenshot_region_request: None,
            start_open: false,
            start_rect: Rect::NOTHING,
            start_query: String::new(),
            start_category: 0,
            start_selected: 0,
            start_run_hit: Rect::NOTHING,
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
            tray_service: Tray::start(),
            tray_items: Vec::new(),
            tray_icon_textures: HashMap::new(),
            tray_menu_open: false,
            tray_menu_owner: None,
            tray_menu_anchor: Rect::NOTHING,
            tray_menu_rect: Rect::NOTHING,
            tray_menu: None,
            tray_menu_hits: Vec::new(),
            tray_item_hits: Vec::new(),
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
            notif_dnd: Rect::NOTHING,
            notif_scroll: 0,
            audio: Audio::start(),
            power: Power::start(),
            notify_rx,
            toasts: VecDeque::new(),
            toast_seq: 0,
            toast_hits: Vec::new(),
            osd: None,
            physical_size: (0, 0),
            tray_volume_slider: Rect::NOTHING,
            tray_brightness_slider: Rect::NOTHING,
            tray_mute: Rect::NOTHING,
            tray_sink: Rect::NOTHING,
            tray_drag: None,
            tray_drag_value: None,
            pointer_down: false,
            terminal_selecting: false,
            low_battery_warned: false,
            last_activity: 0.0,
            calendar_open: false,
            calendar_anchor: Rect::NOTHING,
            calendar_rect: Rect::NOTHING,
            calendar_prev: Rect::NOTHING,
            calendar_next: Rect::NOTHING,
            calendar_month: (0, 0),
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
            wl_frame_at: 0.0,
            term_frame_at: 0.0,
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
            settings_reset_armed: false,
            settings_mtime: std::fs::metadata(Settings::path())
                .and_then(|meta| meta.modified())
                .ok(),
            settings_poll_at: 0.0,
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
            lock_user_chips: Vec::new(),
            lock_since: -10.0,
            center_rect: Rect::NOTHING,
            super_down: false,
            super_used: false,
            cursor_kind: CursorKind::Arrow,
            cursor_style,
            cursor_atlas: CursorAtlas::new(),
            cursor_moving_until: 0.0,
            recording: false,
            record_since: 0.0,
            record_toggle: false,
            screenshot_requested: false,
            anim_at: 0.0,
        };
        hud.sync_input_config();
        hud.refresh_wallpapers();
        if !require_login {
            crate::services::apps::run_autostart();
        }
        hud
    }

    /// Reloads icon overrides when settings.conf is edited externally (e.g. CLI).
    fn poll_external_icons(&mut self, time: f32) {
        if time - self.settings_poll_at < 1.0 {
            return;
        }
        self.settings_poll_at = time;
        let Ok(modified) = std::fs::metadata(Settings::path()).and_then(|meta| meta.modified())
        else {
            return;
        };
        if self.settings_mtime == Some(modified) {
            return;
        }
        self.settings_mtime = Some(modified);
        let fresh = Settings::load();
        if fresh.icons != self.settings.icons {
            self.settings.icons = fresh.icons;
            self.notify(
                tr("图标", "ICONS"),
                tr("已应用外部图标配置", "External icon configuration applied"),
                THEME.accent,
            );
        }
    }

    /// Loads textures for every configured component icon override.
    fn refresh_custom_icons(&mut self, ctx: &egui::Context) {
        if self.custom_icon_source == self.settings.icons {
            return;
        }
        self.custom_icons.clear();
        for (slot, raw) in &self.settings.icons {
            let path = crate::services::icons::resolve(raw);
            let Some((width, height, pixels)) = crate::services::apps::load_component_icon(&path)
            else {
                eprintln!("[icons] cannot load icon.{slot} from {}", path.display());
                continue;
            };
            let image = egui::ColorImage::from_rgba_unmultiplied([width, height], &pixels);
            let texture = ctx.load_texture(
                format!("custom-icon-{slot}"),
                image,
                egui::TextureOptions::LINEAR,
            );
            self.custom_icons.insert(slot.clone(), texture);
        }
        self.custom_icon_source = self.settings.icons.clone();
    }

    /// Validates and applies a picked component icon, then persists settings.
    fn apply_icon(&mut self, slot: &str, path: PathBuf) {
        let Some(info) = crate::services::icons::slot(slot) else {
            return;
        };
        if crate::services::apps::load_component_icon(&path).is_none() {
            let name = path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            self.notify(tr("无法读取图标", "CANNOT READ ICON"), &name, THEME.danger);
            return;
        }
        let label = crate::services::icons::label(info);
        self.settings
            .icons
            .insert(slot.to_string(), path.to_string_lossy().into_owned());
        self.settings.save();
        self.settings_mtime = std::fs::metadata(Settings::path())
            .and_then(|meta| meta.modified())
            .ok();
        self.wallpaper_picker = None;
        self.notify(tr("图标已应用", "ICON APPLIED"), label, THEME.accent);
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
        let texture = load_thumbnail(path, 160, 100)
            .or_else(|| crate::services::apps::load_component_icon(path))
            .map(|(width, height, pixels)| {
                let image = egui::ColorImage::from_rgba_unmultiplied([width, height], &pixels);
                let handle =
                    ctx.load_texture("wallpaper-thumb", image, egui::TextureOptions::LINEAR);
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
            self.metrics = Arc::new(self.telemetry.latest().clone());
        }
        self.physical_size = (
            (width as f32 * scale).round() as u32,
            (height as f32 * scale).round() as u32,
        );
        self.poll_wifi();
        if time - self.files_at > 3.0 {
            self.refresh_files();
            self.files_at = time;
        }
        self.poll_unlock();
        self.pump_notify_events();
        self.toasts.retain(|toast| toast.until > time);
        if self.osd.is_some_and(|osd| osd.until <= time) {
            self.osd = None;
        }
        let power_state = self.power.snapshot();
        self.check_battery(&power_state);
        // Idle auto-lock: any input event refreshes `last_activity`.
        if !self.lock.active
            && self.settings.auto_lock > 0
            && self.last_activity > 0.0
            && time - self.last_activity >= self.settings.auto_lock as f32 * 60.0
            && self.drag.is_none()
            && self.region_select.is_none()
        {
            self.lock_session();
        }

        let wl_active = self
            .wayland
            .as_ref()
            .is_some_and(|wayland| wayland.has_windows());

        for event in self.input.poll() {
            self.last_activity = time;
            match event {
                InputEvent::Modifiers { shift, ctrl, alt } => {
                    let alt_released = self.mod_alt && !alt;
                    self.mod_shift = shift;
                    self.mod_ctrl = ctrl;
                    self.mod_alt = alt;
                    self.alt_down = alt;
                    if alt_released && self.switcher.is_some() {
                        self.confirm_switcher();
                    }
                    continue;
                }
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
                    if self.region_select.is_some() {
                        continue;
                    }
                    if self.start_open {
                        for byte in bytes {
                            if (byte.is_ascii_graphic() || byte == b' ')
                                && self.start_query.len() < 64
                            {
                                self.start_query.push(byte as char);
                            }
                        }
                        self.start_scroll = 0;
                        self.start_selected = 0;
                        continue;
                    }
                    if !wl_active
                        && let Some(terminal) = self.terminal.as_mut()
                        && !(self.mod_ctrl && self.mod_shift)
                    {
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
                    if self.region_select.is_some() {
                        if pressed {
                            self.region_select = None;
                        }
                        continue;
                    }
                    if self.switcher.is_some() {
                        if pressed {
                            match code {
                                15 => self.advance_switcher(self.mod_shift),
                                28 => self.confirm_switcher(),
                                1 => self.switcher = None,
                                _ => {}
                            }
                        }
                        continue;
                    }
                    if self.alt_down && pressed {
                        if code == 15 {
                            self.open_switcher(self.mod_shift);
                            continue;
                        }
                        if code == 60 {
                            self.open_run_dialog();
                            continue;
                        }
                    }
                    if pressed && matches!(code, 113 | 114 | 115 | 224 | 225) {
                        self.handle_media_key(code);
                        continue;
                    }
                    // PrintScreen captures the frame; Shift+PrintScreen opens
                    // the interactive region selector.
                    if pressed && code == 99 {
                        let shift = self.mod_shift;
                        if shift {
                            let cursor = self.cursor.unwrap_or(pos2(
                                self.screen_size.0 * 0.5,
                                self.screen_size.1 * 0.5,
                            ));
                            self.region_select = Some(RegionSelect {
                                start: None,
                                current: cursor,
                            });
                            self.start_open = false;
                            self.tray_open = false;
                            self.power_open = false;
                            self.notif_open = false;
                            self.calendar_open = false;
                        } else {
                            self.screenshot_requested = true;
                        }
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
                    if self.calendar_open && pressed && code == 1 {
                        self.calendar_open = false;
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
                        if code == 38 || code == 30 {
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
                        if (2..=5).contains(&code) {
                            let shift = self.mod_shift;
                            let index = (code - 2) as usize;
                            if shift {
                                self.move_focused_to_workspace(index);
                            } else {
                                self.switch_workspace(index);
                            }
                            continue;
                        }
                        match code {
                            105 => self.snap_focused(SnapZone::Left),
                            106 => self.snap_focused(SnapZone::Right),
                            103 => self.snap_focused(SnapZone::Top),
                            108 => self.restore_or_minimize_focused(),
                            32 => self.toggle_show_desktop(),
                            50 => self.minimize_focused(),
                            16 => self.close_focused(),
                            18 => {
                                let _ = self.launch_named("thunar") || self.launch_named("file");
                            }
                            _ => {}
                        }
                        if matches!(code, 105 | 106 | 103 | 108 | 32 | 50 | 16 | 18) {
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
                    if self.tray_menu_open && pressed && code == 1 {
                        self.close_tray_menu();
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
                                    self.start_selected = 0;
                                }
                                103 => {
                                    self.start_selected = self.start_selected.saturating_sub(1);
                                }
                                108 => {
                                    let count = self.filtered_apps().len();
                                    if self.start_selected + 1 < count {
                                        self.start_selected += 1;
                                    }
                                }
                                28 => {
                                    if let Some(command) = self.start_command() {
                                        self.launch_shell_command(&command);
                                    } else if let Some(index) =
                                        self.filtered_apps().get(self.start_selected).copied()
                                    {
                                        self.launch_app(index);
                                    }
                                    self.start_open = false;
                                    self.start_query.clear();
                                }
                                _ => {}
                            }
                        }
                        continue;
                    }
                    if !wl_active && self.mod_ctrl && self.mod_shift && pressed {
                        match code {
                            46 => {
                                if let Some(text) = self
                                    .terminal
                                    .as_ref()
                                    .and_then(|term| term.selection_text())
                                {
                                    let _ = crate::services::clipboard::write_text(&text);
                                }
                                continue;
                            }
                            47 => {
                                if let Some(text) = crate::services::clipboard::read_text()
                                    && let Some(terminal) = self.terminal.as_mut()
                                {
                                    terminal.clear_selection();
                                    terminal.write(text.as_bytes());
                                }
                                continue;
                            }
                            _ => {}
                        }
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
                        let speed = self.settings.pointer_speed.clamp(0.4, 2.5);
                        cursor.x = (cursor.x + dx as f32 * speed).clamp(0.0, width);
                        cursor.y = (cursor.y + dy as f32 * speed).clamp(0.0, height);
                    }
                    if dx != 0 || dy != 0 {
                        self.cursor_moving_until = time + 0.16;
                    }
                    self.pointer_moved(time);
                    if self.terminal_selecting
                        && let (Some(terminal), Some(cursor)) =
                            (self.terminal.as_mut(), self.cursor)
                    {
                        terminal.update_selection(cursor);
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
                    let next = pos2(x * width, y * height);
                    if self
                        .cursor
                        .is_some_and(|previous| (previous - next).length() > 0.4)
                    {
                        self.cursor_moving_until = time + 0.16;
                    }
                    self.cursor = Some(next);
                    self.pointer_moved(time);
                    if self.terminal_selecting
                        && let (Some(terminal), Some(cursor)) =
                            (self.terminal.as_mut(), self.cursor)
                    {
                        terminal.update_selection(cursor);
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
                InputEvent::Button { button, pressed } => {
                    if button == 272 {
                        self.pointer_down = pressed;
                    }
                    if self.lock.active {
                        self.pointer_down = false;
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
                            } else if let Some((user, _)) = self
                                .lock_user_chips
                                .iter()
                                .find(|(_, rect)| rect.contains(cursor))
                            {
                                self.lock.username = user.clone();
                                self.lock.focus = LockField::Password;
                                self.lock.error = None;
                            }
                        }
                        continue;
                    }
                    if self.region_select.is_some() {
                        if button == 272
                            && let Some(cursor) = self.cursor
                        {
                            if pressed {
                                self.region_select = Some(RegionSelect {
                                    start: Some(cursor),
                                    current: cursor,
                                });
                            } else {
                                self.finish_region_select();
                            }
                        }
                        continue;
                    }
                    if button == 273 {
                        if self.map_open || self.power_open || self.switcher.is_some() {
                            continue;
                        }
                        if pressed && self.tray_menu_open {
                            self.close_tray_menu();
                            continue;
                        }
                        if pressed
                            && let Some(cursor) = self.cursor
                            && let Some((key, rect)) = self
                                .status_bars
                                .iter()
                                .flat_map(|bar| bar.sni_items.iter())
                                .find(|(_, rect)| rect.contains(cursor))
                                .cloned()
                        {
                            self.open_tray_context(&key, rect);
                            self.ui_capture = true;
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
                    if !pressed && self.terminal_selecting {
                        if let Some(terminal) = self.terminal.as_mut() {
                            terminal.end_selection();
                        }
                        self.terminal_selecting = false;
                        self.ui_capture = false;
                        self.pointer_down = false;
                        continue;
                    }
                    if pressed {
                        if self.handle_hud_click(cursor) {
                            self.ui_capture = true;
                            self.sound.play(SoundKind::Click);
                            continue;
                        }
                    } else {
                        let captured = self.ui_capture;
                        self.ui_capture = false;
                        if let Some(kind) = self.tray_drag.take() {
                            self.apply_slider(kind, cursor.x, time, true);
                            self.tray_drag_value = None;
                        }
                        if let Some(drag) = self.drag.take() {
                            if drag.mode == DragMode::Move
                                && let Some(zone) =
                                    snap_zone(cursor, screen_bounds(self.screen_size))
                            {
                                self.apply_snap(drag.id, zone);
                            }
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
                    if self.region_select.is_some() || self.switcher.is_some() || self.calendar_open
                    {
                        continue;
                    }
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
                    // Wheel over the tray adjusts volume or brightness.
                    if self.tray_open
                        && let Some(cursor) = self.cursor
                        && self.tray_rect.contains(cursor)
                    {
                        if self.tray_volume_slider.width() > 0.0
                            && cursor.y < self.tray_brightness_slider.min.y
                        {
                            if self.audio.snapshot().available {
                                let value = self.audio.step(delta as i16 * 5);
                                self.show_osd(OsdKind::Volume, value, true);
                            }
                        } else if let Some(value) = self.power.step_brightness(delta as i16 * 5) {
                            self.show_osd(OsdKind::Brightness, value, true);
                        }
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
            let infos = self
                .wayland
                .as_ref()
                .map(|wayland| wayland.window_infos())
                .unwrap_or_default();
            let mut focus = self.first_window_on_workspace(self.active_workspace);
            if focus.is_none() && self.win_states.is_empty() {
                focus = visible_windows(infos.clone())
                    .into_iter()
                    .find(|info| info.overlay.is_none())
                    .map(|info| info.id);
            }
            self.wl_focus = focus;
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
            let mut mask = 0u32;
            if self.mod_shift {
                mask |= 1;
            }
            if self.mod_ctrl {
                mask |= 4;
            }
            if self.mod_alt {
                mask |= 8;
            }
            if self.pressed.contains(&125) || self.pressed.contains(&126) {
                mask |= 64;
            }
            if mask != self.wl_mods {
                self.wl_mods = mask;
                wayland.submit(WlInput::Modifiers { mask });
            }
        }
        if let Some(terminal) = self.terminal.as_mut()
            && terminal.poll()
        {
            self.term_frame_at = time;
        }
        if let Some(focus) = self.wl_focus
            && self.recent_windows.front().copied() != Some(focus)
        {
            self.recent_windows.retain(|id| *id != focus);
            self.recent_windows.push_front(focus);
            self.recent_windows.truncate(16);
        }

        let painter = ui.painter();
        let ctx = ui.ctx().clone();
        self.cursor_atlas.ensure(&ctx);
        self.poll_external_icons(time);
        self.refresh_custom_icons(&ctx);
        let w = width as f32;
        let h = height as f32;
        self.screen_size = (w, h);
        if self.cursor.is_none() {
            self.cursor = Some(pos2(w / 2.0, h / 2.0));
        }
        if self.lock.active {
            self.draw_lock_screen(painter, w, h, time);
            if let Some(cursor) = self.cursor {
                let moving = time < self.cursor_moving_until;
                self.cursor_atlas.draw(
                    painter,
                    cursor,
                    self.cursor_kind,
                    self.cursor_style,
                    self.settings.cursor_scale,
                    time,
                    self.settings.cursor_animation,
                    moving,
                );
            }
            return;
        }
        let metrics = Arc::clone(&self.metrics);
        self.ensure_app_icons(&ctx);
        self.ensure_tray_icons(&ctx);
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

        draw_topbar(
            painter,
            w,
            &metrics,
            self.fps,
            self.active_workspace,
            self.settings.dnd,
            &self.custom_icons,
        );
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
        const BAR: f32 = STATUS_BAR_HEIGHT;
        const BAR_MARGIN: f32 = STATUS_BAR_MARGIN;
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
                tr("终端 // 伪终端不可用", "SHELL // PTY UNAVAILABLE"),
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
            self.settings.globe_location,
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

        // Application windows float inside the space between the top bar and
        // the enabled status bars, so snapped/maximised windows never cover
        // the HUD chrome.
        let window_area = window_work_area((w, h), &self.settings);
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
        let windows: Vec<WindowInfo> = self
            .windows_cache
            .iter()
            .filter(|info| {
                self.win_states
                    .get(&info.id)
                    .is_none_or(|state| state.workspace == self.active_workspace)
            })
            .cloned()
            .collect();
        let pinned = self.pinned_indices();
        let unread = self.notif_unread;
        let audio_state = self.audio.snapshot();
        let mut drawn = Vec::with_capacity(self.status_bars.len());
        for slot in &self.status_bars {
            let mut hits = if slot.pos.horizontal() {
                draw_statusbar_h(
                    painter,
                    slot.rect,
                    &metrics,
                    self.status_logo.as_ref(),
                    &self.custom_icons,
                    &self.apps,
                    &self.app_icons,
                    &pinned,
                    self.cursor,
                    &windows,
                    &self.win_states,
                    self.wl_focus,
                    &self.window_apps,
                    unread,
                    &audio_state,
                    &power_state,
                    &net,
                    self.settings.dnd,
                    self.active_workspace,
                    &self.tray_items,
                    &self.tray_icon_textures,
                )
            } else {
                draw_statusbar_v(
                    painter,
                    slot.rect,
                    self.status_logo.as_ref(),
                    &self.custom_icons,
                    &self.apps,
                    &self.app_icons,
                    &pinned,
                    self.cursor,
                    &windows,
                    &self.win_states,
                    self.wl_focus,
                    &self.window_apps,
                    unread,
                    &audio_state,
                    &power_state,
                    &net,
                    self.settings.dnd,
                    self.active_workspace,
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
        self.draw_tray(painter, window_area, &audio_state, &power_state, &net);
        self.draw_tray_menu(painter, window_area);
        self.draw_wifi_panel(painter, window_area, time);
        self.draw_notif_panel(painter, window_area);
        self.draw_calendar(painter, window_area);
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
        self.draw_switcher(painter, window_area);
        self.draw_region_select(painter, window_area);
        self.draw_osd(painter, window_area, time);
        self.draw_toasts(painter, w, time);
        // Machines without a hardware backlight emulate brightness by dimming
        // the whole compositor output.
        if power_state.software
            && let Some(brightness) = power_state.brightness
            && brightness < 100
        {
            let alpha = ((100 - brightness) as f32 * 1.7).min(175.0) as u8;
            painter.rect_filled(
                window_area,
                0.0,
                Color32::from_rgba_unmultiplied(0, 0, 0, alpha),
            );
        }

        self.draw_drag_ghost(painter);
        self.cursor_kind = self.hover_cursor();
        if let Some(cursor) = self.cursor {
            let moving = time < self.cursor_moving_until;
            self.cursor_atlas.draw(
                painter,
                cursor,
                self.cursor_kind,
                self.cursor_style,
                self.settings.cursor_scale,
                time,
                self.settings.cursor_animation,
                moving,
            );
        }
    }

    /// Loads launcher/status-bar icons once, decoding PNG/SVG files on a
    /// worker thread so hundreds of icons never stall the first frame.
    fn ensure_app_icons(&mut self, ctx: &egui::Context) {
        if self.app_icons_ready {
            if let Some(rx) = self.app_icon_rx.as_ref() {
                let mut finished = false;
                for _ in 0..32 {
                    match rx.try_recv() {
                        Ok((index, width, height, pixels)) => {
                            if index < self.app_icons.len() {
                                let image = egui::ColorImage::from_rgba_unmultiplied(
                                    [width, height],
                                    &pixels,
                                );
                                self.app_icons[index] = Some(ctx.load_texture(
                                    format!("app-icon-{index}"),
                                    image,
                                    egui::TextureOptions::LINEAR,
                                ));
                            }
                        }
                        Err(TryRecvError::Empty) => break,
                        Err(TryRecvError::Disconnected) => {
                            finished = true;
                            break;
                        }
                    }
                }
                if finished {
                    self.app_icon_rx = None;
                }
            }
            return;
        }
        self.app_icons_ready = true;
        let items: Vec<(usize, PathBuf)> = self
            .apps
            .iter()
            .enumerate()
            .filter_map(|(index, app)| app.icon.clone().map(|path| (index, path)))
            .collect();
        let (tx, rx) = mpsc::channel();
        self.app_icon_rx = Some(rx);
        std::thread::Builder::new()
            .name("app-icons".into())
            .spawn(move || {
                for (index, path) in items {
                    if let Some((width, height, pixels)) = load_icon(&path)
                        && tx.send((index, width, height, pixels)).is_err()
                    {
                        break;
                    }
                }
            })
            .ok();
    }

    /// Polls StatusNotifierItem icons and uploads changed bitmaps as textures.
    fn ensure_tray_icons(&mut self, ctx: &egui::Context) {
        self.tray_items = self.tray_service.snapshot();
        let mut seen = HashSet::new();
        for item in &self.tray_items {
            seen.insert(item.key.clone());
            let reload = self
                .tray_icon_textures
                .get(&item.key)
                .is_none_or(|(serial, _)| *serial != item.icon_serial);
            if reload {
                let texture = item.icon.as_ref().map(|icon| {
                    let image = egui::ColorImage::from_rgba_unmultiplied(
                        [icon.width, icon.height],
                        &icon.rgba,
                    );
                    ctx.load_texture(
                        format!("tray-icon-{}", item.key),
                        image,
                        egui::TextureOptions::LINEAR,
                    )
                });
                self.tray_icon_textures
                    .insert(item.key.clone(), (item.icon_serial, texture));
            }
        }
        self.tray_icon_textures.retain(|key, _| seen.contains(key));
    }

    /// Opens a third-party tray item's menu, or activates it when it has none.
    fn open_tray_item(&mut self, key: &str, rect: Rect) {
        let Some(item) = self.tray_items.iter().find(|item| item.key == key).cloned() else {
            return;
        };
        let x = rect.center().x as i32;
        let y = rect.center().y as i32;
        self.start_open = false;
        self.tray_open = false;
        self.power_open = false;
        self.power_confirm = None;
        self.wifi_open = false;
        self.notif_open = false;
        self.calendar_open = false;
        if item.menu_path.is_some() && (item.item_is_menu || !item.has_activate) {
            self.show_tray_menu(&item.key, rect, x, y);
        } else {
            self.tray_service.activate(&item.key, x, y);
            self.close_tray_menu();
        }
    }

    /// Right-click action for a third-party tray item.
    fn open_tray_context(&mut self, key: &str, rect: Rect) {
        let Some(item) = self.tray_items.iter().find(|item| item.key == key).cloned() else {
            return;
        };
        let x = rect.center().x as i32;
        let y = rect.center().y as i32;
        self.start_open = false;
        self.tray_open = false;
        self.power_open = false;
        self.power_confirm = None;
        self.wifi_open = false;
        self.notif_open = false;
        self.calendar_open = false;
        if item.menu_path.is_some() {
            self.show_tray_menu(&item.key, rect, x, y);
        } else {
            self.tray_service.context_menu(&item.key, x, y);
            self.close_tray_menu();
        }
    }

    fn show_tray_menu(&mut self, key: &str, anchor: Rect, _x: i32, _y: i32) {
        self.tray_service.clear_menu();
        self.tray_service.open_menu(key);
        self.tray_menu_owner = Some(key.to_string());
        self.tray_menu_anchor = anchor;
        self.tray_menu = None;
        self.tray_menu_hits.clear();
        self.tray_menu_open = true;
    }

    fn close_tray_menu(&mut self) {
        if self.tray_menu_open {
            self.tray_service.clear_menu();
        }
        self.tray_menu_open = false;
        self.tray_menu_owner = None;
        self.tray_menu = None;
        self.tray_menu_rect = Rect::NOTHING;
        self.tray_menu_hits.clear();
    }

    /// Floating popup for a DBusMenu exported by a tray item.
    fn draw_tray_menu(&mut self, painter: &Painter, screen: Rect) {
        self.tray_menu_hits.clear();
        if !self.tray_menu_open {
            self.tray_menu_rect = Rect::NOTHING;
            return;
        }
        if let Some(owner) = self.tray_menu_owner.clone()
            && let Some(menu) = self.tray_service.menu()
            && menu.owner == owner
        {
            self.tray_menu = Some(menu);
        }
        let cursor = self.cursor;
        let entries = self
            .tray_menu
            .as_ref()
            .map(|menu| menu.entries.clone())
            .unwrap_or_default();
        let title = self
            .tray_menu
            .as_ref()
            .and_then(|menu| {
                self.tray_items
                    .iter()
                    .find(|item| item.key == menu.owner)
                    .map(|item| item.title.clone())
            })
            .filter(|title| !title.trim().is_empty())
            .unwrap_or_else(|| tr("托盘菜单", "TRAY MENU").to_string());
        let row_height = 22.0;
        let rows = entries.len().max(1);
        let max_label = entries
            .iter()
            .map(|entry| entry.label.chars().count() + entry.depth * 2)
            .max()
            .unwrap_or(10);
        let width = (max_label as f32 * 7.2 + 44.0).clamp(176.0, 300.0);
        let height = 42.0 + rows as f32 * row_height + 12.0;
        let rect = popup_rect(self.tray_menu_anchor, screen, width, height);
        self.tray_menu_rect = rect;
        painter.rect_filled(
            rect.translate(vec2(4.0, 5.0)),
            6.0,
            Color32::from_rgba_unmultiplied(0, 0, 0, 150),
        );
        let inner = panel(painter, rect, &title);
        let left = inner.min.x;
        let right = inner.max.x;
        let mut y = inner.min.y;
        if entries.is_empty() {
            painter.text(
                pos2(left, y),
                Align2::LEFT_TOP,
                tr("菜单加载中…", "LOADING MENU…"),
                FontId::monospace(9.0),
                THEME.muted,
            );
            return;
        }
        let mut hits = Vec::new();
        for entry in &entries {
            let row = Rect::from_min_size(pos2(left, y), vec2(right - left, row_height));
            if entry.separator {
                painter.line_segment(
                    [
                        pos2(left + 4.0, row.center().y),
                        pos2(right - 4.0, row.center().y),
                    ],
                    Stroke::new(1.0, THEME.line),
                );
                y += row_height * 0.6;
                continue;
            }
            let hovered = entry.enabled && cursor.is_some_and(|cursor| row.contains(cursor));
            if hovered {
                painter.rect_filled(row, 2.0, THEME.panel_alt);
            }
            let indent = entry.depth as f32 * 10.0;
            painter.text(
                pos2(row.min.x + 8.0 + indent, row.center().y),
                Align2::LEFT_CENTER,
                clamp_text(&entry.label, 32),
                FontId::monospace(9.5),
                if !entry.enabled {
                    THEME.muted
                } else if hovered {
                    THEME.accent
                } else {
                    THEME.text
                },
            );
            hits.push((entry.id, row));
            y += row_height;
        }
        self.tray_menu_hits = hits;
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
                        self.toggle_maximize(frame.id);
                    }
                }
                return Some(true);
            }
            // The titlebar moves the window; a double click maximises it.
            if frame.titlebar.contains(cursor) {
                let now = self.last_time;
                if let Some((id, at)) = self.titlebar_click
                    && id == frame.id
                    && now - at < 0.4
                {
                    self.titlebar_click = None;
                    self.toggle_maximize(frame.id);
                    return Some(true);
                }
                self.titlebar_click = Some((frame.id, now));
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
        // A DBusMenu popup from a tray icon is the topmost surface.
        if self.tray_menu_open {
            for (id, rect) in self.tray_menu_hits.clone() {
                if !rect.contains(cursor) {
                    continue;
                }
                if let Some(menu) = self.tray_menu.clone()
                    && menu
                        .entries
                        .iter()
                        .find(|entry| entry.id == id && !entry.separator)
                        .is_some_and(|entry| entry.enabled)
                {
                    self.tray_service
                        .menu_event(&menu.service, &menu.path, id, "clicked");
                }
                self.close_tray_menu();
                return true;
            }
            self.close_tray_menu();
            return true;
        }
        // The Alt+Tab switcher floats above every other surface.
        if self.switcher.is_some() {
            if let Some((index, _)) = self
                .switcher_hits
                .iter()
                .find(|(_, rect)| rect.contains(cursor))
                .copied()
            {
                self.select_switcher(index);
            }
            self.switcher = None;
            return true;
        }
        if let Some((id, _)) = self
            .toast_hits
            .iter()
            .find(|(_, rect)| rect.contains(cursor))
            .copied()
        {
            self.toasts.retain(|toast| toast.id != id);
            return true;
        }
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
                    } else if let Some(slot) = picker.icon_slot.clone() {
                        self.apply_icon(&slot, path);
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
                            // Lock first so resuming from sleep requires signing in.
                            self.lock_session();
                            spawn_system("systemctl suspend");
                            self.power_open = false;
                            self.power_confirm = None;
                        }
                        PowerAction::Logout => {
                            self.logout_session();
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
            if self.notif_dnd.contains(cursor) {
                self.settings.dnd = !self.settings.dnd;
                if self.settings.dnd {
                    self.notif_unread = 0;
                    self.toasts.clear();
                }
                self.settings.save();
                return true;
            }
            if self.notif_rect.contains(cursor) {
                return true;
            }
            self.notif_open = false;
            return true;
        }
        if self.calendar_open {
            if self.calendar_prev.contains(cursor) {
                self.shift_calendar_month(-1);
                return true;
            }
            if self.calendar_next.contains(cursor) {
                self.shift_calendar_month(1);
                return true;
            }
            if self.calendar_rect.contains(cursor) {
                return true;
            }
            self.calendar_open = false;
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
                        4 => {
                            self.settings_open = true;
                            self.settings_tab = 3;
                            self.tray_open = false;
                            self.refresh_wallpapers();
                        }
                        5 => self.toggle_show_desktop(),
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
            if self.start_run_hit.contains(cursor) {
                if let Some(command) = self.start_command() {
                    self.launch_shell_command(&command);
                }
                self.start_open = false;
                self.start_query.clear();
                return true;
            }
            for (index, rect) in self.start_item_hits.clone() {
                if rect.contains(cursor) {
                    // Close the menu so the dock is visible, then resolve the
                    // click on release: a tap launches, a drag adds to the dock.
                    self.start_open = false;
                    self.start_query.clear();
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
            if self.tray_mute.contains(cursor) {
                self.audio.toggle_mute();
                let state = self.audio.snapshot();
                self.show_osd(OsdKind::Mute, state.volume, state.available);
                return true;
            }
            if self.tray_volume_slider.contains(cursor) {
                self.tray_drag = Some(SliderKind::Volume);
                self.tray_drag_value = None;
                self.apply_slider(SliderKind::Volume, cursor.x, self.last_time, true);
                return true;
            }
            if self.tray_brightness_slider.contains(cursor) {
                self.tray_drag = Some(SliderKind::Brightness);
                self.tray_drag_value = None;
                self.apply_slider(SliderKind::Brightness, cursor.x, self.last_time, true);
                return true;
            }
            if self.tray_sink.contains(cursor) {
                if let Some(label) = self.audio.cycle_sink() {
                    self.notify(tr("音频输出", "AUDIO OUTPUT"), &label, THEME.accent);
                    self.audio.refresh();
                }
                return true;
            }
            for (key, rect) in self.tray_item_hits.clone() {
                if rect.contains(cursor) {
                    self.open_tray_item(&key, rect);
                    return true;
                }
            }
            for (id, rect) in self.tray_app_hits.clone() {
                if !rect.contains(cursor) {
                    continue;
                }
                self.focus_window(id);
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
            for (index, rect) in &bar.workspaces {
                if rect.contains(cursor) {
                    self.switch_workspace(*index);
                    self.start_open = false;
                    self.tray_open = false;
                    self.power_open = false;
                    self.notif_open = false;
                    self.wifi_open = false;
                    return true;
                }
            }
            if bar.clock.contains(cursor) {
                self.calendar_open = !self.calendar_open;
                if self.calendar_open {
                    self.calendar_anchor = bar.clock;
                    self.calendar_month = current_year_month();
                    self.start_open = false;
                    self.tray_open = false;
                    self.power_open = false;
                    self.wifi_open = false;
                    self.notif_open = false;
                }
                return true;
            }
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
                self.focus_window(*id);
                return true;
            }
            for (key, rect) in &bar.sni_items {
                if !rect.contains(cursor) {
                    continue;
                }
                let key = key.clone();
                let rect = *rect;
                self.open_tray_item(&key, rect);
                return true;
            }
            if bar.tray.contains(cursor) {
                self.tray_open = true;
                self.tray_anchor = bar.tray;
                self.audio.refresh();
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
                self.toggle_show_desktop();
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
        if !self
            .wayland
            .as_ref()
            .is_some_and(|wayland| wayland.has_windows())
            && let Some(terminal) = self.terminal.as_mut()
            && terminal.begin_selection(cursor)
        {
            self.terminal_selecting = true;
            self.flush_input();
            return true;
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
        self.pending_apps.push_back(index);
        if self.pending_apps.len() > 6 {
            self.pending_apps.pop_front();
        }
        self.notify(tr("应用已启动", "APP LAUNCHED"), &name, THEME.accent);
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
        let inner = panel(painter, rect, tr("应用 // 停靠栏", "APPS // DOCK"));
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
                Some(index) => draw_app_icon(
                    painter,
                    area,
                    index,
                    &self.apps,
                    &self.app_icons,
                    &self.custom_icons,
                ),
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
            DockItem::Trash => {
                if !draw_custom_icon(painter, &self.custom_icons, "trash", area) {
                    draw_trash_glyph(painter, area);
                }
            }
            DockItem::Home => {
                if !draw_custom_icon(painter, &self.custom_icons, "home", area) {
                    draw_home_glyph(painter, area);
                }
            }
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
            (_, Some(index)) => draw_app_icon(
                painter,
                ghost,
                index,
                &self.apps,
                &self.app_icons,
                &self.custom_icons,
            ),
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
                self.notify(tr("文件", "FILES"), &label, THEME.accent);
            }
            DockItem::Trash => {
                let trash = home_dir().join(".local/share/Trash/files");
                if trash.is_dir() {
                    self.files_dir = trash;
                    self.files_scroll = 0;
                    self.refresh_files();
                    self.notify(tr("文件", "FILES"), tr("回收站", "Trash"), THEME.accent);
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

    /// Focuses (or restores) a live window of `index`; `false` when the app
    /// has no running window. Clicking a launcher icon never minimises.
    fn focus_running_app(&mut self, index: usize) -> bool {
        let mut best: Option<(u8, u64)> = None;
        for (id, app) in &self.window_apps {
            if *app != index {
                continue;
            }
            let live = self
                .windows_cache
                .iter()
                .any(|info| info.id == *id && info.overlay.is_none());
            if !live {
                continue;
            }
            let score = match self.win_states.get(id) {
                Some(state) => {
                    (state.workspace != self.active_workspace) as u8 * 2 + state.minimized as u8
                }
                None => 1,
            };
            if best.is_none_or(|(best_score, _)| score < best_score) {
                best = Some((score, *id));
            }
        }
        match best {
            Some((_, id)) => {
                self.focus_window(id);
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
        self.start_run_hit = Rect::NOTHING;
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
        let command = self.start_command();
        let row_height = 26.0;
        let rows = ((list.height() / row_height).floor() as usize).max(1);
        self.start_rows = rows;
        let max_scroll = filtered.len().saturating_sub(rows);
        if !filtered.is_empty() {
            self.start_selected = self.start_selected.min(filtered.len() - 1);
            if self.start_selected < self.start_scroll {
                self.start_scroll = self.start_selected;
            }
            if self.start_selected >= self.start_scroll + rows {
                self.start_scroll = self.start_selected + 1 - rows;
            }
        } else {
            self.start_selected = 0;
        }
        self.start_scroll = self.start_scroll.min(max_scroll);
        if let Some(command) = command.as_deref() {
            let cell = Rect::from_min_size(list.min, vec2(list.width(), row_height));
            let hovered = self.cursor.is_some_and(|cursor| cell.contains(cursor));
            painter.rect_filled(
                cell.shrink(1.0),
                3.0,
                if hovered {
                    THEME.panel_alt
                } else {
                    THEME.panel
                },
            );
            painter.rect_stroke(
                cell.shrink(1.0),
                3.0,
                Stroke::new(1.0, THEME.accent),
                StrokeKind::Inside,
            );
            painter.text(
                pos2(cell.min.x + 8.0, cell.center().y),
                Align2::LEFT_CENTER,
                ">_",
                FontId::monospace(10.0),
                THEME.accent,
            );
            painter.text(
                pos2(cell.min.x + 30.0, cell.center().y),
                Align2::LEFT_CENTER,
                clamp_text(
                    &pick(format!("运行 // {command}"), format!("RUN // {command}")),
                    34,
                ),
                FontId::monospace(9.0),
                THEME.accent,
            );
            painter.text(
                pos2(cell.max.x - 6.0, cell.center().y),
                Align2::RIGHT_CENTER,
                "ENTER",
                FontId::monospace(7.0),
                THEME.muted,
            );
            self.start_run_hit = cell;
        } else if filtered.is_empty() {
            let message = if self.start_query.trim_start().starts_with('>') {
                tr("输入命令 · ENTER 运行", "TYPE A COMMAND · ENTER RUN")
            } else {
                tr("无匹配结果", "NO MATCH")
            };
            painter.text(
                list.center(),
                Align2::CENTER_CENTER,
                message,
                FontId::monospace(9.0),
                THEME.muted,
            );
        }
        if command.is_none() {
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
                let selected = slot == self.start_selected;
                let hovered = self.cursor.is_some_and(|cursor| cell.contains(cursor));
                if selected {
                    painter.rect_filled(cell.shrink(1.0), 3.0, THEME.panel_alt);
                    painter.rect_stroke(
                        cell.shrink(1.0),
                        3.0,
                        Stroke::new(1.0, THEME.accent_dim),
                        StrokeKind::Inside,
                    );
                    painter.rect_filled(
                        Rect::from_min_size(
                            cell.min + vec2(1.0, 4.0),
                            vec2(2.0, cell.height() - 8.0),
                        ),
                        0.0,
                        THEME.accent,
                    );
                } else if hovered {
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
                    if selected || hovered {
                        THEME.accent
                    } else {
                        THEME.text
                    },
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
        }

        painter.text(
            pos2(rect.min.x + 12.0, rect.max.y - 6.0),
            Align2::LEFT_BOTTOM,
            pick(
                format!(
                    "{} 应用 · ↑↓ 选择 · ENTER 运行 · ALT+F2 命令",
                    filtered.len()
                ),
                format!(
                    "{} APPS · ↑↓ SELECT · ENTER RUN · ALT+F2 CMD",
                    filtered.len()
                ),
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
            tr("更换壁纸", "Change wallpaper"),
            tr("显示桌面", "Show desktop"),
            tr("锁定屏幕", "Lock screen"),
        ];
        let width = 160.0;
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
        let icon_slot = picker
            .icon_slot
            .as_deref()
            .and_then(crate::services::icons::slot);
        let active_path: Option<PathBuf> = match picker.icon_slot.as_deref() {
            Some(slot) => self
                .settings
                .icons
                .get(slot)
                .map(|raw| crate::services::icons::resolve(raw)),
            None => self.wallpaper_path.as_deref().map(PathBuf::from),
        };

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

        let (picker_title, picker_subtitle) = match icon_slot {
            Some(slot) => {
                let label = crate::services::icons::label(slot);
                (
                    pick(
                        format!("选择图标 // {label}"),
                        format!("SELECT ICON // {}", label.to_uppercase()),
                    ),
                    tr("图标文件", "ICON FILE").to_string(),
                )
            }
            None => (
                tr("选择壁纸", "SELECT WALLPAPER").to_string(),
                tr("文件系统", "FILE SYSTEM").to_string(),
            ),
        };
        let subtitle_x = rect.min.x + 30.0 + picker_title.chars().count() as f32 * 10.5;
        painter.text(
            pos2(rect.min.x + 18.0, rect.min.y + 19.0),
            Align2::LEFT_CENTER,
            picker_title,
            FontId::monospace(11.0),
            THEME.accent,
        );
        painter.text(
            pos2(subtitle_x, rect.min.y + 19.0),
            Align2::LEFT_CENTER,
            picker_subtitle,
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
            let active = !row.is_dir && active_path.as_deref() == Some(row.path.as_path());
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

        let picker_footer = match icon_slot {
            Some(_) => tr(
                "点击图片设为图标 · ESC 关闭",
                "CLICK AN IMAGE TO SET ICON · ESC CLOSES",
            ),
            None => tr(
                "点击图片立即应用 · ESC 关闭",
                "CLICK AN IMAGE TO APPLY · ESC CLOSES",
            ),
        };
        painter.text(
            pos2(rect.min.x + 18.0, rect.max.y - 18.0),
            Align2::LEFT_CENTER,
            picker_footer,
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
            self.settings_reset_armed = false;
            return;
        }
        let width = (w - 28.0).clamp(620.0, 1180.0);
        let height = (h - 24.0).clamp(540.0, 860.0);
        let rect = Rect::from_center_size(pos2(w * 0.5, h * 0.5), vec2(width, height));
        self.settings_rect = rect;

        painter.rect_filled(
            rect.translate(vec2(8.0, 12.0)),
            16.0,
            Color32::from_rgba_unmultiplied(0, 0, 0, 170),
        );
        painter.rect_filled(rect, 16.0, Color32::from_rgb(4, 11, 8));
        painter.rect_stroke(
            rect,
            16.0,
            Stroke::new(1.0, Color32::from_rgba_unmultiplied(47, 163, 107, 120)),
            StrokeKind::Inside,
        );

        // Window header: title, subtitle and a comfortable close button.
        let header = Rect::from_min_max(rect.min, pos2(rect.max.x, rect.min.y + 64.0));
        painter.text(
            pos2(header.min.x + 24.0, header.min.y + 24.0),
            Align2::LEFT_CENTER,
            tr("设置", "Settings"),
            FontId::proportional(20.0),
            THEME.text,
        );
        painter.text(
            pos2(header.min.x + 24.0, header.min.y + 45.0),
            Align2::LEFT_CENTER,
            tr(
                "调整外观、输入与会话行为，所有更改立即生效",
                "Tune appearance, input and session behavior; changes apply immediately",
            ),
            FontId::proportional(11.0),
            THEME.muted,
        );
        let close = Rect::from_center_size(
            pos2(rect.max.x - 34.0, header.min.y + 30.0),
            vec2(30.0, 30.0),
        );
        let close_hovered = self.cursor.is_some_and(|cursor| close.contains(cursor));
        if close_hovered {
            painter.rect_filled(close, 8.0, SETTINGS_CARD_HOVER);
        }
        let inner = close.shrink(9.0);
        let stroke = Stroke::new(
            1.6,
            if close_hovered {
                THEME.accent
            } else {
                THEME.muted
            },
        );
        painter.line_segment([inner.left_top(), inner.right_bottom()], stroke);
        painter.line_segment([inner.right_top(), inner.left_bottom()], stroke);
        self.settings_hits.push((SettingAction::Close, close));
        painter.line_segment(
            [
                pos2(rect.min.x, header.max.y),
                pos2(rect.max.x, header.max.y),
            ],
            Stroke::new(1.0, THEME.line),
        );

        // Sidebar: icon + label categories; narrows on compact windows.
        let sidebar_width = if rect.width() < 960.0 { 176.0 } else { 212.0 };
        let side = Rect::from_min_max(
            pos2(rect.min.x + 14.0, header.max.y + 14.0),
            pos2(rect.min.x + 14.0 + sidebar_width, rect.max.y - 40.0),
        );
        for (index, name) in SETTINGS_TABS.iter().enumerate() {
            let cell = Rect::from_min_size(
                pos2(side.min.x, side.min.y + index as f32 * 48.0),
                vec2(side.width(), 42.0),
            );
            let selected = self.settings_tab == index;
            let hovered = self.cursor.is_some_and(|cursor| cell.contains(cursor));
            if selected {
                painter.rect_filled(cell, 9.0, SETTINGS_CARD_HOVER);
                painter.rect_filled(
                    Rect::from_min_max(
                        pos2(cell.min.x + 1.0, cell.min.y + 9.0),
                        pos2(cell.min.x + 4.0, cell.max.y - 9.0),
                    ),
                    1.5,
                    THEME.accent,
                );
            } else if hovered {
                painter.rect_filled(cell, 9.0, SETTINGS_CARD);
            }
            let color = if selected {
                THEME.accent
            } else if hovered {
                THEME.text
            } else {
                THEME.muted
            };
            draw_settings_tab_icon(
                painter,
                index,
                pos2(cell.min.x + 28.0, cell.center().y),
                color,
            );
            painter.text(
                pos2(cell.min.x + 50.0, cell.center().y),
                Align2::LEFT_CENTER,
                settings_tab_name(name),
                FontId::proportional(13.5),
                if selected { THEME.text } else { color },
            );
            self.settings_hits.push((SettingAction::Tab(index), cell));
        }
        // Reset button pinned to the bottom of the sidebar (two-step confirm).
        let reset = Rect::from_min_size(
            pos2(side.min.x, side.max.y - 38.0),
            vec2(side.width(), 34.0),
        );
        let reset_hovered = self.cursor.is_some_and(|cursor| reset.contains(cursor));
        if self.settings_reset_armed {
            painter.rect_filled(reset, 8.0, THEME.danger);
        } else if reset_hovered {
            painter.rect_filled(reset, 8.0, SETTINGS_CARD_HOVER);
        } else {
            painter.rect_filled(reset, 8.0, SETTINGS_CARD);
        }
        painter.rect_stroke(
            reset,
            8.0,
            Stroke::new(
                1.0,
                if self.settings_reset_armed {
                    THEME.danger
                } else {
                    THEME.line
                },
            ),
            StrokeKind::Inside,
        );
        painter.text(
            reset.center(),
            Align2::CENTER_CENTER,
            if self.settings_reset_armed {
                tr("再次点击确认重置", "CLICK AGAIN TO CONFIRM")
            } else {
                tr("恢复默认设置", "RESTORE DEFAULTS")
            },
            FontId::proportional(11.5),
            if self.settings_reset_armed {
                Color32::from_rgb(8, 12, 10)
            } else {
                THEME.muted
            },
        );
        self.settings_hits
            .push((SettingAction::ResetDefaults, reset));

        let full_content = Rect::from_min_max(
            pos2(side.max.x + 28.0, header.max.y + 18.0),
            pos2(rect.max.x - 28.0, rect.max.y - 42.0),
        );
        draw_settings_heading(painter, full_content, self.settings_tab);
        let content = Rect::from_min_max(
            pos2(full_content.min.x, full_content.min.y + 62.0),
            full_content.max,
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
                self.setting_row(
                    painter,
                    content,
                    3,
                    tr("光标动态", "CURSOR MOTION"),
                    &[
                        (
                            tr("开", "ON"),
                            self.settings.cursor_animation,
                            SettingAction::CursorAnimation(true),
                        ),
                        (
                            tr("关", "OFF"),
                            !self.settings.cursor_animation,
                            SettingAction::CursorAnimation(false),
                        ),
                    ],
                );
                painter.text(
                    pos2(content.min.x + 4.0, content.min.y + 4.0 * SETTING_ROW_STRIDE + 2.0),
                    Align2::LEFT_TOP,
                    tr(
                        "帧率越高动画越顺滑，CPU 占用也越高；窗口特效包含圆角、投影和开启动画。",
                        "Higher frame rates use more CPU; window effects add rounded corners, shadows and open animations.",
                    ),
                    FontId::proportional(11.0),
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
                self.setting_row(
                    painter,
                    content,
                    2,
                    tr("地球仪位置", "GLOBE LOCATION"),
                    &[
                        (
                            tr("显示", "SHOW"),
                            self.settings.globe_location,
                            SettingAction::GlobeLocation(true),
                        ),
                        (
                            tr("隐藏", "HIDE"),
                            !self.settings.globe_location,
                            SettingAction::GlobeLocation(false),
                        ),
                    ],
                );
                let grid = Rect::from_min_max(
                    pos2(
                        content.min.x,
                        content.min.y + 3.0 * SETTING_ROW_STRIDE + 4.0,
                    ),
                    content.max,
                );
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
                self.setting_row(
                    painter,
                    content,
                    5,
                    tr("自动锁屏", "AUTO LOCK"),
                    &[
                        (
                            tr("关", "OFF"),
                            self.settings.auto_lock_index() == 0,
                            SettingAction::AutoLock(0),
                        ),
                        (
                            "1m",
                            self.settings.auto_lock_index() == 1,
                            SettingAction::AutoLock(1),
                        ),
                        (
                            "5m",
                            self.settings.auto_lock_index() == 2,
                            SettingAction::AutoLock(2),
                        ),
                        (
                            "10m",
                            self.settings.auto_lock_index() == 3,
                            SettingAction::AutoLock(3),
                        ),
                        (
                            "15m",
                            self.settings.auto_lock_index() == 4,
                            SettingAction::AutoLock(4),
                        ),
                        (
                            "30m",
                            self.settings.auto_lock_index() == 5,
                            SettingAction::AutoLock(5),
                        ),
                    ],
                );
                let button = Rect::from_min_size(
                    pos2(
                        content.min.x,
                        content.min.y + 6.0 * SETTING_ROW_STRIDE + 6.0,
                    ),
                    vec2(168.0, 40.0),
                );
                let hovered = self.cursor.is_some_and(|cursor| button.contains(cursor));
                painter.rect_filled(
                    button,
                    9.0,
                    if hovered { THEME.accent } else { SETTINGS_CARD },
                );
                painter.rect_stroke(
                    button,
                    9.0,
                    Stroke::new(1.0, THEME.accent),
                    StrokeKind::Inside,
                );
                painter.text(
                    button.center(),
                    Align2::CENTER_CENTER,
                    tr("立即锁定", "LOCK NOW"),
                    FontId::proportional(12.5),
                    if hovered {
                        Color32::from_rgb(4, 12, 8)
                    } else {
                        THEME.accent
                    },
                );
                self.settings_hits.push((SettingAction::LockNow, button));
                let note_y = button.max.y + 16.0;
                painter.text(
                    pos2(content.min.x + 4.0, note_y),
                    Align2::LEFT_TOP,
                    tr(
                        "锁定后输入系统账号和密码（PAM）即可登录，支持 root 或普通用户切换。",
                        "Sign in with any system account password (PAM), including root.",
                    ),
                    FontId::proportional(11.0),
                    THEME.muted,
                );
                if let Ok(display) = std::fs::read_to_string("/tmp/blackk-mirror-display") {
                    let display = display.trim();
                    if !display.is_empty() {
                        painter.text(
                            pos2(content.min.x + 4.0, note_y + 24.0),
                            Align2::LEFT_TOP,
                            pick(
                                format!("OBS 屏幕采集 (XSHM)：X Server {display} · Display 0"),
                                format!(
                                    "OBS Display Capture (XSHM): X Server {display} · Display 0"
                                ),
                            ),
                            FontId::proportional(11.0),
                            THEME.accent,
                        );
                    }
                }
            }
            3 => {
                self.setting_row(
                    painter,
                    content,
                    0,
                    tr("指针速度", "POINTER SPEED"),
                    &[
                        (
                            "0.5×",
                            self.settings.pointer_speed_index() == 0,
                            SettingAction::PointerSpeed(0),
                        ),
                        (
                            "0.75×",
                            self.settings.pointer_speed_index() == 1,
                            SettingAction::PointerSpeed(1),
                        ),
                        (
                            "1.0×",
                            self.settings.pointer_speed_index() == 2,
                            SettingAction::PointerSpeed(2),
                        ),
                        (
                            "1.25×",
                            self.settings.pointer_speed_index() == 3,
                            SettingAction::PointerSpeed(3),
                        ),
                        (
                            "1.5×",
                            self.settings.pointer_speed_index() == 4,
                            SettingAction::PointerSpeed(4),
                        ),
                        (
                            "2.0×",
                            self.settings.pointer_speed_index() == 5,
                            SettingAction::PointerSpeed(5),
                        ),
                    ],
                );
                self.setting_row(
                    painter,
                    content,
                    1,
                    tr("触控板滚动", "TOUCHPAD SCROLL"),
                    &[
                        (
                            tr("开", "ON"),
                            self.settings.touchpad_scroll,
                            SettingAction::TouchpadScroll(true),
                        ),
                        (
                            tr("关", "OFF"),
                            !self.settings.touchpad_scroll,
                            SettingAction::TouchpadScroll(false),
                        ),
                    ],
                );
                self.setting_row(
                    painter,
                    content,
                    2,
                    tr("自然滚动", "NATURAL SCROLL"),
                    &[
                        (
                            tr("开", "ON"),
                            self.settings.touchpad_natural,
                            SettingAction::TouchpadNatural(true),
                        ),
                        (
                            tr("关", "OFF"),
                            !self.settings.touchpad_natural,
                            SettingAction::TouchpadNatural(false),
                        ),
                    ],
                );
                self.setting_row(
                    painter,
                    content,
                    3,
                    tr("轻点点击", "TAP TO CLICK"),
                    &[
                        (
                            tr("开", "ON"),
                            self.settings.touchpad_tap,
                            SettingAction::TouchpadTap(true),
                        ),
                        (
                            tr("关", "OFF"),
                            !self.settings.touchpad_tap,
                            SettingAction::TouchpadTap(false),
                        ),
                    ],
                );
                painter.text(
                    pos2(content.min.x + 4.0, content.min.y + 4.0 * SETTING_ROW_STRIDE + 4.0),
                    Align2::LEFT_TOP,
                    tr(
                        "触控板：单指移动、双指滚动、轻点点击；支持热插拔键鼠。终端选区后 Ctrl+Shift+C / V 复制粘贴。",
                        "Touchpad: one-finger motion, two-finger scroll, tap-to-click; hot-plug keyboards/mice. Terminal selection + Ctrl+Shift+C/V.",
                    ),
                    FontId::proportional(11.0),
                    THEME.muted,
                );
                painter.text(
                    pos2(content.min.x + 4.0, content.min.y + 4.0 * SETTING_ROW_STRIDE + 28.0),
                    Align2::LEFT_TOP,
                    tr(
                        "当前键位固定为 US；输入法需在 /etc/environment 设置 GTK_IM_MODULE / QT_IM_MODULE 并自启动 fcitx/ibus。",
                        "Keyboard layout is fixed to US; input methods need GTK_IM_MODULE / QT_IM_MODULE in /etc/environment and autostarted fcitx/ibus.",
                    ),
                    FontId::proportional(11.0),
                    THEME.muted,
                );
            }
            4 => {
                // Accent colour card; clicking a swatch repaints the HUD.
                let accent_card = setting_row_rect(content, 0);
                painter.rect_filled(accent_card, 10.0, SETTINGS_CARD);
                painter.rect_stroke(
                    accent_card,
                    10.0,
                    Stroke::new(1.0, THEME.line),
                    StrokeKind::Inside,
                );
                painter.text(
                    pos2(accent_card.min.x + 18.0, accent_card.min.y + 22.0),
                    Align2::LEFT_CENTER,
                    tr("强调色", "ACCENT"),
                    FontId::proportional(13.5),
                    THEME.text,
                );
                painter.text(
                    pos2(accent_card.min.x + 18.0, accent_card.min.y + 42.0),
                    Align2::LEFT_CENTER,
                    tr("界面高亮与焦点颜色", "Highlight and focus colour"),
                    FontId::proportional(10.5),
                    THEME.muted,
                );
                let swatch = 28.0;
                let swatch_gap = 10.0;
                let swatch_total = theme::ACCENTS.len() as f32 * swatch
                    + (theme::ACCENTS.len() - 1) as f32 * swatch_gap;
                let swatch_x = accent_card.max.x - 18.0 - swatch_total;
                for (index, (name, rgb)) in theme::ACCENTS.iter().enumerate() {
                    let cell = Rect::from_center_size(
                        pos2(
                            swatch_x + index as f32 * (swatch + swatch_gap) + swatch * 0.5,
                            accent_card.center().y,
                        ),
                        vec2(swatch, swatch),
                    );
                    let selected = self.settings.accent == *name;
                    let hovered = self.cursor.is_some_and(|cursor| cell.contains(cursor));
                    painter.rect_filled(cell, 7.0, Color32::from_rgb(rgb[0], rgb[1], rgb[2]));
                    painter.rect_stroke(
                        cell,
                        7.0,
                        Stroke::new(
                            if selected { 2.5 } else { 1.0 },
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

                // Wallpaper card: thumbnail tiles for `无`, local images and
                // the tile that opens the picker.
                let ctx = painter.ctx().clone();
                let options = self.wallpapers.clone();
                let current = self.wallpaper_path.clone();
                let per_row = 4usize;
                let total = options.len() + 2;
                let wp_rows = total.div_ceil(per_row);
                let wp_card = Rect::from_min_size(
                    pos2(content.min.x, content.min.y + SETTING_ROW_STRIDE),
                    vec2(content.width(), 48.0 + wp_rows as f32 * 54.0 + 8.0),
                );
                painter.rect_filled(wp_card, 10.0, SETTINGS_CARD);
                painter.rect_stroke(
                    wp_card,
                    10.0,
                    Stroke::new(1.0, THEME.line),
                    StrokeKind::Inside,
                );
                painter.text(
                    pos2(wp_card.min.x + 18.0, wp_card.min.y + 20.0),
                    Align2::LEFT_CENTER,
                    tr("壁纸", "WALLPAPER"),
                    FontId::proportional(13.5),
                    THEME.text,
                );
                painter.text(
                    pos2(wp_card.max.x - 18.0, wp_card.min.y + 20.0),
                    Align2::RIGHT_CENTER,
                    "PNG · JPG · WEBP · BMP · GIF",
                    FontId::proportional(9.5),
                    THEME.muted,
                );
                let tile_gap = 8.0;
                let tile = vec2(
                    (wp_card.width() - 36.0 - tile_gap * (per_row - 1) as f32) / per_row as f32,
                    46.0,
                );
                let grid_x = wp_card.min.x + 18.0;
                let grid_top = wp_card.min.y + 42.0;
                for index in 0..total {
                    let cell = Rect::from_min_size(
                        pos2(
                            grid_x + (index % per_row) as f32 * (tile.x + tile_gap),
                            grid_top + (index / per_row) as f32 * (tile.y + tile_gap),
                        ),
                        tile,
                    );
                    let hovered = self.cursor.is_some_and(|cursor| cell.contains(cursor));
                    if index == 0 {
                        let selected = current.is_none();
                        painter.rect_filled(
                            cell,
                            6.0,
                            if selected {
                                THEME.accent_dim
                            } else if hovered {
                                SETTINGS_CARD_HOVER
                            } else {
                                SETTINGS_CARD
                            },
                        );
                        painter.rect_stroke(
                            cell,
                            6.0,
                            Stroke::new(
                                if selected { 1.5 } else { 1.0 },
                                if selected || hovered {
                                    THEME.accent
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
                            FontId::proportional(11.5),
                            if selected { THEME.accent } else { THEME.muted },
                        );
                        self.settings_hits
                            .push((SettingAction::WallpaperNone, cell));
                    } else if index > options.len() {
                        painter.rect_filled(
                            cell,
                            6.0,
                            if hovered {
                                SETTINGS_CARD_HOVER
                            } else {
                                SETTINGS_CARD
                            },
                        );
                        painter.rect_stroke(
                            cell,
                            6.0,
                            Stroke::new(1.0, if hovered { THEME.accent } else { THEME.line }),
                            StrokeKind::Inside,
                        );
                        painter.text(
                            cell.center(),
                            Align2::CENTER_CENTER,
                            tr("＋ 添加壁纸", "＋ ADD WALLPAPER"),
                            FontId::proportional(11.5),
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
                            6.0,
                            if hovered {
                                SETTINGS_CARD_HOVER
                            } else {
                                SETTINGS_CARD
                            },
                        );
                        if let Some((texture, size)) = self.wallpaper_thumb(&ctx, path) {
                            painter.image(texture, cell, cover_uv(size, cell), Color32::WHITE);
                            // Scrims keep the caption readable on bright photos.
                            painter.rect_filled(
                                cell,
                                6.0,
                                Color32::from_rgba_unmultiplied(0, 0, 0, 36),
                            );
                            painter.rect_filled(
                                Rect::from_min_max(pos2(cell.min.x, cell.max.y - 16.0), cell.max),
                                0.0,
                                Color32::from_rgba_unmultiplied(0, 0, 0, 180),
                            );
                        }
                        painter.text(
                            pos2(cell.center().x, cell.max.y - 9.0),
                            Align2::CENTER_CENTER,
                            clamp_text(name, 14),
                            FontId::proportional(9.5),
                            if selected { THEME.accent } else { THEME.text },
                        );
                        painter.rect_stroke(
                            cell,
                            6.0,
                            Stroke::new(
                                if selected { 1.5 } else { 1.0 },
                                if selected || hovered {
                                    THEME.accent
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

                let rows_area = Rect::from_min_size(
                    pos2(content.min.x, wp_card.max.y + 10.0),
                    vec2(content.width(), content.max.y - (wp_card.max.y + 10.0)),
                );
                self.setting_row(
                    painter,
                    rows_area,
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
                self.setting_row(
                    painter,
                    rows_area,
                    1,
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
                self.setting_row(
                    painter,
                    rows_area,
                    2,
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
                self.setting_row(
                    painter,
                    rows_area,
                    3,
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
                self.setting_row(
                    painter,
                    rows_area,
                    4,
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
            5 => {
                self.draw_icon_settings(painter, content);
            }
            _ => {}
        }

        let footer_y = rect.max.y - 20.0;
        painter.line_segment(
            [
                pos2(rect.min.x + 14.0, footer_y - 16.0),
                pos2(rect.max.x - 14.0, footer_y - 16.0),
            ],
            Stroke::new(1.0, THEME.line),
        );
        painter.text(
            pos2(rect.min.x + 22.0, footer_y),
            Align2::LEFT_CENTER,
            "~/.config/blackk-ui/settings.conf",
            FontId::proportional(10.0),
            THEME.muted,
        );
        painter.text(
            pos2(rect.center().x, footer_y),
            Align2::CENTER_CENTER,
            format!(
                "{}×{}  ·  v{}",
                self.screen_size.0 as u32,
                self.screen_size.1 as u32,
                env!("CARGO_PKG_VERSION")
            ),
            FontId::proportional(10.0),
            THEME.muted,
        );
        painter.text(
            pos2(rect.max.x - 22.0, footer_y),
            Align2::RIGHT_CENTER,
            tr("Super + K 打开 / 关闭", "Super + K to toggle"),
            FontId::proportional(10.0),
            THEME.muted,
        );
    }

    /// System tray popup: network, audio, brightness, power and running apps.
    fn draw_tray(
        &mut self,
        painter: &Painter,
        screen: Rect,
        audio: &AudioState,
        power: &PowerState,
        net: &NetState,
    ) {
        self.tray_app_hits.clear();
        self.tray_item_hits.clear();
        self.tray_volume_slider = Rect::NOTHING;
        self.tray_brightness_slider = Rect::NOTHING;
        self.tray_mute = Rect::NOTHING;
        self.tray_sink = Rect::NOTHING;
        if !self.tray_open {
            self.tray_rect = Rect::NOTHING;
            return;
        }
        let windows: Vec<WindowInfo> = self
            .windows_cache
            .iter()
            .filter(|info| info.overlay.is_none())
            .cloned()
            .collect();
        let shown = windows.len().min(8);
        let list_height = if shown == 0 {
            14.0
        } else {
            shown as f32 * 20.0
        };
        let sni_shown = self.tray_items.len().min(4);
        let sni_height = if sni_shown == 0 {
            0.0
        } else {
            14.0 + sni_shown as f32 * 20.0 + 4.0
        };
        let width = 300.0;
        let height = (258.0 + sni_height + list_height).min(520.0);
        let anchor = self.tray_anchor;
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
        let left = (right - width).clamp(
            screen.min.x + 6.0,
            (screen.max.x - 6.0 - width).max(screen.min.x + 6.0),
        );
        let rect = Rect::from_min_size(pos2(left, top), vec2(width, height));
        self.tray_rect = rect;

        painter.rect_filled(
            rect.translate(vec2(4.0, 5.0)),
            6.0,
            Color32::from_rgba_unmultiplied(0, 0, 0, 150),
        );
        let inner = panel(painter, rect, tr("系统 // 托盘", "SYSTEM // TRAY"));
        let left = inner.min.x;
        let right = inner.max.x;
        let top = inner.min.y;
        let cursor = self.cursor;

        // NETWORK: default-route interface, address and live rates.
        painter.text(
            pos2(left, top),
            Align2::LEFT_TOP,
            tr("网络", "NETWORK"),
            FontId::monospace(8.0),
            THEME.muted,
        );
        let iface_label = match (net.iface.is_empty(), net.local_ip.is_empty()) {
            (false, false) => format!("{} · {}", net.iface, net.local_ip),
            (false, true) => net.iface.clone(),
            (true, false) => net.local_ip.clone(),
            _ => tr("离线", "OFFLINE").to_string(),
        };
        painter.text(
            pos2(right, top),
            Align2::RIGHT_TOP,
            clamp_text(&iface_label, 30),
            FontId::monospace(8.0),
            THEME.muted,
        );
        painter.text(
            pos2(left, top + 13.0),
            Align2::LEFT_TOP,
            format!("↓ {}", human_rate(self.metrics.net_rx)),
            FontId::monospace(10.0),
            THEME.accent,
        );
        painter.text(
            pos2(right, top + 13.0),
            Align2::RIGHT_TOP,
            format!("↑ {}", human_rate(self.metrics.net_tx)),
            FontId::monospace(10.0),
            THEME.cyan,
        );
        painter.line_segment(
            [pos2(left, top + 30.0), pos2(right, top + 30.0)],
            Stroke::new(1.0, THEME.line),
        );

        // AUDIO: click the speaker/label to mute, drag the bar to set volume.
        let audio_y = top + 38.0;
        let mute_rect = Rect::from_min_size(pos2(left, audio_y - 2.0), vec2(78.0, 14.0));
        self.tray_mute = mute_rect;
        let mute_hovered = cursor.is_some_and(|cursor| mute_rect.contains(cursor));
        draw_volume_state(
            painter,
            pos2(left + 7.0, audio_y + 5.0),
            7.0,
            audio.volume,
            audio.muted,
            audio.available,
            &self.custom_icons,
        );
        painter.text(
            pos2(left + 18.0, audio_y + 5.0),
            Align2::LEFT_CENTER,
            tr("音频", "AUDIO"),
            FontId::monospace(8.0),
            if mute_hovered {
                THEME.accent
            } else {
                THEME.muted
            },
        );
        let audio_text = if !audio.available {
            String::from("N/A")
        } else if audio.muted {
            tr("静音", "MUTED").to_string()
        } else {
            format!("{}%", audio.volume)
        };
        painter.text(
            pos2(right, audio_y + 5.0),
            Align2::RIGHT_CENTER,
            audio_text,
            FontId::monospace(9.5),
            if !audio.available {
                THEME.muted
            } else if audio.muted {
                THEME.warn
            } else {
                THEME.accent
            },
        );
        let volume_slider =
            Rect::from_min_size(pos2(left, audio_y + 17.0), vec2(right - left, 8.0));
        self.tray_volume_slider = volume_slider.expand2(vec2(0.0, 6.0));
        let volume_fraction = if audio.available && !audio.muted {
            audio.volume as f32 / 100.0
        } else {
            0.0
        };
        let volume_hot = cursor.is_some_and(|cursor| self.tray_volume_slider.contains(cursor))
            || self.tray_drag == Some(SliderKind::Volume);
        draw_slider(
            painter,
            volume_slider,
            volume_fraction,
            audio.available,
            volume_hot,
        );
        // OUTPUT: current playback device; click to cycle when several exist.
        let sink_row = Rect::from_min_size(pos2(left, audio_y + 34.0), vec2(right - left, 14.0));
        let default_sink = audio.sinks.iter().find(|sink| sink.default);
        let sink_switchable = audio.sinks.len() > 1;
        let sink_text = match (audio.backend, default_sink) {
            (Some(backend), Some(sink)) => format!(
                "{} · {}{}",
                backend.to_uppercase(),
                clamp_text(&sink.label, 22),
                if sink_switchable { " ⇄" } else { "" }
            ),
            (Some(backend), None) => backend.to_uppercase().to_string(),
            (None, _) => tr("未检测到输出设备", "NO OUTPUT DEVICE").to_string(),
        };
        let sink_hovered =
            sink_switchable && cursor.is_some_and(|cursor| sink_row.contains(cursor));
        if sink_switchable {
            self.tray_sink = sink_row;
            if sink_hovered {
                painter.rect_filled(sink_row, 2.0, THEME.panel_alt);
                painter.rect_stroke(
                    sink_row,
                    2.0,
                    Stroke::new(1.0, THEME.accent_dim),
                    StrokeKind::Inside,
                );
            }
        }
        painter.text(
            pos2(left + 2.0, sink_row.center().y),
            Align2::LEFT_CENTER,
            tr("输出", "OUTPUT"),
            FontId::monospace(7.5),
            THEME.muted,
        );
        painter.text(
            pos2(right - 2.0, sink_row.center().y),
            Align2::RIGHT_CENTER,
            sink_text,
            FontId::monospace(7.5),
            if sink_hovered {
                THEME.accent
            } else {
                THEME.muted
            },
        );
        painter.line_segment(
            [pos2(left, top + 92.0), pos2(right, top + 92.0)],
            Stroke::new(1.0, THEME.line),
        );

        // BRIGHTNESS: backlight slider (disabled when no panel backlight exists).
        let bright_y = top + 100.0;
        draw_sun_glyph(painter, pos2(left + 7.0, bright_y + 5.0), 5.0);
        painter.text(
            pos2(left + 18.0, bright_y + 5.0),
            Align2::LEFT_CENTER,
            if power.software {
                tr("亮度 · 软件", "BRIGHTNESS · SW")
            } else {
                tr("亮度", "BRIGHTNESS")
            },
            FontId::monospace(8.0),
            THEME.muted,
        );
        let brightness = power.brightness;
        painter.text(
            pos2(right, bright_y + 5.0),
            Align2::RIGHT_CENTER,
            brightness
                .map(|value| format!("{value}%"))
                .unwrap_or_else(|| String::from("N/A")),
            FontId::monospace(9.5),
            if brightness.is_some() {
                THEME.accent
            } else {
                THEME.muted
            },
        );
        let bright_slider =
            Rect::from_min_size(pos2(left, bright_y + 17.0), vec2(right - left, 8.0));
        self.tray_brightness_slider = bright_slider.expand2(vec2(0.0, 6.0));
        let bright_hot = cursor.is_some_and(|cursor| self.tray_brightness_slider.contains(cursor))
            || self.tray_drag == Some(SliderKind::Brightness);
        draw_slider(
            painter,
            bright_slider,
            brightness.unwrap_or(0) as f32 / 100.0,
            brightness.is_some(),
            bright_hot,
        );
        painter.line_segment(
            [pos2(left, top + 134.0), pos2(right, top + 134.0)],
            Stroke::new(1.0, THEME.line),
        );

        // POWER: battery charge, charging state and estimated time left.
        let power_y = top + 142.0;
        let power_label = match power.battery.as_ref() {
            Some(battery) if !battery.name.is_empty() => pick(
                format!("电源 // {}", battery.name.to_uppercase()),
                format!("POWER // {}", battery.name.to_uppercase()),
            ),
            _ => tr("电源", "POWER").to_string(),
        };
        painter.text(
            pos2(left, power_y),
            Align2::LEFT_TOP,
            power_label,
            FontId::monospace(8.0),
            THEME.muted,
        );
        let (power_headline, power_detail) = match power.battery.as_ref() {
            Some(battery) => {
                let state = match battery.status.as_str() {
                    "Charging" => tr("充电中", "CHARGING").to_string(),
                    "Discharging" => tr("放电中", "DISCHARGING").to_string(),
                    "Full" => tr("已充满", "FULL").to_string(),
                    "" => tr("电池", "BATTERY").to_string(),
                    other => other.to_uppercase(),
                };
                let time = battery
                    .minutes_left()
                    .map(|minutes| {
                        pick(
                            format!(" · {}小时{:02}分", minutes / 60, minutes % 60),
                            format!(" · {}h{:02}m", minutes / 60, minutes % 60),
                        )
                    })
                    .unwrap_or_default();
                (
                    format!("{} · {}", battery.percent, state),
                    format!("{}%{time}", battery.percent),
                )
            }
            None => (
                tr(
                    if power.on_ac {
                        "交流电源"
                    } else {
                        "无电源"
                    },
                    if power.on_ac { "AC" } else { "NO POWER" },
                )
                .to_string(),
                tr(
                    if power.on_ac {
                        "外接电源"
                    } else {
                        "未检测到电池"
                    },
                    if power.on_ac {
                        "AC POWER"
                    } else {
                        "NO BATTERY"
                    },
                )
                .to_string(),
            ),
        };
        painter.text(
            pos2(right, power_y),
            Align2::RIGHT_TOP,
            clamp_text(&power_headline, 26),
            FontId::monospace(8.5),
            power
                .battery
                .as_ref()
                .map(|battery| {
                    if battery.percent <= 15 && battery.discharging() {
                        THEME.danger
                    } else if battery.charging() {
                        THEME.accent
                    } else {
                        THEME.text
                    }
                })
                .unwrap_or(THEME.muted),
        );
        draw_battery_state(
            painter,
            pos2(left + 7.0, power_y + 16.0),
            8.0,
            power.battery.as_ref(),
            power.on_ac,
            &self.custom_icons,
        );
        painter.text(
            pos2(left + 20.0, power_y + 16.0),
            Align2::LEFT_CENTER,
            clamp_text(&power_detail, 28),
            FontId::monospace(9.0),
            THEME.text,
        );
        painter.line_segment(
            [pos2(left, top + 178.0), pos2(right, top + 178.0)],
            Stroke::new(1.0, THEME.line),
        );

        let mut running_y = top + 186.0;
        if sni_shown > 0 {
            let sni_top = top + 182.0;
            painter.text(
                pos2(left, sni_top),
                Align2::LEFT_TOP,
                pick(
                    format!("托盘图标 // {sni_shown}"),
                    format!("TRAY ICONS // {sni_shown}"),
                ),
                FontId::monospace(8.0),
                THEME.muted,
            );
            let mut sni_hits = Vec::new();
            for (index, item) in self.tray_items.iter().take(sni_shown).enumerate() {
                let row = Rect::from_min_size(
                    pos2(left, sni_top + 14.0 + index as f32 * 20.0),
                    vec2(right - left, 20.0),
                );
                if cursor.is_some_and(|cursor| row.contains(cursor)) {
                    painter.rect_filled(row, 2.0, THEME.panel_alt);
                }
                let icon = Rect::from_min_size(
                    pos2(row.min.x + 3.0, row.center().y - 7.0),
                    vec2(14.0, 14.0),
                );
                draw_tray_icon(
                    painter,
                    icon,
                    item,
                    self.tray_icon_textures
                        .get(&item.key)
                        .and_then(|(_, texture)| texture.as_ref()),
                );
                let title = if item.title.trim().is_empty() {
                    tr("托盘应用", "TRAY APP")
                } else {
                    &item.title
                };
                painter.text(
                    pos2(icon.max.x + 5.0, row.center().y),
                    Align2::LEFT_CENTER,
                    clamp_text(title, 22),
                    FontId::monospace(9.0),
                    THEME.text,
                );
                sni_hits.push((item.key.clone(), row));
            }
            self.tray_item_hits = sni_hits;
            running_y += 14.0 + sni_shown as f32 * 20.0 + 6.0;
            painter.line_segment(
                [pos2(left, running_y - 4.0), pos2(right, running_y - 4.0)],
                Stroke::new(1.0, THEME.line_soft),
            );
        }

        painter.text(
            pos2(left, running_y),
            Align2::LEFT_TOP,
            pick(format!("运行中 // {shown}"), format!("RUNNING // {shown}")),
            FontId::monospace(8.0),
            THEME.muted,
        );

        let list_top = running_y + 16.0;
        if shown == 0 {
            painter.text(
                pos2(left, list_top),
                Align2::LEFT_TOP,
                tr("暂无运行中的应用", "NO RUNNING APPS"),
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
            match mapped {
                Some(index) => draw_app_icon(
                    painter,
                    icon,
                    index,
                    &self.apps,
                    &self.app_icons,
                    &self.custom_icons,
                ),
                None => draw_generic_window_icon(painter, icon, THEME.accent, &self.custom_icons),
            }
            let label = match mapped.and_then(|index| self.apps.get(index)) {
                Some(app) => clamp_text(&app.name, 20),
                None => {
                    let title = if info.title.is_empty() {
                        tr("窗口", "WINDOW")
                    } else {
                        &info.title
                    };
                    clamp_text(title, 20)
                }
            };
            let state = self.win_states.get(&info.id);
            let minimized = state.is_some_and(|state| state.minimized);
            painter.text(
                pos2(icon.max.x + 5.0, row.center().y),
                Align2::LEFT_CENTER,
                label,
                FontId::monospace(9.0),
                if minimized { THEME.muted } else { THEME.text },
            );
            let workspace = state.map(|state| state.workspace).unwrap_or(0);
            let tag = if workspace != self.active_workspace {
                pick(
                    format!("工{}", workspace + 1),
                    format!("WS{}", workspace + 1),
                )
            } else if minimized {
                tr("最小化", "MIN").to_string()
            } else {
                String::new()
            };
            if !tag.is_empty() {
                painter.text(
                    pos2(row.max.x - 4.0, row.center().y),
                    Align2::RIGHT_CENTER,
                    tag,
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
        let actions: Vec<(PowerAction, &str, Color32)> = if let Some(action) = confirm {
            let label = match action {
                PowerAction::Shutdown => tr("确认关机？", "SHUT DOWN?"),
                PowerAction::Reboot => tr("确认重启？", "RESTART?"),
                _ => tr("确认操作？", "CONFIRM?"),
            };
            vec![
                (PowerAction::Confirm, label, THEME.danger),
                (PowerAction::Cancel, tr("取消", "Cancel"), THEME.muted),
            ]
        } else {
            vec![
                (PowerAction::Suspend, tr("挂起", "Suspend"), THEME.cyan),
                (PowerAction::Reboot, tr("重启", "Restart"), THEME.warn),
                (PowerAction::Shutdown, tr("关机", "Shut down"), THEME.danger),
                (PowerAction::Logout, tr("注销", "Log out"), THEME.cyan),
                (PowerAction::Cancel, tr("取消", "Cancel"), THEME.muted),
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
                tr("电源 // 确认", "POWER // CONFIRM")
            } else {
                tr("电源 // 会话", "POWER // SESSION")
            },
        );
        let left = inner.min.x;
        let right = inner.max.x;
        let mut y = inner.min.y;
        for (action, label, tone) in actions {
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
                label,
                FontId::monospace(10.0),
                if hovered { tone } else { THEME.text },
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
            self.notify(tr("无线网络", "WIFI"), &message, tone);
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
        if !self.notif_open && !self.settings.dnd {
            self.notif_unread = self.notif_unread.saturating_add(1);
        }
        if !self.settings.dnd && !self.lock.active {
            self.toast_seq = self.toast_seq.wrapping_add(1).max(1);
            let now = self.last_time;
            self.toasts.push_back(Toast {
                id: self.toast_seq,
                title: title.to_string(),
                body: body.to_string(),
                tone,
                started: now,
                until: now + 4.5,
            });
            while self.toasts.len() > 4 {
                self.toasts.pop_front();
            }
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
        let metrics = Arc::clone(&self.metrics);
        let width = (screen.width() * 0.68).clamp(560.0, 920.0);
        let height = (screen.height() * 0.68).clamp(340.0, 620.0);
        let rect = Rect::from_center_size(screen.center(), vec2(width, height));
        self.tm_rect = rect;
        painter.rect_filled(
            rect.translate(vec2(4.0, 5.0)),
            6.0,
            Color32::from_rgba_unmultiplied(0, 0, 0, 150),
        );
        let inner = panel(
            painter,
            rect,
            tr("系统 // 任务管理器", "SYSTEM // TASK MANAGER"),
        );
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
            tr("进程号", "PID"),
            FontId::monospace(8.0),
            THEME.muted,
        );
        painter.text(
            pos2(left + 64.0, header_y),
            Align2::LEFT_TOP,
            tr("名称", "NAME"),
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
            tr("内存", "MEM"),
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
                tr("暂无进程数据", "NO PROCESS DATA"),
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
            tr("无线网络 // 密码", "WIFI // PASSWORD")
        } else {
            tr("无线网络 // 网络", "WIFI // NETWORKS")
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
                    tr("密码", "PASSWORD")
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
                tr("连接", "CONNECT"),
                cursor.is_some_and(|cursor| connect.contains(cursor)),
                THEME.accent,
            );
            popup_button(
                painter,
                cancel,
                tr("取消", "CANCEL"),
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
                tr("正在扫描…", "SCANNING...")
            } else {
                tr("无线网络不可用", "WIFI UNAVAILABLE")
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
        self.notif_dnd = Rect::NOTHING;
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
        let inner = panel(painter, rect, tr("消息 // 通知", "MESSAGES // NOTIFY"));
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
        let clear = Rect::from_min_size(pos2(left, footer_y), vec2(72.0, 20.0));
        let dnd = Rect::from_min_size(pos2(left + 78.0, footer_y), vec2(112.0, 20.0));
        let close = Rect::from_min_size(pos2(right - 56.0, footer_y), vec2(56.0, 20.0));
        let dnd_hovered = cursor.is_some_and(|cursor| dnd.contains(cursor));
        popup_button(
            painter,
            dnd,
            if self.settings.dnd {
                tr("免打扰 开", "DND ON")
            } else {
                tr("免打扰 关", "DND OFF")
            },
            dnd_hovered,
            if self.settings.dnd {
                THEME.accent
            } else {
                THEME.muted
            },
        );
        popup_button(
            painter,
            clear,
            tr("清空", "CLEAR"),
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
        self.notif_dnd = dnd;
        self.notif_close = close;
    }

    /// Clock calendar popup rooted at the status-bar clock.
    fn draw_calendar(&mut self, painter: &Painter, screen: Rect) {
        self.calendar_prev = Rect::NOTHING;
        self.calendar_next = Rect::NOTHING;
        if !self.calendar_open {
            self.calendar_rect = Rect::NOTHING;
            return;
        }
        let (today_year, today_month, today_day, _) = today_parts();
        let (year, month) = self.calendar_month;
        let width = 250.0;
        let height = 236.0;
        let rect = popup_rect(self.calendar_anchor, screen, width, height);
        self.calendar_rect = rect;
        painter.rect_filled(
            rect.translate(vec2(4.0, 5.0)),
            6.0,
            Color32::from_rgba_unmultiplied(0, 0, 0, 150),
        );
        let inner = panel(painter, rect, tr("时钟 // 日历", "CLOCK // CALENDAR"));
        let cursor = self.cursor;
        let prev =
            Rect::from_center_size(pos2(rect.max.x - 62.0, rect.min.y + 17.0), vec2(18.0, 18.0));
        let next =
            Rect::from_center_size(pos2(rect.max.x - 40.0, rect.min.y + 17.0), vec2(18.0, 18.0));
        self.calendar_prev = prev;
        self.calendar_next = next;
        for (button, label) in [(prev, "<"), (next, ">")] {
            let hovered = cursor.is_some_and(|cursor| button.contains(cursor));
            if hovered {
                painter.rect_filled(button, 3.0, THEME.panel_alt);
            }
            painter.text(
                button.center(),
                Align2::CENTER_CENTER,
                label,
                FontId::monospace(11.0),
                if hovered { THEME.accent } else { THEME.muted },
            );
        }
        const MONTHS_ZH: [&str; 12] = [
            "一月",
            "二月",
            "三月",
            "四月",
            "五月",
            "六月",
            "七月",
            "八月",
            "九月",
            "十月",
            "十一月",
            "十二月",
        ];
        const MONTHS_EN: [&str; 12] = [
            "JANUARY",
            "FEBRUARY",
            "MARCH",
            "APRIL",
            "MAY",
            "JUNE",
            "JULY",
            "AUGUST",
            "SEPTEMBER",
            "OCTOBER",
            "NOVEMBER",
            "DECEMBER",
        ];
        let month_name = if i18n::zh() {
            format!("{}年 · {}", year, MONTHS_ZH[(month - 1) as usize])
        } else {
            format!("{} {}", MONTHS_EN[(month - 1) as usize], year)
        };
        painter.text(
            pos2(inner.min.x, inner.min.y),
            Align2::LEFT_TOP,
            month_name,
            FontId::monospace(11.0),
            THEME.accent,
        );
        let weekdays = if i18n::zh() {
            ["一", "二", "三", "四", "五", "六", "日"]
        } else {
            ["MO", "TU", "WE", "TH", "FR", "SA", "SU"]
        };
        let cell_w = inner.width() / 7.0;
        let grid_top = inner.min.y + 26.0;
        let cell_h = 20.0;
        for (index, day) in weekdays.iter().enumerate() {
            let center = pos2(inner.min.x + cell_w * (index as f32 + 0.5), grid_top + 6.0);
            painter.text(
                center,
                Align2::CENTER_CENTER,
                *day,
                FontId::monospace(7.5),
                if index >= 5 { THEME.cyan } else { THEME.muted },
            );
        }
        painter.line_segment(
            [
                pos2(inner.min.x, grid_top + 14.0),
                pos2(inner.max.x, grid_top + 14.0),
            ],
            Stroke::new(1.0, THEME.line),
        );
        let first_weekday = weekday_of(year, month, 1);
        let offset = ((first_weekday + 6) % 7) as usize; // Monday-first grid
        let days = days_in_month(year, month);
        let is_this_month = year == today_year && month == today_month;
        let grid_y = grid_top + 18.0;
        for day in 1..=days {
            let slot = offset + (day - 1) as usize;
            let col = (slot % 7) as f32;
            let row = (slot / 7) as f32;
            let center = pos2(
                inner.min.x + cell_w * (col + 0.5),
                grid_y + cell_h * (row + 0.5),
            );
            let is_today = is_this_month && day == today_day;
            if is_today {
                painter.circle_filled(center, 8.5, THEME.accent_dim);
                painter.circle_stroke(center, 8.5, Stroke::new(1.0, THEME.accent));
            }
            painter.text(
                center,
                Align2::CENTER_CENTER,
                day.to_string(),
                FontId::monospace(9.0),
                if is_today {
                    THEME.accent
                } else if slot % 7 >= 5 {
                    THEME.cyan
                } else {
                    THEME.text
                },
            );
        }
        painter.text(
            pos2(inner.min.x, inner.max.y),
            Align2::LEFT_BOTTOM,
            tr(
                "点击 < > 切换月份 · ESC 关闭",
                "< > SWITCH MONTH · ESC CLOSE",
            ),
            FontId::monospace(7.5),
            THEME.muted,
        );
    }

    /// Alt+Tab window switcher overlay.
    fn draw_switcher(&mut self, painter: &Painter, screen: Rect) {
        self.switcher_hits.clear();
        let Some(state) = self.switcher.clone() else {
            return;
        };
        let live = visible_windows(
            self.wayland
                .as_ref()
                .map(|wayland| wayland.window_infos())
                .unwrap_or_default(),
        );
        let mut rows: Vec<(usize, u64, WindowInfo)> = Vec::new();
        for (index, id) in state.items.iter().enumerate() {
            if let Some(info) = live
                .iter()
                .find(|info| info.id == *id && info.overlay.is_none())
            {
                rows.push((index, *id, info.clone()));
            }
        }
        if rows.is_empty() {
            return;
        }
        let row_h = 34.0;
        let max_rows = 8usize;
        let selected_pos = rows
            .iter()
            .position(|(index, _, _)| *index == state.index)
            .unwrap_or(0)
            .min(rows.len() - 1);
        let start = selected_pos.saturating_sub(max_rows - 1);
        let shown = rows.len().min(max_rows);
        let width = 430.0;
        let height = 46.0 + shown as f32 * row_h + 10.0;
        let rect = Rect::from_center_size(screen.center(), vec2(width, height));
        painter.rect_filled(
            rect.translate(vec2(5.0, 6.0)),
            8.0,
            Color32::from_rgba_unmultiplied(0, 0, 0, 170),
        );
        let inner = panel(painter, rect, tr("切换 // ALT+TAB", "SWITCH // ALT+TAB"));
        let left = inner.min.x;
        let right = inner.max.x;
        let cursor = self.cursor;
        for (slot, (item_index, id, info)) in rows.iter().skip(start).take(shown).enumerate() {
            let row = Rect::from_min_size(
                pos2(left, inner.min.y + slot as f32 * row_h),
                vec2(right - left, row_h - 3.0),
            );
            let active = *item_index == state.index;
            let hovered = cursor.is_some_and(|cursor| row.contains(cursor));
            if active {
                painter.rect_filled(row, 4.0, THEME.panel_alt);
                painter.rect_stroke(row, 4.0, Stroke::new(1.0, THEME.accent), StrokeKind::Inside);
                painter.rect_filled(
                    Rect::from_min_size(row.min + vec2(2.0, 4.0), vec2(2.0, row.height() - 8.0)),
                    0.0,
                    THEME.accent,
                );
            } else if hovered {
                painter.rect_filled(row, 4.0, THEME.panel);
            }
            let icon = Rect::from_center_size(
                pos2(
                    row.min.x + 20.0 + if active { 3.0 } else { 0.0 },
                    row.center().y,
                ),
                vec2(18.0, 18.0),
            );
            let mapped = self.window_apps.get(id).copied();
            match mapped {
                Some(index) => draw_app_icon(
                    painter,
                    icon,
                    index,
                    &self.apps,
                    &self.app_icons,
                    &self.custom_icons,
                ),
                None => draw_generic_window_icon(painter, icon, THEME.accent, &self.custom_icons),
            }
            let label = match mapped.and_then(|index| self.apps.get(index)) {
                Some(app) => clamp_text(&app.name, 26),
                None => {
                    let title = if info.title.is_empty() {
                        tr("窗口", "WINDOW")
                    } else {
                        &info.title
                    };
                    clamp_text(title, 26)
                }
            };
            painter.text(
                pos2(icon.max.x + 8.0, row.center().y),
                Align2::LEFT_CENTER,
                label,
                FontId::monospace(9.5),
                if active { THEME.accent } else { THEME.text },
            );
            let win_state = self.win_states.get(id);
            let workspace = win_state.map(|state| state.workspace).unwrap_or(0);
            let minimized = win_state.is_some_and(|state| state.minimized);
            let mut tags = format!("WS{}", workspace + 1);
            if minimized {
                tags.push_str(" · MIN");
            }
            painter.text(
                pos2(row.max.x - 8.0, row.center().y),
                Align2::RIGHT_CENTER,
                tags,
                FontId::monospace(7.5),
                THEME.muted,
            );
            self.switcher_hits.push((*item_index, row));
        }
        painter.text(
            pos2(inner.min.x, inner.max.y),
            Align2::LEFT_BOTTOM,
            tr(
                "TAB 切换 · 松开 ALT 确认 · ESC 取消",
                "TAB CYCLE · RELEASE ALT · ESC CANCEL",
            ),
            FontId::monospace(7.5),
            THEME.muted,
        );
    }

    /// Dimmed interactive region selector opened by Shift+PrintScreen.
    fn draw_region_select(&mut self, painter: &Painter, screen: Rect) {
        let Some(region) = self.region_select.as_ref() else {
            return;
        };
        painter.rect_filled(screen, 0.0, Color32::from_rgba_unmultiplied(0, 0, 0, 130));
        painter.text(
            pos2(screen.center().x, screen.min.y + 28.0),
            Align2::CENTER_CENTER,
            if region.start.is_some() {
                tr(
                    "松开鼠标保存选区 · ESC 取消",
                    "RELEASE TO CAPTURE REGION · ESC CANCELS",
                )
            } else {
                tr(
                    "点击并拖动选择截图区域 · ESC 取消",
                    "CLICK AND DRAG TO SELECT REGION · ESC CANCELS",
                )
            },
            FontId::monospace(10.5),
            THEME.accent,
        );
        if let Some(start) = region.start {
            let end = region.current;
            let rect = Rect::from_min_max(
                pos2(start.x.min(end.x), start.y.min(end.y)),
                pos2(start.x.max(end.x), start.y.max(end.y)),
            );
            if rect.width() > 1.0 && rect.height() > 1.0 {
                painter.rect_filled(rect, 0.0, Color32::from_rgba_unmultiplied(47, 163, 107, 26));
                painter.rect_stroke(
                    rect,
                    0.0,
                    Stroke::new(1.5, THEME.accent),
                    StrokeKind::Inside,
                );
                for corner in [
                    rect.left_top(),
                    rect.right_top(),
                    rect.left_bottom(),
                    rect.right_bottom(),
                ] {
                    painter.rect_filled(
                        Rect::from_center_size(corner, vec2(6.0, 6.0)),
                        1.0,
                        THEME.accent,
                    );
                }
                painter.text(
                    pos2(rect.min.x, (rect.min.y - 6.0).max(screen.min.y + 44.0)),
                    Align2::LEFT_BOTTOM,
                    pick(
                        format!("{:.0} × {:.0}", rect.width(), rect.height()),
                        format!("{:.0} × {:.0}", rect.width(), rect.height()),
                    ),
                    FontId::monospace(9.0),
                    THEME.accent,
                );
            }
        }
    }

    /// On-screen display for volume and brightness keys/drags.
    fn draw_osd(&mut self, painter: &Painter, screen: Rect, time: f32) {
        let Some(osd) = self.osd else {
            return;
        };
        let remaining = (osd.until - time).clamp(0.0, 1.0);
        let alpha = (remaining.min(1.0) * 255.0).round() as u8;
        let width = 236.0;
        let height = 46.0;
        let rect = Rect::from_center_size(
            pos2(screen.center().x, screen.max.y - 96.0),
            vec2(width, height),
        );
        let accent = THEME.accent;
        painter.rect_filled(
            rect,
            8.0,
            Color32::from_rgba_unmultiplied(0, 0, 0, (225u16 * alpha as u16 / 255) as u8),
        );
        painter.rect_stroke(
            rect,
            8.0,
            Stroke::new(
                1.0,
                Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), alpha),
            ),
            StrokeKind::Inside,
        );
        let icon_pos = pos2(rect.min.x + 22.0, rect.center().y + 4.0);
        let title = match osd.kind {
            OsdKind::Volume => tr("音量", "VOLUME"),
            OsdKind::Mute => tr("静音", "MUTE"),
            OsdKind::Brightness => tr("亮度", "BRIGHTNESS"),
        };
        match osd.kind {
            OsdKind::Volume | OsdKind::Mute => draw_volume_state(
                painter,
                icon_pos,
                8.0,
                osd.value,
                osd.kind == OsdKind::Mute || !osd.available,
                osd.available,
                &self.custom_icons,
            ),
            OsdKind::Brightness => draw_sun_glyph(painter, icon_pos, 6.0),
        }
        painter.text(
            pos2(rect.min.x + 44.0, rect.min.y + 6.0),
            Align2::LEFT_TOP,
            title,
            FontId::monospace(8.0),
            THEME.muted,
        );
        let text = if !osd.available {
            String::from("N/A")
        } else if osd.kind == OsdKind::Mute {
            String::from("MUTED")
        } else {
            format!("{}%", osd.value)
        };
        painter.text(
            pos2(rect.max.x - 12.0, rect.min.y + 6.0),
            Align2::RIGHT_TOP,
            text,
            FontId::monospace(9.5),
            if osd.available {
                THEME.accent
            } else {
                THEME.muted
            },
        );
        let bar = Rect::from_min_size(
            pos2(rect.min.x + 44.0, rect.min.y + 24.0),
            vec2(rect.width() - 56.0, 8.0),
        );
        draw_slider(
            painter,
            bar,
            if osd.available {
                osd.value as f32 / 100.0
            } else {
                0.0
            },
            osd.available,
            false,
        );
    }

    /// Transient top-right notification cards.
    fn draw_toasts(&mut self, painter: &Painter, width: f32, time: f32) {
        self.toast_hits.clear();
        if self.toasts.is_empty() {
            return;
        }
        let card_width = 298.0;
        let card_height = 52.0;
        let gap = 8.0;
        let mut y = 66.0;
        for toast in self.toasts.iter().rev() {
            let age = (time - toast.started).max(0.0);
            let remaining = (toast.until - time).max(0.0);
            let appear = (age / 0.18).clamp(0.0, 1.0);
            let fade = (remaining / 0.35).clamp(0.0, 1.0);
            let alpha = (appear.min(fade) * 255.0) as u8;
            let slide = (1.0 - appear) * 20.0;
            let rect = Rect::from_min_size(
                pos2(width - 14.0 - card_width + slide, y),
                vec2(card_width, card_height),
            );
            painter.rect_filled(
                rect,
                6.0,
                Color32::from_rgba_unmultiplied(3, 9, 7, (238u16 * alpha as u16 / 255) as u8),
            );
            let tone = toast.tone;
            let tone_alpha = Color32::from_rgba_unmultiplied(tone.r(), tone.g(), tone.b(), alpha);
            painter.rect_stroke(rect, 6.0, Stroke::new(1.0, tone_alpha), StrokeKind::Inside);
            painter.rect_filled(
                Rect::from_min_size(rect.min + vec2(2.0, 5.0), vec2(2.5, rect.height() - 10.0)),
                0.0,
                tone_alpha,
            );
            painter.text(
                pos2(rect.min.x + 12.0, rect.min.y + 7.0),
                Align2::LEFT_TOP,
                clamp_text(&toast.title, 34),
                FontId::monospace(9.0),
                tone_alpha,
            );
            let body_color = Color32::from_rgba_unmultiplied(
                THEME.text.r(),
                THEME.text.g(),
                THEME.text.b(),
                alpha,
            );
            painter.text(
                pos2(rect.min.x + 12.0, rect.min.y + 24.0),
                Align2::LEFT_TOP,
                clamp_text(&toast.body, 42),
                FontId::monospace(8.5),
                body_color,
            );
            if age < 4.5 {
                let progress = (remaining / 4.5).clamp(0.0, 1.0);
                painter.rect_filled(
                    Rect::from_min_size(
                        pos2(rect.min.x + 12.0, rect.max.y - 4.0),
                        vec2((rect.width() - 24.0) * progress, 1.5),
                    ),
                    0.0,
                    tone_alpha,
                );
            }
            if alpha > 24 {
                self.toast_hits.push((toast.id, rect));
            }
            y += card_height + gap;
            if y > 420.0 {
                break;
            }
        }
    }

    /// Stepper row for the terminal wallpaper transparency (5–100%, 5% steps).
    fn setting_terminal_alpha(&mut self, painter: &Painter, inner: Rect, row: usize) {
        let card = setting_row_rect(inner, row);
        let value = self.settings.terminal_alpha.clamp(5, 100);
        let enabled = self.settings.terminal_bg_index() >= 2;
        painter.rect_filled(card, 10.0, SETTINGS_CARD);
        painter.rect_stroke(card, 10.0, Stroke::new(1.0, THEME.line), StrokeKind::Inside);
        painter.text(
            pos2(card.min.x + 18.0, card.min.y + 22.0),
            Align2::LEFT_CENTER,
            tr("壁纸透明度", "WALLPAPER ALPHA"),
            FontId::proportional(13.5),
            if enabled { THEME.text } else { THEME.muted },
        );
        painter.text(
            pos2(card.min.x + 18.0, card.min.y + 42.0),
            Align2::LEFT_CENTER,
            tr(
                "磨砂 / 壁纸终端的背景不透明度",
                "Background opacity of frosted / wallpaper terminals",
            ),
            FontId::proportional(10.5),
            THEME.muted,
        );
        let minus =
            Rect::from_center_size(pos2(card.max.x - 236.0, card.center().y), vec2(32.0, 32.0));
        let bar =
            Rect::from_center_size(pos2(card.max.x - 146.0, card.center().y), vec2(112.0, 14.0));
        let plus =
            Rect::from_center_size(pos2(card.max.x - 56.0, card.center().y), vec2(32.0, 32.0));
        let down = value.saturating_sub(5).max(5);
        let up = (value + 5).min(100);
        for (rect, glyph, target, usable) in [
            (minus, "-", down, down != value),
            (plus, "+", up, up != value),
        ] {
            let hovered = self.cursor.is_some_and(|cursor| rect.contains(cursor));
            painter.rect_filled(
                rect,
                8.0,
                if hovered && usable {
                    THEME.accent
                } else {
                    Color32::from_rgb(11, 28, 22)
                },
            );
            painter.rect_stroke(
                rect,
                8.0,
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
                FontId::proportional(16.0),
                if hovered && usable {
                    Color32::from_rgb(3, 12, 8)
                } else if usable {
                    THEME.accent
                } else {
                    THEME.muted
                },
            );
            if usable {
                self.settings_hits
                    .push((SettingAction::TerminalAlpha(target), rect));
            }
        }
        painter.rect_filled(bar, 7.0, Color32::from_rgb(4, 10, 8));
        let fill = Rect::from_min_max(
            pos2(bar.min.x + 2.0, bar.min.y + 2.0),
            pos2(
                bar.min.x + 2.0 + (bar.width() - 4.0) * value as f32 / 100.0,
                bar.max.y - 2.0,
            ),
        );
        painter.rect_filled(fill, 5.0, if enabled { THEME.accent } else { THEME.muted });
        painter.rect_stroke(bar, 7.0, Stroke::new(1.0, THEME.line), StrokeKind::Inside);
        painter.text(
            pos2(bar.center().x, bar.min.y - 10.0),
            Align2::CENTER_CENTER,
            format!("{value}%"),
            FontId::proportional(10.5),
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
        let card = setting_row_rect(inner, row);
        painter.rect_filled(card, 10.0, SETTINGS_CARD);
        painter.rect_stroke(card, 10.0, Stroke::new(1.0, THEME.line), StrokeKind::Inside);
        painter.text(
            pos2(card.min.x + 18.0, card.min.y + 22.0),
            Align2::LEFT_CENTER,
            label,
            FontId::proportional(13.5),
            THEME.text,
        );
        let compact = card.width() < 690.0;
        let hint = setting_hint(label);
        if !hint.is_empty() && !compact {
            painter.text(
                pos2(card.min.x + 18.0, card.min.y + 42.0),
                Align2::LEFT_CENTER,
                hint,
                FontId::proportional(10.5),
                THEME.muted,
            );
        }
        // Pair of ON/OFF choices renders as a normal desktop toggle switch.
        if options.len() == 2 && is_toggle_option(options[0].0) && is_toggle_option(options[1].0) {
            let on_index = options
                .iter()
                .position(|(text, _, _)| matches!(*text, "开" | "ON"))
                .unwrap_or(0);
            let off_index = 1 - on_index;
            let on = options[on_index].1;
            let target = if on {
                options[off_index].2
            } else {
                options[on_index].2
            };
            let switch =
                Rect::from_center_size(pos2(card.max.x - 44.0, card.center().y), vec2(48.0, 26.0));
            let hovered = self
                .cursor
                .is_some_and(|cursor| switch.expand(6.0).contains(cursor));
            let track = if on {
                if hovered {
                    THEME.accent
                } else {
                    THEME.accent_dim
                }
            } else if hovered {
                Color32::from_rgb(28, 46, 39)
            } else {
                Color32::from_rgb(18, 32, 26)
            };
            painter.rect_filled(switch, 13.0, track);
            painter.rect_stroke(
                switch,
                13.0,
                Stroke::new(
                    1.0,
                    if on {
                        THEME.accent
                    } else if hovered {
                        THEME.accent_dim
                    } else {
                        THEME.line
                    },
                ),
                StrokeKind::Inside,
            );
            let knob_x = if on {
                switch.max.x - 13.0
            } else {
                switch.min.x + 13.0
            };
            painter.circle_filled(
                pos2(knob_x, switch.center().y),
                9.0,
                if on {
                    Color32::from_rgb(4, 14, 9)
                } else {
                    THEME.muted
                },
            );
            self.settings_hits.push((target, switch.expand(6.0)));
            return;
        }
        let (char_width, padding, min_width, gap, min_left) = if compact {
            (10.8, 16.0, 48.0, 4.0, 150.0)
        } else {
            (12.5, 28.0, 62.0, 6.0, 250.0)
        };
        let widths: Vec<f32> = options
            .iter()
            .map(|(text, _, _)| (text.chars().count() as f32 * char_width + padding).max(min_width))
            .collect();
        let total = widths.iter().sum::<f32>() + options.len().saturating_sub(1) as f32 * gap;
        let mut x = (card.max.x - 18.0 - total).max(card.min.x + min_left);
        for ((text, selected, action), width) in options.iter().zip(widths.iter()) {
            let cell =
                Rect::from_center_size(pos2(x + width * 0.5, card.center().y), vec2(*width, 32.0));
            let hovered = self.cursor.is_some_and(|cursor| cell.contains(cursor));
            painter.rect_filled(
                cell,
                8.0,
                if *selected {
                    THEME.accent
                } else if hovered {
                    Color32::from_rgb(18, 40, 32)
                } else {
                    Color32::from_rgb(11, 28, 22)
                },
            );
            painter.rect_stroke(
                cell,
                8.0,
                Stroke::new(
                    1.0,
                    if *selected {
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
                *text,
                FontId::proportional(11.5),
                if *selected {
                    Color32::from_rgb(3, 12, 8)
                } else {
                    THEME.text
                },
            );
            self.settings_hits.push((*action, cell));
            x += width + gap;
        }
    }

    /// Icons tab: grid of component slots with current overrides and clear buttons.
    fn draw_icon_settings(&mut self, painter: &Painter, content: Rect) {
        let grid_top = content.min.y + 2.0;
        let columns = 2usize;
        let gap = 10.0;
        let cell_width = (content.width() - gap) / columns as f32;
        let cell_height = 44.0;
        let row_gap = 8.0;
        for (index, slot) in crate::services::icons::SLOTS.iter().enumerate() {
            let col = index % columns;
            let row = index / columns;
            let cell = Rect::from_min_size(
                pos2(
                    content.min.x + col as f32 * (cell_width + gap),
                    grid_top + row as f32 * (cell_height + row_gap),
                ),
                vec2(cell_width, cell_height),
            );
            let custom = self.settings.icons.get(slot.key).cloned();
            painter.rect_filled(cell, 8.0, SETTINGS_CARD);
            let clear = Rect::from_min_size(
                pos2(cell.max.x - 64.0, cell.center().y - 14.0),
                vec2(54.0, 28.0),
            );
            let pick_rect = if custom.is_some() {
                Rect::from_min_max(cell.min, pos2(clear.min.x - 4.0, cell.max.y))
            } else {
                cell
            };
            let hovered = self.cursor.is_some_and(|cursor| pick_rect.contains(cursor));
            if hovered {
                painter.rect_filled(cell, 8.0, SETTINGS_CARD_HOVER);
            }
            painter.rect_stroke(
                cell,
                8.0,
                Stroke::new(
                    1.0,
                    if custom.is_some() || hovered {
                        THEME.accent_dim
                    } else {
                        THEME.line
                    },
                ),
                StrokeKind::Inside,
            );
            let label = crate::services::icons::label(slot);
            painter.text(
                pos2(cell.min.x + 14.0, cell.min.y + 15.0),
                Align2::LEFT_CENTER,
                label,
                FontId::proportional(12.5),
                THEME.text,
            );
            painter.text(
                pos2(cell.min.x + 14.0, cell.min.y + 32.0),
                Align2::LEFT_CENTER,
                format!("icon.{}", slot.key),
                FontId::proportional(9.5),
                THEME.muted,
            );
            let right = if custom.is_some() {
                clear.min.x - 8.0
            } else {
                cell.max.x - 14.0
            };
            let status = match custom.as_deref() {
                Some(raw) => {
                    let path = crate::services::icons::resolve(raw);
                    path.file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                        .unwrap_or_else(|| raw.to_string())
                }
                None => tr("默认", "DEFAULT").to_string(),
            };
            painter.text(
                pos2(right, cell.center().y),
                Align2::RIGHT_CENTER,
                clamp_text(&status, 18),
                FontId::proportional(10.0),
                if custom.is_some() {
                    THEME.accent
                } else {
                    THEME.muted
                },
            );
            self.settings_hits
                .push((SettingAction::IconPick(index as u8), pick_rect));
            if custom.is_some() {
                let clear_hovered = self.cursor.is_some_and(|cursor| clear.contains(cursor));
                painter.rect_filled(
                    clear,
                    7.0,
                    if clear_hovered {
                        THEME.danger
                    } else {
                        Color32::from_rgb(11, 28, 22)
                    },
                );
                painter.rect_stroke(
                    clear,
                    7.0,
                    Stroke::new(
                        1.0,
                        if clear_hovered {
                            THEME.danger
                        } else {
                            THEME.line
                        },
                    ),
                    StrokeKind::Inside,
                );
                painter.text(
                    clear.center(),
                    Align2::CENTER_CENTER,
                    tr("清除", "CLEAR"),
                    FontId::proportional(10.0),
                    if clear_hovered {
                        Color32::from_rgb(8, 12, 10)
                    } else {
                        THEME.muted
                    },
                );
                self.settings_hits
                    .push((SettingAction::IconClear(index as u8), clear));
            }
        }
        painter.text(
            pos2(content.min.x + 2.0, content.max.y - 8.0),
            Align2::LEFT_BOTTOM,
            tr(
                "支持 PNG / SVG / JPG / WEBP / BMP / GIF；也可用 blackk-ui --set icon.<名称>=<路径>，图片可放入 ~/.config/blackk-ui/icons/ 后写相对路径。",
                "PNG / SVG / JPG / WEBP / BMP / GIF; or use blackk-ui --set icon.<slot>=<path>. Relative paths resolve in ~/.config/blackk-ui/.",
            ),
            FontId::proportional(10.5),
            THEME.muted,
        );
    }

    /// Scrollable grid of every application; clicking a cell pins/unpins it.
    fn draw_pinned_grid(&mut self, painter: &Painter, area: Rect) {
        painter.text(
            pos2(area.min.x + 2.0, area.min.y + 10.0),
            Align2::LEFT_CENTER,
            tr("固定应用（点击切换）", "PINNED APPS (CLICK TO TOGGLE)"),
            FontId::proportional(13.0),
            THEME.text,
        );
        let grid_top = area.min.y + 30.0;
        let columns = 3usize;
        let row_height = 32.0;
        let gap = 8.0;
        let rows = (((area.max.y - grid_top + gap) / (row_height + gap)).floor() as usize).max(1);
        self.pin_rows = rows;
        self.pin_rect = Rect::from_min_max(pos2(area.min.x, grid_top), area.max);
        let total_rows = self.apps.len().div_ceil(columns);
        let max_scroll = total_rows.saturating_sub(rows);
        self.pin_scroll = self.pin_scroll.min(max_scroll);
        if max_scroll > 0 {
            painter.text(
                pos2(area.max.x, area.min.y + 10.0),
                Align2::RIGHT_CENTER,
                format!("{}/{}", self.pin_scroll + 1, max_scroll + 1),
                FontId::proportional(10.0),
                THEME.muted,
            );
        }
        let width = (area.width() - gap * (columns - 1) as f32) / columns as f32;
        let start = self.pin_scroll * columns;
        for (slot, index) in (start..self.apps.len()).take(rows * columns).enumerate() {
            let Some(app) = self.apps.get(index) else {
                continue;
            };
            let name = clamp_text(&app.name, if width > 150.0 { 20 } else { 14 });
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
                7.0,
                if selected {
                    THEME.accent_dim
                } else if hovered {
                    SETTINGS_CARD_HOVER
                } else {
                    SETTINGS_CARD
                },
            );
            painter.rect_stroke(
                cell,
                7.0,
                Stroke::new(
                    1.0,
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
                pos2(cell.min.x + 12.0, cell.center().y),
                Align2::LEFT_CENTER,
                name,
                FontId::proportional(11.5),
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
            tr("安全会话", "SECURE SESSION"),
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
        let height = 356.0f32.min(h - 120.0);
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
                tr("系统登录", "SYSTEM LOGIN")
            } else {
                tr("会话已锁定", "SESSION LOCKED")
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
            tr("用户", "USR"),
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
            tr("密码", "PWD"),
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

        // Quick-select chips for regular local accounts.
        self.lock_user_chips.clear();
        let chip_y = rect.min.y + 178.0;
        let mut chip_x = rect.min.x + 26.0;
        painter.text(
            pos2(chip_x, chip_y + 10.0),
            Align2::LEFT_CENTER,
            tr("用户", "USERS"),
            FontId::monospace(7.5),
            THEME.muted,
        );
        chip_x += 40.0;
        for user in &self.lock.users {
            let chip_width = (user.chars().count() as f32 * 6.5 + 18.0).max(44.0);
            if chip_x + chip_width > rect.max.x - 20.0 {
                break;
            }
            let chip = Rect::from_min_size(pos2(chip_x, chip_y), vec2(chip_width, 21.0));
            let selected = self.lock.username == *user;
            let hovered = self.cursor.is_some_and(|cursor| chip.contains(cursor));
            painter.rect_filled(
                chip,
                4.0,
                if selected {
                    THEME.accent_dim
                } else if hovered {
                    THEME.panel_alt
                } else {
                    Color32::from_rgb(4, 14, 10)
                },
            );
            painter.rect_stroke(
                chip,
                4.0,
                Stroke::new(
                    1.0,
                    if selected || hovered {
                        THEME.accent
                    } else {
                        THEME.line
                    },
                ),
                StrokeKind::Inside,
            );
            painter.text(
                chip.center(),
                Align2::CENTER_CENTER,
                user,
                FontId::monospace(8.5),
                if selected { THEME.accent } else { THEME.text },
            );
            self.lock_user_chips.push((user.clone(), chip));
            chip_x += chip_width + 5.0;
        }

        let status_y = rect.min.y + 232.0;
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
                tr("验证中", "VERIFYING"),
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
        self.windows_cache = infos.clone();
        // Drop stale per-window state before the empty-window early return,
        // otherwise closed windows keep their app mapping and clicking the
        // pinned launcher later "focuses" a window that no longer exists.
        let live_ids: Vec<u64> = infos.iter().map(|info| info.id).collect();
        self.wl_textures.retain(|id, _| live_ids.contains(id));
        self.win_states.retain(|id, _| live_ids.contains(id));
        self.window_apps.retain(|id, _| live_ids.contains(id));
        self.synced_windows.retain(|id| live_ids.contains(id));
        self.recent_windows.retain(|id| live_ids.contains(id));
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
        let tiles: Vec<_> = infos
            .iter()
            .filter(|info| info.overlay.is_none())
            .cloned()
            .collect();
        if tiles.is_empty() {
            self.wl_rects.clear();
            if !self.wl_layout.is_empty() {
                self.wl_layout.clear();
                if let Some(wayland) = self.wayland.as_ref() {
                    wayland.set_layout(Vec::new());
                }
            }
            self.win_frames.clear();
            self.minimized_strip.clear();
            self.drag = None;
            return;
        }

        let area = center;
        let memory = self.win_memory.clone();
        for info in &tiles {
            // The next window after a launch claims the pending application, so
            // the status bar shows its icon instead of a raw window title; when
            // nothing is pending, match the title against known applications.
            if !self.win_states.contains_key(&info.id) {
                let matched = self
                    .pending_apps
                    .pop_front()
                    .or_else(|| match_window_app(info, &self.apps));
                if let Some(app) = matched {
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
                    workspace: self.active_workspace,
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

        // Only windows on the active virtual desktop are laid out and drawn.
        let active_tiles: Vec<_> = tiles
            .iter()
            .filter(|info| {
                self.win_states
                    .get(&info.id)
                    .is_some_and(|state| state.workspace == self.active_workspace)
            })
            .cloned()
            .collect();
        if active_tiles.is_empty() {
            self.wl_rects.clear();
            self.win_frames.clear();
            self.minimized_strip.clear();
            self.drag = None;
            if !self.wl_layout.is_empty() {
                self.wl_layout.clear();
                if let Some(wayland) = self.wayland.as_ref() {
                    wayland.set_layout(Vec::new());
                }
            }
            return;
        }

        let mut minimized = Vec::new();
        let mut visible = Vec::new();
        for info in &active_tiles {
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
                draw_win_glyph(painter, rect, kind, hovered, &self.custom_icons);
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

        // Snap preview while a window is dragged against a screen edge.
        if let Some(drag) = self.drag.as_ref()
            && drag.mode == DragMode::Move
            && let Some(cursor) = self.cursor
            && let Some(zone) = snap_zone(cursor, screen_bounds(self.screen_size))
        {
            let target = snap_rect(area, zone);
            let accent = THEME.accent;
            painter.rect_filled(
                target,
                8.0,
                Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 30),
            );
            painter.rect_stroke(
                target.shrink(2.0),
                7.0,
                Stroke::new(1.5, THEME.accent),
                StrokeKind::Inside,
            );
            let (zh, en) = zone.label();
            painter.text(
                target.center(),
                Align2::CENTER_CENTER,
                tr(zh, en),
                FontId::monospace(13.0),
                THEME.accent,
            );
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
            self.wl_frame_at = self.last_time;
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

    /// Physical `(x, y, width, height)` crop requested by Shift+PrintScreen.
    pub fn take_screenshot_region(&mut self) -> Option<(u32, u32, u32, u32)> {
        self.screenshot_region_request.take()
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
        // While the user is interacting (or menus/windows are live) render at
        // the configured active rate. Once everything has been idle briefly,
        // drop ambient animations (cursor glow, pulses, graphs) to a low pace
        // so a software-rendered desktop does not burn a CPU core doing
        // nothing; the next pointer/key event instantly restores full speed.
        let idle_for = self.last_time - self.last_activity;
        let fps = if self.busy() || idle_for < 1.2 {
            self.settings.fps_cap.max(15)
        } else if idle_for < 8.0 {
            self.settings.idle_fps.clamp(2, 4)
        } else {
            1
        };
        Duration::from_millis((1000 / fps) as u64)
    }

    /// Effective interface scale for a physical framebuffer size.
    pub fn ui_scale_factor(&self, width: f32, height: f32) -> f32 {
        self.settings.ui_scale_factor(width, height)
    }

    /// True while something on screen needs a fast refresh (menus, dragging,
    /// or live application windows). The idle desktop can drop to a lower rate.
    pub fn busy(&self) -> bool {
        self.switcher.is_some()
            || self.region_select.is_some()
            || self.osd.is_some()
            || !self.toasts.is_empty()
            || self.drag.is_some()
            || self.icon_drag.is_some()
            || self.tray_drag.is_some()
            || !self.pressed.is_empty()
            || self.last_time - self.wl_frame_at < 0.4
            || self.last_time - self.term_frame_at < 0.4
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
        self.calendar_open = false;
        self.switcher = None;
        self.region_select = None;
        self.tray_drag = None;
        self.terminal_selecting = false;
        self.close_tray_menu();
        self.osd = None;
        self.toasts.clear();
        self.drag = None;
        self.alt_down = false;
        self.mod_shift = false;
        self.mod_ctrl = false;
        self.mod_alt = false;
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
        self.notify(
            tr("会话", "SESSION"),
            tr("桌面已锁定", "Desktop locked"),
            THEME.cyan,
        );
    }

    fn unlock_session(&mut self) {
        self.terminal_selecting = false;
        self.lock.active = false;
        self.lock.login = false;
        self.lock.focus = LockField::Password;
        self.lock.password.clear();
        self.lock.error = None;
        self.lock.attempts = 0;
        self.last_activity = self.last_time;
        self.audio.refresh();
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
                    if let Some(previous) = auth::session_user()
                        && previous.name != user
                    {
                        auth::stop_user_manager();
                        auth::terminate_user(&previous.name);
                    }
                    match auth::switch_session(&user) {
                        Ok(record) => {
                            auth::set_session_user(Some(record.clone()));
                            self.apply_session_user(&record);
                            self.unlock_session();
                            self.notify(
                                tr("会话", "SESSION"),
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

    /// Ends the current desktop session, kills its processes and returns to
    /// the fresh system login screen.
    fn logout_session(&mut self) {
        let previous = auth::session_user().map(|user| user.name);
        if let Some(name) = previous.as_deref() {
            auth::terminate_user(name);
        }
        auth::clear_session();
        if let Some(wayland) = self.wayland.as_ref() {
            for info in wayland.window_infos() {
                wayland.close_window(info.id);
            }
            wayland.set_layout(Vec::new());
        }
        self.windows_cache.clear();
        self.wl_textures.clear();
        self.wl_focus = None;
        self.wl_mods = 0;
        self.wl_rects.clear();
        self.wl_layout.clear();
        self.win_states.clear();
        self.win_frames.clear();
        self.window_apps.clear();
        self.pending_apps.clear();
        self.recent_windows.clear();
        self.synced_windows.clear();
        self.minimized_strip.clear();
        self.drag = None;
        self.titlebar_click = None;
        self.icon_drag = None;
        self.terminal = None;
        self.terminal_selecting = false;
        self.notifications.clear();
        self.notif_unread = 0;
        self.toasts.clear();
        self.osd = None;
        self.files.clear();
        self.files_dir = home_dir();
        self.files_at = -10.0;
        self.wallpaper_path = None;
        self.wallpaper = None;
        self.wallpapers.clear();
        self.wallpaper_thumbs.clear();
        self.wallpaper_picker = None;
        self.settings = Settings::load();
        self.sync_input_config();
        self.settings_open = false;
        self.start_open = false;
        self.context_open = false;
        self.tray_open = false;
        self.power_open = false;
        self.power_confirm = None;
        self.map_open = false;
        self.tm_open = false;
        self.wifi_open = false;
        self.wifi_target = None;
        self.wifi_password.clear();
        self.notif_open = false;
        self.calendar_open = false;
        self.switcher = None;
        self.region_select = None;
        self.tray_drag = None;
        self.close_tray_menu();
        self.pressed.clear();
        self.pointer_down = false;
        self.terminal_selecting = false;
        self.mod_shift = false;
        self.mod_ctrl = false;
        self.mod_alt = false;
        self.alt_down = false;
        self.super_down = false;
        self.lock = LockScreen::new(true, auth::default_login_user());
        self.lock_since = self.last_time;
        self.last_activity = self.last_time;
        self.audio.refresh();
        self.flush_input();
    }

    /// Switches the desktop UI, preferences and child credentials to `user`.
    fn apply_session_user(&mut self, user: &auth::UserRecord) {
        // Settings, app discovery, home folders and spawned shells all read
        // these variables, so point the process environment at the account.
        crate::services::apps::configure_session_environment(user);
        crate::services::apps::ensure_user_dirs();
        self.settings = Settings::load();
        self.sync_input_config();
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
        self.app_icon_rx = None;
        self.apps = apps;
        self.dock = dock_from_settings(&self.settings.dock, &self.apps)
            .unwrap_or_else(|| default_dock(&self.apps));
        self.launcher_offset = 0;
        self.terminal = Terminal::spawn(80, 24);
        self.lock.username = user.name.clone();
        self.lock.users = auth::human_users();
        self.active_workspace = (self.settings.workspace as usize).min(WORKSPACES - 1);
        self.recent_windows.clear();
        self.switcher = None;
        self.region_select = None;
        self.calendar_open = false;
        self.toasts.clear();
        self.osd = None;
        self.last_activity = self.last_time;
        crate::services::apps::run_autostart();
        static PREFLIGHT_WARNED: std::sync::atomic::AtomicBool =
            std::sync::atomic::AtomicBool::new(false);
        if !PREFLIGHT_WARNED.swap(true, std::sync::atomic::Ordering::Relaxed) {
            let missing = crate::services::apps::missing_runtime_tools();
            if !missing.is_empty() {
                let list = missing.join(", ");
                self.notify(
                    tr("依赖缺失", "MISSING TOOLS"),
                    &pick(
                        format!("缺少：{list}（图形应用/OBS/截图可能不可用）"),
                        format!("Missing: {list} (GUI apps/OBS/capture may not work)"),
                    ),
                    THEME.warn,
                );
            }
        }
    }

    /// Drains D-Bus notifications from applications into the message centre.
    fn pump_notify_events(&mut self) {
        let mut events = Vec::new();
        while let Ok(event) = self.notify_rx.try_recv() {
            events.push(event);
        }
        for event in events {
            let title = match (event.app_name.trim(), event.summary.trim()) {
                ("", "") => tr("通知", "NOTIFY").to_string(),
                ("", summary) => summary.to_string(),
                (app, "") => app.to_string(),
                (app, summary) => format!("{app} // {summary}"),
            };
            let body = if event.body.trim().is_empty() {
                event.summary
            } else {
                event.body
            };
            let tone = match event.urgency {
                2 => THEME.danger,
                0 => THEME.muted,
                _ => THEME.accent,
            };
            self.notify(&title, &body, tone);
        }
    }

    /// Warns once when the battery drops below 15% while discharging.
    fn check_battery(&mut self, state: &PowerState) {
        let Some(battery) = state.battery.as_ref() else {
            self.low_battery_warned = false;
            return;
        };
        if battery.discharging() && battery.percent <= 15 {
            if !self.low_battery_warned {
                self.low_battery_warned = true;
                let body = pick(
                    format!("电量仅剩 {}%，请连接电源", battery.percent),
                    format!("Battery at {}% — connect a charger", battery.percent),
                );
                self.notify(tr("电源", "POWER"), &body, THEME.danger);
            }
        } else if battery.charging() || battery.percent > 20 {
            self.low_battery_warned = false;
        }
    }

    fn show_osd(&mut self, kind: OsdKind, value: u8, available: bool) {
        self.osd = Some(Osd {
            kind,
            value,
            available,
            until: self.last_time + 1.7,
        });
    }

    /// Handles the laptop multimedia keys without forwarding them to clients.
    fn handle_media_key(&mut self, code: u16) {
        match code {
            113 => {
                self.audio.toggle_mute();
                let state = self.audio.snapshot();
                self.show_osd(OsdKind::Mute, state.volume, state.available);
            }
            114 | 115 => {
                let state = self.audio.snapshot();
                if !state.available {
                    self.show_osd(OsdKind::Volume, 0, false);
                } else {
                    let delta = if code == 115 { 5 } else { -5 };
                    let value = self.audio.step(delta);
                    let muted = self.audio.snapshot().muted;
                    self.show_osd(OsdKind::Volume, value, !muted || value > 0);
                }
            }
            224 | 225 => {
                if !self.power.has_backlight() {
                    self.show_osd(OsdKind::Brightness, 0, false);
                } else {
                    let delta = if code == 225 { 5 } else { -5 };
                    match self.power.step_brightness(delta) {
                        Some(value) => self.show_osd(OsdKind::Brightness, value, true),
                        None => self.show_osd(OsdKind::Brightness, 0, false),
                    }
                }
            }
            _ => {}
        }
    }

    /// Opens the Alt+F2 command prompt (start menu in `>` command mode).
    fn open_run_dialog(&mut self) {
        self.start_open = true;
        self.start_query = String::from(">");
        self.start_category = 0;
        self.start_scroll = 0;
        self.start_selected = 0;
        self.settings_open = false;
        self.tray_open = false;
        self.power_open = false;
        self.wifi_open = false;
        self.notif_open = false;
        self.calendar_open = false;
        self.context_open = false;
    }

    /// Command line when the start menu query is in `>command` mode.
    fn start_command(&self) -> Option<String> {
        let trimmed = self.start_query.trim_start();
        let command = trimmed.strip_prefix('>')?.trim();
        (!command.is_empty()).then(|| command.to_string())
    }

    fn launch_shell_command(&mut self, command: &str) {
        match crate::services::apps::spawn_shell(command) {
            Ok(mut child) => {
                std::thread::spawn(move || {
                    let _ = child.wait();
                });
                self.notify(
                    tr("运行命令", "RUN COMMAND"),
                    &clamp_text(command, 36),
                    THEME.accent,
                );
            }
            Err(err) => self.notify(
                tr("运行失败", "RUN FAILED"),
                &format!("{command} — {err}"),
                THEME.danger,
            ),
        }
    }

    /// Opens or cycles the Alt+Tab switcher.
    fn open_switcher(&mut self, reverse: bool) {
        if self.switcher.is_some() {
            self.advance_switcher(reverse);
            return;
        }
        let infos: Vec<WindowInfo> = self
            .wayland
            .as_ref()
            .map(|wayland| wayland.window_infos())
            .unwrap_or_default();
        let live: HashSet<u64> = infos
            .iter()
            .filter(|info| info.overlay.is_none())
            .map(|info| info.id)
            .collect();
        let mut items: Vec<u64> = self
            .recent_windows
            .iter()
            .copied()
            .filter(|id| live.contains(id))
            .collect();
        for info in infos.iter().filter(|info| info.overlay.is_none()) {
            if !items.contains(&info.id) {
                items.push(info.id);
            }
        }
        if items.is_empty() {
            return;
        }
        let index = if items.len() > 1 {
            if reverse { items.len() - 1 } else { 1 }
        } else {
            0
        };
        self.switcher = Some(SwitcherState { items, index });
        self.start_open = false;
        self.context_open = false;
        self.settings_open = false;
        self.tray_open = false;
        self.power_open = false;
        self.wifi_open = false;
        self.notif_open = false;
        self.calendar_open = false;
    }

    fn advance_switcher(&mut self, reverse: bool) {
        if let Some(state) = self.switcher.as_mut() {
            let len = state.items.len();
            if len > 0 {
                state.index = if reverse {
                    (state.index + len - 1) % len
                } else {
                    (state.index + 1) % len
                };
            }
        }
    }

    fn select_switcher(&mut self, index: usize) {
        if let Some(state) = self.switcher.take()
            && let Some(id) = state.items.get(index).copied()
        {
            self.focus_window(id);
        }
    }

    fn confirm_switcher(&mut self) {
        if let Some(state) = self.switcher.take()
            && let Some(id) = state.items.get(state.index).copied()
        {
            self.focus_window(id);
        }
    }

    /// First visible window on a workspace, preferring unminimised ones.
    fn first_window_on_workspace(&self, workspace: usize) -> Option<u64> {
        let infos = self
            .wayland
            .as_ref()
            .map(|wayland| visible_windows(wayland.window_infos()))
            .unwrap_or_default();
        let mut fallback = None;
        for info in infos {
            if info.overlay.is_some() {
                continue;
            }
            let Some(state) = self.win_states.get(&info.id) else {
                continue;
            };
            if state.workspace != workspace {
                continue;
            }
            if !state.minimized {
                return Some(info.id);
            }
            if fallback.is_none() {
                fallback = Some(info.id);
            }
        }
        fallback
    }

    fn switch_workspace(&mut self, index: usize) {
        let index = index.min(WORKSPACES - 1);
        if index == self.active_workspace {
            return;
        }
        self.drag = None;
        self.titlebar_click = None;
        self.icon_drag = None;
        self.active_workspace = index;
        self.settings.workspace = index as u8;
        self.settings.save();
        self.synced_windows.clear();
        self.wl_focus = self.first_window_on_workspace(index);
        if let Some(wayland) = self.wayland.as_ref() {
            wayland.submit(WlInput::Focus(self.wl_focus));
        }
    }

    fn move_focused_to_workspace(&mut self, target: usize) {
        let target = target.min(WORKSPACES - 1);
        let Some(id) = self.wl_focus else {
            return;
        };
        if let Some(state) = self.win_states.get_mut(&id) {
            state.workspace = target;
        }
        if target != self.active_workspace {
            self.wl_focus = self.first_window_on_workspace(self.active_workspace);
            if let Some(wayland) = self.wayland.as_ref() {
                wayland.submit(WlInput::Focus(self.wl_focus));
            }
            let body = pick(
                format!("窗口已移至工作区 {}", target + 1),
                format!("Window moved to workspace {}", target + 1),
            );
            self.notify(tr("工作区", "WORKSPACE"), &body, THEME.accent_dim);
        }
    }

    /// Switches to `id`'s workspace, restores it and gives it focus.
    fn focus_window(&mut self, id: u64) {
        if let Some(state) = self.win_states.get(&id) {
            let workspace = state.workspace.min(WORKSPACES - 1);
            if workspace != self.active_workspace {
                self.active_workspace = workspace;
                self.settings.workspace = workspace as u8;
                self.settings.save();
                self.synced_windows.clear();
            }
        }
        if let Some(state) = self.win_states.get_mut(&id) {
            state.minimized = false;
        }
        self.wl_focus = Some(id);
        self.recent_windows.retain(|entry| *entry != id);
        self.recent_windows.push_front(id);
        self.recent_windows.truncate(16);
        if let Some(wayland) = self.wayland.as_ref() {
            wayland.submit(WlInput::Focus(Some(id)));
        }
    }

    fn toggle_show_desktop(&mut self) {
        let any_visible = self
            .win_states
            .values()
            .any(|state| state.workspace == self.active_workspace && !state.minimized);
        for state in self.win_states.values_mut() {
            if state.workspace == self.active_workspace {
                state.minimized = any_visible;
            }
        }
        if any_visible {
            self.wl_focus = None;
        }
        if let Some(wayland) = self.wayland.as_ref() {
            wayland.submit(WlInput::Focus(self.wl_focus));
        }
    }

    fn minimize_focused(&mut self) {
        let Some(id) = self.wl_focus else {
            return;
        };
        if let Some(state) = self.win_states.get_mut(&id) {
            state.minimized = true;
        }
        self.wl_focus = self.first_window_on_workspace(self.active_workspace);
        if let Some(wayland) = self.wayland.as_ref() {
            wayland.submit(WlInput::Focus(self.wl_focus));
        }
    }

    fn close_focused(&mut self) {
        let Some(id) = self.wl_focus else {
            return;
        };
        self.remember_window(id);
        if let Some(state) = self.win_states.get_mut(&id) {
            state.minimized = true;
        }
        if let Some(wayland) = self.wayland.as_ref() {
            wayland.close_window(id);
        }
        self.wl_focus = self.first_window_on_workspace(self.active_workspace);
        if self.wl_focus == Some(id) {
            self.wl_focus = None;
        }
        if let Some(wayland) = self.wayland.as_ref() {
            wayland.submit(WlInput::Focus(self.wl_focus));
        }
    }

    fn snap_focused(&mut self, zone: SnapZone) {
        let Some(id) = self.wl_focus else {
            return;
        };
        self.apply_snap(id, zone);
        self.remember_window(id);
        self.synced_windows.remove(&id);
    }

    fn restore_or_minimize_focused(&mut self) {
        let Some(id) = self.wl_focus else {
            return;
        };
        let maximized = self
            .win_states
            .get(&id)
            .is_some_and(|state| state.maximized);
        if maximized {
            self.toggle_maximize(id);
        } else {
            self.minimize_focused();
        }
    }

    /// Applies a snap layout to `id` (maximised for `Top`, tiles otherwise).
    fn apply_snap(&mut self, id: u64, zone: SnapZone) {
        let screen = window_work_area(self.screen_size, &self.settings);
        let (pos, size, maximized) = snap_geometry(screen, zone);
        let workspace = self.active_workspace;
        if let Some(state) = self.win_states.get_mut(&id) {
            state.workspace = workspace;
            state.minimized = false;
            state.maximized = maximized;
            if let Some(pos) = pos {
                state.pos = Some(pos);
            }
            if let Some(size) = size {
                state.size = Some(size);
            }
        }
        self.wl_focus = Some(id);
        if let Some(wayland) = self.wayland.as_ref() {
            wayland.submit(WlInput::Focus(Some(id)));
        }
    }

    /// Maximises or restores a window, remembering the restore geometry.
    fn toggle_maximize(&mut self, id: u64) {
        let (width, height) = self.screen_size;
        let memory = self.win_memory.clone();
        if let Some(state) = self.win_states.get_mut(&id) {
            state.maximized = !state.maximized;
            state.minimized = false;
            if !state.maximized && state.pos.is_none() {
                let size = memory.size.unwrap_or(vec2(width * 0.7, height * 0.58));
                let pos = memory
                    .pos
                    .unwrap_or(pos2((width - size.x) * 0.5, (height - size.y) * 0.5));
                state.pos = Some(pos);
                state.size = Some(size);
            }
        }
        self.wl_focus = Some(id);
        self.remember_window(id);
        self.synced_windows.remove(&id);
    }

    fn pointer_moved(&mut self, time: f32) {
        if let Some(cursor) = self.cursor {
            if let Some(region) = self.region_select.as_mut() {
                region.current = cursor;
            }
            if self.pointer_down
                && let Some(kind) = self.tray_drag
            {
                self.apply_slider(kind, cursor.x, time, false);
            }
        }
    }

    /// Updates a tray slider from the pointer x position.
    fn apply_slider(&mut self, kind: SliderKind, x: f32, _time: f32, force: bool) {
        let rect = match kind {
            SliderKind::Volume => self.tray_volume_slider,
            SliderKind::Brightness => self.tray_brightness_slider,
        };
        if rect.width() <= 0.0 {
            return;
        }
        let ratio = ((x - rect.min.x) / rect.width()).clamp(0.0, 1.0);
        let value = (ratio * 100.0).round() as u8;
        if !force && self.tray_drag_value == Some(value) {
            return;
        }
        self.tray_drag_value = Some(value);
        match kind {
            SliderKind::Volume => {
                if self.audio.snapshot().available {
                    self.audio.set_volume(value);
                    self.show_osd(OsdKind::Volume, value, true);
                } else {
                    self.show_osd(OsdKind::Volume, 0, false);
                }
            }
            SliderKind::Brightness => match self.power.set_brightness(value.max(1)) {
                Some(applied) => self.show_osd(OsdKind::Brightness, applied, true),
                None => self.show_osd(OsdKind::Brightness, 0, false),
            },
        }
    }

    fn finish_region_select(&mut self) {
        let Some(region) = self.region_select.take() else {
            return;
        };
        let Some(start) = region.start else {
            return;
        };
        let end = region.current;
        let x0 = start.x.min(end.x);
        let y0 = start.y.min(end.y);
        let x1 = start.x.max(end.x);
        let y1 = start.y.max(end.y);
        if x1 - x0 < 4.0 || y1 - y0 < 4.0 {
            return;
        }
        let scale = self.ui_scale;
        let (physical_w, physical_h) = self.physical_size;
        if physical_w == 0 || physical_h == 0 {
            return;
        }
        let px = ((x0 * scale).round() as i64).clamp(0, physical_w as i64 - 1) as u32;
        let py = ((y0 * scale).round() as i64).clamp(0, physical_h as i64 - 1) as u32;
        let pw = (((x1 - x0) * scale).round() as i64).clamp(1, (physical_w - px) as i64) as u32;
        let ph = (((y1 - y0) * scale).round() as i64).clamp(1, (physical_h - py) as i64) as u32;
        self.screenshot_region_request = Some((px, py, pw, ph));
    }

    fn shift_calendar_month(&mut self, delta: i32) {
        let (mut year, mut month) = self.calendar_month;
        if delta < 0 {
            if month <= 1 {
                month = 12;
                year -= 1;
            } else {
                month -= 1;
            }
        } else {
            if month >= 12 {
                month = 1;
                year += 1;
            } else {
                month += 1;
            }
        }
        self.calendar_month = (year, month);
    }

    fn apply_setting(&mut self, action: SettingAction) {
        if !matches!(action, SettingAction::ResetDefaults) {
            self.settings_reset_armed = false;
        }
        match action {
            SettingAction::Tab(index) => {
                self.settings_tab = index.min(SETTINGS_TABS.len() - 1);
                if SETTINGS_TABS.get(self.settings_tab) == Some(&"外观") {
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
                self.wallpaper_picker = Some(WallpaperPicker::new(home_dir(), None));
            }
            SettingAction::IconPick(index) => {
                let Some(slot) = crate::services::icons::SLOTS.get(index as usize) else {
                    return;
                };
                let icons_dir = crate::services::icons::config_dir().join("icons");
                let dir = if icons_dir.is_dir() {
                    icons_dir
                } else {
                    home_dir()
                };
                self.wallpaper_picker = Some(WallpaperPicker::new(dir, Some(slot.key.to_string())));
                return;
            }
            SettingAction::IconClear(index) => {
                if let Some(slot) = crate::services::icons::SLOTS.get(index as usize) {
                    self.settings.icons.remove(slot.key);
                }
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
            SettingAction::CursorAnimation(on) => self.settings.cursor_animation = on,
            SettingAction::GlobeLocation(on) => self.settings.globe_location = on,
            SettingAction::AutoLock(index) => self.settings.set_auto_lock_index(index),
            SettingAction::PointerSpeed(index) => self.settings.set_pointer_speed_index(index),
            SettingAction::TouchpadScroll(on) => self.settings.touchpad_scroll = on,
            SettingAction::TouchpadNatural(on) => self.settings.touchpad_natural = on,
            SettingAction::TouchpadTap(on) => self.settings.touchpad_tap = on,
            SettingAction::ResetDefaults => {
                if !self.settings_reset_armed {
                    self.settings_reset_armed = true;
                    return;
                }
                self.settings_reset_armed = false;
                self.settings = Settings::default();
                theme::set_accent(theme::accent_rgb(&self.settings.accent));
                self.cursor_style = CursorStyle::Accent;
                self.sound = Sound::new(
                    self.settings.sound,
                    SoundPack::from_settings(&self.settings.sound_pack),
                );
                self.wallpaper_path = None;
                self.wallpaper = None;
                self.wallpaper_thumbs.clear();
                self.keyboard_hits.clear();
                self.dock = default_dock(&self.apps);
                self.active_workspace = 0;
                self.refresh_wallpapers();
                self.notify(
                    tr("设置", "SETTINGS"),
                    tr("已恢复默认设置", "Settings restored to defaults"),
                    THEME.accent,
                );
            }
            SettingAction::SoundPack(index) => {
                self.settings.set_sound_pack_index(index);
                self.sound
                    .set_pack(SoundPack::from_settings(&self.settings.sound_pack));
            }
        }
        self.sync_input_config();
        self.settings.save();
    }

    /// Pushes pointer/touchpad options to the evdev input threads.
    fn sync_input_config(&self) {
        self.input.set_config(crate::services::input::InputConfig {
            touchpad_scroll: self.settings.touchpad_scroll,
            touchpad_natural: self.settings.touchpad_natural,
            touchpad_tap: self.settings.touchpad_tap,
        });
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
            let over = self.notif_close.contains(cursor)
                || self.notif_clear.contains(cursor)
                || self.notif_dnd.contains(cursor);
            return if over {
                CursorKind::Hand
            } else {
                CursorKind::Arrow
            };
        }
        if self.calendar_open {
            let over = self.calendar_prev.contains(cursor) || self.calendar_next.contains(cursor);
            return if over {
                CursorKind::Hand
            } else {
                CursorKind::Arrow
            };
        }
        if self.tray_menu_open {
            return if self
                .tray_menu_hits
                .iter()
                .any(|(_, rect)| rect.contains(cursor))
            {
                CursorKind::Hand
            } else {
                CursorKind::Arrow
            };
        }
        if self.tray_open {
            let over = self.tray_mute.contains(cursor)
                || self.tray_sink.contains(cursor)
                || self.tray_volume_slider.contains(cursor)
                || self.tray_brightness_slider.contains(cursor)
                || self
                    .tray_item_hits
                    .iter()
                    .any(|(_, rect)| rect.contains(cursor));
            if over {
                return CursorKind::Hand;
            }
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
                || bar.clock.contains(cursor)
                || bar.workspaces.iter().any(|(_, rect)| rect.contains(cursor))
                || bar.settings.contains(cursor)
                || bar.tray.contains(cursor)
                || bar.wifi.contains(cursor)
                || bar.bell.contains(cursor)
                || bar.pinned.iter().any(|(_, rect)| rect.contains(cursor))
                || bar.tasks.iter().any(|(_, rect)| rect.contains(cursor))
                || bar.tray_apps.iter().any(|(_, rect)| rect.contains(cursor))
                || bar.sni_items.iter().any(|(_, rect)| rect.contains(cursor));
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

#[allow(clippy::too_many_arguments)]
fn draw_topbar(
    painter: &Painter,
    width: f32,
    metrics: &MetricsSnapshot,
    fps: f32,
    workspace: usize,
    dnd: bool,
    custom_icons: &CustomIcons,
) {
    let rect = Rect::from_min_size(pos2(0.0, 0.0), vec2(width, 56.0));
    painter.rect_filled(rect, 0.0, Color32::BLACK);
    painter.line_segment(
        [pos2(0.0, 56.0), pos2(width, 56.0)],
        Stroke::new(1.0, THEME.line),
    );

    let brand_area = Rect::from_min_size(pos2(24.0, 14.0), vec2(100.0, 28.0));
    if !draw_custom_icon(painter, custom_icons, "brand", brand_area) {
        painter.text(
            pos2(24.0, 28.0),
            Align2::LEFT_CENTER,
            "BLACK//K",
            FontId::monospace(18.0),
            THEME.accent,
        );
    }
    painter.circle_filled(pos2(133.0, 28.0), 2.2, THEME.accent);
    painter.text(
        pos2(143.0, 28.0),
        Align2::LEFT_CENTER,
        tr("会话 01", "SESSION 01"),
        FontId::monospace(10.0),
        THEME.muted,
    );
    let user = auth::session_user()
        .map(|user| user.name)
        .unwrap_or_else(auth::current_user);
    let initial = user.chars().next().unwrap_or('k').to_ascii_lowercase();
    let mut status = pick(
        format!(
            "{initial}@{}   ·   DRM/KMS   ·   TTY1   ·   工作区 {}/{}",
            metrics.host,
            workspace + 1,
            WORKSPACES
        ),
        format!(
            "{initial}@{}   ·   DRM/KMS   ·   TTY1   ·   WS {}/{}",
            metrics.host,
            workspace + 1,
            WORKSPACES
        ),
    );
    if dnd {
        status.push_str(tr("   ·   免打扰", "   ·   DND"));
    }
    painter.text(
        pos2(258.0, 28.0),
        Align2::LEFT_CENTER,
        status,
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

/// Draws `texture` scaled to fit inside `rect`, preserving aspect ratio.
fn draw_texture_fit(painter: &Painter, texture: &TextureHandle, rect: Rect) {
    let size = texture.resolution_vec2();
    if size.x <= 0.0 || size.y <= 0.0 || rect.width() <= 0.0 || rect.height() <= 0.0 {
        return;
    }
    let scale = (rect.width() / size.x).min(rect.height() / size.y);
    let target = Rect::from_center_size(rect.center(), size * scale);
    painter.image(
        texture.id(),
        target,
        Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
        Color32::WHITE,
    );
}

/// Draws a user-supplied component icon when `slot` has an override.
fn draw_custom_icon(painter: &Painter, icons: &CustomIcons, slot: &str, rect: Rect) -> bool {
    let Some(texture) = icons.get(slot) else {
        return false;
    };
    draw_texture_fit(painter, texture, rect);
    true
}

/// Paints the show-desktop glyph used by both bar orientations.
fn draw_show_desktop_glyph(
    painter: &Painter,
    rect: Rect,
    cursor: Option<Pos2>,
    custom_icons: &CustomIcons,
) {
    if cursor.is_some_and(|cursor| rect.contains(cursor)) {
        painter.rect_filled(rect, 3.0, THEME.panel_alt);
    }
    if draw_custom_icon(painter, custom_icons, "show_desktop", rect.shrink(1.0)) {
        return;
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
    custom_icons: &CustomIcons,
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
            let color = apps.get(index).map(|_| THEME.accent).unwrap_or(THEME.muted);
            draw_generic_window_icon(painter, icon, color, custom_icons);
        }
    }
}

/// Heuristically maps a window to an application by its title or command name.
fn match_window_app(info: &WindowInfo, apps: &[AppEntry]) -> Option<usize> {
    let title = info.title.trim().to_lowercase();
    if title.len() < 3 || matches!(title.as_str(), "x11-window" | "wl-surface" | "menu") {
        return None;
    }
    apps.iter().position(|app| {
        let name = app.name.to_lowercase();
        let first = name.split_whitespace().next().unwrap_or("");
        (!first.is_empty() && first.len() >= 3 && title.contains(first))
            || (!name.is_empty() && title.contains(&name))
            || app.command_name().is_some_and(|cmd| {
                let cmd = cmd.to_lowercase();
                cmd.len() >= 3 && title.contains(&cmd)
            })
    })
}

/// Generic application-window glyph (outline + title bar + prompt) used when
/// no themed icon can be loaded, so status bars never fall back to text.
fn draw_generic_window_icon(
    painter: &Painter,
    area: Rect,
    color: Color32,
    custom_icons: &CustomIcons,
) {
    if draw_custom_icon(painter, custom_icons, "window", area) {
        return;
    }
    let side = area.width().min(area.height());
    let rect = Rect::from_center_size(area.center(), vec2(side, side)).shrink(side * 0.14);
    let radius = (side * 0.08).max(1.0);
    painter.rect_stroke(
        rect,
        radius,
        Stroke::new((side * 0.075).max(1.0), color),
        StrokeKind::Inside,
    );
    let bar = rect.min.y + rect.height() * 0.28;
    painter.line_segment(
        [pos2(rect.min.x, bar), pos2(rect.max.x, bar)],
        Stroke::new((side * 0.055).max(1.0), color.linear_multiply(0.75)),
    );
    if side < 18.0 {
        return;
    }
    let cx = rect.center().x - rect.width() * 0.12;
    let cy = rect.min.y + rect.height() * 0.64;
    let w = rect.width() * 0.22;
    let stroke = Stroke::new((side * 0.06).max(1.0), color);
    painter.line_segment([pos2(cx - w, cy - w * 0.7), pos2(cx, cy)], stroke);
    painter.line_segment([pos2(cx, cy), pos2(cx - w, cy + w * 0.7)], stroke);
    painter.line_segment(
        [
            pos2(cx + w * 0.45, cy + w * 0.45),
            pos2(cx + w * 1.35, cy + w * 0.45),
        ],
        stroke,
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_statusbar_h(
    painter: &Painter,
    rect: Rect,
    metrics: &MetricsSnapshot,
    logo: Option<&TextureHandle>,
    custom_icons: &CustomIcons,
    apps: &[AppEntry],
    icons: &[Option<TextureHandle>],
    pinned: &[usize],
    cursor: Option<Pos2>,
    windows: &[WindowInfo],
    states: &HashMap<u64, WinState>,
    focused: Option<u64>,
    window_apps: &HashMap<u64, usize>,
    unread: usize,
    audio: &AudioState,
    power_state: &PowerState,
    net: &NetState,
    dnd: bool,
    active_workspace: usize,
    tray_items: &[TrayItem],
    tray_textures: &HashMap<String, (u64, Option<TextureHandle>)>,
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
    if !draw_custom_icon(painter, custom_icons, "logo", start) {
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
    draw_show_desktop_glyph(painter, show, cursor, custom_icons);
    hits.show_desktop = show;
    x = show.max.x + 6.0;

    // Virtual desktop switcher.
    let ws_size = 15.0;
    for index in 0..WORKSPACES {
        let cell = Rect::from_min_size(pos2(x, mid_y - ws_size * 0.5), vec2(ws_size, ws_size));
        let active = index == active_workspace;
        let hovered = cursor.is_some_and(|cursor| cell.contains(cursor));
        if active {
            painter.rect_filled(cell, 3.0, THEME.accent_dim);
        } else if hovered {
            painter.rect_filled(cell, 3.0, THEME.panel_alt);
        }
        painter.rect_stroke(
            cell,
            3.0,
            Stroke::new(
                1.0,
                if active {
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
            (index + 1).to_string(),
            FontId::monospace(8.0),
            if active { THEME.accent } else { THEME.muted },
        );
        hits.workspaces.push((index, cell));
        x = cell.max.x + 3.0;
    }
    x += 3.0;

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
        draw_app_icon(painter, icon, index, apps, icons, custom_icons);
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
        let mapped = window_apps.get(&info.id).copied();
        // Icon-only buttons keep the bar tidy; windows that cannot be matched
        // to an application get a generic window glyph instead of title text.
        let button = Rect::from_min_size(pos2(x, mid_y - 9.0), vec2(24.0, 18.0));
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
        // Keep the icon square inside the 18px task button.
        let side = button.height() - 4.0;
        let icon = Rect::from_center_size(button.center(), vec2(side, side));
        match mapped {
            Some(index) => draw_app_icon(painter, icon, index, apps, icons, custom_icons),
            None => draw_generic_window_icon(
                painter,
                icon,
                if minimized { THEME.muted } else { THEME.accent },
                custom_icons,
            ),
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
    draw_power_glyph(painter, power, power_hovered, custom_icons);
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

    // Network glyph (wired/wireless) opens the network panel.
    hits.wifi = Rect::from_center_size(pos2(rx, mid_y), vec2(18.0, rect.height() - 8.0));
    if cursor.is_some_and(|cursor| hits.wifi.contains(cursor)) {
        painter.rect_filled(hits.wifi, 4.0, THEME.panel_alt);
    }
    draw_network_glyph(
        painter,
        pos2(rx, mid_y - 1.0),
        8.0,
        &net.iface,
        custom_icons,
    );
    rx -= 18.0;

    // Volume and battery share the tray popup target.
    let volume = Rect::from_center_size(pos2(rx, mid_y), vec2(18.0, rect.height() - 8.0));
    draw_volume_state(
        painter,
        pos2(rx, mid_y - 1.0),
        8.0,
        audio.volume,
        audio.muted,
        audio.available,
        custom_icons,
    );
    rx -= 16.0;
    draw_battery_state(
        painter,
        pos2(rx, mid_y - 1.0),
        9.0,
        power_state.battery.as_ref(),
        power_state.on_ac,
        custom_icons,
    );
    hits.tray = Rect::from_min_max(
        pos2(rx - 9.0, rect.min.y + 4.0),
        pos2(volume.max.x, rect.max.y - 4.0),
    );
    if cursor.is_some_and(|cursor| hits.tray.contains(cursor)) {
        painter.rect_filled(hits.tray, 4.0, THEME.panel_alt);
    }
    rx -= 22.0;
    hits.clock = Rect::from_min_max(
        pos2(clock_right - 48.0, rect.min.y + 4.0),
        pos2(clock_right, rect.max.y - 4.0),
    );

    // Notification bell with an unread badge.
    hits.bell = Rect::from_center_size(pos2(rx, mid_y), vec2(18.0, rect.height() - 8.0));
    let bell_hovered = cursor.is_some_and(|cursor| hits.bell.contains(cursor));
    if bell_hovered {
        painter.rect_filled(hits.bell, 4.0, THEME.panel_alt);
    }
    draw_bell(painter, hits.bell, bell_hovered, dnd, custom_icons);
    if unread > 0 && !dnd {
        painter.circle_filled(hits.bell.right_top() + vec2(-3.0, 4.0), 2.4, THEME.warn);
    }
    rx -= 20.0;

    // Third-party StatusNotifierItem icons sit left of the bell.
    for item in tray_items.iter().take(6) {
        if rx < x + 24.0 {
            break;
        }
        let slot = Rect::from_center_size(pos2(rx - 8.0, mid_y), vec2(18.0, 18.0));
        let hovered = cursor.is_some_and(|cursor| slot.expand(1.0).contains(cursor));
        if hovered {
            painter.rect_filled(slot.expand(1.0), 3.0, THEME.panel_alt);
        }
        draw_tray_icon(
            painter,
            slot,
            item,
            tray_textures
                .get(&item.key)
                .and_then(|(_, tex)| tex.as_ref()),
        );
        hits.sni_items.push((item.key.clone(), slot));
        rx -= 20.0;
    }

    // Settings gear left of the bell.
    let gear = Rect::from_center_size(pos2(rx - tool * 0.5, mid_y), vec2(tool, tool));
    rx -= tool + 6.0;
    let gear_hovered = cursor.is_some_and(|cursor| gear.contains(cursor));
    if gear_hovered {
        painter.rect_filled(gear, 3.0, THEME.panel_alt);
    }
    draw_gear(painter, gear, gear_hovered, custom_icons);
    hits.settings = gear.expand(2.0);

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
        draw_app_icon(painter, icon, index, apps, icons, custom_icons);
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
    custom_icons: &CustomIcons,
    apps: &[AppEntry],
    icons: &[Option<TextureHandle>],
    pinned: &[usize],
    cursor: Option<Pos2>,
    windows: &[WindowInfo],
    states: &HashMap<u64, WinState>,
    focused: Option<u64>,
    window_apps: &HashMap<u64, usize>,
    unread: usize,
    audio: &AudioState,
    power_state: &PowerState,
    net: &NetState,
    dnd: bool,
    active_workspace: usize,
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
    let bottom_top = rect.max.y - 172.0;

    // Start button (logo).
    let start = Rect::from_center_size(pos2(cx, y + cell * 0.5), vec2(cell, cell));
    hits.start = start;
    if !draw_custom_icon(painter, custom_icons, "logo", start) {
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
    draw_show_desktop_glyph(painter, show, cursor, custom_icons);
    hits.show_desktop = show;
    y = show.max.y + 6.0;

    // 2×2 virtual desktop switcher.
    let ws_size = 12.0;
    let ws_gap = 3.0;
    let ws_width = ws_size * 2.0 + ws_gap;
    let ws_left = cx - ws_width * 0.5;
    for index in 0..WORKSPACES {
        let col = (index % 2) as f32;
        let row = (index / 2) as f32;
        let cell_rect = Rect::from_min_size(
            pos2(
                ws_left + col * (ws_size + ws_gap),
                y + row * (ws_size + ws_gap),
            ),
            vec2(ws_size, ws_size),
        );
        let active = index == active_workspace;
        let hovered = cursor.is_some_and(|cursor| cell_rect.contains(cursor));
        if active {
            painter.rect_filled(cell_rect, 2.0, THEME.accent_dim);
        } else if hovered {
            painter.rect_filled(cell_rect, 2.0, THEME.panel_alt);
        }
        painter.rect_stroke(
            cell_rect,
            2.0,
            Stroke::new(1.0, if active { THEME.accent } else { THEME.line }),
            StrokeKind::Inside,
        );
        painter.text(
            cell_rect.center(),
            Align2::CENTER_CENTER,
            (index + 1).to_string(),
            FontId::monospace(6.5),
            if active { THEME.accent } else { THEME.muted },
        );
        hits.workspaces.push((index, cell_rect));
        y = (cell_rect.max.y + 1.0).max(y);
    }
    y += 5.0;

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
        draw_app_icon(painter, icon, index, apps, icons, custom_icons);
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
        let mapped = window_apps.get(&info.id).copied();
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
            Some(index) => draw_app_icon(painter, button, index, apps, icons, custom_icons),
            None => draw_generic_window_icon(
                painter,
                button.shrink(2.0),
                if minimized { THEME.muted } else { THEME.accent },
                custom_icons,
            ),
        }
        hits.tasks.push((info.id, button));
        y += cell + 3.0;
    }

    // Bottom tools: settings gear above the vertical clock.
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
    hits.clock = Rect::from_min_max(
        pos2(rect.min.x + 2.0, clock_top),
        pos2(rect.max.x - 2.0, clock_top + clock_height),
    );
    by = clock_top - 6.0;
    let gear = Rect::from_center_size(pos2(cx, by - tool * 0.5), vec2(tool, tool));
    by -= tool + 3.0;
    let power = Rect::from_center_size(pos2(cx, by - tool * 0.5), vec2(tool, tool));
    by -= tool + 3.0;
    let bell = Rect::from_center_size(pos2(cx, by - tool * 0.5), vec2(tool, tool));
    by -= tool + 3.0;
    let wifi = Rect::from_center_size(pos2(cx, by - tool * 0.5), vec2(tool, tool));
    by -= tool + 3.0;
    let tray = Rect::from_center_size(pos2(cx, by - tool * 0.45), vec2(tool * 1.6, tool * 0.8));
    let gear_hovered = cursor.is_some_and(|cursor| gear.contains(cursor));
    if gear_hovered {
        painter.rect_filled(gear, 3.0, THEME.panel_alt);
    }
    draw_gear(painter, gear, gear_hovered, custom_icons);
    let power_hovered = cursor.is_some_and(|cursor| power.contains(cursor));
    if power_hovered {
        painter.rect_filled(power, 3.0, THEME.panel_alt);
    }
    draw_power_glyph(painter, power, power_hovered, custom_icons);
    let bell_hovered = cursor.is_some_and(|cursor| bell.contains(cursor));
    if bell_hovered {
        painter.rect_filled(bell, 3.0, THEME.panel_alt);
    }
    draw_bell(painter, bell, bell_hovered, dnd, custom_icons);
    if unread > 0 && !dnd {
        painter.circle_filled(bell.right_top() + vec2(-3.0, 4.0), 2.4, THEME.warn);
    }
    let wifi_hovered = cursor.is_some_and(|cursor| wifi.contains(cursor));
    if wifi_hovered {
        painter.rect_filled(wifi, 3.0, THEME.panel_alt);
    }
    draw_network_glyph(painter, wifi.center(), 7.0, &net.iface, custom_icons);
    let tray_hovered = cursor.is_some_and(|cursor| tray.contains(cursor));
    if tray_hovered {
        painter.rect_filled(tray, 3.0, THEME.panel_alt);
    }
    draw_battery_state(
        painter,
        pos2(tray.min.x + 7.0, tray.center().y - 1.0),
        6.5,
        power_state.battery.as_ref(),
        power_state.on_ac,
        custom_icons,
    );
    draw_volume_state(
        painter,
        pos2(tray.max.x - 7.0, tray.center().y - 1.0),
        5.5,
        audio.volume,
        audio.muted,
        audio.available,
        custom_icons,
    );
    hits.settings = gear.expand(2.0);
    hits.power = power.expand(2.0);
    hits.bell = bell.expand(2.0);
    hits.wifi = wifi.expand(2.0);
    hits.tray = tray.expand(2.0);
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
    let left = (right - width).clamp(
        screen.min.x + 6.0,
        (screen.max.x - 6.0 - width).max(screen.min.x + 6.0),
    );
    Rect::from_min_size(pos2(left, top), vec2(width, height))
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

/// Horizontal mixer slider used by the tray and the volume/brightness OSD.
fn draw_slider(painter: &Painter, rect: Rect, fraction: f32, enabled: bool, hot: bool) {
    let fraction = fraction.clamp(0.0, 1.0);
    painter.rect_filled(rect, 4.0, THEME.panel_alt);
    painter.rect_stroke(
        rect,
        4.0,
        Stroke::new(1.0, if hot { THEME.accent_dim } else { THEME.line }),
        StrokeKind::Inside,
    );
    if enabled && fraction > 0.0 {
        painter.rect_filled(
            Rect::from_min_size(rect.min, vec2(rect.width() * fraction, rect.height())),
            4.0,
            if hot { THEME.accent } else { THEME.accent_dim },
        );
    }
    let knob_x = rect.min.x + rect.width() * fraction;
    painter.circle_filled(
        pos2(
            knob_x.clamp(rect.min.x + 4.0, rect.max.x - 4.0),
            rect.center().y,
        ),
        5.5,
        if !enabled {
            THEME.muted
        } else if hot {
            THEME.accent
        } else {
            THEME.text
        },
    );
    painter.circle_filled(
        pos2(
            knob_x.clamp(rect.min.x + 4.0, rect.max.x - 4.0),
            rect.center().y,
        ),
        2.0,
        Color32::BLACK,
    );
}

/// Draws a third-party tray icon, falling back to its initial when the app
/// did not provide a usable icon.
fn draw_tray_icon(painter: &Painter, rect: Rect, item: &TrayItem, texture: Option<&TextureHandle>) {
    match texture {
        Some(texture) => {
            painter.image(
                texture.id(),
                rect.shrink(2.0),
                Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                Color32::WHITE,
            );
            if item.status == "NeedsAttention" {
                painter.circle_filled(rect.right_top() + vec2(-2.0, 2.0), 2.2, THEME.warn);
            }
        }
        None => {
            painter.rect_stroke(
                rect.shrink(2.5),
                2.0,
                Stroke::new(1.0, THEME.accent_dim),
                StrokeKind::Inside,
            );
            let label = item
                .title
                .chars()
                .next()
                .map(|ch| ch.to_uppercase().to_string())
                .unwrap_or_else(|| String::from("T"));
            painter.text(
                rect.center(),
                Align2::CENTER_CENTER,
                label,
                FontId::monospace(8.5),
                THEME.accent,
            );
        }
    }
}

/// Sun glyph for brightness controls.
fn draw_sun_glyph(painter: &Painter, center: Pos2, radius: f32) {
    painter.circle_filled(center, radius * 0.42, THEME.accent_dim);
    painter.circle_stroke(center, radius * 0.72, Stroke::new(1.0, THEME.accent_dim));
    for step in 0..8 {
        let angle = step as f32 / 8.0 * std::f32::consts::TAU;
        let (sin, cos) = angle.sin_cos();
        let dir = vec2(cos, sin);
        painter.line_segment(
            [center + dir * radius * 0.85, center + dir * radius * 1.25],
            Stroke::new(1.0, THEME.accent_dim),
        );
    }
}

/// Notification bell glyph with a small clapper; muted for do-not-disturb.
fn draw_bell(
    painter: &Painter,
    rect: Rect,
    hovered: bool,
    muted: bool,
    custom_icons: &CustomIcons,
) {
    if let Some(texture) = custom_icons
        .get(if muted { "bell_dnd" } else { "bell" })
        .or_else(|| custom_icons.get("bell"))
    {
        let side = rect.width().min(rect.height()).min(18.0);
        draw_texture_fit(
            painter,
            texture,
            Rect::from_center_size(rect.center(), vec2(side, side)),
        );
        return;
    }
    let color = if muted {
        THEME.muted
    } else if hovered {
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
    if muted {
        painter.line_segment(
            [
                pos2(center.x - w * 1.1, center.y + w * 1.1),
                pos2(center.x + w * 1.1, center.y - w * 1.1),
            ],
            Stroke::new(1.1, THEME.warn),
        );
    }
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

fn draw_gear(painter: &Painter, rect: Rect, hovered: bool, custom_icons: &CustomIcons) {
    if draw_custom_icon(painter, custom_icons, "gear", rect.shrink(1.0)) {
        return;
    }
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

/// Picks the wired or wireless glyph for the default-route interface.
fn draw_network_glyph(
    painter: &Painter,
    center: Pos2,
    radius: f32,
    iface: &str,
    custom_icons: &CustomIcons,
) {
    if let Some(texture) = custom_icons.get("wifi") {
        draw_texture_fit(
            painter,
            texture,
            Rect::from_center_size(center, vec2(radius * 2.4, radius * 2.4)),
        );
        return;
    }
    if iface.is_empty() {
        draw_ethernet(painter, center, radius, true);
    } else if crate::services::netmon::iface_is_wireless(iface) {
        draw_wifi(painter, center, radius);
    } else {
        draw_ethernet(painter, center, radius, false);
    }
}

/// RJ45 port glyph used when the default route runs over an Ethernet NIC.
fn draw_ethernet(painter: &Painter, center: Pos2, radius: f32, offline: bool) {
    let line = if offline {
        THEME.muted
    } else {
        THEME.accent_dim
    };
    let hot = if offline { THEME.muted } else { THEME.accent };
    let port = Rect::from_center_size(
        center + vec2(0.0, -radius * 0.2),
        vec2(radius * 1.5, radius * 1.05),
    );
    painter.rect_stroke(port, 1.5, Stroke::new(1.0, line), StrokeKind::Inside);
    let pin_top = port.min.y + port.height() * 0.26;
    let pin_bottom = port.min.y + port.height() * 0.66;
    for offset in [-0.28f32, 0.0, 0.28] {
        let x = port.center().x + offset * port.width();
        painter.line_segment(
            [pos2(x, pin_top), pos2(x, pin_bottom)],
            Stroke::new(1.0, hot),
        );
    }
    // Latch tab and cable stub below the port.
    let tab = Rect::from_center_size(
        pos2(port.center().x, port.max.y + radius * 0.2),
        vec2(radius * 0.62, radius * 0.28),
    );
    painter.rect_filled(tab, 0.6, hot);
    painter.line_segment(
        [
            pos2(port.center().x, tab.max.y),
            pos2(port.center().x, center.y + radius * 0.92),
        ],
        Stroke::new(1.0, line),
    );
    if offline {
        painter.line_segment(
            [
                center + vec2(-radius * 0.85, radius * 0.8),
                center + vec2(radius * 0.85, -radius * 0.85),
            ],
            Stroke::new(1.0, THEME.muted),
        );
    }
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

/// Speaker glyph reflecting the real output volume/mute state.
fn draw_volume_state(
    painter: &Painter,
    center: Pos2,
    radius: f32,
    volume: u8,
    muted: bool,
    available: bool,
    custom_icons: &CustomIcons,
) {
    if let Some(texture) = custom_icons
        .get(if muted { "volume_muted" } else { "volume" })
        .or_else(|| custom_icons.get("volume"))
    {
        draw_texture_fit(
            painter,
            texture,
            Rect::from_center_size(center, vec2(radius * 2.4, radius * 2.4)),
        );
        return;
    }
    let color = if !available || muted {
        THEME.muted
    } else {
        THEME.accent_dim
    };
    painter.add(Shape::convex_polygon(
        vec![
            center + vec2(-radius, -2.0),
            center + vec2(-radius + 3.0, -2.0),
            center + vec2(-1.0, -radius * 0.7),
            center + vec2(-1.0, radius * 0.7),
            center + vec2(-radius + 3.0, 2.0),
            center + vec2(-radius, 2.0),
        ],
        color,
        Stroke::NONE,
    ));
    if !available {
        painter.line_segment(
            [
                center + vec2(-radius * 0.5, -radius * 0.8),
                center + vec2(radius * 0.9, radius * 0.8),
            ],
            Stroke::new(1.0, THEME.muted),
        );
        return;
    }
    if muted {
        let cross = radius * 0.55;
        let origin = center + vec2(radius * 0.25, 0.0);
        painter.line_segment(
            [origin + vec2(-cross, -cross), origin + vec2(cross, cross)],
            Stroke::new(1.3, THEME.warn),
        );
        painter.line_segment(
            [origin + vec2(cross, -cross), origin + vec2(-cross, cross)],
            Stroke::new(1.3, THEME.warn),
        );
        return;
    }
    let arcs = match volume {
        0 => 0,
        1..=40 => 1,
        _ => 2,
    };
    for step in 1..=arcs {
        let mut prev = None;
        for index in 0..=8 {
            let angle = -0.85 + index as f32 / 8.0 * 1.7;
            let point = center
                + vec2(
                    angle.cos() * radius * (0.35 + step as f32 * 0.45),
                    angle.sin() * radius * (0.35 + step as f32 * 0.45),
                );
            if let Some(last) = prev {
                painter.line_segment([last, point], Stroke::new(1.0, THEME.accent));
            }
            prev = Some(point);
        }
    }
}

/// Battery glyph filled to the real charge level, coloured by urgency.
fn draw_battery_state(
    painter: &Painter,
    center: Pos2,
    radius: f32,
    battery: Option<&Battery>,
    on_ac: bool,
    custom_icons: &CustomIcons,
) {
    let preview_charging = battery.is_some_and(|battery| battery.charging());
    if let Some(texture) = custom_icons
        .get(if preview_charging {
            "battery_charging"
        } else {
            "battery"
        })
        .or_else(|| custom_icons.get("battery"))
    {
        draw_texture_fit(
            painter,
            texture,
            Rect::from_center_size(center, vec2(radius * 2.4, radius * 2.4)),
        );
        return;
    }
    let body = Rect::from_center_size(center + vec2(-1.0, 0.0), vec2(radius * 1.6, radius));
    let (color, fill, charging) = match battery {
        Some(battery) => {
            let color = if battery.percent <= 15 {
                THEME.danger
            } else if battery.percent <= 30 {
                THEME.warn
            } else {
                THEME.accent
            };
            (color, battery.percent as f32 / 100.0, battery.charging())
        }
        None => (THEME.muted, if on_ac { 0.85 } else { 0.0 }, false),
    };
    painter.rect_stroke(
        body,
        1.0,
        Stroke::new(1.0, color.linear_multiply(0.8)),
        egui::StrokeKind::Inside,
    );
    let inner = Rect::from_min_size(body.min + vec2(1.0, 1.0), body.size() - vec2(2.0, 2.0));
    if fill > 0.0 {
        painter.rect_filled(
            Rect::from_min_size(
                inner.min,
                vec2(inner.width() * fill.clamp(0.0, 1.0), inner.height()),
            ),
            0.0,
            color,
        );
    }
    painter.rect_filled(
        Rect::from_min_size(pos2(body.max.x, body.center().y - 2.0), vec2(1.5, 4.0)),
        0.0,
        color.linear_multiply(0.8),
    );
    if charging {
        let bolt = vec![
            center + vec2(0.8, -radius * 0.34),
            center + vec2(-0.8, 0.2),
            center + vec2(0.4, 0.2),
            center + vec2(-0.5, radius * 0.42),
        ];
        painter.add(Shape::line(bolt, Stroke::new(1.1, Color32::BLACK)));
    }
}

/// Power symbol: an open circle with a stem, like a hardware power button.
fn draw_power_glyph(painter: &Painter, rect: Rect, hovered: bool, custom_icons: &CustomIcons) {
    if draw_custom_icon(painter, custom_icons, "power", rect.shrink(1.0)) {
        return;
    }
    let color = if hovered {
        THEME.accent
    } else {
        THEME.accent_dim
    };
    let center = rect.center() + vec2(0.0, 0.5);
    let radius = rect.width().min(rect.height()) * 0.27;
    let stroke = Stroke::new(1.6, color);
    // Standard power symbol (IEC 5009): a ring open at the top with a
    // vertical stem passing through the gap. Angle 0 maps to 12 o'clock.
    let gap = 0.62;
    let segments = 40;
    let mut arc = Vec::with_capacity(segments + 1);
    for step in 0..=segments {
        let angle = gap + step as f32 / segments as f32 * (std::f32::consts::TAU - gap * 2.0);
        arc.push(center + vec2(angle.sin(), -angle.cos()) * radius);
    }
    // Round caps at both ends of the arc.
    if let (Some(first), Some(last)) = (arc.first().copied(), arc.last().copied()) {
        painter.circle_filled(first, 0.8, color);
        painter.circle_filled(last, 0.8, color);
    }
    painter.add(Shape::line(arc, stroke));
    let stem_top = center.y - radius - radius * 0.32;
    let stem_bottom = center.y - radius * 0.28;
    painter.line_segment(
        [pos2(center.x, stem_top), pos2(center.x, stem_bottom)],
        Stroke::new(1.6, color),
    );
    painter.circle_filled(pos2(center.x, stem_top), 0.8, color);
}

/// Small green window controls: minus, box, cross.
fn draw_win_glyph(
    painter: &Painter,
    rect: Rect,
    kind: WinButton,
    hovered: bool,
    custom_icons: &CustomIcons,
) {
    if hovered {
        painter.rect_filled(rect, 2.0, Color32::from_rgba_unmultiplied(47, 163, 107, 34));
    }
    let slot = match kind {
        WinButton::Minimize => "win_min",
        WinButton::Maximize => "win_max",
        WinButton::Close => "win_close",
    };
    if draw_custom_icon(painter, custom_icons, slot, rect.shrink(1.0)) {
        return;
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

/// Full logical screen rectangle for the current interface scale.
fn screen_bounds((width, height): (f32, f32)) -> Rect {
    Rect::from_min_size(Pos2::ZERO, vec2(width, height))
}

/// Usable window area: everything below the top bar and inside status bars.
fn window_work_area((width, height): (f32, f32), settings: &Settings) -> Rect {
    let edges = settings.bar_edges();
    let bar = STATUS_BAR_HEIGHT + STATUS_BAR_MARGIN;
    let top = TOP_BAR_HEIGHT
        + if edges.contains(&BarEdge::Top) {
            bar
        } else {
            0.0
        };
    let bottom = if edges.contains(&BarEdge::Bottom) {
        bar
    } else {
        0.0
    };
    let left = if edges.contains(&BarEdge::Left) {
        bar
    } else {
        0.0
    };
    let right = if edges.contains(&BarEdge::Right) {
        bar
    } else {
        0.0
    };
    Rect::from_min_max(
        pos2(left, top),
        pos2(
            (width - right).max(left + 200.0).min(width),
            (height - bottom).max(top + 150.0).min(height),
        ),
    )
}

/// Edge/corner under the pointer during a window drag.
fn snap_zone(cursor: Pos2, screen: Rect) -> Option<SnapZone> {
    const EDGE: f32 = 12.0;
    if screen.width() <= 0.0 || screen.height() <= 0.0 {
        return None;
    }
    let left = cursor.x <= screen.min.x + EDGE;
    let right = cursor.x >= screen.max.x - EDGE;
    let top = cursor.y <= screen.min.y + EDGE;
    match (left, right, top) {
        (true, _, true) => Some(SnapZone::TopLeft),
        (_, true, true) => Some(SnapZone::TopRight),
        (true, false, false) => Some(SnapZone::Left),
        (false, true, false) => Some(SnapZone::Right),
        (false, false, true) => Some(SnapZone::Top),
        _ => None,
    }
}

/// Target rectangle for a snap zone (also used by the drag preview).
fn snap_rect(screen: Rect, zone: SnapZone) -> Rect {
    let width = screen.width();
    let height = screen.height();
    let (x, y, w, h) = match zone {
        SnapZone::Left => (0.0, 0.0, width * 0.5, height),
        SnapZone::Right => (width * 0.5, 0.0, width * 0.5, height),
        SnapZone::Top => (0.0, 0.0, width, height),
        SnapZone::TopLeft => (0.0, 0.0, width * 0.5, height * 0.5),
        SnapZone::TopRight => (width * 0.5, 0.0, width * 0.5, height * 0.5),
    };
    Rect::from_min_size(screen.min + vec2(x, y), vec2(w, h))
}

/// Returns `(pos, size, maximized)` to apply when snapping a window.
fn snap_geometry(screen: Rect, zone: SnapZone) -> (Option<Pos2>, Option<egui::Vec2>, bool) {
    if zone == SnapZone::Top {
        return (None, None, true);
    }
    let target = snap_rect(screen, zone);
    (Some(target.min), Some(target.size()), false)
}

/// Current local date as `(year, month, day, weekday)` with Sunday = 0.
fn today_parts() -> (i32, u32, u32, u32) {
    unsafe {
        let now = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&now, &mut tm);
        (
            tm.tm_year + 1900,
            (tm.tm_mon + 1) as u32,
            tm.tm_mday as u32,
            tm.tm_wday.max(0) as u32,
        )
    }
}

fn current_year_month() -> (i32, u32) {
    let (year, month, _, _) = today_parts();
    (year, month)
}

fn days_in_month(year: i32, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 {
                29
            } else {
                28
            }
        }
        _ => 30,
    }
}

/// Weekday of the first day of a month, Sunday = 0 (Zeller/Sakamoto).
fn weekday_of(year: i32, month: u32, day: u32) -> u32 {
    const TABLE: [i32; 12] = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
    let mut y = year;
    if month < 3 {
        y -= 1;
    }
    let w = (y + y / 4 - y / 100 + y / 400 + TABLE[(month - 1) as usize] + day as i32) % 7;
    w.rem_euclid(7) as u32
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
        "输入" => tr("输入", "INPUT"),
        "外观" => tr("外观", "APPEARANCE"),
        _ => tr("图标", "ICONS"),
    }
}

fn settings_tab_desc(tab: usize) -> &'static str {
    match tab {
        0 => tr(
            "界面渲染、帧率与窗口特效",
            "Rendering, frame rate and window effects",
        ),
        1 => tr(
            "状态栏布局、光标、地球仪与固定应用",
            "Status bar layout, cursor, globe and pinned apps",
        ),
        2 => tr(
            "锁屏、终端、音效与系统控制",
            "Lock screen, terminal, sound and system controls",
        ),
        3 => tr(
            "指针速度、触控板与键盘输入",
            "Pointer speed, touchpad and keyboard input",
        ),
        4 => tr(
            "强调色、壁纸、光标与界面缩放",
            "Accent colour, wallpaper, cursor and UI scale",
        ),
        _ => tr(
            "自定义状态栏、顶栏、应用栏与窗口按钮图标",
            "Custom icons for bars, dock and window controls",
        ),
    }
}

/// Draws the title and one-line description at the top of a settings tab.
fn draw_settings_heading(painter: &Painter, content: Rect, tab: usize) {
    let name = SETTINGS_TABS.get(tab).copied().unwrap_or("性能");
    painter.text(
        pos2(content.min.x, content.min.y + 8.0),
        Align2::LEFT_CENTER,
        settings_tab_name(name),
        FontId::proportional(18.0),
        THEME.text,
    );
    painter.text(
        pos2(content.min.x, content.min.y + 32.0),
        Align2::LEFT_CENTER,
        settings_tab_desc(tab),
        FontId::proportional(11.5),
        THEME.muted,
    );
    painter.line_segment(
        [
            pos2(content.min.x, content.min.y + 48.0),
            pos2(content.max.x, content.min.y + 48.0),
        ],
        Stroke::new(1.0, THEME.line),
    );
}

/// Simple geometric icons for the settings categories.
fn draw_settings_tab_icon(painter: &Painter, index: usize, center: Pos2, color: Color32) {
    let stroke = Stroke::new(1.6, color);
    match index {
        0 => {
            // Performance: bar chart.
            for (offset, height) in [(-6.0, 7.0), (0.0, 12.0), (6.0, 9.0)] {
                let bottom = center.y + 6.0;
                painter.rect_filled(
                    Rect::from_min_size(
                        pos2(center.x + offset - 1.5, bottom - height),
                        vec2(3.0, height),
                    ),
                    1.0,
                    color,
                );
            }
        }
        1 => {
            // Interface: monitor.
            let screen = Rect::from_center_size(pos2(center.x, center.y - 1.5), vec2(16.0, 11.0));
            painter.rect_stroke(screen, 2.0, stroke, StrokeKind::Inside);
            painter.line_segment(
                [pos2(center.x, screen.max.y), pos2(center.x, center.y + 6.0)],
                stroke,
            );
            painter.line_segment(
                [
                    pos2(center.x - 4.5, center.y + 6.0),
                    pos2(center.x + 4.5, center.y + 6.0),
                ],
                stroke,
            );
        }
        2 => {
            // Session: power symbol.
            painter.circle_stroke(pos2(center.x, center.y + 1.0), 6.5, stroke);
            painter.line_segment(
                [pos2(center.x, center.y - 7.0), pos2(center.x, center.y)],
                stroke,
            );
        }
        3 => {
            // Input: mouse.
            let body = Rect::from_center_size(center, vec2(11.0, 16.0));
            painter.rect_stroke(body, 5.5, stroke, StrokeKind::Inside);
            painter.line_segment(
                [pos2(center.x, center.y - 4.0), pos2(center.x, center.y)],
                stroke,
            );
        }
        4 => {
            // Appearance: palette dots.
            painter.circle_stroke(center, 7.0, stroke);
            painter.circle_filled(pos2(center.x - 2.5, center.y - 2.0), 1.5, color);
            painter.circle_filled(pos2(center.x + 2.5, center.y - 1.0), 1.5, color);
            painter.circle_filled(pos2(center.x, center.y + 2.5), 1.5, color);
        }
        _ => {
            // Icons: four tiles.
            for (dx, dy) in [(-5.0, -5.0), (1.5, -5.0), (-5.0, 1.5), (1.5, 1.5)] {
                painter.rect_filled(
                    Rect::from_min_size(pos2(center.x + dx, center.y + dy), vec2(4.5, 4.5)),
                    1.5,
                    color,
                );
            }
        }
    }
}

fn setting_row_rect(inner: Rect, row: usize) -> Rect {
    Rect::from_min_size(
        pos2(inner.min.x, inner.min.y + row as f32 * SETTING_ROW_STRIDE),
        vec2(inner.width(), SETTING_ROW_HEIGHT),
    )
}

fn is_toggle_option(label: &str) -> bool {
    matches!(label, "开" | "关" | "ON" | "OFF")
}

/// Short explanation shown under a setting label.
fn setting_hint(label: &str) -> &'static str {
    match label {
        "帧率上限" | "FPS LIMIT" => tr(
            "动画与界面的最高刷新率，越高越流畅但更耗 CPU",
            "Maximum refresh rate; smoother but uses more CPU",
        ),
        "空闲帧率" | "IDLE FPS" => tr(
            "无操作时降低刷新率以节省资源",
            "Lower refresh rate while idle to save resources",
        ),
        "窗口特效" | "WINDOW EFFECTS" => tr(
            "圆角、投影与窗口开启动画",
            "Rounded corners, shadows and window open animations",
        ),
        "光标动态" | "CURSOR MOTION" => tr(
            "位图光标随状态播放帧动画",
            "Animate bitmap cursor frames with state",
        ),
        "状态栏" | "STATUS BARS" => tr(
            "可同时在多个屏幕边缘显示状态栏",
            "Show status bars on multiple screen edges",
        ),
        "光标大小" | "CURSOR SIZE" => {
            tr("鼠标指针的缩放尺寸", "Scaling size of the mouse pointer")
        }
        "地球仪位置" | "GLOBE LOCATION" => tr(
            "在地球仪上显示或隐藏本地大致位置标记与连线",
            "Show or hide the approximate local position marker and links on the globe",
        ),
        "启动时锁定" | "LOCK ON STARTUP" => tr(
            "进入桌面时先显示锁屏界面",
            "Show the lock screen when the session starts",
        ),
        "终端应用" | "CONSOLE APPS" => tr(
            "命令行程序在桌面内置终端或外部终端中运行",
            "Run console applications in the built-in or an external terminal",
        ),
        "终端背景" | "TERM BACKGROUND" => tr(
            "内置终端窗口的背景样式",
            "Background style of the built-in terminal",
        ),
        "音效风格" | "SOUND STYLE" => tr(
            "界面操作的提示音音色",
            "Timbre of interface feedback sounds",
        ),
        "自动锁屏" | "AUTO LOCK" => tr(
            "无操作达到设定时间后自动锁定",
            "Lock the session after a period of inactivity",
        ),
        "指针速度" | "POINTER SPEED" => tr(
            "同时作用于鼠标与触控板的移动速度",
            "Movement speed for both mouse and touchpad",
        ),
        "触控板滚动" | "TOUCHPAD SCROLL" => tr(
            "双指上下滑动滚动页面",
            "Scroll pages with two-finger swipes",
        ),
        "自然滚动" | "NATURAL SCROLL" => tr(
            "内容跟随手指方向滚动",
            "Content follows your finger movement",
        ),
        "轻点点击" | "TAP TO CLICK" => {
            tr("轻点触控板触发单击", "Tap the touchpad once to click")
        }
        "虚拟键盘" | "KEYBOARD" => tr(
            "在屏幕上显示虚拟键盘",
            "Show the on-screen virtual keyboard",
        ),
        "光标样式" | "CURSOR STYLE" => tr(
            "指针的配色与填充风格",
            "Colour and fill style of the cursor",
        ),
        "按键动效" | "KEY EFFECT" => tr(
            "按键时的高亮反馈动画",
            "Highlight animation when keys are pressed",
        ),
        "音效" | "SOUND" => tr("操作与提示音效开关", "Enable interface and feedback sounds"),
        "界面缩放" | "UI SCALE" => tr(
            "自动按 1280×800 等比缩放，或固定比例",
            "Scale uniformly from 1280×800 or use a fixed scale",
        ),
        _ => "",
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calendar_math() {
        // 2026-12-01 is a Tuesday (Sunday = 0).
        assert_eq!(weekday_of(2026, 12, 1), 2);
        assert_eq!(days_in_month(2026, 12), 31);
        assert_eq!(days_in_month(2024, 2), 29);
        assert_eq!(days_in_month(2026, 2), 28);
        assert_eq!(days_in_month(2100, 2), 28);
        assert_eq!(days_in_month(2000, 2), 29);
    }

    #[test]
    fn snap_zones() {
        let screen = Rect::from_min_size(Pos2::ZERO, vec2(1280.0, 800.0));
        assert_eq!(snap_zone(pos2(4.0, 400.0), screen), Some(SnapZone::Left));
        assert_eq!(
            snap_zone(pos2(1276.0, 400.0), screen),
            Some(SnapZone::Right)
        );
        assert_eq!(snap_zone(pos2(600.0, 5.0), screen), Some(SnapZone::Top));
        assert_eq!(snap_zone(pos2(6.0, 8.0), screen), Some(SnapZone::TopLeft));
        assert_eq!(snap_zone(pos2(640.0, 400.0), screen), None);
    }

    #[test]
    fn snap_geometry_halves_and_quarters() {
        let work = Rect::from_min_max(pos2(0.0, 56.0), pos2(1280.0, 763.0));
        let left = snap_rect(work, SnapZone::Left);
        assert_eq!(left.min, pos2(0.0, 56.0));
        assert_eq!(left.width(), 640.0);
        assert_eq!(left.height(), 707.0);
        let top_right = snap_rect(work, SnapZone::TopRight);
        assert_eq!(top_right.min, pos2(640.0, 56.0));
        assert_eq!(top_right.width(), 640.0);
        assert_eq!(top_right.size().y, 353.5);
        let (_, _, maximized) = snap_geometry(work, SnapZone::Top);
        assert!(maximized);
        let (pos, size, maximized) = snap_geometry(work, SnapZone::Right);
        assert!(!maximized);
        assert_eq!(pos, Some(pos2(640.0, 56.0)));
        assert_eq!(size, Some(vec2(640.0, 707.0)));
    }

    #[test]
    fn work_area_reserves_chrome() {
        let settings = Settings::default();
        let work = window_work_area((1280.0, 800.0), &settings);
        assert_eq!(work.min.y, TOP_BAR_HEIGHT);
        assert_eq!(work.max.y, 800.0 - STATUS_BAR_HEIGHT - STATUS_BAR_MARGIN);
    }
}
