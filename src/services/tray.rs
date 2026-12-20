//! StatusNotifierItem / AppIndicator tray host on the private session bus.
//!
//! Owns `org.kde.StatusNotifierWatcher` so GTK/AppIndicator apps (for example
//! PortalAutoLogin) can register their tray icons. The poller thread reads the
//! icon, title and DBusMenu of each registered item and hands snapshots to the
//! render thread; click/menu actions are sent back through a command channel.

use std::collections::HashMap;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use zbus::blocking::Connection;
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Structure, Type, Value};

const WATCHER_NAME: &str = "org.kde.StatusNotifierWatcher";
const WATCHER_PATH: &str = "/StatusNotifierWatcher";
const ITEM_IFACE: &str = "org.kde.StatusNotifierItem";
const MENU_IFACE: &str = "com.canonical.dbusmenu";
const PROPS_IFACE: &str = "org.freedesktop.DBus.Properties";
const DEFAULT_ITEM_PATH: &str = "/StatusNotifierItem";

#[derive(Clone, Debug)]
pub struct TrayIcon {
    pub width: usize,
    pub height: usize,
    /// Straight RGBA8, top-down.
    pub rgba: Vec<u8>,
}

#[derive(Clone, Debug)]
pub struct TrayItem {
    /// Stable identifier: bus name, optionally followed by the object path.
    pub key: String,
    pub title: String,
    pub status: String,
    pub item_is_menu: bool,
    pub has_activate: bool,
    pub menu_path: Option<String>,
    pub icon: Option<Arc<TrayIcon>>,
    pub icon_serial: u64,
}

#[derive(Clone, Debug)]
pub struct TrayMenuEntry {
    pub id: i32,
    pub label: String,
    pub enabled: bool,
    pub separator: bool,
    pub depth: usize,
}

#[derive(Clone, Debug)]
pub struct TrayMenu {
    pub owner: String,
    pub service: String,
    pub path: String,
    pub entries: Vec<TrayMenuEntry>,
}

#[derive(Clone)]
struct ItemRef {
    service: String,
    path: String,
    key: String,
}

struct Shared {
    registered: Arc<Mutex<Vec<ItemRef>>>,
    items: Mutex<Vec<TrayItem>>,
    menu: Mutex<Option<TrayMenu>>,
}

struct Watcher {
    registered: Arc<Mutex<Vec<ItemRef>>>,
}

#[zbus::interface(name = "org.kde.StatusNotifierWatcher")]
impl Watcher {
    fn register_status_notifier_item(
        &self,
        service: String,
        #[zbus(header)] header: zbus::message::Header<'_>,
    ) {
        let sender = header
            .sender()
            .map(|name| name.to_string())
            .unwrap_or_default();
        let (service, path) = if service.starts_with('/') {
            (sender, service)
        } else if let Some((name, path)) = service.split_once('/') {
            (name.to_string(), format!("/{path}"))
        } else {
            (service, String::from(DEFAULT_ITEM_PATH))
        };
        if service.is_empty() || !path.starts_with('/') {
            return;
        }
        let key = if path == DEFAULT_ITEM_PATH {
            service.clone()
        } else {
            format!("{service}{path}")
        };
        if let Ok(mut list) = self.registered.lock()
            && !list.iter().any(|item| item.key == key)
        {
            list.push(ItemRef { service, path, key });
        }
    }

    fn register_status_notifier_host(&self, _service: String) {}

    #[zbus(property)]
    fn registered_status_notifier_items(&self) -> Vec<String> {
        self.registered
            .lock()
            .map(|items| items.iter().map(|item| item.key.clone()).collect())
            .unwrap_or_default()
    }

    #[zbus(property)]
    fn is_status_notifier_host_registered(&self) -> bool {
        true
    }

    #[zbus(property)]
    fn protocol_version(&self) -> i32 {
        0
    }
}

enum Command {
    OpenMenu {
        key: String,
    },
    Activate {
        key: String,
        x: i32,
        y: i32,
        secondary: bool,
    },
    ContextMenu {
        key: String,
        x: i32,
        y: i32,
    },
    MenuEvent {
        service: String,
        path: String,
        id: i32,
        event: String,
    },
}

