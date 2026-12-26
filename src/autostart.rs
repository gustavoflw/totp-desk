//! Starting the app when the person logs in. The system's own list is the only record.

/// Passed to the app when the system starts it, so it opens in the tray.
pub const HIDDEN: &str = "--hidden";

#[cfg(target_os = "macos")]
mod system {
    use super::HIDDEN;
    use std::path::{Path, PathBuf};

    fn file() -> Option<PathBuf> {
        Some(PathBuf::from(std::env::var_os("HOME")?).join("Library/LaunchAgents/local.authizi.plist"))
    }

    pub fn enabled() -> bool {
        file().is_some_and(|file| file.exists())
    }

    pub(super) fn plist(program: &str) -> String {
        let program = program.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>Label</key><string>local.authizi</string>
  <key>ProgramArguments</key><array><string>{program}</string><string>{HIDDEN}</string></array>
  <key>RunAtLoad</key><true/>
  <key>ProcessType</key><string>Interactive</string>
</dict></plist>
"#
        )
    }

    pub fn set(on: bool, program: &Path) -> Result<(), String> {
        let file = file().ok_or("No home folder")?;
        if !on {
            return match std::fs::remove_file(file) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
                _ => Ok(()),
            };
        }
        let program = program.to_str().ok_or("The app's location cannot be written down")?;
        // A copy run from the disk image, or from quarantine, will not be there next time.
        if program.starts_with("/Volumes/") || program.contains("/AppTranslocation/") {
            return Err("Move Authizi to Applications first".into());
        }
        file.parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| std::fs::write(&file, plist(program)))
            .map_err(|e| e.to_string())
    }
}

#[cfg(windows)]
mod system {
    use super::HIDDEN;
    use std::os::windows::process::CommandExt;
    use std::path::{Path, PathBuf};
    use std::process::Command;

    const RUN: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";

    fn reg(args: &[&str]) -> Result<bool, String> {
        let root = std::env::var_os("SystemRoot").ok_or("No Windows folder")?;
        Command::new(PathBuf::from(root).join(r"System32\reg.exe"))
            .args(args)
            .creation_flags(0x0800_0000) // no console window
            .output()
            .map(|out| out.status.success())
            .map_err(|e| e.to_string())
    }

    pub fn enabled() -> bool {
        reg(&["query", RUN, "/v", "Authizi"]) == Ok(true)
    }

    pub fn set(on: bool, program: &Path) -> Result<(), String> {
        let done = if on {
            let command = format!("\"{}\" {HIDDEN}", program.display());
            reg(&["add", RUN, "/v", "Authizi", "/t", "REG_SZ", "/d", &command, "/f"])?
        } else {
            !enabled() || reg(&["delete", RUN, "/v", "Authizi", "/f"])?
        };
        if done { Ok(()) } else { Err("Windows did not accept the change".into()) }
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
mod system {
    use super::HIDDEN;
    use std::path::{Path, PathBuf};

    fn file() -> Option<PathBuf> {
        Some(crate::settings::dir()?.parent()?.join("autostart/authizi.desktop"))
    }

    pub fn enabled() -> bool {
        file().is_some_and(|file| file.exists())
    }

    pub fn set(on: bool, program: &Path) -> Result<(), String> {
        let file = file().ok_or("No home folder")?;
        if !on {
            return match std::fs::remove_file(file) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
                _ => Ok(()),
            };
        }
        // An AppImage runs from a temporary folder; this says where the image itself is.
        let program = std::env::var_os("APPIMAGE").map_or_else(|| program.to_owned(), PathBuf::from);
        let program = program.to_str().ok_or("The app's location cannot be written down")?;
        // Quoting as the desktop entry format asks for.
        let mut quoted = String::new();
        for c in program.chars() {
            match c {
                '"' | '`' | '$' | '\\' => quoted.extend(['\\', '\\', c]),
                '%' => quoted.push_str("%%"),
                '\n' => return Err("The app's location cannot be written down".into()),
                c => quoted.push(c),
            }
        }
        let entry = format!("[Desktop Entry]\nType=Application\nName=Authizi\nExec=\"{quoted}\" {HIDDEN}\nTerminal=false\n");
        file.parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| std::fs::write(&file, entry))
            .map_err(|e| e.to_string())
    }
}

pub use system::enabled;

pub fn set(on: bool) -> Result<(), String> {
    let program = std::env::current_exe().map_err(|e| e.to_string())?;
    system::set(on, &program).map_err(|e| format!("Could not change what starts at login: {e}"))
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    #[test]
    fn writes_an_escaped_launch_agent() {
        let plist = super::system::plist("/A & B/<x>");
        assert!(plist.contains("<string>/A &amp; B/&lt;x&gt;</string><string>--hidden</string>"));
    }
}
