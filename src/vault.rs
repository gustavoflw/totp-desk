//! Everything that talks to the official Bitwarden CLI.
//! Secrets go to the CLI through environment variables, never command arguments.
use crate::totp::{Key, parse_key};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde::Deserialize;
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, PoisonError};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};
use zeroize::{Zeroize, Zeroizing};

pub struct Entry {
    pub name: String,
    pub username: String,
    pub key: Result<Key, &'static str>,
}

/// What matching needs to know about a login. Never its password.
pub struct Login {
    pub id: String,
    pub name: String,
    pub username: String,
    /// Host names of its websites.
    pub hosts: Vec<String>,
    /// The authenticator key exactly as stored.
    pub totp: Option<Zeroizing<String>>,
    /// Changes whenever the item does.
    pub revision: String,
}

pub struct Loaded {
    pub entries: Vec<Entry>,
    pub logins: Vec<Login>,
    pub warning: &'static str,
}

fn find_cli() -> Result<PathBuf, String> {
    if let Some(path) = std::env::var_os("BW_PATH") {
        return std::path::absolute(path).map_err(|e| e.to_string());
    }
    let name = if cfg!(windows) { "bw.exe" } else { "bw" };
    let path = std::env::var_os("PATH").unwrap_or_default();
    search_dirs(&path)
        .map(|dir| dir.join(name))
        .find(|file| file.is_file())
        .ok_or_else(|| "Bitwarden CLI (bw) not found. Install it, or set BW_PATH.".into())
}

/// The folders to look for programs in. Relative ones are skipped: they depend on the
/// folder the app was started from, where anyone could have left a `bw`.
fn search_dirs(path: &std::ffi::OsStr) -> impl Iterator<Item = PathBuf> {
    std::env::split_paths(path)
        .chain(["/opt/homebrew/bin", "/usr/local/bin"].map(PathBuf::from))
        .filter(|dir| dir.is_absolute())
}

/// A growing buffer that wipes each allocation it outgrows.
struct SecretBuf(Zeroizing<Vec<u8>>);

impl SecretBuf {
    fn new() -> Self {
        Self(Zeroizing::new(Vec::with_capacity(1 << 16)))
    }
}

impl Write for SecretBuf {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let needed = self.0.len() + bytes.len();
        if needed > self.0.capacity() {
            let mut bigger = Zeroizing::new(Vec::with_capacity(needed * 2));
            bigger.extend_from_slice(&self.0);
            self.0 = bigger;
        }
        self.0.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn drain(mut pipe: impl Read + Send + 'static, prompted: Option<Arc<AtomicBool>>) -> thread::JoinHandle<Zeroizing<Vec<u8>>> {
    thread::spawn(move || {
        let mut all = SecretBuf::new();
        let mut chunk = Zeroizing::new([0u8; 4096]);
        while let Ok(n @ 1..) = pipe.read(&mut chunk[..]) {
            let _ = all.write_all(&chunk[..n]);
            if let Some(flag) = &prompted {
                if String::from_utf8_lossy(&all.0).to_lowercase().contains("master password") {
                    flag.store(true, Ordering::Relaxed);
                }
            }
        }
        all.0
    })
}

/// Runs the CLI and returns its trimmed output. `stop_on_prompt` kills it
/// as soon as it asks for a password nobody can type.
fn run(args: &[&str], env: &[(&str, &str)], seconds: u64, stop_on_prompt: bool) -> Result<Zeroizing<String>, String> {
    run_with_input(args, None, env, seconds, stop_on_prompt)
}

/// `input` is written to the CLI's standard input, where other programs cannot read it.
fn run_with_input(
    args: &[&str],
    input: Option<Zeroizing<String>>,
    env: &[(&str, &str)],
    seconds: u64,
    stop_on_prompt: bool,
) -> Result<Zeroizing<String>, String> {
    let mut command = Command::new(find_cli()?);
    // Apps opened from Finder get a short PATH, and a Homebrew `bw` needs `node` on it.
    let path = std::env::var_os("PATH").unwrap_or_default();
    if let Ok(joined) = std::env::join_paths(search_dirs(&path)) {
        command.env("PATH", joined);
    }
    command
        .args(args)
        .env_remove("BW_RESPONSE")
        .env_remove("BW_QUIET")
        .envs(env.iter().copied())
        .stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut command, 0x0800_0000); // no console window

