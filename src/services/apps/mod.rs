//! Desktop application discovery for the HUD launcher.
//!
//! Scans the XDG application directories, picks one app per role (files,
//! browser, terminal, editor, viewer) and resolves each icon through the
//! system icon themes, so the launcher adapts to the installed distribution.

use std::collections::{HashMap, HashSet};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;

pub struct AppEntry {
    pub name: String,
    pub category: &'static str,
    command: Vec<String>,
    pub icon: Option<PathBuf>,
}

fn category_label(categories: &str) -> &'static str {
    let categories = categories.to_ascii_lowercase();
    if categories.contains("network") || categories.contains("webbrowser") {
        "网络"
    } else if categories.contains("development") {
        "开发"
    } else if categories.contains("graphics")
        || categories.contains("audio")
        || categories.contains("video")
    {
        "影音"
    } else if categories.contains("office") {
        "办公"
    } else if categories.contains("system")
        || categories.contains("settings")
        || categories.contains("utility")
    {
        "系统"
    } else {
        "其他"
    }
}

#[repr(C)]
struct CapHeader {
    version: u32,
    pid: i32,
}

#[repr(C)]
struct CapData {
    effective: u32,
    permitted: u32,
    inheritable: u32,
}

impl AppEntry {
    pub fn launch(&self) {
        let Some((program, args)) = self.command.split_first() else {
            return;
        };
        let mut command = Command::new(program);
        command
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            // Xwayland is the display path this compositor supports today.
            // Force a dark GTK theme so client-drawn titlebars/frames match the
            // black HUD chrome instead of the default light-blue Adwaita one.
            .env("GDK_BACKEND", "x11")
            .env("MOZ_ENABLE_WAYLAND", "0")
            .env("QT_QPA_PLATFORM", "xcb")
            .env("GTK_THEME", "Adwaita:dark")
            .env("QT_STYLE_OVERRIDE", "Adwaita-Dark");
        let stderr = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open("/tmp/blackk-app.log")
            .ok();
        command.stderr(stderr.map(Stdio::from).unwrap_or_else(Stdio::null));
        // The HUD may carry CAP_SYS_TTY_CONFIG, and bwrap refuses to run with
        // unexpected capabilities. Drop every capability in the child.
        unsafe {
            command.pre_exec(|| {
                libc::prctl(libc::PR_CAP_AMBIENT_CLEAR_ALL, 0, 0, 0, 0);
                let mut header = CapHeader {
                    version: 0x2008_0522,
                    pid: 0,
                };
                let mut data = [
                    CapData {
                        effective: 0,
                        permitted: 0,
                        inheritable: 0,
                    },
                    CapData {
                        effective: 0,
                        permitted: 0,
                        inheritable: 0,
                    },
                ];
                libc::syscall(
                    libc::SYS_capset,
                    &mut header as *mut CapHeader,
                    data.as_mut_ptr(),
                );
                Ok(())
            });
        }
        match command.spawn() {
            Ok(mut child) => {
                // Reap the child so exited apps do not linger as zombies.
                std::thread::spawn(move || {
                    let _ = child.wait();
                });
            }
            Err(err) => eprintln!("[apps] failed to launch {program}: {err}"),
        }
    }
}

/// Prepares a child process launched from the HUD: detaches stdin/stdout and
/// drops inherited capabilities. Bubblewrap (used by GTK image loaders)
/// refuses to start when the parent process still carries capabilities.
pub fn prepare_child(command: &mut Command) {
    command.stdin(Stdio::null()).stdout(Stdio::null());
    // The HUD may carry CAP_SYS_TTY_CONFIG; make the child start with none.
    unsafe {
        command.pre_exec(|| {
            libc::prctl(libc::PR_CAP_AMBIENT_CLEAR_ALL, 0, 0, 0, 0);
            let mut header = CapHeader {
                version: 0x2008_0522,
                pid: 0,
            };
            let mut data = [
                CapData {
                    effective: 0,
                    permitted: 0,
                    inheritable: 0,
                },
                CapData {
                    effective: 0,
                    permitted: 0,
                    inheritable: 0,
                },
            ];
            libc::syscall(
                libc::SYS_capset,
                &mut header as *mut CapHeader,
                data.as_mut_ptr(),
            );
            Ok(())
        });
    }
}

