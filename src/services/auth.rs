//! System accounts, PAM verification and per-login child credentials.
//!
//! `libpam` is resolved at runtime with `dlopen`, so the HUD runs even when
//! the library is missing. `verify` blocks (it talks to PAM helpers), so the
//! login screen calls it from a worker thread.

use std::ffi::CString;
use std::os::raw::{c_char, c_int, c_void};
use std::sync::{Mutex, OnceLock};

const PAM_SUCCESS: c_int = 0;
const PAM_PROMPT_ECHO_OFF: c_int = 1;
const PAM_PROMPT_ECHO_ON: c_int = 2;
const PAM_CONV_ERR: c_int = 19;

#[repr(C)]
struct PamMessage {
    msg_style: c_int,
    msg: *const c_char,
}

#[repr(C)]
struct PamResponse {
    resp: *mut c_char,
    resp_retcode: c_int,
}

#[repr(C)]
struct PamConv {
    conv: extern "C" fn(c_int, *mut *mut PamMessage, *mut *mut PamResponse, *mut c_void) -> c_int,
    appdata_ptr: *mut c_void,
}

type PamStart =
    unsafe extern "C" fn(*const c_char, *const c_char, *const PamConv, *mut *mut c_void) -> c_int;
type PamAuthenticate = unsafe extern "C" fn(*mut c_void, c_int) -> c_int;
type PamEnd = unsafe extern "C" fn(*mut c_void, c_int) -> c_int;

struct Pam {
    start: PamStart,
    authenticate: PamAuthenticate,
    end: PamEnd,
}

fn pam() -> Option<&'static Pam> {
    static PAM: OnceLock<Option<Pam>> = OnceLock::new();
    PAM.get_or_init(load).as_ref()
}

fn load() -> Option<Pam> {
    unsafe {
        let mut handle = std::ptr::null_mut();
        for name in [c"libpam.so.0", c"libpam.so"] {
            handle = libc::dlopen(name.as_ptr(), libc::RTLD_NOW);
            if !handle.is_null() {
                break;
            }
        }
        if handle.is_null() {
            return None;
        }
        let start = libc::dlsym(handle, c"pam_start".as_ptr());
        let authenticate = libc::dlsym(handle, c"pam_authenticate".as_ptr());
        let end = libc::dlsym(handle, c"pam_end".as_ptr());
        if start.is_null() || authenticate.is_null() || end.is_null() {
            return None;
        }
        Some(Pam {
            start: std::mem::transmute::<*mut c_void, PamStart>(start),
            authenticate: std::mem::transmute::<*mut c_void, PamAuthenticate>(authenticate),
            end: std::mem::transmute::<*mut c_void, PamEnd>(end),
        })
    }
}

extern "C" fn conversation(
    num_msg: c_int,
    msg: *mut *mut PamMessage,
    resp: *mut *mut PamResponse,
    appdata: *mut c_void,
) -> c_int {
    if num_msg <= 0 || msg.is_null() || resp.is_null() || appdata.is_null() {
        return PAM_CONV_ERR;
    }
    unsafe {
        let responses =
            libc::calloc(num_msg as usize, std::mem::size_of::<PamResponse>()) as *mut PamResponse;
        if responses.is_null() {
            return PAM_CONV_ERR;
        }
        let password = appdata as *const c_char;
        for index in 0..num_msg as usize {
            let message = *msg.add(index);
            if message.is_null() {
                continue;
            }
            let style = (*message).msg_style;
            if style == PAM_PROMPT_ECHO_OFF || style == PAM_PROMPT_ECHO_ON {
                (*responses.add(index)).resp = libc::strdup(password);
            }
        }
        *resp = responses;
    }
    PAM_SUCCESS
}

/// Verifies `password` for `user` through PAM. Blocking; call from a thread.
pub fn verify(user: &str, password: &str) -> Result<(), String> {
    use crate::app::i18n::tr;

    let Some(pam) = pam() else {
        return Err(tr("PAM 不可用", "PAM unavailable").to_string());
    };
    let user = CString::new(user).map_err(|_| tr("无效用户名", "Invalid user name").to_string())?;
    let password = CString::new(password)
        .map_err(|_| tr("密码包含非法字符", "Password contains invalid characters").to_string())?;
    for service in ["login", "su"] {
        let Ok(service) = CString::new(service) else {
            continue;
        };
        let conv = PamConv {
            conv: conversation,
            appdata_ptr: password.as_ptr() as *mut c_void,
        };
        let mut handle: *mut c_void = std::ptr::null_mut();
        let started = unsafe { (pam.start)(service.as_ptr(), user.as_ptr(), &conv, &mut handle) };
        if started != PAM_SUCCESS || handle.is_null() {
            continue;
        }
        let result = unsafe { (pam.authenticate)(handle, 0) };
        unsafe { (pam.end)(handle, PAM_SUCCESS) };
        if result == PAM_SUCCESS {
            return Ok(());
        }
        return Err(tr("密码错误", "Incorrect password").to_string());
    }
    Err(tr("认证服务不可用", "Authentication service unavailable").to_string())
}