    let mut child = command.spawn().map_err(|e| format!("Could not start bw: {e}"))?;
    if let (Some(input), Some(mut stdin)) = (input, child.stdin.take()) {
        // On its own thread so a CLI that never reads cannot stall the deadline below.
        thread::spawn(move || {
            let _ = stdin.write_all(input.as_bytes());
        });
    }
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
        let env = [("AUTHIZI_PASSWORD", password), ("BW_NOINTERACTION", "true")];
        run(&["unlock", "--raw", "--passwordenv", "AUTHIZI_PASSWORD"], &env, 60, false)?
    };
    if session.is_empty() {
        return Err("Could not unlock".into());
    }
    Ok(session)
}

/// The parts of a listed item the app uses. Everything else, passwords and notes
/// included, is skipped while reading and never copied.
#[derive(Deserialize)]
struct Item {
    id: Option<String>,
    name: Option<String>,
    #[serde(rename = "revisionDate")]
    revision: Option<String>,
    login: Option<ItemLogin>,
}

#[derive(Deserialize)]
struct ItemLogin {
    username: Option<String>,
    totp: Option<String>,
    uris: Option<Vec<ItemUri>>,
}

#[derive(Deserialize)]
struct ItemUri {
    uri: Option<String>,
}

/// The host name in an address such as `https://user@login.example.com:443/path`.
fn host(uri: &str) -> Option<String> {
    let rest = uri.split_once("://").map_or(uri, |(_, rest)| rest);
    let authority = rest.split(['/', '?', '#']).next()?;
    let host = authority.rsplit('@').next()?.split(':').next()?;
    host.contains('.').then(|| host.to_ascii_lowercase())
}

/// Sorts logins into the list shown and what matching needs.
fn to_loaded(json: &str, warning: &'static str) -> Result<Loaded, String> {
    let items: Vec<Item> = serde_json::from_str(json).map_err(|_| "Could not read the vault list")?;
    let (mut entries, mut logins) = (Vec::new(), Vec::new());
    for item in items {
        let Some(login) = item.login else { continue };
        let name = item.name.unwrap_or_else(|| "(no name)".into());
        let username = login.username.unwrap_or_default();
        let totp = login.totp.map(Zeroizing::new).filter(|s| !s.is_empty());
        if let Some(raw) = &totp {
            entries.push(Entry { name: name.clone(), username: username.clone(), key: parse_key(raw) });
        }
        logins.push(Login {
            id: item.id.unwrap_or_default(),
            name,
            username,
            hosts: login.uris.into_iter().flatten().filter_map(|u| host(u.uri.as_deref()?)).collect(),
            totp,
            revision: item.revision.unwrap_or_default(),
        });
    }
    entries.sort_by_key(|e| e.name.to_lowercase());
    logins.sort_by_key(|l| l.name.to_lowercase());
    Ok(Loaded { entries, logins, warning })
}

/// One use of the CLI at a time, so that locking after one does not cut off another.
static CLI_TURN: Mutex<()> = Mutex::new(());

const NOT_LOCKED: &str = "Could not lock the Bitwarden CLI. Run `bw lock` in a terminal.";

/// Unlocks, does the work, then locks again so the session key stops working, whether
/// or not the work succeeded. Also says whether locking worked.
fn with_session<T>(
    password: &str,
    work: impl FnOnce(&[(&str, &str)]) -> Result<T, String>,
) -> Result<(T, bool), String> {
    let _turn = CLI_TURN.lock().unwrap_or_else(PoisonError::into_inner);
    let session = unlock(password)?;
    let env = [("BW_SESSION", session.as_str()), ("BW_NOINTERACTION", "true")];
    let outcome = work(&env);
    let locked = run(&["lock"], &[("BW_NOINTERACTION", "true")], 30, false).is_ok();
    Ok((outcome?, locked))
}

