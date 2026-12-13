//! Password verification through PAM.
//!
//! `libpam` is resolved at runtime with `dlopen`, so the HUD runs even when
//! the library is missing. `verify` blocks (it talks to PAM helpers), so the
//! lock screen calls it from a worker thread.

use std::ffi::CString;
use std::os::raw::{c_char, c_int, c_void};
use std::sync::OnceLock;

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

/// Login name of the running user (shown on the lock screen).
pub fn current_user() -> String {
    std::env::var("USER")
        .or_else(|_| std::env::var("LOGNAME"))
        .unwrap_or_else(|_| String::from("kali"))
}
