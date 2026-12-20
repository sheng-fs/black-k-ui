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
    /// Menu group label taken from the desktop environment's own menu.
    pub category: String,
    /// Raw `Categories=` tokens of the desktop file.
    pub categories: Vec<String>,
    /// `Terminal=true` entries run inside the HUD terminal instead of a window.
    pub terminal: bool,
    command: Vec<String>,
    pub icon: Option<PathBuf>,
}

impl AppEntry {
    /// Shell command line for running this entry inside the built-in terminal.
    pub fn command_line(&self) -> String {
        self.command
            .iter()
            .map(|arg| shell_quote(arg))
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// Basename of the executable, used to match windows to applications.
    pub fn command_name(&self) -> Option<&str> {
        self.command
            .first()
            .and_then(|arg| Path::new(arg).file_name())
            .and_then(|name| name.to_str())
    }
}

/// Quotes one argv element so the shell reads it back verbatim.
fn shell_quote(arg: &str) -> String {
    let plain = !arg.is_empty()
        && arg
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_./:=@+^,".contains(c));
    if plain {
        return arg.to_string();
    }
    format!("'{}'", arg.replace('\'', "'\\''"))
}

/// One category shown in the start menu sidebar.
pub struct AppGroup {
    pub label: String,
    pub members: Vec<usize>,
}

/// XDG main categories used for applications the system menu does not group.
const STANDARD_GROUPS: [(&str, &str, &str); 11] = [
    ("Network", "网络", "Network"),
    ("Development", "开发", "Development"),
    ("Graphics", "图形", "Graphics"),
    ("AudioVideo", "影音", "Audio & Video"),
    ("Office", "办公", "Office"),
    ("Utility", "实用工具", "Utilities"),
    ("Settings", "设置", "Settings"),
    ("System", "系统", "System"),
    ("Education", "教育", "Education"),
    ("Game", "游戏", "Games"),
    ("Science", "科研", "Science"),
];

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
        match spawn_program(program, args) {
            Ok(mut child) => {
                // Reap the child so exited apps do not linger as zombies.
                std::thread::spawn(move || {
                    let _ = child.wait();
                });
            }
            Err(err) => eprintln!("[apps] failed to launch {program}: {err}"),
        }
    }

    /// argv of this entry, used to run it inside an external terminal.
    pub fn argv(&self) -> &[String] {
        &self.command
    }
}

/// Spawns a desktop application with the HUD's X11 environment.
fn spawn_program(program: &str, args: &[String]) -> std::io::Result<std::process::Child> {
    let mut command = Command::new(program);
    // Xwayland is the display path this compositor supports today.
    // Force a dark GTK theme so client-drawn titlebars/frames match the
    // black HUD chrome instead of the default light-blue Adwaita one.
    command
        .args(args)
        .env("GDK_BACKEND", "x11")
        .env("MOZ_ENABLE_WAYLAND", "0")
        .env("QT_QPA_PLATFORM", "xcb")
        .env("SAL_USE_VCLPLUGIN", "gtk3")
        .env("GTK_THEME", "Adwaita:dark")
        .env("QT_STYLE_OVERRIDE", "Adwaita-Dark")
        .env("XDG_CURRENT_DESKTOP", "BLACKK")
        .env("XDG_SESSION_DESKTOP", "blackk")
        .env("XDG_SESSION_TYPE", "x11")
        .env("XDG_SESSION_CLASS", "user")
        .env("DESKTOP_SESSION", "blackk")
        .env_remove("WAYLAND_DISPLAY");
    if std::env::var_os("XDG_DATA_DIRS").is_none() {
        command.env("XDG_DATA_DIRS", "/usr/local/share:/usr/share");
    }
    if std::env::var_os("XDG_CONFIG_DIRS").is_none() {
        command.env("XDG_CONFIG_DIRS", "/etc/xdg");
    }
    if let Some((uid, _, _)) = crate::services::auth::child_identity() {
        let runtime = format!("/run/user/{uid}");
        if Path::new(&runtime).is_dir() {
            command.env("XDG_RUNTIME_DIR", runtime);
        }
    }
    apply_child_identity(&mut command);
    prepare_child(&mut command);
    let stderr = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open("/tmp/blackk-app.log")
        .ok();
    command.stderr(stderr.map(Stdio::from).unwrap_or_else(Stdio::null));
    command.spawn()
}

