#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod import;
mod import_view;
mod matching;
mod theme;
mod totp;
mod vault;

use eframe::egui;
use std::cell::RefCell;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use zeroize::{Zeroize, Zeroizing};

const IDLE_LOCK: Duration = Duration::from_secs(5 * 60);
const CLIPBOARD_CLEAR: Duration = Duration::from_secs(30);
/// How long a row says "Copied".
const COPIED_FLASH: Duration = Duration::from_secs(2);

/// Remembers what was copied so it can be removed again, unless replaced meanwhile.
#[derive(Default)]
struct Clipboard {
    held: Arc<Mutex<Held>>,
    generation: Arc<AtomicU64>,
    /// What was last copied and when, for the countdown on screen.
    last: RefCell<Option<(String, Instant)>>,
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
    /// What is still waiting to be cleared, and in how many seconds.
    fn pending(&self) -> Option<(String, u64)> {
        let last = self.last.borrow();
        let (label, at) = last.as_ref()?;
        let left = CLIPBOARD_CLEAR.checked_sub(at.elapsed())?;
        Some((label.clone(), left.as_secs_f32().ceil() as u64))
    }

    fn copy(&self, code: &str, label: &str) -> bool {
        let Ok(mut held) = self.held.lock() else { return false };
        if held.board.is_none() {
            held.board = arboard::Clipboard::new().ok();
        }
        if !held.board.as_mut().is_some_and(|board| board.set_text(code).is_ok()) {
            return false;
        }
        held.copied = code.to_owned();
        drop(held);
        *self.last.borrow_mut() = Some((label.to_owned(), Instant::now()));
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

#[derive(Clone, Copy)]
enum Tone {
    Info,
    Warning,
    Error,
}

struct App {
    state: State,
    /// Every login's name and key, for matching scanned keys. Empty while locked.
    logins: Vec<vault::Login>,
    /// The QR import screen, while it is open.
    import: Option<import_view::ImportView>,
    password: Zeroizing<String>,
    search: String,
    message: String,
    tone: Tone,
    /// Index of the entry just copied, and when.
    copied: Option<(usize, Instant)>,
    last_activity: SystemTime,
    focus_search: bool,
    clipboard: Clipboard,
}

impl App {
    fn new() -> Self {
        Self {
            state: State::Locked,
            logins: Vec::new(),
            import: None,
            // Reserved up front so typing does not leave copies behind when the buffer grows.
            password: Zeroizing::new(String::with_capacity(256)),
            search: String::new(),
            message: String::new(),
            tone: Tone::Info,
            copied: None,
            last_activity: SystemTime::now(),
            focus_search: false,
            clipboard: Clipboard::default(),
        }
    }

    fn say(&mut self, tone: Tone, message: impl Into<String>) {
        self.tone = tone;
        self.message = message.into();
    }

    fn lock(&mut self) {
        self.state = State::Locked;
        self.search.clear();
        self.copied = None;
        self.import = None;
        self.logins.clear();
        self.say(Tone::Info, "Locked.");
    }

    fn message_label(&self, ui: &mut egui::Ui) {
        let p = theme::palette(ui);
        let color = match self.tone {
            Tone::Info => p.muted,
            Tone::Warning => p.warning,
            Tone::Error => p.danger,
        };
        ui.label(egui::RichText::new(&self.message).color(color));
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
        self.say(Tone::Info, "Unlocking…");
    }

    fn locked_view(&mut self, ui: &mut egui::Ui) {
        let p = theme::palette(ui);
        let busy = matches!(self.state, State::Unlocking { .. });
        let mut submit = None;
        ui.vertical_centered(|ui| {
            ui.add_space((ui.available_height() * 0.12).max(8.0));
            theme::logo(ui, 88.0);
            ui.add_space(8.0);
            ui.label(egui::RichText::new("Authizi").size(26.0).strong().color(p.text));
            ui.label(egui::RichText::new("Your Bitwarden 2FA codes").color(p.muted));
            ui.add_space(24.0);

            ui.set_max_width(ui.available_width().min(300.0));
            let size = egui::vec2(ui.available_width(), 38.0);
            ui.add_enabled_ui(!busy, |ui| {
                let text = egui::RichText::new(SYSTEM_UNLOCK.0).strong().color(p.on_accent);
                if ui.add(egui::Button::new(text).fill(p.accent).min_size(size)).clicked() {
                    self.password.zeroize();
                    submit = Some(Zeroizing::new(String::new()));
                }
                ui.label(egui::RichText::new(SYSTEM_UNLOCK.1).small().color(p.muted));
                ui.add_space(8.0);
                ui.label(egui::RichText::new("or").small().color(p.muted));
                let field = ui.add(
                    egui::TextEdit::singleline(&mut *self.password)
                        .password(true)
                        .char_limit(128)
                        .hint_text("Bitwarden master password")
                        .margin(egui::Margin::symmetric(10, 9))
                        .desired_width(f32::INFINITY),
                );
                let entered = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                let unlock = ui.add_enabled(!self.password.is_empty(), egui::Button::new("Unlock").min_size(size));
                if (unlock.clicked() || entered) && !self.password.is_empty() {
                    submit = Some(Zeroizing::new(self.password.as_str().to_owned()));
                    self.password.zeroize();
                }
            });

            ui.add_space(12.0);
            if busy {
                ui.add(egui::Spinner::new().color(p.accent));
            }
            if !self.message.is_empty() {
                self.message_label(ui);
            }
            ui.add_space(12.0);
            if !busy && ui.link("Import from a QR code image").clicked() {
                self.import = Some(Default::default());
            }
        });
        if let Some(password) = submit {
            self.unlock(ui.ctx(), password);
        }
    }

    fn unlocked_view(&mut self, ui: &mut egui::Ui) {
        let State::Unlocked(entries) = &self.state else { return };
        let p = theme::palette(ui);
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64());
        let flashing = self.copied.filter(|(_, at)| at.elapsed() < COPIED_FLASH).map(|(index, _)| index);
        let mut lock = false;
        let mut import = false;
        let mut chosen = None;
        let mut enter = false;

        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                lock = ui.button("Lock").clicked();
                import = ui.button("Import").on_hover_text("Read keys from a QR code image").clicked();
                let field = ui.add(
                    egui::TextEdit::singleline(&mut self.search)
                        .hint_text("Search")
                        .margin(egui::Margin::symmetric(10, 8))
                        .desired_width(f32::INFINITY),
                );
                if std::mem::take(&mut self.focus_search) {
                    field.request_focus();
                }
                enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            });
        });
        ui.add_space(4.0);
        if !self.message.is_empty() {
            self.message_label(ui);
        }

        let query = self.search.trim().to_lowercase();
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            let mut shown = 0;
            for (index, entry) in entries.iter().enumerate() {
                if !format!("{} {}", entry.name, entry.username).to_lowercase().contains(&query) {
                    continue;
                }
                shown += 1;
                let code = entry.key.as_ref().ok().map(|key| {
                    let period = key.period();
                    let (code, left) = key.code(now as u64);
                    let fraction = (1.0 - (now % period as f64) / period as f64) as f32;
                    (code, left, fraction)
                });
                let clicked = entry_row(ui, entry, code.as_ref(), flashing == Some(index));
                if clicked || std::mem::take(&mut enter) {
                    if let Some((code, ..)) = code {
                        chosen = Some((index, code, entry.name.clone()));
                    }
                }
            }
            if shown == 0 && !entries.is_empty() {
                ui.vertical_centered(|ui| {
                    ui.add_space(32.0);
                    ui.label(egui::RichText::new("No matches").color(p.muted));
                });
            }
        });

        if let Some((index, code, name)) = chosen {
            if self.clipboard.copy(&code, &name) {
                self.copied = Some((index, Instant::now()));
                self.say(Tone::Info, "");
            } else {
                self.say(Tone::Error, "Could not use the clipboard.");
            }
        }
        if import {
            self.import = Some(Default::default());
        }
        if lock {
            self.lock();
        }
    }
}