pub struct Tray {
    shared: Arc<Shared>,
    commands: Sender<Command>,
}

impl Tray {
    /// Starts the watcher and item poller threads.
    pub fn start() -> Self {
        let registered = Arc::new(Mutex::new(Vec::new()));
        let shared = Arc::new(Shared {
            registered: Arc::clone(&registered),
            items: Mutex::new(Vec::new()),
            menu: Mutex::new(None),
        });

        let watcher_registered = Arc::clone(&registered);
        let _ = thread::Builder::new()
            .name("tray-watcher".into())
            .spawn(move || {
                let watcher = Watcher {
                    registered: watcher_registered,
                };
                let result = zbus::blocking::connection::Builder::session()
                    .and_then(|builder| builder.name(WATCHER_NAME))
                    .and_then(|builder| builder.serve_at(WATCHER_PATH, watcher))
                    .and_then(|builder| builder.build());
                match result {
                    Ok(_connection) => {
                        println!("[tray] org.kde.StatusNotifierWatcher ready");
                        loop {
                            thread::sleep(Duration::from_secs(3600));
                        }
                    }
                    Err(err) => eprintln!("[tray] watcher unavailable: {err}"),
                }
            });

        let (tx, rx) = mpsc::channel();
        let poll_shared = Arc::clone(&shared);
        let _ = thread::Builder::new()
            .name("tray-poll".into())
            .spawn(move || poll_loop(poll_shared, rx));

        Self {
            shared,
            commands: tx,
        }
    }

    pub fn snapshot(&self) -> Vec<TrayItem> {
        self.shared
            .items
            .lock()
            .map(|items| items.clone())
            .unwrap_or_default()
    }

    pub fn menu(&self) -> Option<TrayMenu> {
        self.shared.menu.lock().ok().and_then(|menu| menu.clone())
    }

    pub fn clear_menu(&self) {
        if let Ok(mut menu) = self.shared.menu.lock() {
            *menu = None;
        }
    }

    pub fn open_menu(&self, key: &str) {
        let _ = self.commands.send(Command::OpenMenu {
            key: key.to_string(),
        });
    }

    pub fn activate(&self, key: &str, x: i32, y: i32) {
        let _ = self.commands.send(Command::Activate {
            key: key.to_string(),
            x,
            y,
            secondary: false,
        });
    }

    pub fn context_menu(&self, key: &str, x: i32, y: i32) {
        let _ = self.commands.send(Command::ContextMenu {
            key: key.to_string(),
            x,
            y,
        });
    }

    pub fn menu_event(&self, service: &str, path: &str, id: i32, event: &str) {
        let _ = self.commands.send(Command::MenuEvent {
            service: service.to_string(),
            path: path.to_string(),
            id,
            event: event.to_string(),
        });
    }
}

#[derive(Default)]
struct LiveItem {
    menu_path: Option<String>,
}