/// Applies the signed-in account's environment for the HUD and every child
/// process it launches (locale, XDG session markers, input method variables).
pub fn configure_session_environment(user: &crate::services::auth::UserRecord) {
    unsafe {
        std::env::set_var("HOME", &user.home);
        std::env::set_var("USER", &user.name);
        std::env::set_var("LOGNAME", &user.name);
        std::env::set_var("SHELL", &user.shell);
        std::env::set_var("XDG_SESSION_TYPE", "x11");
        std::env::set_var("XDG_SESSION_CLASS", "user");
        std::env::set_var("XDG_CURRENT_DESKTOP", "BLACKK");
        std::env::set_var("XDG_SESSION_DESKTOP", "blackk");
        std::env::set_var("DESKTOP_SESSION", "blackk");
    }
    // Pull session-wide variables (locale, input method, proxy, etc.) from
    // /etc/environment when the service environment does not define them.
    if let Ok(text) = std::fs::read_to_string("/etc/environment") {
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let key = key.trim();
            let value = value.trim().trim_matches('"');
            let valid = !key.is_empty()
                && key
                    .chars()
                    .all(|ch| ch.is_ascii_alphanumeric() || ch == '_');
            if valid && std::env::var_os(key).is_none() {
                unsafe {
                    std::env::set_var(key, value);
                }
            }
        }
    }
    // systemd services frequently start without LANG/LC_*; recover them from
    // the distro locale configuration so apps and the shell stay localized.
    if std::env::var("LANG").ok().is_none_or(|v| v.is_empty()) {
        for path in ["/etc/default/locale", "/etc/locale.conf"] {
            let Ok(text) = std::fs::read_to_string(path) else {
                continue;
            };
            let mut found = None;
            for line in text.lines() {
                let Some((key, value)) = line.trim().split_once('=') else {
                    continue;
                };
                let value = value.trim().trim_matches('"');
                if value.is_empty() {
                    continue;
                }
                if key == "LANG" && found.is_none() {
                    found = Some(value.to_string());
                } else if matches!(key, "LANGUAGE" | "LC_MESSAGES")
                    && std::env::var_os(key).is_none()
                {
                    unsafe {
                        std::env::set_var(key, value);
                    }
                }
            }
            if let Some(lang) = found {
                unsafe {
                    std::env::set_var("LANG", lang);
                }
                break;
            }
        }
    }
}

/// Creates/updates the user's localized XDG folders non-interactively.
pub fn ensure_user_dirs() {
    if !in_path("xdg-user-dirs-update") {
        return;
    }
    if let Ok(mut child) = spawn_program("xdg-user-dirs-update", &[]) {
        std::thread::spawn(move || {
            let _ = child.wait();
        });
    }
}

/// Core external tools required by the desktop; returned names are missing.
pub fn missing_runtime_tools() -> Vec<&'static str> {
    let tools: [(&str, &str); 8] = [
        ("Xwayland", "Xwayland"),
        ("openbox", "openbox"),
        ("xcompmgr", "xcompmgr"),
        ("xdotool", "xdotool"),
        ("Xvfb", "Xvfb"),
        ("ffmpeg", "ffmpeg"),
        ("dbus-daemon", "dbus-daemon"),
        ("xclip", "xclip"),
    ];
    tools
        .into_iter()
        .filter(|(_, command)| !in_path(command))
        .map(|(name, _)| name)
        .collect()
}

/// Spawns a detached helper (e.g. `xdg-open`) with the session credentials.
pub fn spawn_detached(program: &str, args: &[String]) -> std::io::Result<std::process::Child> {
    spawn_program(program, args)
}

/// Runs a shell command line with the desktop session environment and user.
pub fn spawn_shell(line: &str) -> std::io::Result<std::process::Child> {
    spawn_program("/bin/sh", &[String::from("-c"), line.to_string()])
}

