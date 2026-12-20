//! X11 clipboard bridge for HUD-owned text widgets (the built-in terminal).
//!
//! Uses `xclip` or `xsel` when available; both work against the rootless
//! Xwayland display shared by all desktop applications.

use std::io::Write;
use std::process::{Command, Stdio};

fn in_path(program: &str) -> bool {
    std::env::var_os("PATH")
        .is_some_and(|paths| std::env::split_paths(&paths).any(|dir| dir.join(program).is_file()))
        || ["/usr/bin", "/bin", "/usr/local/bin"]
            .iter()
            .any(|dir| std::path::Path::new(dir).join(program).is_file())
}

pub fn read_text() -> Option<String> {
    for (program, args) in [
        ("xclip", &["-o", "-selection", "clipboard"][..]),
        ("xsel", &["--clipboard", "--output"][..]),
    ] {
        if !in_path(program) {
            continue;
        }
        if let Ok(output) = Command::new(program)
            .args(args)
            .stderr(Stdio::null())
            .output()
            && output.status.success()
        {
            let text = String::from_utf8_lossy(&output.stdout).into_owned();
            if !text.is_empty() {
                return Some(text);
            }
        }
    }
    None
}

pub fn write_text(text: &str) -> bool {
    for (program, args) in [
        ("xclip", &["-selection", "clipboard", "-in"][..]),
        ("xsel", &["--clipboard", "--input"][..]),
    ] {
        if !in_path(program) {
            continue;
        }
        let Ok(mut child) = Command::new(program)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        else {
            continue;
        };
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(text.as_bytes());
        }
        if child.wait().is_ok_and(|status| status.success()) {
            return true;
        }
    }
    false
}