/// A highlighted bar saying what is on the clipboard and for how much longer.
fn clipboard_strip(ui: &mut egui::Ui, label: &str, left: u64) {
    let p = theme::palette(ui);
    let frame = egui::Frame::new()
        .fill(p.accent.gamma_multiply(0.16))
        .stroke(egui::Stroke::new(1.0, p.accent.gamma_multiply(0.5)))
        .corner_radius(8)
        .inner_margin(egui::Margin::symmetric(12, 7));
    frame.show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(egui::RichText::new(format!("clears in {left}s")).monospace().color(p.accent));
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    let text = egui::RichText::new(format!("✔ Copied {label}")).color(p.text);
                    ui.add(egui::Label::new(text).truncate());
                });
            });
        });
    });
}

/// The button names what the person actually does, and the line under it who asks.
/// On Linux the prompt depends on the system, so no particular one is promised.
const SYSTEM_UNLOCK: (&str, &str) = if cfg!(target_os = "macos") {
    ("Unlock with Touch ID", "Your Bitwarden desktop app confirms it")
} else if cfg!(windows) {
    ("Unlock with Windows Hello", "Your Bitwarden desktop app confirms it")
} else {
    ("Unlock with Bitwarden desktop app", "Confirm with your system when asked")
};

/// Splits a code in two halves so it is easier to read and type.
fn grouped(code: &str) -> String {
    if code.len() < 6 {
        return code.to_owned();
    }
    let (first, second) = code.split_at(code.len() / 2);
    format!("{first} {second}")
}