pub fn load(password: &str) -> Result<Loaded, String> {
    let (mut loaded, locked) = with_session(password, |env| {
        let warning = match run(&["sync"], env, 20, false) {
            Ok(_) => "",
            Err(_) => "Could not sync. Showing the last synced copy.",
        };
        let json = run(&["list", "items"], env, 60, false)?;
        to_loaded(&json, warning)
    })?;
    if !locked {
        loaded.warning = NOT_LOCKED;
    }
    Ok(loaded)
}

pub enum Target {
    /// `revision` is what the person saw when choosing this login.
    Existing { id: String, revision: String },
    New { name: String, username: String },
}

/// One authenticator key to put into one login.
pub struct Change {
    pub target: Target,
    /// An `otpauth://` link.
    pub key: Zeroizing<String>,
    /// Whether the person agreed to replace a different key.
    pub replace: bool,
}

const PREVIOUS_KEY: &str = "Previous authenticator key";

/// Sets the key on a login as the CLI returned it. Everything else stays as it was.
fn set_key(item: &mut Value, revision: &str, key: &str, replace: bool) -> Result<(), String> {
    if !item["login"].is_object() {
        return Err("Not a login".into());
    }
    if item["revisionDate"].as_str().unwrap_or("") != revision {
        return Err("Changed in Bitwarden since it was loaded. Choose it again.".into());
    }
    if item["viewPassword"] == Value::Bool(false) {
        return Err("Your organization does not let you see this login's secrets".into());
    }
    let old = item["login"]["totp"].as_str().filter(|s| !s.is_empty()).map(|s| Zeroizing::new(s.to_owned()));
    if let Some(old) = old {
        if !replace {
            return Err("This login already has a different key".into());
        }
        let kept = json!({ "name": PREVIOUS_KEY, "value": old.as_str(), "type": 1, "linkedId": null });
        match item["fields"].as_array_mut() {
            Some(fields) => fields.push(kept),
            None => item["fields"] = json!([kept]),
        }
    }
    item["login"]["totp"] = key.into();
    Ok(())
}

fn new_login(name: &str, username: &str, key: &str) -> Value {
    json!({
        "type": 1, "name": name, "notes": null, "favorite": false, "fields": [], "reprompt": 0,
        "organizationId": null, "collectionIds": null, "folderId": null,
        "login": { "uris": [], "username": username, "password": null, "totp": key },
    })
}

/// Whether the saved item holds what was sent, including what should not have changed.
fn kept_everything(sent: &Value, saved: &Value) -> bool {
    let count = |item: &Value, pointer: &str| item.pointer(pointer).and_then(Value::as_array).map_or(0, Vec::len);
    ["/login/totp", "/login/password", "/login/username", "/name", "/notes"]
        .iter()
        .all(|p| sent.pointer(p) == saved.pointer(p))
        && ["/login/uris", "/login/fido2Credentials", "/fields", "/attachments"]
            .iter()
            .all(|p| count(sent, p) == count(saved, p))
}

/// The CLI takes items as base64 text.
fn encode(item: &Value) -> Zeroizing<String> {
    let mut json = SecretBuf::new();
    serde_json::to_writer(&mut json, item).expect("writing to memory cannot fail");
    Zeroizing::new(STANDARD.encode(&*json.0))
}

/// An item as the CLI shows it, password and all. Its text is wiped when dropped.
struct Secret(Value);

impl Drop for Secret {
    fn drop(&mut self) {
        fn wipe(value: &mut Value) {
            match value {
                Value::String(text) => text.zeroize(),
                Value::Array(all) => all.iter_mut().for_each(wipe),
                Value::Object(all) => all.values_mut().for_each(wipe),
                _ => {}
            }
        }
        wipe(&mut self.0);
    }
}