/// Drops the child to the logged-in desktop account when the HUD runs as root.
///
/// Registered before [`prepare_child`] so privileges are dropped while the
/// capability-pruning closure still runs with the right ordering.
pub(crate) fn apply_child_identity(command: &mut Command) {
    let Some((uid, gid, groups)) = crate::services::auth::child_identity() else {
        return;
    };
    let groups: Vec<libc::gid_t> = groups.iter().map(|group| *group as libc::gid_t).collect();
    unsafe {
        command.pre_exec(move || {
            if libc::setgroups(groups.len(), groups.as_ptr()) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            if libc::setgid(gid) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            if libc::setuid(uid) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
}

/// Opens `argv` in the first installed GUI terminal; `false` when none exists.
pub fn spawn_in_terminal(argv: &[String]) -> bool {
    const TERMINALS: [(&str, &str); 5] = [
        ("qterminal", "-e"),
        ("xfce4-terminal", "-x"),
        ("konsole", "-e"),
        ("xterm", "-e"),
        ("gnome-terminal", "--"),
    ];
    for (terminal, flag) in TERMINALS {
        if !in_path(terminal) {
            continue;
        }
        let mut args = vec![flag.to_string()];
        args.extend(argv.iter().cloned());
        match spawn_program(terminal, &args) {
            Ok(mut child) => {
                std::thread::spawn(move || {
                    let _ = child.wait();
                });
                return true;
            }
            Err(err) => eprintln!("[apps] failed to open {terminal}: {err}"),
        }
    }
    false
}

/// Looks a program up in `PATH`.
fn in_path(program: &str) -> bool {
    std::env::var_os("PATH")
        .is_some_and(|paths| std::env::split_paths(&paths).any(|dir| dir.join(program).is_file()))
        || ["/usr/bin", "/bin", "/usr/local/bin"]
            .iter()
            .any(|dir| Path::new(dir).join(program).is_file())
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

    // Use a private bus with a world-connectable socket: the HUD runs as root
    // while desktop apps are dropped to the logged-in user, and both need to
    // reach the same session bus (notifications, portals, MPRIS, ...).
    let socket = mask_root.join("bus.sock");
    let pidfile = mask_root.join("bus.pid");
    let config = mask_root.join("bus.conf");
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::set_permissions(&mask_root, std::fs::Permissions::from_mode(0o755));
    if let Some(pid) = std::fs::read_to_string(&pidfile)
        .ok()
        .and_then(|pid| pid.trim().parse::<i32>().ok())
    {
        unsafe {
            libc::kill(pid, libc::SIGTERM);
        }
    }
    let _ = std::fs::remove_file(&socket);
    let _ = std::fs::write(
        &config,
        format!(
            "<!DOCTYPE busconfig PUBLIC \"-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN\" \
             \"http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd\">\n\
             <busconfig>\n\
             <type>session</type>\n\
             <listen>unix:path={}</listen>\n\
             <auth>EXTERNAL</auth>\n\
             <policy context=\"default\">\n\
             <allow user=\"*\"/>\n\
             <allow own=\"*\"/>\n\
             <allow send_destination=\"*\" eavesdrop=\"true\"/>\n\
             <allow eavesdrop=\"true\"/>\n\
             <allow receive_sender=\"*\"/>\n\
             </policy>\n\
             </busconfig>\n",
            socket.display()
        ),
    );
    let output = Command::new("dbus-daemon")
        .args(["--config-file"])
        .arg(&config)
        .args(["--fork", "--print-address=1", "--print-pid=1"])
        .output();
    let mut address = String::new();
    if let Ok(output) = &output
        && output.status.success()
    {
        let text = String::from_utf8_lossy(&output.stdout);
        let mut lines = text.lines();
        address = lines.next().unwrap_or("").trim().to_string();
        if let Some(pid) = lines.next().map(str::trim).filter(|pid| !pid.is_empty()) {
            let _ = std::fs::write(&pidfile, pid);
        }
        let _ = std::fs::set_permissions(&socket, std::fs::Permissions::from_mode(0o777));
    }
    if address.is_empty() {
        // Fallback to the stock session bus configuration.
        let Ok(output) = Command::new("dbus-daemon")
            .args(["--session", "--fork", "--print-address=1"])
            .output()
        else {
            return;
        };
        address = String::from_utf8_lossy(&output.stdout).trim().to_string();
    }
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
            category: String::new(),
            categories: split_categories(&entry.categories),
            terminal: false,
            command,
            icon: resolve_icon(&entry.icon),
        });
    }

    // Append the rest of the graphical applications, including the Kali tool
    // groups, so the start menu mirrors what the desktop environment offers.
    // Console tools are kept: they run inside the HUD terminal.
    let mut used: HashSet<String> = apps.iter().map(|app| app.name.to_lowercase()).collect();
    let mut programs: HashSet<String> = apps
        .iter()
        .filter_map(|app| app.command.first().cloned())
        .collect();
    let mut extra = Vec::new();
    for entry in &entries {
        if entry.hidden || entry.categories.is_empty() {
            continue;
        }
        let in_scope = entry.categories.split(';').any(|category| {
            category.starts_with("kali-")
                || STANDARD_GROUPS
                    .iter()
                    .any(|(token, _, _)| *token == category)
        });
        if !in_scope {
            continue;
        }
        let mut command = exec_args(&entry.exec);
        // Kali wraps console tools in a terminal helper; keep the inner
        // command so it can run in the HUD terminal.
        if entry.terminal
            && command
                .first()
                .is_some_and(|program| program.ends_with("/kali-menu/exec-in-shell"))
        {
            command.remove(0);
        }
        let Some(program) = command.first() else {
            continue;
        };
        // Console helpers share one wrapper binary, so dedupe them by their
        // full command line instead of the program path.
        let key = if entry.terminal {
            command.join(" ")
        } else {
            program.clone()
        };
        if entry.name.trim().is_empty()
            || used.contains(&entry.name.to_lowercase())
            || programs.contains(&key)
        {
            continue;
        }
        used.insert(entry.name.to_lowercase());
        programs.insert(key);
        extra.push(AppEntry {
            name: entry.name.clone(),
            category: String::new(),
            categories: split_categories(&entry.categories),
            terminal: entry.terminal,
            command,
            icon: resolve_icon(&entry.icon),
        });
        if apps.len() + extra.len() >= 300 {
            break;
        }
    }
    extra.sort_by_key(|a| a.name.to_lowercase());
    apps.extend(extra);
    apps
}