/// Login name of the running user.
pub fn current_user() -> String {
    std::env::var("USER")
        .or_else(|_| std::env::var("LOGNAME"))
        .unwrap_or_else(|_| String::from("kali"))
}

/// True when the HUD itself runs with root privileges (the systemd greeter).
pub fn is_root() -> bool {
    unsafe { libc::getuid() == 0 }
}

/// One account from `/etc/passwd` plus its supplementary groups.
#[derive(Clone, Debug)]
pub struct UserRecord {
    pub name: String,
    pub uid: u32,
    pub gid: u32,
    pub home: String,
    pub shell: String,
    pub groups: Vec<u32>,
}

/// Looks up a local account in `/etc/passwd`.
pub fn lookup_user(name: &str) -> Option<UserRecord> {
    if name.is_empty() || name.contains(':') || name.contains('\n') {
        return None;
    }
    let passwd = std::fs::read_to_string("/etc/passwd").ok()?;
    for line in passwd.lines() {
        let mut parts = line.split(':');
        let (Some(user), Some(_), Some(uid), Some(gid), Some(_), Some(home), Some(shell)) = (
            parts.next(),
            parts.next(),
            parts.next(),
            parts.next(),
            parts.next(),
            parts.next(),
            parts.next(),
        ) else {
            continue;
        };
        if user != name {
            continue;
        }
        let uid = uid.parse::<u32>().ok()?;
        let gid = gid.parse::<u32>().ok()?;
        let shell = if shell.is_empty() { "/bin/sh" } else { shell };
        let mut groups = vec![gid];
        if let Ok(group_file) = std::fs::read_to_string("/etc/group") {
            for group in group_file.lines() {
                let mut fields = group.split(':');
                let (Some(_), Some(_), Some(group_gid), Some(members)) =
                    (fields.next(), fields.next(), fields.next(), fields.next())
                else {
                    continue;
                };
                if members.split(',').any(|member| member == name)
                    && let Ok(group_gid) = group_gid.parse::<u32>()
                    && !groups.contains(&group_gid)
                {
                    groups.push(group_gid);
                }
            }
        }
        return Some(UserRecord {
            name: user.to_string(),
            uid,
            gid,
            home: if home.is_empty() {
                String::from("/")
            } else {
                home.to_string()
            },
            shell: shell.to_string(),
            groups,
        });
    }
    None
}

/// Account pre-filled on the login screen: `BLACKK_DEFAULT_USER`, otherwise
/// the first regular account, otherwise the current user.
/// Regular local accounts shown as quick-select chips on the login screen.
pub fn human_users() -> Vec<String> {
    let Ok(passwd) = std::fs::read_to_string("/etc/passwd") else {
        return Vec::new();
    };
    let mut users: Vec<(u32, String)> = Vec::new();
    for line in passwd.lines() {
        let fields: Vec<&str> = line.split(':').collect();
        if fields.len() < 7 {
            continue;
        }
        let Ok(uid) = fields[2].parse::<u32>() else {
            continue;
        };
        let shell = fields[6];
        if (1000..60000).contains(&uid)
            && !shell.ends_with("nologin")
            && !shell.ends_with("false")
            && !fields[0].is_empty()
        {
            users.push((uid, fields[0].to_string()));
        }
    }
    users.sort_by_key(|(uid, _)| *uid);
    users.into_iter().take(6).map(|(_, name)| name).collect()
}

pub fn default_login_user() -> String {
    if let Ok(user) = std::env::var("BLACKK_DEFAULT_USER") {
        let user = user.trim();
        if !user.is_empty() {
            return user.to_string();
        }
    }
    if let Ok(passwd) = std::fs::read_to_string("/etc/passwd") {
        for line in passwd.lines() {
            let mut parts = line.split(':');
            let (Some(name), Some(_), Some(uid)) = (parts.next(), parts.next(), parts.next())
            else {
                continue;
            };
            if let Ok(uid) = uid.parse::<u32>()
                && (1000..60000).contains(&uid)
            {
                return name.to_string();
            }
        }
    }
    current_user()
}

/// Account currently owning the desktop session (set after a successful login).
static SESSION_USER: Mutex<Option<UserRecord>> = Mutex::new(None);

pub fn session_user() -> Option<UserRecord> {
    SESSION_USER.lock().ok().and_then(|user| user.clone())
}

pub fn set_session_user(user: Option<UserRecord>) {
    if let Ok(mut slot) = SESSION_USER.lock() {
        *slot = user;
    }
}

/// Credentials applied to desktop children launched by the root HUD.
static CHILD_IDENTITY: Mutex<Option<(u32, u32, Vec<u32>)>> = Mutex::new(None);