type Cli<'a> = dyn Fn(&[&str], Option<Zeroizing<String>>) -> Result<Zeroizing<String>, String> + 'a;

fn parse(json: &str) -> Result<Value, String> {
    serde_json::from_str(json).map_err(|_| "Could not read what bw returned".into())
}

fn apply(cli: &Cli, change: &Change) -> Result<(), String> {
    let (sent, id) = match &change.target {
        Target::Existing { id, revision } => {
            let mut item = Secret(parse(&cli(&["get", "item", id], None)?)?);
            set_key(&mut item.0, revision, &change.key, change.replace)?;
            cli(&["edit", "item", id], Some(encode(&item.0)))?;
            (item, id.clone())
        }
        Target::New { name, username } => {
            let item = Secret(new_login(name, username, &change.key));
            let made = Secret(parse(&cli(&["create", "item"], Some(encode(&item.0)))?)?);
            let id = made.0["id"].as_str().ok_or("bw did not say which item it created")?.to_owned();
            (item, id)
        }
    };
    let saved = Secret(parse(&cli(&["get", "item", &id], None)?)?);
    if !kept_everything(&sent.0, &saved.0) {
        return Err("Saved, but it does not read back as expected. Check this login in Bitwarden.".into());
    }
    Ok(())
}

pub struct Saved {
    /// One result for each change, in order.
    pub results: Vec<Result<(), String>>,
    /// The vault as it is afterwards, if it could be read.
    pub loaded: Option<Loaded>,
}