fn split_categories(categories: &str) -> Vec<String> {
    categories
        .split(';')
        .map(str::trim)
        .filter(|category| !category.is_empty())
        .map(str::to_string)
        .collect()
}

/// Builds the start menu categories from the desktop environment's menu file.
///
/// Kali ships `kali-applications.menu`, whose top-level entries (Reconnaissance,
/// Web Analysis, …) are what the system menu shows. Anything the menu does not
/// cover is grouped by its XDG main category instead.
pub fn discover_groups(apps: &mut [AppEntry], chinese: bool) -> Vec<AppGroup> {
    let mut groups: Vec<AppGroup> = Vec::new();
    let mut assigned = vec![false; apps.len()];

    for (label, tokens) in system_groups(chinese) {
        let members: Vec<usize> = apps
            .iter()
            .enumerate()
            .filter(|(_, app)| app.categories.iter().any(|token| tokens.contains(token)))
            .map(|(index, _)| index)
            .collect();
        if members.is_empty() {
            continue;
        }
        for index in &members {
            assigned[*index] = true;
        }
        groups.push(AppGroup { label, members });
    }

    for (token, zh, en) in STANDARD_GROUPS {
        let members: Vec<usize> = apps
            .iter()
            .enumerate()
            .filter(|(index, app)| {
                !assigned[*index] && app.categories.iter().any(|entry| entry == token)
            })
            .map(|(index, _)| index)
            .collect();
        if members.is_empty() {
            continue;
        }
        for index in &members {
            assigned[*index] = true;
        }
        groups.push(AppGroup {
            label: if chinese { zh } else { en }.to_string(),
            members,
        });
    }

    let rest: Vec<usize> = (0..apps.len()).filter(|index| !assigned[*index]).collect();
    if !rest.is_empty() {
        groups.push(AppGroup {
            label: if chinese { "其他" } else { "Other" }.to_string(),
            members: rest,
        });
    }

    // Rows show the first group that claims them.
    for group in &groups {
        for index in &group.members {
            if apps[*index].category.is_empty() {
                apps[*index].category = group.label.clone();
            }
        }
    }
    groups
}

/// Top-level entries of the system application menu, in menu order.
fn system_groups(chinese: bool) -> Vec<(String, Vec<String>)> {
    const MENUS: [&str; 2] = [
        "/etc/xdg/menus/applications-merged/kali-applications.menu",
        "/etc/xdg/menus/applications.menu",
    ];
    for path in MENUS {
        let Ok(text) = std::fs::read_to_string(path) else {
            continue;
        };
        let groups = parse_menu(&text, chinese);
        if !groups.is_empty() {
            return groups;
        }
    }
    Vec::new()
}

