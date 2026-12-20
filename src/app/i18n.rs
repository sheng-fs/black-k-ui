//! Runtime UI language, taken from the system locale.
//!
//! The desktop ships two complete label sets and picks one on startup from
//! `LC_ALL` / `LC_MESSAGES` / `LANGUAGE` / `LANG` (first non-empty wins,
//! including the colon-separated fallback list in `LANGUAGE`). Any locale
//! beginning with `zh` selects Chinese; every other locale — including
//! unsupported ones — falls back to English so labels remain readable.

use std::sync::OnceLock;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    Zh,
    En,
}

static LANG: OnceLock<Lang> = OnceLock::new();

/// Resolves the UI language once for the lifetime of the process.
pub fn lang() -> Lang {
    *LANG.get_or_init(|| {
        let raw = ["LC_ALL", "LC_MESSAGES", "LANGUAGE", "LANG"]
            .iter()
            .filter_map(|key| std::env::var(key).ok())
            .find(|value| !value.is_empty())
            .or_else(|| locale_from_file("/etc/default/locale"))
            .or_else(|| locale_from_file("/etc/locale.conf"))
            .unwrap_or_default()
            .split(':')
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        if raw.starts_with("zh") {
            Lang::Zh
        } else {
            Lang::En
        }
    })
}

/// Reads `LANG=` from a locale configuration file (systemd services often
/// start without the login environment, so the locale must be looked up).
fn locale_from_file(path: &str) -> Option<String> {
    let text = std::fs::read_to_string(path).ok()?;
    ["LC_ALL=", "LC_MESSAGES=", "LANG=", "LANGUAGE="]
        .iter()
        .find_map(|key| {
            text.lines().find_map(|line| {
                let value = line.trim().strip_prefix(key)?.trim_matches('"').trim();
                (!value.is_empty()).then(|| value.to_string())
            })
        })
}

pub fn zh() -> bool {
    lang() == Lang::Zh
}

/// Picks the Chinese or English variant of a static label.
pub fn tr(zh_text: &'static str, en_text: &'static str) -> &'static str {
    if zh() { zh_text } else { en_text }
}

/// Picks one of two already-formatted strings.
pub fn pick(zh_text: String, en_text: String) -> String {
    if zh() { zh_text } else { en_text }
}
