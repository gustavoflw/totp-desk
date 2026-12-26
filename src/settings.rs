//! The choices about where the window lives. Holds nothing secret.
use std::path::{Path, PathBuf};

/// Where the app keeps its own small files.
pub fn dir() -> Option<PathBuf> {
    let var = |name| std::env::var_os(name).map(PathBuf::from).filter(|p| p.is_absolute());
    if cfg!(target_os = "macos") {
        Some(var("HOME")?.join("Library/Application Support/Authizi"))
    } else if cfg!(windows) {
        Some(var("APPDATA")?.join("Authizi"))
    } else {
        Some(var("XDG_CONFIG_HOME").or_else(|| Some(var("HOME")?.join(".config")))?.join("authizi"))
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Settings {
    /// The window hangs from the tray icon, like a menu.
    pub attached: bool,
    /// As an ordinary window: closing it leaves the app in the tray.
    pub keep_in_tray: bool,
}

impl Default for Settings {
    fn default() -> Self {
        // Linux desktops mostly do not let a program place its own window.
        Self { attached: cfg!(any(target_os = "macos", windows)), keep_in_tray: false }
    }
}

impl Settings {
    /// Whether there should be a tray icon.
    pub fn in_tray(self) -> bool {
        self.attached || self.keep_in_tray
    }
}

pub fn load(dir: &Path) -> Settings {
    let saved = std::fs::read(dir.join("settings.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
        .unwrap_or_default();
    let default = Settings::default();
    Settings {
        attached: saved["attached"].as_bool().unwrap_or(default.attached),
        keep_in_tray: saved["keep_in_tray"].as_bool().unwrap_or(default.keep_in_tray),
    }
}

pub fn save(dir: &Path, settings: Settings) -> Result<(), String> {
    let text = serde_json::json!({ "attached": settings.attached, "keep_in_tray": settings.keep_in_tray }).to_string();
    std::fs::create_dir_all(dir)
        .and_then(|()| std::fs::write(dir.join("settings.json"), text))
        .map_err(|e| format!("Could not save the setting: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remembers_the_choices() {
        let dir = std::env::temp_dir().join(format!("authizi-settings-{}", std::process::id()));
        assert_eq!(load(&dir), Settings::default());
        for (attached, keep_in_tray) in [(false, true), (true, false), (false, false)] {
            let chosen = Settings { attached, keep_in_tray };
            save(&dir, chosen).unwrap();
            assert_eq!(load(&dir), chosen);
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
}