pub fn set_child_identity(identity: Option<(u32, u32, Vec<u32>)>) {
    if let Ok(mut slot) = CHILD_IDENTITY.lock() {
        *slot = identity;
    }
}

pub fn child_identity() -> Option<(u32, u32, Vec<u32>)> {
    CHILD_IDENTITY.lock().ok().and_then(|slot| slot.clone())
}

/// Validates an account and prepares child-process credentials for it.
pub fn switch_session(user: &str) -> Result<UserRecord, String> {
    use crate::app::i18n::pick;

    let record = lookup_user(user).ok_or_else(|| {
        pick(
            format!("用户不存在: {user}"),
            format!("No such user: {user}"),
        )
    })?;
    if record.uid == 0 {
        stop_user_manager();
        set_child_identity(None);
    } else {
        ensure_runtime_dir(&record);
        start_user_manager(&record);
        set_child_identity(Some((record.uid, record.gid, record.groups.clone())));
    }
    Ok(record)
}

/// UID whose linger flag was enabled by this HUD process (if any).
static LINGER_UID: Mutex<Option<(u32, String)>> = Mutex::new(None);

/// Starts the account's systemd user manager so its session bus, PipeWire
/// and WirePlumber come up even though the greeter authenticates through PAM
/// without opening a logind session. Lingering keeps the user manager alive
/// after unrelated logind sessions (SSH, SU) come and go.
fn start_user_manager(user: &UserRecord) {
    let uid = user.uid;
    let name = user.name.clone();
    let linger_path = format!("/var/lib/systemd/linger/{name}");
    let already_lingering = std::path::Path::new(&linger_path).exists();
    if let Ok(mut slot) = LINGER_UID.lock()
        && !already_lingering
    {
        *slot = Some((uid, name.clone()));
    }
    let _ = std::thread::Builder::new()
        .name("user-session".into())
        .spawn(move || {
            if !already_lingering {
                let output = clean_command("loginctl")
                    .args(["enable-linger", &name])
                    .output();
                match output {
                    Ok(output) if output.status.success() => {
                        println!("[auth] lingering enabled for {name}");
                    }
                    Ok(output) => eprintln!(
                        "[auth] failed to enable linger for {name}: {}",
                        String::from_utf8_lossy(&output.stderr).trim()
                    ),
                    Err(err) => eprintln!("[auth] failed to enable linger for {name}: {err}"),
                }
            }
            let unit = format!("user@{uid}.service");
            let output = clean_command("systemctl").args(["start", &unit]).output();
            match output {
                Ok(output) if output.status.success() => {
                    println!("[auth] user manager started for {name}");
                }
                Ok(output) => eprintln!(
                    "[auth] failed to start {unit}: {}",
                    String::from_utf8_lossy(&output.stderr).trim()
                ),
                Err(err) => eprintln!("[auth] failed to start {unit}: {err}"),
            }
        });
}

/// Releases the account's user manager when logging out or switching away.
pub fn stop_user_manager() {
    let managed = LINGER_UID.lock().ok().and_then(|mut slot| slot.take());
    if let Some((uid, name)) = managed {
        let _ = clean_command("loginctl")
            .args(["disable-linger", &name])
            .output();
        let unit = format!("user@{uid}.service");
        let _ = clean_command("systemctl").args(["stop", &unit]).output();
    }
}

/// Terminates every process belonging to `name` (used on logout and when the
/// greeter switches to a different account).
pub fn terminate_user(name: &str) {
    let _ = clean_command("loginctl")
        .args(["terminate-user", name])
        .output();
}

/// Forgets the signed-in account so the next login goes through the full
/// session setup again (autostart, settings, terminal, user manager).
pub fn clear_session() {
    stop_user_manager();
    set_session_user(None);
    set_child_identity(None);
    let root = lookup_user("root");
    unsafe {
        if let Some(root) = root {
            std::env::set_var("HOME", root.home);
            std::env::set_var("SHELL", root.shell);
        }
        std::env::set_var("USER", "root");
        std::env::set_var("LOGNAME", "root");
    }
}

fn clean_command(program: &str) -> std::process::Command {
    let mut command = std::process::Command::new(program);
    command
        .env_remove("XDG_RUNTIME_DIR")
        .env_remove("DBUS_SESSION_BUS_ADDRESS");
    command
}

/// Creates `/run/user/<uid>` when missing so user daemons can reach it.
fn ensure_runtime_dir(user: &UserRecord) {
    let path = format!("/run/user/{}", user.uid);
    if std::path::Path::new(&path).exists() {
        return;
    }
    let _ = std::fs::create_dir_all(&path);
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700));
    if let Ok(c_path) = CString::new(path) {
        unsafe {
            libc::chown(c_path.as_ptr(), user.uid, user.gid);
        }
    }
}
