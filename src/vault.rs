//! Everything that talks to the official Bitwarden CLI.
//! Secrets go to the CLI through environment variables, never command arguments.
use crate::totp::{Key, parse_key};
use serde_json::Value;
use std::io::Read;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};
use zeroize::Zeroizing;

pub struct Entry {
    pub name: String,
    pub username: String,
    pub key: Result<Key, &'static str>,
}

pub struct Loaded {
    pub entries: Vec<Entry>,
    pub warning: &'static str,
}

fn find_cli() -> Result<PathBuf, String> {
    if let Some(path) = std::env::var_os("BW_PATH") {
        return std::path::absolute(path).map_err(|e| e.to_string());
    }
    let name = if cfg!(windows) { "bw.exe" } else { "bw" };
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .chain(["/opt/homebrew/bin", "/usr/local/bin"].map(PathBuf::from))
        .map(|dir| dir.join(name))
        .find(|file| file.is_file())
        .ok_or_else(|| "Bitwarden CLI (bw) not found. Install it, or set BW_PATH.".into())
}

fn drain(mut pipe: impl Read + Send + 'static, prompted: Option<Arc<AtomicBool>>) -> thread::JoinHandle<Zeroizing<Vec<u8>>> {
    thread::spawn(move || {
        let mut all = Zeroizing::new(Vec::new());
        let mut chunk = Zeroizing::new([0u8; 4096]);
        while let Ok(n @ 1..) = pipe.read(&mut chunk[..]) {
            all.extend_from_slice(&chunk[..n]);
            if let Some(flag) = &prompted {
                if String::from_utf8_lossy(&all).to_lowercase().contains("master password") {
                    flag.store(true, Ordering::Relaxed);
                }
            }
        }
        all
    })
}

/// Runs the CLI and returns its trimmed output. `stop_on_prompt` kills it
/// as soon as it asks for a password nobody can type.
fn run(args: &[&str], env: &[(&str, &str)], seconds: u64, stop_on_prompt: bool) -> Result<Zeroizing<String>, String> {
    let mut command = Command::new(find_cli()?);
    // Apps opened from Finder get a short PATH, and a Homebrew `bw` needs `node` on it.
    let path = std::env::var_os("PATH").unwrap_or_default();
    let dirs = std::env::split_paths(&path).chain(["/opt/homebrew/bin", "/usr/local/bin"].map(PathBuf::from));
    if let Ok(joined) = std::env::join_paths(dirs) {
        command.env("PATH", joined);
    }
    command
        .args(args)
        .env_remove("BW_RESPONSE")
        .env_remove("BW_QUIET")
        .envs(env.iter().copied())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut command, 0x0800_0000); // no console window

    let mut child = command.spawn().map_err(|e| format!("Could not start bw: {e}"))?;
    let prompted = Arc::new(AtomicBool::new(false));
    let out = drain(child.stdout.take().expect("piped"), None);
    let err = drain(child.stderr.take().expect("piped"), stop_on_prompt.then(|| prompted.clone()));

    let deadline = Instant::now() + Duration::from_secs(seconds);
    let status = loop {
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            break Some(status);
        }
        if Instant::now() > deadline || prompted.load(Ordering::Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            break None;
        }
        thread::sleep(Duration::from_millis(30));
    };
    let out = out.join().map_err(|_| "Could not read from bw")?;
    let err = err.join().map_err(|_| "Could not read from bw")?;

    if status.is_some_and(|s| s.success()) {
        let text = std::str::from_utf8(&out).map_err(|_| "bw returned invalid text")?;
        Ok(Zeroizing::new(text.trim().to_owned()))
    } else {
        let message = String::from_utf8_lossy(&err);
        Err(message.trim().lines().last().unwrap_or("Bitwarden CLI did not finish").to_owned())
    }
}

/// With no password, the CLI asks the Bitwarden desktop app for Touch ID / Windows Hello.
fn unlock(password: &str) -> Result<Zeroizing<String>, String> {
    let session = if password.is_empty() {
        run(&["unlock", "--raw"], &[("BW_NOINTERACTION", "false")], 60, true)?
    } else {
        let env = [("TOTP_DESK_PASSWORD", password), ("BW_NOINTERACTION", "true")];
        run(&["unlock", "--raw", "--passwordenv", "TOTP_DESK_PASSWORD"], &env, 60, false)?
    };
    if session.is_empty() {
        return Err("Could not unlock".into());
    }
    Ok(session)
}

/// Keeps only logins that have an authenticator key; passwords are dropped here.
fn to_entries(json: &str) -> Result<Vec<Entry>, String> {
    let items: Vec<Value> = serde_json::from_str(json).map_err(|_| "Could not read the vault list")?;
    let mut entries: Vec<Entry> = items
        .iter()
        .filter_map(|item| {
            let raw = item["login"]["totp"].as_str().filter(|s| !s.is_empty())?;
            Some(Entry {
                name: item["name"].as_str().unwrap_or("(no name)").to_owned(),
                username: item["login"]["username"].as_str().unwrap_or("").to_owned(),
                key: parse_key(raw),
            })
        })
        .collect();
    entries.sort_by_key(|e| e.name.to_lowercase());
    Ok(entries)
}

pub fn load(password: &str) -> Result<Loaded, String> {
    let session = unlock(password)?;
    let env = [("BW_SESSION", session.as_str()), ("BW_NOINTERACTION", "true")];
    let warning = match run(&["sync"], &env, 20, false) {
        Ok(_) => "",
        Err(_) => "Could not sync. Showing the last synced copy.",
    };
    let json = run(&["list", "items"], &env, 60, false)?;
    Ok(Loaded { entries: to_entries(&json)?, warning })
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn loads_only_logins_with_a_key() {
        // SAFETY: this is the only test that touches the environment.
        unsafe { std::env::set_var("BW_PATH", concat!(env!("CARGO_MANIFEST_DIR"), "/demo/fake-bw.sh")) };
        for password in ["", "demo"] {
            let names: Vec<String> = load(password).unwrap().entries.into_iter().map(|e| e.name).collect();
            assert_eq!(names, ["Broken Entry", "Example Bank", "Example Mail"]);
        }
        assert_eq!(load("wrong").err().unwrap(), "Invalid master password.");
    }
}