/// Ensures launched desktop apps get a session bus (GTK/XFCE apps need one).
///
/// A private bus is used even when logind exported one: the bare DRM session
/// cannot always reach the systemd user bus, which leaves apps like Thunar
/// waiting forever before drawing their main window.
pub fn ensure_session_bus() {
    // This session has no portal backend, and dbus-activating
    // xdg-desktop-portal makes it spin at 100% CPU. Shadow its service file
    // with a no-op so GTK falls back to native dialogs instead.
    let mask_root = std::env::temp_dir().join("blackk-data");
    let service_dir = mask_root.join("dbus-1/services");
    let _ = std::fs::create_dir_all(&service_dir);
    let _ = std::fs::write(
        service_dir.join("org.freedesktop.portal.Desktop.service"),
        "[D-BUS Service]\nName=org.freedesktop.portal.Desktop\nExec=/bin/false\n",
    );
    let existing = std::env::var("XDG_DATA_DIRS")
        .unwrap_or_else(|_| "/usr/local/share:/usr/share".to_string());
    unsafe {
        std::env::set_var(
            "XDG_DATA_DIRS",
            format!("{}:{}", mask_root.display(), existing),
        );
    }

    let Ok(output) = Command::new("dbus-daemon")
        .args(["--session", "--fork", "--print-address=1"])
        .output()
    else {
        return;
    };
    let address = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if address.is_empty() {
        return;
    }
    unsafe {
        std::env::set_var("DBUS_SESSION_BUS_ADDRESS", address);
    }
}

struct Role {
    category: &'static str,
    preferred: &'static [&'static str],
}

const ROLES: [Role; 5] = [
    Role {
        category: "FileManager",
        preferred: &[
            "thunar",
            "org.gnome.Nautilus",
            "nautilus",
            "dolphin",
            "pcmanfm",
            "caja",
            "nemo",
        ],
    },
    Role {
        category: "WebBrowser",
        preferred: &[
            "firefox-esr",
            "firefox",
            "chromium",
            "google-chrome",
            "brave-browser",
        ],
    },
    Role {
        category: "TerminalEmulator",
        preferred: &[
            "qterminal",
            "xfce4-terminal",
            "gnome-terminal",
            "konsole",
            "xterm",
            "alacritty",
            "kitty",
        ],
    },
    Role {
        category: "TextEditor",
        preferred: &[
            "org.xfce.mousepad",
            "mousepad",
            "gedit",
            "kate",
            "pluma",
            "org.gnome.TextEditor",
        ],
    },
    Role {
        category: "Viewer",
        preferred: &[
            "atril",
            "org.gnome.eog",
            "eog",
            "org.gnome.Loupe",
            "gwenview",
        ],
    },
];

struct DesktopEntry {
    id: String,
    name: String,
    exec: String,
    icon: String,
    categories: String,
    hidden: bool,
    terminal: bool,
}

/// Returns one launchable app per role, in launcher order.
pub fn discover() -> Vec<AppEntry> {
    let entries = scan_desktop_entries();
    let mut apps = Vec::new();
    for role in ROLES {
        let mut best: Option<(usize, &DesktopEntry)> = None;
        for entry in &entries {
            if entry.hidden || entry.terminal {
                continue;
            }
            let preferred = role
                .preferred
                .iter()
                .position(|id| entry.id.eq_ignore_ascii_case(id));
            let in_category = entry
                .categories
                .split(';')
                .any(|category| category == role.category);
            if preferred.is_none() && !in_category {
                continue;
            }
            let rank = preferred.unwrap_or(100);
            if best.is_none_or(|(current, _)| rank < current) {
                best = Some((rank, entry));
            }
        }
        let Some((_, entry)) = best else {
            continue;
        };
        let command = exec_args(&entry.exec);
        if command.is_empty() {
            continue;
        }
        apps.push(AppEntry {
            name: entry.name.clone(),
            category: category_label(&entry.categories),
            command,
            icon: resolve_icon(&entry.icon),
        });
    }

    // Append other graphical applications so the launcher has enough entries
    // to scroll when a distribution ships many desktop files.
    let mut used: HashSet<String> = apps.iter().map(|app| app.name.to_lowercase()).collect();
    let mut programs: HashSet<String> = apps
        .iter()
        .filter_map(|app| app.command.first().cloned())
        .collect();
    let allowed = [
        "Utility",
        "System",
        "Graphics",
        "Office",
        "Development",
        "Network",
        "AudioVideo",
        "Settings",
    ];
    let mut extra = Vec::new();
    for entry in &entries {
        if entry.hidden || entry.terminal || entry.categories.is_empty() {
            continue;
        }
        let in_scope = entry
            .categories
            .split(';')
            .any(|category| allowed.contains(&category));
        if !in_scope {
            continue;
        }
        let command = exec_args(&entry.exec);
        let Some(program) = command.first() else {
            continue;
        };
        if entry.name.trim().is_empty()
            || used.contains(&entry.name.to_lowercase())
            || programs.contains(program)
        {
            continue;
        }
        used.insert(entry.name.to_lowercase());
        programs.insert(program.clone());
        extra.push(AppEntry {
            name: entry.name.clone(),
            category: category_label(&entry.categories),
            command,
            icon: resolve_icon(&entry.icon),
        });
        if apps.len() + extra.len() >= 18 {
            break;
        }
    }
    extra.sort_by_key(|a| a.name.to_lowercase());
    apps.extend(extra);
    apps
}