/// Unlocks, syncs and applies the changes one at a time, then locks the CLI again.
/// Nothing is written unless the sync works, so no newer edit gets overwritten.
pub fn save(password: &str, changes: &[Change]) -> Result<Saved, String> {
    let (mut saved, locked) = with_session(password, |env| {
        run(&["sync"], env, 30, false).map_err(|e| format!("Could not sync, so nothing was saved: {e}"))?;
        let cli = |args: &[&str], input| run_with_input(args, input, env, 60, false);
        let results = changes.iter().map(|change| apply(&cli, change)).collect();
        let loaded = run(&["list", "items"], env, 60, false).and_then(|json| to_loaded(&json, "")).ok();
        Ok(Saved { results, loaded })
    })?;
    if let Some(loaded) = saved.loaded.as_mut().filter(|_| !locked) {
        loaded.warning = NOT_LOCKED;
    }
    Ok(saved)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn loads_only_logins_with_a_key() {
        // SAFETY: this is the only test that touches the environment.
        unsafe { std::env::set_var("BW_PATH", concat!(env!("CARGO_MANIFEST_DIR"), "/demo/fake-bw.sh")) };
        let dir = std::env::temp_dir().join(format!("authizi-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        // SAFETY: as above.
        unsafe { std::env::set_var("FAKE_BW_DIR", &dir) };
        for password in ["", "demo"] {
            let names: Vec<String> = load(password).unwrap().entries.into_iter().map(|e| e.name).collect();
            assert_eq!(names, ["Broken Entry", "Example Bank", "Example Mail"]);
        }
        assert_eq!(load("wrong").err().unwrap(), "Invalid master password.");

        // Saving goes through the real process handling, including standard input.
        let plain = load("demo").unwrap().logins.into_iter().find(|l| l.name == "No 2FA Here").unwrap();
        let change = |target| Change { target, key: Zeroizing::new("GEZDGNBVGY3TQOJQ".into()), replace: false };
        let changes = [
            change(Target::Existing { id: plain.id, revision: plain.revision }),
            change(Target::New { name: "Added".into(), username: "me".into() }),
        ];
        assert!(save("wrong", &changes).is_err());
        let saved = save("demo", &changes).unwrap();
        assert_eq!(saved.results, [Ok(()), Ok(())]);
        assert_eq!(saved.loaded.unwrap().entries.len(), 5);
        // Every successful unlock was followed by a lock.
        assert_eq!(std::fs::read_to_string(dir.join("locks")).unwrap().lines().count(), 4);
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[cfg(test)]
mod save_tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::HashMap;

    const NEW: &str = "otpauth://totp/x?secret=JBSWY3DPEHPK3PXP";

    fn item(totp: Value) -> Value {
        json!({
            "id": "a", "revisionDate": "r1", "name": "Site", "notes": "n",
            "fields": [{ "name": "pin", "value": "1", "type": 1 }],
            "login": { "username": "me", "password": "pw", "totp": totp,
                       "uris": [{ "uri": "https://example.com" }], "fido2Credentials": [{ "keyValue": "k" }] },
        })
    }

    /// A CLI holding items in memory. `log` records the commands.
    fn run_change(start: Value, change: Change) -> (Result<(), String>, Value, Vec<String>) {
        let store = RefCell::new(HashMap::from([("a".to_owned(), start)]));
        let log = RefCell::new(Vec::new());
        let cli = |args: &[&str], input: Option<Zeroizing<String>>| {
            log.borrow_mut().push(args.join(" "));
            let decoded = input.map(|i| serde_json::from_slice::<Value>(&STANDARD.decode(i.as_bytes()).unwrap()).unwrap());
            let mut store = store.borrow_mut();
            let out = match args[0] {
                "get" => store[args[2]].clone(),
                "edit" => {
                    store.insert(args[2].to_owned(), decoded.unwrap());
                    Value::Null
                }
                _ => {
                    let mut made = decoded.unwrap();
                    made["id"] = "b".into();
                    store.insert("b".to_owned(), made.clone());
                    made
                }
            };
            Ok(Zeroizing::new(out.to_string()))
        };
        let result = apply(&cli, &change);
        let after = store.borrow()["a"].clone();
        (result, after, log.into_inner())
    }

    fn existing(revision: &str, replace: bool) -> Change {
        let target = Target::Existing { id: "a".into(), revision: revision.into() };
        Change { target, key: Zeroizing::new(NEW.into()), replace }
    }

    #[test]
    fn adds_a_key_and_changes_nothing_else() {
        let (result, after, log) = run_change(item(Value::Null), existing("r1", false));
        assert_eq!(result, Ok(()));
        assert_eq!(after, item(NEW.into()));
        assert_eq!(log, ["get item a", "edit item a", "get item a"]);
    }

    #[test]
    fn never_overwrites_without_permission() {
        for change in [existing("r1", false), existing("old", true)] {
            let (result, after, log) = run_change(item("OLDKEY".into()), change);
            assert!(result.is_err());
            assert_eq!(after, item("OLDKEY".into()));
            assert_eq!(log, ["get item a"], "nothing may be written");
        }
    }

    #[test]
    fn keeps_a_replaced_key_on_the_item() {
        let (result, after, _) = run_change(item("OLDKEY".into()), existing("r1", true));
        assert_eq!(result, Ok(()));
        assert_eq!(after["login"]["totp"], NEW);
        assert_eq!(after["fields"][0]["name"], "pin");
        assert_eq!((&after["fields"][1]["name"], &after["fields"][1]["value"]), (&json!(PREVIOUS_KEY), &json!("OLDKEY")));
    }

    #[test]
    fn creates_a_login() {
        let target = Target::New { name: "Other".into(), username: "me".into() };
        let change = Change { target, key: Zeroizing::new(NEW.into()), replace: false };
        let (result, _, log) = run_change(item(Value::Null), change);
        assert_eq!(result, Ok(()));
        assert_eq!(log, ["create item", "get item b"]);
    }

    #[test]
    fn keeps_everything_in_a_growing_buffer() {
        let mut buffer = SecretBuf::new();
        let part = [7u8; 50_000];
        for _ in 0..4 {
            buffer.write_all(&part).unwrap();
        }
        assert_eq!(*buffer.0, [part; 4].concat());
    }

    #[test]
    fn reads_host_names() {
        assert_eq!(host("https://me@Login.Example.com:443/a?b"), Some("login.example.com".into()));
        assert_eq!(host("example.com/path"), Some("example.com".into()));
        assert_eq!(host("androidapp"), None);
    }
}