/// Walks the freedesktop menu XML and returns each top-level menu with the
/// category tokens collected from its whole subtree.
fn parse_menu(text: &str, chinese: bool) -> Vec<(String, Vec<String>)> {
    struct Ctx {
        name: String,
        directory: Option<String>,
        tokens: Vec<String>,
    }
    let mut stack: Vec<Ctx> = Vec::new();
    let mut groups = Vec::new();
    let mut rest = text;
    while let Some(open) = rest.find('<') {
        let after = &rest[open + 1..];
        let Some(close) = after.find('>') else {
            break;
        };
        let raw = after[..close].trim();
        rest = &after[close + 1..];
        let closing = raw.starts_with('/');
        let tag = raw.trim_start_matches('/').trim();
        match tag {
            "Menu" if !closing => stack.push(Ctx {
                name: String::new(),
                directory: None,
                tokens: Vec::new(),
            }),
            "Menu" => {
                let Some(ctx) = stack.pop() else {
                    continue;
                };
                // Only menus directly below the root become sidebar entries.
                if stack.len() != 1 {
                    continue;
                }
                let label = ctx
                    .directory
                    .as_deref()
                    .and_then(|file| directory_label(file, chinese))
                    .unwrap_or(ctx.name);
                let label = clean_label(&label);
                if !label.is_empty() && !ctx.tokens.is_empty() {
                    groups.push((label, ctx.tokens));
                }
            }
            "Name" | "Directory" | "Category" if !closing => {
                let end_tag = format!("</{tag}>");
                let Some(end) = rest.find(&end_tag) else {
                    break;
                };
                let value = rest[..end].trim().to_string();
                rest = &rest[end + end_tag.len()..];
                let Some(ctx) = stack.last_mut() else {
                    continue;
                };
                match tag {
                    "Name" => ctx.name = value,
                    "Directory" => ctx.directory = Some(value),
                    _ => {
                        for ancestor in stack.iter_mut() {
                            ancestor.tokens.push(value.clone());
                        }
                    }
                }
            }
            _ => {}
        }
    }
    groups
}

/// Localised `Name` of a `*.directory` file, e.g. `01 - 侦察`.
fn directory_label(file: &str, chinese: bool) -> Option<String> {
    let mut dirs = Vec::new();
    if let Ok(home) = std::env::var("HOME") {
        dirs.push(PathBuf::from(home).join(".local/share/desktop-directories"));
    }
    dirs.push(PathBuf::from("/usr/local/share/desktop-directories"));
    dirs.push(PathBuf::from("/usr/share/desktop-directories"));
    for dir in dirs {
        let Ok(text) = std::fs::read_to_string(dir.join(file)) else {
            continue;
        };
        let mut plain = None;
        let mut chinese_name = None;
        for line in text.lines() {
            if let Some(value) = line.strip_prefix("Name[zh_CN]=") {
                chinese_name = Some(value.trim().to_string());
            } else if let Some(value) = line.strip_prefix("Name=") {
                plain = Some(value.trim().to_string());
            }
        }
        if chinese && chinese_name.is_some() {
            return chinese_name;
        }
        if plain.is_some() {
            return plain;
        }
    }
    None
}

/// Drops the bullet and the `01 - ` order prefix Kali puts in front of
/// submenu titles; the sidebar order already carries that information.
fn clean_label(label: &str) -> String {
    let label = label.trim_start_matches(['•', ' ']).trim();
    let digits = label.chars().take_while(char::is_ascii_digit).count();
    if digits > 0
        && let Some(rest) = label[digits..].strip_prefix(" - ")
    {
        return rest.trim().to_string();
    }
    label.to_string()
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
            .is_none_or(|ext| !(ext.eq_ignore_ascii_case("png") || ext.eq_ignore_ascii_case("svg")))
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
        if name == "scalable" {
            size_penalty = 1;
            continue;
        }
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

/// Decodes a PNG or SVG icon into straight RGBA8.
pub fn load_icon(path: &Path) -> Option<(usize, usize, Vec<u8>)> {
    if path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("svg"))
    {
        return load_svg_icon(path);
    }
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

/// Decodes a user-supplied component icon (PNG/SVG/JPEG/WebP/BMP/GIF) into
/// straight RGBA8, downscaling oversized artwork to keep textures small.
pub fn load_component_icon(path: &Path) -> Option<(usize, usize, Vec<u8>)> {
    if path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("svg"))
    {
        return load_svg_icon(path);
    }
    let reader = image::ImageReader::open(path)
        .ok()?
        .with_guessed_format()
        .ok()?;
    let decoded = reader.decode().ok()?;
    if decoded.width() == 0 || decoded.height() == 0 {
        return None;
    }
    let decoded = if decoded.width() > 256 || decoded.height() > 256 {
        decoded.resize(256, 256, image::imageops::FilterType::Lanczos3)
    } else {
        decoded
    };
    let rgba = decoded.into_rgba8();
    let (width, height) = rgba.dimensions();
    Some((width as usize, height as usize, rgba.into_raw()))
}