fn scan_desktop_entries() -> Vec<DesktopEntry> {
    let mut dirs = Vec::new();
    match std::env::var("XDG_DATA_HOME") {
        Ok(dir) if !dir.is_empty() => dirs.push(PathBuf::from(dir).join("applications")),
        _ => {
            if let Ok(home) = std::env::var("HOME") {
                dirs.push(PathBuf::from(home).join(".local/share/applications"));
            }
        }
    }
    dirs.push(PathBuf::from("/usr/local/share/applications"));
    dirs.push(PathBuf::from("/usr/share/applications"));

    let mut entries = Vec::new();
    for dir in dirs {
        let Ok(files) = std::fs::read_dir(&dir) else {
            continue;
        };
        for file in files.flatten() {
            let path = file.path();
            if path.extension().is_none_or(|ext| ext != "desktop") {
                continue;
            }
            let Some(id) = path
                .file_stem()
                .map(|stem| stem.to_string_lossy().into_owned())
            else {
                continue;
            };
            if let Some(entry) = parse_desktop(&path, id) {
                entries.push(entry);
            }
        }
    }
    entries
}

fn parse_desktop(path: &Path, id: String) -> Option<DesktopEntry> {
    let text = std::fs::read_to_string(path).ok()?;
    let mut in_entry = false;
    let mut name = None;
    let mut exec = None;
    let mut icon = None;
    let mut categories = String::new();
    let mut hidden = false;
    let mut terminal = false;

    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_entry = line == "[Desktop Entry]";
            continue;
        }
        if !in_entry {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        match key {
            "Name" => name = Some(value.to_string()),
            "Exec" => exec = Some(value.to_string()),
            "Icon" => icon = Some(value.to_string()),
            "Categories" => categories = value.to_string(),
            "NoDisplay" | "Hidden" if value.trim() == "true" => hidden = true,
            "Terminal" if value.trim() == "true" => terminal = true,
            _ => {}
        }
    }

    Some(DesktopEntry {
        id,
        name: name?,
        exec: exec?,
        icon: icon?,
        categories,
        hidden,
        terminal,
    })
}

/// Splits an Exec line into argv, dropping field codes such as `%U`.
fn exec_args(exec: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut current = String::new();
    let mut quote = None;
    for character in exec.chars() {
        match quote {
            Some(delimiter) if character == delimiter => quote = None,
            Some(_) => current.push(character),
            None => match character {
                '"' | '\'' => quote = Some(character),
                ' ' | '\t' => {
                    if !current.is_empty() {
                        args.push(std::mem::take(&mut current));
                    }
                }
                _ => current.push(character),
            },
        }
    }
    if !current.is_empty() {
        args.push(current);
    }
    args.retain(|arg| !(arg.len() == 2 && arg.starts_with('%')));
    args
}

fn resolve_icon(icon: &str) -> Option<PathBuf> {
    if icon.is_empty() {
        return None;
    }
    let path = Path::new(icon);
    if path.is_absolute() {
        return path.exists().then(|| path.to_path_buf());
    }
    let name = strip_extension(icon);
    icon_index().get(name).cloned()
}