/// One account: name on the left, code and countdown ring on the right.
/// `code` is the code, the seconds left and the fraction of its life left.
fn entry_row(ui: &mut egui::Ui, entry: &vault::Entry, code: Option<&(String, u64, f32)>, copied: bool) -> bool {
    let p = theme::palette(ui);
    let sense = if code.is_some() { egui::Sense::click() } else { egui::Sense::hover() };
    let (rect, response) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 60.0), sense);
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::Role::Button, code.is_some(), format!("{} {}", entry.name, entry.username))
    });
    if !ui.is_rect_visible(rect) {
        return response.clicked();
    }

    let active = code.is_some() && (response.hovered() || response.has_focus());
    let border = if active || copied { p.accent } else { p.border };
    let fill = if active { p.card_hover } else { p.card };
    let painter = ui.painter();
    painter.rect(rect, 10.0, fill, egui::Stroke::new(1.0, border), egui::StrokeKind::Inside);

    let inner = rect.shrink2(egui::vec2(14.0, 0.0));
    let right = match code {
        Some((code, left, fraction)) => {
            let urgency = match left {
                0..=5 => Some(p.danger),
                6..=10 => Some(p.warning),
                _ => None,
            };
            let center = egui::pos2(inner.right() - 14.0, rect.center().y);
            painter.circle_stroke(center, 13.0, egui::Stroke::new(3.0, p.border));
            theme::arc(painter, center, 13.0, *fraction, egui::Stroke::new(3.0, urgency.unwrap_or(p.accent)));
            painter.text(center, egui::Align2::CENTER_CENTER, left, egui::FontId::proportional(11.0), p.muted);
            painter
                .text(
                    egui::pos2(center.x - 26.0, rect.center().y),
                    egui::Align2::RIGHT_CENTER,
                    grouped(code),
                    egui::FontId::monospace(22.0),
                    urgency.unwrap_or(p.text),
                )
                .left()
        }
        None => painter
            .text(inner.right_center(), egui::Align2::RIGHT_CENTER, "Invalid key", egui::FontId::proportional(13.0), p.danger)
            .left(),
    };

    let width = (right - inner.left() - 12.0).max(0.0);
    let line = |y: f32, text: &str, size: f32, color: egui::Color32| {
        let mut job = egui::text::LayoutJob::simple_singleline(text.to_owned(), egui::FontId::proportional(size), color);
        job.wrap = egui::text::TextWrapping::truncate_at_width(width);
        let galley = painter.layout_job(job);
        painter.galley(egui::pos2(inner.left(), y - galley.size().y / 2.0), galley, color);
    };
    let (detail, detail_color) = if copied { ("✔ Copied", p.accent) } else { (entry.username.as_str(), p.muted) };
    let name_color = if code.is_some() { p.text } else { p.muted };
    if detail.is_empty() {
        line(rect.center().y, &entry.name, 15.0, name_color);
    } else {
        line(rect.center().y - 9.0, &entry.name, 15.0, name_color);
        line(rect.center().y + 11.0, detail, 12.0, detail_color);
    }

    let clicked = response.clicked();
    if code.is_some() {
        response.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text("Click to copy");
    }
    clicked
}