fn poll_loop(shared: Arc<Shared>, rx: Receiver<Command>) {
    let connection = match Connection::session() {
        Ok(connection) => connection,
        Err(err) => {
            eprintln!("[tray] session bus unavailable: {err}");
            return;
        }
    };
    let mut live: HashMap<String, ItemRef> = HashMap::new();
    let mut live_info: HashMap<String, LiveItem> = HashMap::new();
    let mut failures: HashMap<String, u32> = HashMap::new();
    let mut icon_sigs: HashMap<String, String> = HashMap::new();
    let mut icon_cache: HashMap<String, (Option<Arc<TrayIcon>>, u64)> = HashMap::new();
    let mut activate_cache: HashMap<String, bool> = HashMap::new();
    let mut icon_serial: u64 = 1;
    let mut last_poll: Option<Instant> = None;

    loop {
        // Drain UI commands promptly without waiting for the next poll tick.
        match rx.recv_timeout(Duration::from_millis(150)) {
            Ok(command) => {
                handle_command(&connection, &shared, &live, &live_info, command);
                continue;
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
        }

        if last_poll.is_some_and(|at| at.elapsed() < Duration::from_millis(900)) {
            continue;
        }
        last_poll = Some(Instant::now());

        let refs = shared
            .registered
            .lock()
            .map(|items| items.clone())
            .unwrap_or_default();
        let mut next_items = Vec::new();
        let mut next_live = HashMap::new();
        let mut next_info = HashMap::new();
        let mut next_sigs = HashMap::new();
        let mut next_cache = HashMap::new();
        let mut dropped = Vec::new();

        for item_ref in &refs {
            match query_item(&connection, item_ref) {
                Some(raw) => {
                    failures.remove(&item_ref.key);
                    let sig = format!(
                        "{}|{}|{}",
                        raw.icon_name, raw.attention_icon, raw.pixmap_sig
                    );
                    let (icon, serial, this_sig) = if icon_sigs.get(&item_ref.key) == Some(&sig) {
                        let (icon, serial) = icon_cache
                            .get(&item_ref.key)
                            .cloned()
                            .unwrap_or((None, icon_serial));
                        (icon, serial, sig)
                    } else {
                        let serial = icon_serial;
                        icon_serial += 1;
                        let icon = decode_icon(&raw).map(Arc::new);
                        (icon, serial, sig)
                    };
                    next_sigs.insert(item_ref.key.clone(), this_sig);
                    next_cache.insert(item_ref.key.clone(), (icon.clone(), serial));
                    let has_activate = *activate_cache
                        .entry(item_ref.key.clone())
                        .or_insert_with(|| item_has_activate(&connection, item_ref));
                    next_items.push(TrayItem {
                        key: item_ref.key.clone(),
                        title: raw.title,
                        status: raw.status,
                        item_is_menu: raw.item_is_menu,
                        has_activate,
                        menu_path: raw.menu_path.clone(),
                        icon,
                        icon_serial: serial,
                    });
                    next_live.insert(item_ref.key.clone(), item_ref.clone());
                    next_info.insert(
                        item_ref.key.clone(),
                        LiveItem {
                            menu_path: raw.menu_path,
                        },
                    );
                }
                None => {
                    let count = failures.entry(item_ref.key.clone()).or_default();
                    *count += 1;
                    if *count < 3 {
                        if let Some(previous) = shared.items.lock().ok().and_then(|items| {
                            items.iter().find(|item| item.key == item_ref.key).cloned()
                        }) {
                            let sig = icon_sigs.get(&item_ref.key).cloned().unwrap_or_default();
                            let entry = icon_cache
                                .get(&item_ref.key)
                                .cloned()
                                .unwrap_or((previous.icon.clone(), previous.icon_serial));
                            next_sigs.insert(item_ref.key.clone(), sig);
                            next_cache.insert(item_ref.key.clone(), entry);
                            next_items.push(previous);
                            next_live.insert(item_ref.key.clone(), item_ref.clone());
                        }
                    } else {
                        dropped.push(item_ref.key.clone());
                    }
                }
            }
        }

        icon_sigs = next_sigs;
        icon_cache = next_cache;
        live = next_live;
        live_info = next_info;
        if let Ok(mut items) = shared.items.lock() {
            *items = next_items;
        }
        if !dropped.is_empty()
            && let Ok(mut registered) = shared.registered.lock()
        {
            registered.retain(|item| !dropped.contains(&item.key));
        }
    }
}

fn handle_command(
    connection: &Connection,
    shared: &Arc<Shared>,
    live: &HashMap<String, ItemRef>,
    live_info: &HashMap<String, LiveItem>,
    command: Command,
) {
    match command {
        Command::OpenMenu { key } => {
            let Some(item) = live.get(&key) else {
                return;
            };
            let Some(menu_path) = live_info
                .get(&key)
                .and_then(|info| info.menu_path.as_deref())
            else {
                return;
            };
            if let Some(menu) = fetch_menu(connection, &item.service, menu_path, &key)
                && let Ok(mut slot) = shared.menu.lock()
            {
                *slot = Some(menu);
            }
        }
        Command::Activate {
            key,
            x,
            y,
            secondary,
        } => {
            let Some(item) = live.get(&key) else {
                return;
            };
            let method = if secondary {
                "SecondaryActivate"
            } else {
                "Activate"
            };
            let _ = connection.call_method(
                Some(item.service.as_str()),
                item.path.as_str(),
                Some(ITEM_IFACE),
                method,
                &(x, y),
            );
        }
        Command::ContextMenu { key, x, y } => {
            let Some(item) = live.get(&key) else {
                return;
            };
            let _ = connection.call_method(
                Some(item.service.as_str()),
                item.path.as_str(),
                Some(ITEM_IFACE),
                "ContextMenu",
                &(x, y),
            );
        }
        Command::MenuEvent {
            service,
            path,
            id,
            event,
        } => {
            let data = Value::from(0i32);
            let _ = connection.call_method(
                Some(service.as_str()),
                path.as_str(),
                Some(MENU_IFACE),
                "Event",
                &(id, event.as_str(), data, 0u32),
            );
        }
    }
}

struct RawItem {
    title: String,
    status: String,
    item_is_menu: bool,
    menu_path: Option<String>,
    icon_name: String,
    attention_icon: String,
    pixmap_sig: String,
    pixmaps: Vec<(i32, i32, Vec<u8>)>,
    attention_pixmaps: Vec<(i32, i32, Vec<u8>)>,
    needs_attention: bool,
}

fn query_item(connection: &Connection, item_ref: &ItemRef) -> Option<RawItem> {
    let reply = connection
        .call_method(
            Some(item_ref.service.as_str()),
            item_ref.path.as_str(),
            Some(PROPS_IFACE),
            "GetAll",
            &(ITEM_IFACE,),
        )
        .ok()?;
    let body = reply.body();
    let props: HashMap<String, OwnedValue> = body.deserialize().ok()?;

    let title = string_prop(&props, "Title")
        .or_else(|| string_prop(&props, "Id"))
        .unwrap_or_default();
    let status = string_prop(&props, "Status").unwrap_or_else(|| String::from("Active"));
    let needs_attention = status == "NeedsAttention";
    let item_is_menu = bool_prop(&props, "ItemIsMenu").unwrap_or(false);
    let menu_path = props
        .get("Menu")
        .and_then(|value| OwnedObjectPath::try_from(value.clone()).ok())
        .map(|path| path.to_string())
        .filter(|path| !path.is_empty() && path != "/");
    let icon_name = string_prop(&props, "IconName").unwrap_or_default();
    let attention_icon = string_prop(&props, "AttentionIconName").unwrap_or_default();
    let pixmaps = pixmap_prop(&props, "IconPixmap");
    let attention_pixmaps = pixmap_prop(&props, "AttentionIconPixmap");
    let pixmap_sig = format!(
        "{}:{}",
        pixmaps
            .iter()
            .map(|(w, h, data)| format!("{w}x{h}:{}", data.len()))
            .collect::<Vec<_>>()
            .join(","),
        attention_pixmaps
            .iter()
            .map(|(w, h, data)| format!("{w}x{h}:{}", data.len()))
            .collect::<Vec<_>>()
            .join(",")
    );

    Some(RawItem {
        title,
        status,
        item_is_menu,
        menu_path,
        icon_name,
        attention_icon,
        pixmap_sig,
        pixmaps,
        attention_pixmaps,
        needs_attention,
    })
}

/// AppIndicator items only expose menus and have no `Activate` method.
fn item_has_activate(connection: &Connection, item_ref: &ItemRef) -> bool {
    let Ok(reply) = connection.call_method(
        Some(item_ref.service.as_str()),
        item_ref.path.as_str(),
        Some("org.freedesktop.DBus.Introspectable"),
        "Introspect",
        &(),
    ) else {
        return false;
    };
    let body = reply.body();
    let Ok(xml) = body.deserialize::<String>() else {
        return false;
    };
    xml.contains("name=\"Activate\"")
}

fn string_prop(props: &HashMap<String, OwnedValue>, key: &str) -> Option<String> {
    props
        .get(key)
        .and_then(|value| String::try_from(value.clone()).ok())
        .filter(|value| !value.is_empty())
}

fn bool_prop(props: &HashMap<String, OwnedValue>, key: &str) -> Option<bool> {
    props
        .get(key)
        .and_then(|value| bool::try_from(value.clone()).ok())
}

fn pixmap_prop(props: &HashMap<String, OwnedValue>, key: &str) -> Vec<(i32, i32, Vec<u8>)> {
    props
        .get(key)
        .and_then(|value| <Vec<(i32, i32, Vec<u8>)>>::try_from(value.clone()).ok())
        .unwrap_or_default()
}

fn decode_icon(raw: &RawItem) -> Option<TrayIcon> {
    let name = if raw.needs_attention && !raw.attention_icon.is_empty() {
        &raw.attention_icon
    } else {
        &raw.icon_name
    };
    if !name.is_empty()
        && let Some((width, height, rgba)) = crate::services::apps::load_icon_by_name(name)
        && width > 0
        && height > 0
    {
        return Some(TrayIcon {
            width,
            height,
            rgba,
        });
    }
    let pixmaps = if raw.needs_attention && !raw.attention_pixmaps.is_empty() {
        &raw.attention_pixmaps
    } else {
        &raw.pixmaps
    };
    let (width, height, data) = pixmaps
        .iter()
        .filter(|(width, height, data)| {
            *width > 0 && *height > 0 && data.len() >= *width as usize * *height as usize * 4
        })
        .min_by_key(|(width, height, _)| {
            let longest = (*width).max(*height);
            if longest >= 48 {
                longest
            } else {
                1000 + longest
            }
        })?;
    let width = *width as usize;
    let height = *height as usize;
    let mut rgba = Vec::with_capacity(width * height * 4);
    // IconPixmap is ARGB32 in network (big-endian) byte order.
    for pixel in data.as_chunks::<4>().0.iter().take(width * height) {
        rgba.extend_from_slice(&[pixel[1], pixel[2], pixel[3], pixel[0]]);
    }
    Some(TrayIcon {
        width,
        height,
        rgba,
    })
}

#[derive(serde::Deserialize, Type)]
struct RawLayout {
    id: i32,
    properties: HashMap<String, OwnedValue>,
    children: Vec<OwnedValue>,
}

fn fetch_menu(
    connection: &Connection,
    service: &str,
    menu_path: &str,
    owner: &str,
) -> Option<TrayMenu> {
    let _ = connection.call_method(
        Some(service),
        menu_path,
        Some(MENU_IFACE),
        "AboutToShow",
        &(0i32,),
    );
    let reply = connection
        .call_method(
            Some(service),
            menu_path,
            Some(MENU_IFACE),
            "GetLayout",
            &(0i32, -1i32, Vec::<String>::new()),
        )
        .ok()?;
    let body = reply.body();
    let (_revision, root): (u32, RawLayout) = body.deserialize().ok()?;
    let mut entries = Vec::new();
    for child in root.children {
        if let Some(layout) = layout_from_value(child) {
            collect_layout(layout, 0, &mut entries);
        }
    }
    Some(TrayMenu {
        owner: owner.to_string(),
        service: service.to_string(),
        path: menu_path.to_string(),
        entries,
    })
}

fn layout_from_value(value: OwnedValue) -> Option<RawLayout> {
    let structure = Structure::try_from(value).ok()?;
    let (id, properties, children) =
        <(i32, HashMap<String, OwnedValue>, Vec<OwnedValue>)>::try_from(structure).ok()?;
    Some(RawLayout {
        id,
        properties,
        children,
    })
}

fn collect_layout(layout: RawLayout, depth: usize, out: &mut Vec<TrayMenuEntry>) {
    let visible = bool_prop(&layout.properties, "visible").unwrap_or(true);
    if !visible {
        return;
    }
    let kind = string_prop(&layout.properties, "type").unwrap_or_default();
    let label = string_prop(&layout.properties, "label")
        .map(|label| label.replace('_', ""))
        .unwrap_or_default();
    if kind == "separator" {
        out.push(TrayMenuEntry {
            id: layout.id,
            label: String::new(),
            enabled: false,
            separator: true,
            depth,
        });
        return;
    }
    let enabled = bool_prop(&layout.properties, "enabled").unwrap_or(true);
    if layout.children.is_empty() {
        if !label.trim().is_empty() {
            out.push(TrayMenuEntry {
                id: layout.id,
                label,
                enabled,
                separator: false,
                depth,
            });
        }
        return;
    }
    if !label.trim().is_empty() {
        out.push(TrayMenuEntry {
            id: layout.id,
            label,
            enabled: false,
            separator: false,
            depth,
        });
    }
    for child in layout.children {
        if let Some(child_layout) = layout_from_value(child) {
            collect_layout(child_layout, depth + 1, out);
        }
    }
}
