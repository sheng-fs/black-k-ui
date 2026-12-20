//! Customisable HUD component icons.
//!
//! Every drawable component icon has a stable slot name.  Users can replace
//! it with an image by writing `icon.<slot>=<path>` to
//! `~/.config/blackk-ui/settings.conf` (or by running
//! `blackk-ui --set icon.<slot>=<path>`).  Relative paths resolve against the
//! configuration directory and `~` / `$HOME` are expanded.

use std::path::{Path, PathBuf};

/// One replaceable component icon.
pub struct IconSlot {
    /// Stable key used as `icon.<key>` in the configuration file.
    pub key: &'static str,
    /// Chinese label shown in the settings panel.
    pub zh: &'static str,
    /// English label shown in the settings panel.
    pub en: &'static str,
}

/// Every component icon that can be overridden from the configuration.
pub const SLOTS: &[IconSlot] = &[
    IconSlot {
        key: "logo",
        zh: "启动徽标",
        en: "Start logo",
    },
    IconSlot {
        key: "brand",
        zh: "顶栏标识",
        en: "Top bar brand",
    },
    IconSlot {
        key: "show_desktop",
        zh: "显示桌面",
        en: "Show desktop",
    },
    IconSlot {
        key: "wifi",
        zh: "网络",
        en: "Network",
    },
    IconSlot {
        key: "volume",
        zh: "音量",
        en: "Volume",
    },
    IconSlot {
        key: "volume_muted",
        zh: "静音",
        en: "Muted volume",
    },
    IconSlot {
        key: "battery",
        zh: "电池",
        en: "Battery",
    },
    IconSlot {
        key: "battery_charging",
        zh: "充电电池",
        en: "Charging battery",
    },
    IconSlot {
        key: "bell",
        zh: "通知",
        en: "Notifications",
    },
    IconSlot {
        key: "bell_dnd",
        zh: "免打扰",
        en: "Do not disturb",
    },
    IconSlot {
        key: "gear",
        zh: "设置",
        en: "Settings",
    },
    IconSlot {
        key: "power",
        zh: "电源",
        en: "Power",
    },
    IconSlot {
        key: "trash",
        zh: "回收站",
        en: "Trash",
    },
    IconSlot {
        key: "home",
        zh: "主目录",
        en: "Home",
    },
    IconSlot {
        key: "win_min",
        zh: "最小化按钮",
        en: "Minimize button",
    },
    IconSlot {
        key: "win_max",
        zh: "最大化按钮",
        en: "Maximize button",
    },
    IconSlot {
        key: "win_close",
        zh: "关闭按钮",
        en: "Close button",
    },
    IconSlot {
        key: "window",
        zh: "通用窗口",
        en: "Generic window",
    },
];

/// File extensions accepted for component icons.
const ICON_EXTS: [&str; 7] = ["png", "svg", "jpg", "jpeg", "webp", "bmp", "gif"];

/// Looks up a slot by its stable key.
pub fn slot(key: &str) -> Option<&'static IconSlot> {
    SLOTS.iter().find(|slot| slot.key == key)
}

/// True when `key` is a known icon slot name.
pub fn is_slot(key: &str) -> bool {
    slot(key).is_some()
}

/// Human-readable label for a slot in the current interface language.
pub fn label(slot: &IconSlot) -> &'static str {
    if crate::app::i18n::lang() == crate::app::i18n::Lang::Zh {
        slot.zh
    } else {
        slot.en
    }
}

/// True when the path looks like an image usable as a component icon.
pub fn is_icon_image(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            ICON_EXTS
                .iter()
                .any(|known| ext.eq_ignore_ascii_case(known))
        })
}

/// Directory holding `settings.conf`, used to resolve relative icon paths.
pub fn config_dir() -> PathBuf {
    crate::services::settings::Settings::path()
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."))
}

/// Expands `~` / `$HOME` and resolves relative paths against the config dir.
pub fn resolve(raw: &str) -> PathBuf {
    let raw = raw.trim();
    let home = std::env::var("HOME").unwrap_or_default();
    if let Some(rest) = raw.strip_prefix("~/") {
        return PathBuf::from(&home).join(rest);
    }
    if let Some(rest) = raw.strip_prefix("$HOME/") {
        return PathBuf::from(&home).join(rest);
    }
    let path = PathBuf::from(raw);
    if path.is_absolute() {
        path
    } else {
        config_dir().join(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slots_are_unique_and_valid() {
        let mut seen = std::collections::HashSet::new();
        for slot in SLOTS {
            assert!(seen.insert(slot.key), "duplicate icon slot {}", slot.key);
            assert!(is_slot(slot.key));
        }
        assert!(!is_slot("missing"));
    }

    #[test]
    fn accepts_common_image_formats() {
        assert!(is_icon_image(Path::new("wifi.png")));
        assert!(is_icon_image(Path::new("wifi.SVG")));
        assert!(is_icon_image(Path::new("wifi.jpg")));
        assert!(!is_icon_image(Path::new("wifi.txt")));
    }
}
