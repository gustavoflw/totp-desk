#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod totp;
mod vault;

use eframe::egui;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use zeroize::{Zeroize, Zeroizing};

const IDLE_LOCK: Duration = Duration::from_secs(5 * 60);
const CLIPBOARD_CLEAR: Duration = Duration::from_secs(30);

/// Remembers what was copied so it can be removed again, unless replaced meanwhile.
#[derive(Default)]
struct Clipboard {
    held: Arc<Mutex<Held>>,
    generation: Arc<AtomicU64>,
}

/// On Linux the copying app serves the clipboard contents, so the handle has to stay open.
#[derive(Default)]
struct Held {
    board: Option<arboard::Clipboard>,
    copied: String,
}

fn clear_if_unchanged(held: &Mutex<Held>) {
    let Ok(mut held) = held.lock() else { return };
    let Held { board, copied } = &mut *held;
    if let Some(board) = board {
        if !copied.is_empty() && board.get_text().is_ok_and(|text| text == *copied) {
            let _ = board.clear();
        }
    }
    copied.zeroize();
}

impl Clipboard {
    fn copy(&self, code: &str) -> bool {
        let Ok(mut held) = self.held.lock() else { return false };
        if held.board.is_none() {
            held.board = arboard::Clipboard::new().ok();
        }
        if !held.board.as_mut().is_some_and(|board| board.set_text(code).is_ok()) {
            return false;
        }
        held.copied = code.to_owned();
        drop(held);
        let mine = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        let (held, generation) = (self.held.clone(), self.generation.clone());
        thread::spawn(move || {
            thread::sleep(CLIPBOARD_CLEAR);
            if generation.load(Ordering::SeqCst) == mine {
                clear_if_unchanged(&held);
            }
        });
        true
    }
}

impl Drop for Clipboard {
    fn drop(&mut self) {
        clear_if_unchanged(&self.held);
    }
}

enum State {
    Locked,
    Unlocking { result: mpsc::Receiver<Result<vault::Loaded, String>>, with_password: bool },
    Unlocked(Vec<vault::Entry>),
}

struct App {
    state: State,
    password: Zeroizing<String>,
    search: String,
    message: String,
    last_activity: SystemTime,
    focus_search: bool,
    clipboard: Clipboard,
}

impl App {
    fn new() -> Self {
        Self {
            state: State::Locked,
            // Reserved up front so typing does not leave copies behind when the buffer grows.
            password: Zeroizing::new(String::with_capacity(256)),
            search: String::new(),
            message: String::new(),
            last_activity: SystemTime::now(),
            focus_search: false,
            clipboard: Clipboard::default(),
        }
    }

    fn lock(&mut self) {
        self.state = State::Locked;
        self.search.clear();
        self.message = "Locked.".into();
    }

    fn unlock(&mut self, ctx: &egui::Context, password: Zeroizing<String>) {
        let (send, result) = mpsc::channel();
        let ctx = ctx.clone();
        let with_password = !password.is_empty();
        thread::spawn(move || {
            let _ = send.send(vault::load(&password));
            ctx.request_repaint();
        });
        self.state = State::Unlocking { result, with_password };
        self.message = "Unlocking…".into();
    }

    fn locked_view(&mut self, ui: &mut egui::Ui) {
        let busy = matches!(self.state, State::Unlocking { .. });
        let mut submit = None;
        ui.add_enabled_ui(!busy, |ui| {
            ui.add_space(60.0);
            if ui.button("Unlock with Bitwarden desktop app").clicked() {
                self.password.zeroize();
                submit = Some(Zeroizing::new(String::new()));
            }
            ui.add_space(10.0);
            let field = ui.add(
                egui::TextEdit::singleline(&mut *self.password)
                    .password(true)
                    .char_limit(128)
                    .hint_text("or master password")
                    .desired_width(f32::INFINITY),
            );
            let entered = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if (ui.button("Unlock").clicked() || entered) && !self.password.is_empty() {
                submit = Some(Zeroizing::new(self.password.as_str().to_owned()));
                self.password.zeroize();
            }
        });
        if let Some(password) = submit {
            self.unlock(ui.ctx(), password);
        }
    }

    fn unlocked_view(&mut self, ui: &mut egui::Ui) {
        let State::Unlocked(entries) = &self.state else { return };
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let mut lock = false;
        let mut chosen = None;
        let mut enter = false;

        ui.horizontal(|ui| {
            lock = ui.button("Lock").clicked();
            let field = ui.add(egui::TextEdit::singleline(&mut self.search).hint_text("Search").desired_width(f32::INFINITY));
            if std::mem::take(&mut self.focus_search) {
                field.request_focus();
            }
            enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        });
        ui.separator();

        let query = self.search.trim().to_lowercase();
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            for entry in entries.iter().filter(|e| format!("{} {}", e.name, e.username).to_lowercase().contains(&query)) {
                let (code, left) = match &entry.key {
                    Ok(key) => {
                        let (code, left) = key.code(now);
                        (code, format!("{left}s"))
                    }
                    Err(_) => ("bad key".to_owned(), String::new()),
                };
                let label = format!("{}\n{}", entry.name, entry.username);
                let button = egui::Button::new(label)
                    .right_text(egui::RichText::new(format!("{code}  {left:>4}")).monospace().size(18.0))
                    .wrap()
                    .min_size(egui::vec2(ui.available_width(), 44.0));
                let clicked = ui.add(button).clicked();
                if (clicked || std::mem::take(&mut enter)) && entry.key.is_ok() {
                    chosen = Some((code, entry.name.clone()));
                }
            }
        });

        if let Some((code, name)) = chosen {
            self.message = if self.clipboard.copy(&code) {
                format!("Copied {name}. Clipboard clears in 30s.")
            } else {
                "Could not use the clipboard.".into()
            };
        }
        if lock {
            self.lock();
        }
    }
}

impl eframe::App for App {
    // Runs before drawing, including while the window is hidden.
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let idle = self.last_activity.elapsed().map_or(true, |idle| idle >= IDLE_LOCK);
        if matches!(self.state, State::Unlocked(_)) && idle {
            self.lock();
        }
        // Wall-clock time, so time spent asleep counts as idle. Checked before new input is counted.
        if ctx.input(|i| !i.events.is_empty()) {
            self.last_activity = SystemTime::now();
        }

        if let State::Unlocking { result, with_password } = &self.state {
            let with_password = *with_password;
            match result.try_recv() {
                Ok(Ok(loaded)) => {
                    self.message = if loaded.entries.is_empty() {
                        "No logins with an authenticator key found.".into()
                    } else {
                        loaded.warning.into()
                    };
                    self.state = State::Unlocked(loaded.entries);
                    self.last_activity = SystemTime::now();
                    self.focus_search = true;
                }
                Ok(Err(error)) => {
                    self.state = State::Locked;
                    self.message = if with_password { error } else { "Desktop unlock unavailable. Use your master password.".into() };
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.state = State::Locked;
                    self.message = "Unlock failed.".into();
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        ctx.request_repaint_after(Duration::from_millis(500));
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        egui::CentralPanel::default().show(ui, |ui| {
            if !self.message.is_empty() {
                ui.label(&self.message);
                ui.separator();
            }
            if matches!(self.state, State::Unlocked(_)) {
                self.unlocked_view(ui);
            } else {
                self.locked_view(ui);
            }
        });
    }
}

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size([420.0, 600.0]).with_min_inner_size([340.0, 300.0]),
        ..Default::default()
    };
    eframe::run_native("TOTP Desk", options, Box::new(|_| Ok(Box::new(App::new()))))
}