fn strip_extension(icon: &str) -> &str {
    for extension in [".png", ".svg", ".svgz", ".xpm"] {
        if icon.len() > extension.len()
            && icon[icon.len() - extension.len()..].eq_ignore_ascii_case(extension)
        {
            return &icon[..icon.len() - extension.len()];
        }
    }
    icon
}

fn icon_index() -> &'static HashMap<String, PathBuf> {
    static INDEX: OnceLock<HashMap<String, PathBuf>> = OnceLock::new();
    INDEX.get_or_init(build_icon_index)
}

fn build_icon_index() -> HashMap<String, PathBuf> {
    let mut best: HashMap<String, (u32, PathBuf)> = HashMap::new();
    for root in icon_roots() {
        walk_icons(&root, 0, &mut best);
    }
    best.into_iter()
        .map(|(name, (_, path))| (name, path))
        .collect()
}

fn icon_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    match std::env::var("XDG_DATA_HOME") {
        Ok(dir) if !dir.is_empty() => roots.push(PathBuf::from(dir).join("icons")),
        _ => {
            if let Ok(home) = std::env::var("HOME") {
                roots.push(PathBuf::from(&home).join(".local/share/icons"));
                roots.push(PathBuf::from(home).join(".icons"));
            }
        }
    }
    roots.push(PathBuf::from("/usr/local/share/icons"));
    roots.push(PathBuf::from("/usr/share/icons"));
    roots.push(PathBuf::from("/usr/local/share/pixmaps"));
    roots.push(PathBuf::from("/usr/share/pixmaps"));
    roots
}

fn walk_icons(dir: &Path, depth: usize, best: &mut HashMap<String, (u32, PathBuf)>) {
    if depth > 4 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if file_type.is_dir() {
            walk_icons(&path, depth + 1, best);
            continue;
        }
        if path
            .extension()
            .is_none_or(|ext| !ext.eq_ignore_ascii_case("png"))
        {
            continue;
        }
        let Some(stem) = path
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
        else {
            continue;
        };
        let score = icon_score(&path);
        if best.get(&stem).is_none_or(|(current, _)| score < *current) {
            best.insert(stem, (score, path));
        }
    }
}

/// Lower is better: prefer hicolor and sizes close to 64x64.
fn icon_score(path: &Path) -> u32 {
    let mut size_penalty = 6;
    for component in path.components() {
        let name = component.as_os_str().to_string_lossy();
        let Some((width, height)) = name.split_once('x') else {
            continue;
        };
        let (Ok(width), Ok(height)) = (width.parse::<u32>(), height.parse::<u32>()) else {
            continue;
        };
        if width != height {
            continue;
        }
        size_penalty = match width {
            64 => 0,
            48 => 1,
            128 | 96 => 2,
            256 => 3,
            32 => 4,
            22 | 24 => 6,
            _ => 5,
        };
    }
    let theme_penalty = if path.to_string_lossy().contains("/hicolor/") {
        0
    } else {
        100
    };
    theme_penalty + size_penalty
}

/// Decodes a PNG icon into straight RGBA8.
pub fn load_icon(path: &Path) -> Option<(usize, usize, Vec<u8>)> {
    let file = std::fs::File::open(path).ok()?;
    let mut decoder = png::Decoder::new(file);
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().ok()?;
    let mut buffer = vec![0; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buffer).ok()?;
    let data = &buffer[..info.buffer_size()];
    let (width, height) = (info.width as usize, info.height as usize);

    let mut rgba = Vec::with_capacity(width * height * 4);
    match info.color_type {
        png::ColorType::Rgba => rgba.extend_from_slice(data),
        png::ColorType::Rgb => {
            for pixel in data.as_chunks::<3>().0 {
                rgba.extend_from_slice(&[pixel[0], pixel[1], pixel[2], 255]);
            }
        }
        png::ColorType::Grayscale => {
            for value in data {
                rgba.extend_from_slice(&[*value, *value, *value, 255]);
            }
        }
        png::ColorType::GrayscaleAlpha => {
            for pixel in data.as_chunks::<2>().0 {
                rgba.extend_from_slice(&[pixel[0], pixel[0], pixel[0], pixel[1]]);
            }
        }
        png::ColorType::Indexed => return None,
    }
    if rgba.len() != width * height * 4 {
        return None;
    }
    Some((width, height, rgba))
}