/// Loads an icon by the desktop theme name used by tray items.
pub fn load_icon_by_name(name: &str) -> Option<(usize, usize, Vec<u8>)> {
    resolve_icon(name).and_then(|path| load_icon(&path))
}

/// Rasterises a vector icon to a 64px bitmap; most Linux icon themes ship
/// SVG-only artwork for stock applications.
fn load_svg_icon(path: &Path) -> Option<(usize, usize, Vec<u8>)> {
    let data = std::fs::read(path).ok()?;
    let tree = resvg::usvg::Tree::from_data(
        &data,
        &resvg::usvg::Options::default(),
        &resvg::usvg::Resolvers::default(),
    )
    .ok()?;
    let source = tree.size();
    let longest = source.width().max(source.height());
    if longest <= 0.0 {
        return None;
    }
    let scale = 64.0 / longest;
    let width = (source.width() * scale).round().max(1.0) as u32;
    let height = (source.height() * scale).round().max(1.0) as u32;
    let mut pixmap = resvg::tiny_skia::Pixmap::new(width, height)?;
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    // tiny-skia stores premultiplied alpha; egui expects straight RGBA.
    let mut rgba = pixmap.take();
    for pixel in rgba.as_chunks_mut::<4>().0 {
        let alpha = pixel[3] as u32;
        if alpha == 0 {
            pixel[..3].fill(0);
        } else if alpha < 255 {
            for channel in &mut pixel[..3] {
                *channel = ((*channel as u32 * 255 + alpha / 2) / alpha).min(255) as u8;
            }
        }
    }
    Some((width as usize, height as usize, rgba))
}

/// One entry read from an XDG autostart `.desktop` file.
#[derive(Default)]
struct AutoStartEntry {
    exec: Option<String>,
    terminal: bool,
    hidden: bool,
    enabled: bool,
    try_exec: Option<String>,
    only_show_in: Option<Vec<String>>,
    not_show_in: Option<Vec<String>>,
}

fn parse_autostart(path: &Path) -> Option<AutoStartEntry> {
    let text = std::fs::read_to_string(path).ok()?;
    let mut entry = AutoStartEntry {
        enabled: true,
        ..Default::default()
    };
    let mut in_entry = false;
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
        let value = value.trim();
        match key {
            "Exec" => entry.exec = Some(value.to_string()),
            "TryExec" => {
                if !value.is_empty() {
                    entry.try_exec = Some(value.to_string());
                }
            }
            "Terminal" => entry.terminal = value == "true",
            "Hidden" => entry.hidden = value == "true",
            "X-GNOME-Autostart-enabled" => entry.enabled = value != "false",
            "OnlyShowIn" => {
                let names = split_desktop_list(value);
                if !names.is_empty() {
                    entry.only_show_in = Some(names);
                }
            }
            "NotShowIn" => {
                let names = split_desktop_list(value);
                if !names.is_empty() {
                    entry.not_show_in = Some(names);
                }
            }
            _ => {}
        }
    }
    entry.exec.as_ref()?;
    Some(entry)
}

fn split_desktop_list(value: &str) -> Vec<String> {
    value
        .split(';')
        .map(str::trim)
        .filter(|item| !item.is_empty())
        .map(str::to_string)
        .collect()
}

fn program_available(program: &str) -> bool {
    let path = Path::new(program);
    if path.is_absolute() {
        return path.is_file();
    }
    in_path(program)
}