impl eframe::App for App {
    // Runs before drawing, including while the window is hidden.
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let idle = self.last_activity.elapsed().map_or(true, |idle| idle >= IDLE_LOCK);
        if (matches!(self.state, State::Unlocked(_)) || self.import.is_some()) && idle {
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
                    if loaded.entries.is_empty() {
                        self.say(Tone::Info, "No logins with an authenticator key found.");
                    } else {
                        self.say(Tone::Warning, loaded.warning);
                    }
                    self.logins = loaded.logins;
                    self.state = State::Unlocked(loaded.entries);
                    if let Some(import) = &mut self.import {
                        import.waiting_for_unlock = false;
                    }
                    self.last_activity = SystemTime::now();
                    self.focus_search = true;
                }
                Ok(Err(error)) => {
                    self.state = State::Locked;
                    if with_password {
                        self.say(Tone::Error, error);
                    } else {
                        self.say(Tone::Warning, "That did not work. Check the Bitwarden app, or use your master password.");
                    }
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.state = State::Locked;
                    self.say(Tone::Error, "Unlock failed.");
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        let dropped: Vec<_> = ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_owned()).collect());
        if !dropped.is_empty() {
            self.import.get_or_insert_default().read_files(ctx, dropped);
        }
        if let Some(import) = &mut self.import {
            import.poll();
        }

        // Often enough for the countdown rings to move smoothly.
        let counting = matches!(self.state, State::Unlocked(_)) || self.clipboard.pending().is_some();
        let delay = if counting { 100 } else { 500 };
        ctx.request_repaint_after(Duration::from_millis(delay));
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let frame = egui::Frame::central_panel(ui.style()).inner_margin(14);
        egui::CentralPanel::default().frame(frame).show(ui, |ui| {
            if let Some((label, left)) = self.clipboard.pending() {
                clipboard_strip(ui, &label, left);
            }
            let unlocked = matches!(self.state, State::Unlocked(_));
            let mut reloaded = None;
            if let Some(import) = self.import.as_mut().filter(|i| unlocked || !i.waiting_for_unlock) {
                match import.show(ui, &self.clipboard, unlocked.then_some(self.logins.as_slice())) {
                    import_view::Event::None => {}
                    import_view::Event::Close => self.import = None,
                    import_view::Event::Reloaded(loaded) => reloaded = Some(loaded),
                }
                if let Some(loaded) = reloaded {
                    self.logins = loaded.logins;
                    self.state = State::Unlocked(loaded.entries);
                }
            } else if matches!(self.state, State::Unlocked(_)) {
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
    eframe::run_native("Authizi", options, Box::new(|cc| {
        theme::install(&cc.egui_ctx);
        Ok(Box::new(App::new()))
    }))
}