/// Launches the user's and system's XDG autostart entries for this session.
///
/// Entries hidden or disabled through `Hidden=true` / `OnlyShowIn` /
/// `NotShowIn` are skipped, matching the freedesktop autostart specification.
pub fn run_autostart() {
    let mut dirs: Vec<PathBuf> = Vec::new();
    match std::env::var("XDG_CONFIG_DIRS") {
        Ok(value) if !value.is_empty() => {
            for dir in value.split(':').filter(|dir| !dir.is_empty()) {
                dirs.push(PathBuf::from(dir).join("autostart"));
            }
        }
        _ => dirs.push(PathBuf::from("/etc/xdg/autostart")),
    }
    match std::env::var("XDG_CONFIG_HOME") {
        Ok(value) if !value.is_empty() => dirs.push(PathBuf::from(value).join("autostart")),
        _ => {
            if let Ok(home) = std::env::var("HOME") {
                dirs.push(PathBuf::from(home).join(".config/autostart"));
            }
        }
    }

    let mut entries: HashMap<String, AutoStartEntry> = HashMap::new();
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
            if matches!(
                id.as_str(),
                "user-dirs-update-gtk" | "xdg-user-dirs-gtk-update"
            ) {
                continue;
            }
            if let Some(entry) = parse_autostart(&path) {
                entries.insert(id, entry);
            }
        }
    }

    let desktop_names = ["BLACKK", "blackk"];
    for (id, entry) in entries {
        if entry.hidden || !entry.enabled {
            continue;
        }
        if entry.only_show_in.as_ref().is_some_and(|list| {
            !list
                .iter()
                .any(|name| desktop_names.contains(&name.as_str()))
        }) {
            continue;
        }
        if entry.not_show_in.as_ref().is_some_and(|list| {
            list.iter()
                .any(|name| desktop_names.contains(&name.as_str()))
        }) {
            continue;
        }
        if let Some(try_exec) = entry.try_exec.as_deref()
            && !program_available(try_exec)
        {
            continue;
        }
        let Some(exec) = entry.exec else {
            continue;
        };
        let args = exec_args(&exec);
        let Some((program, rest)) = args.split_first() else {
            continue;
        };
        if entry.terminal {
            if !spawn_in_terminal(&args) {
                eprintln!("[autostart] failed to open terminal for {id}");
            }
            continue;
        }
        match spawn_program(program, rest) {
            Ok(mut child) => {
                println!("[autostart] started {id}");
                std::thread::spawn(move || {
                    let _ = child.wait();
                });
            }
            Err(err) => eprintln!("[autostart] failed to start {id}: {err}"),
        }
    }
}

/// Image formats accepted as wallpapers.
const WALLPAPER_EXTS: [&str; 6] = ["png", "jpg", "jpeg", "webp", "bmp", "gif"];

/// True when the path looks like a wallpaper the HUD can decode.
pub fn is_wallpaper_image(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            WALLPAPER_EXTS
                .iter()
                .any(|known| ext.eq_ignore_ascii_case(known))
        })
}

/// Decodes a wallpaper in any supported format, downscaling huge photos so the
/// texture stays within a sane memory budget.
pub fn load_wallpaper(path: &Path) -> Option<(usize, usize, Vec<u8>)> {
    let reader = image::ImageReader::open(path)
        .ok()?
        .with_guessed_format()
        .ok()?;
    let decoded = reader.decode().ok()?;
    let decoded = if decoded.width() > 2560 || decoded.height() > 1600 {
        decoded.resize(2560, 1600, image::imageops::FilterType::Triangle)
    } else {
        decoded
    };
    let rgba = decoded.into_rgba8();
    let (width, height) = rgba.dimensions();
    Some((width as usize, height as usize, rgba.into_raw()))
}

/// Decodes a small RGBA preview for thumbnail grids and picker rows.
pub fn load_thumbnail(
    path: &Path,
    max_width: u32,
    max_height: u32,
) -> Option<(usize, usize, Vec<u8>)> {
    let reader = image::ImageReader::open(path)
        .ok()?
        .with_guessed_format()
        .ok()?;
    let decoded = reader.decode().ok()?;
    let thumb = decoded.thumbnail(max_width, max_height);
    let rgba = thumb.into_rgba8();
    let (width, height) = rgba.dimensions();
    Some((width as usize, height as usize, rgba.into_raw()))
}
