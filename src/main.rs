#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod autostart;
mod background;
mod camera;
mod import;
mod import_view;
mod matching;
mod screen_lock;
mod settings;
mod theme;
mod totp;
mod tray;
mod vault;
mod window;

use eframe::egui;
use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use zeroize::{Zeroize, Zeroizing};

const IDLE_LOCK: Duration = Duration::from_secs(5 * 60);
const CLIPBOARD_CLEAR: Duration = Duration::from_secs(30);
/// How long a row says "Copied".
const COPIED_FLASH: Duration = Duration::from_secs(2);
/// How long the padlock takes to open after unlocking, or to close after locking.
const PADLOCK: Duration = Duration::from_millis(800);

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
    copied: Zeroizing<String>,
}

fn clear_if_unchanged(held: &Mutex<Held>) {
    let Ok(mut held) = held.lock() else { return };
    let Held { board, copied } = &mut *held;
    if let Some(board) = board {
        if !copied.is_empty() && board.get_text().is_ok_and(|text| *Zeroizing::new(text) == **copied) {
            let _ = board.clear();
        }
    }
    copied.zeroize();
}

/// Puts text on the clipboard, asking clipboard history tools (and on Windows, cloud
/// sync) to leave it out. It is a request: not every tool honours it.
fn set_secret_text(board: &mut arboard::Clipboard, text: &str) -> Result<(), arboard::Error> {
    #[cfg(target_os = "macos")]
    use arboard::SetExtApple;
    #[cfg(all(unix, not(target_os = "macos")))]
    use arboard::SetExtLinux;
    #[cfg(windows)]
    use arboard::SetExtWindows;

    let set = board.set().exclude_from_history();
    #[cfg(windows)]
    let set = set.exclude_from_cloud().exclude_from_monitoring();
    set.text(text)
}

impl Clipboard {
    /// What is still waiting to be cleared, and in how many seconds.
    /// Also the fraction of the time that remains.
    fn pending(&self) -> Option<(String, u64, f32)> {
        let last = self.last.borrow();
        let (label, at) = last.as_ref()?;
        let left = CLIPBOARD_CLEAR.checked_sub(at.elapsed())?;
        let fraction = left.as_secs_f32() / CLIPBOARD_CLEAR.as_secs_f32();
        Some((label.clone(), left.as_secs_f32().ceil() as u64, fraction))
    }

    fn copy(&self, code: &str, label: &str) -> bool {
        let Ok(mut held) = self.held.lock() else { return false };
        if held.board.is_none() {
            held.board = arboard::Clipboard::new().ok();
        }
        if !held.board.as_mut().is_some_and(|board| set_secret_text(board, code).is_ok()) {
            return false;
        }
        held.copied = Zeroizing::new(code.to_owned());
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
    /// When the vault opened, while the padlock animation plays.
    opening: Option<Instant>,
    /// The vault being read again, while the list stays on screen.
    refreshing: Option<mpsc::Receiver<Result<vault::Loaded, String>>>,
    /// When it was locked, while the same animation plays backwards.
    closing: Option<Instant>,
    last_activity: SystemTime,
    focus_search: bool,
    clipboard: Clipboard,
    /// Set by the screen lock watcher.
    screen_locked: Arc<AtomicBool>,
    background: background::Background,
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
            opening: None,
            closing: None,
            refreshing: None,
            last_activity: SystemTime::now(),
            focus_search: false,
            clipboard: Clipboard::default(),
            screen_locked: Arc::default(),
            background: Default::default(),
        }
    }

    fn say(&mut self, tone: Tone, message: impl Into<String>) {
        self.tone = tone;
        self.message = message.into();
    }

    fn lock(&mut self) {
        self.closing = matches!(self.state, State::Unlocked(_)).then(Instant::now);
        self.refreshing = None;
        self.state = State::Locked;
        self.password.zeroize();
        self.search.clear();
        self.copied = None;
        self.opening = None;
        self.import = None;
        self.logins.clear();
        self.say(Tone::Info, "Locked.");
    }

    /// Reads the vault again. The session is never kept, so this unlocks through the desktop app.
    fn refresh(&mut self, ctx: &egui::Context) {
        let (send, result) = mpsc::channel();
        let ctx = ctx.clone();
        thread::spawn(move || {
            let _ = send.send(vault::load(""));
            ctx.request_repaint();
        });
        self.refreshing = Some(result);
        self.say(Tone::Info, "Refreshing…");
    }

    fn poll_refresh(&mut self) {
        let Some(result) = &self.refreshing else { return };
        let outcome = match result.try_recv() {
            Ok(outcome) => outcome,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => Err(String::new()),
        };
        self.refreshing = None;
        match outcome {
            Ok(loaded) => {
                self.say(Tone::Warning, loaded.warning);
                self.copied = None;
                self.logins = loaded.logins;
                self.state = State::Unlocked(loaded.entries);
            }
            Err(_) => self.say(Tone::Warning, "Could not refresh. To use your master password, lock and unlock again."),
        }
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

    /// The unlock screen's header alone, while the padlock opens or closes.
    fn padlock_view(ui: &mut egui::Ui, progress: f32) {
        ui.vertical_centered(|ui| {
            heading(ui, progress);
        });
    }

    fn locked_view(&mut self, ui: &mut egui::Ui) {
        let p = theme::palette(ui);
        let busy = matches!(self.state, State::Unlocking { .. });
        let mut submit = None;
        ui.vertical_centered(|ui| {
            heading(ui, 0.0);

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
                let field = password_field(
                    ui,
                    egui::TextEdit::singleline(&mut *self.password)
                        .hint_text("Bitwarden master password")
                        .margin(egui::Margin::symmetric(10, 9)),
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
            let link = egui::Button::new((theme::icon(14.0, |p, r, _| theme::authenticator_mark(p, r)), "Import from Google Authenticator")).frame(false);
            if !busy && ui.add(link).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                self.import = Some(Default::default());
            }
            let settings = egui::Button::new("⚙ Settings").frame(false);
            if !busy && ui.add(settings).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                self.background.open_settings();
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
        let mut refresh = false;
        let mut settings = false;
        let refreshing = self.refreshing.is_some();
        let mut chosen = None;
        let mut enter = false;

        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let padlock = theme::icon(14.0, |p, r, color| theme::padlock(p, r, 0.0, color));
                lock = ui.add(egui::Button::new((padlock, "Lock"))).on_hover_text("Lock the vault").clicked();
                let mark = theme::icon(14.0, |p, r, _| theme::authenticator_mark(p, r));
                import = ui
                    .add(egui::Button::new((mark, "Import")))
                    .on_hover_text("Import accounts from Google Authenticator")
                    .clicked();
                settings = ui.add(egui::Button::new("⚙")).on_hover_text("Settings").clicked();
                let arrow = theme::icon(14.0, theme::refresh);
                let button = ui.add_enabled(!refreshing, egui::Button::new(arrow));
                button.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, !refreshing, "Refresh"));
                refresh = button.on_hover_text("Refresh from Bitwarden").clicked();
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
        if settings {
            self.background.open_settings();
        }
        if refresh {
            self.refresh(ui.ctx());
        }
        if import {
            self.import = Some(Default::default());
        }
        if lock {
            self.lock();
        }
    }
}

/// A field for the master password that keeps no undo history. egui would otherwise
/// hold on to what was typed, and Undo would bring it back after locking.
fn password_field(ui: &mut egui::Ui, edit: egui::TextEdit<'_>) -> egui::Response {
    let mut output = edit.password(true).char_limit(128).desired_width(f32::INFINITY).show(ui);
    let response = output.response.response;
    output.state.clear_undoer();
    output.state.store(ui.ctx(), response.id);
    response
}

/// Logo with its padlock, and the name. `open` is how far the padlock has opened.
fn heading(ui: &mut egui::Ui, open: f32) {
    let p = theme::palette(ui);
    ui.add_space((ui.available_height() * 0.12).max(8.0));
    let logo = theme::logo(ui, 88.0);

    // A badge on the logo's corner: the shackle lifts, then it turns the accent colour.
    let eased = 1.0 - (1.0 - (open * 2.0).min(1.0)).powi(3);
    let center = logo.right_bottom() - egui::vec2(4.0, 4.0);
    let painter = ui.painter();
    if open > 0.0 {
        let ripple = egui::Stroke::new(2.0, p.accent.gamma_multiply(1.0 - open));
        painter.circle_stroke(center, 18.0 + 26.0 * open, ripple);
    }
    let (fill, color) = if eased > 0.5 { (p.accent, p.on_accent) } else { (p.card, p.muted) };
    painter.circle(center, 18.0, fill, egui::Stroke::new(2.0, p.background));
    theme::padlock(painter, egui::Rect::from_center_size(center, egui::Vec2::splat(22.0)), eased, color);

    ui.add_space(8.0);
    ui.label(egui::RichText::new("Authizi").size(26.0).strong().color(p.text));
    ui.label(egui::RichText::new("Your Bitwarden 2FA codes").color(p.muted));
    ui.add_space(24.0);
}

/// A highlighted bar saying what is on the clipboard and for how much longer.
fn clipboard_strip(ui: &mut egui::Ui, label: &str, left: u64, fraction: f32) {
    let p = theme::palette(ui);
    let frame = egui::Frame::new()
        .fill(p.accent.gamma_multiply(0.16))
        .stroke(egui::Stroke::new(1.0, p.accent.gamma_multiply(0.5)))
        .corner_radius(8)
        .inner_margin(egui::Margin::symmetric(12, 7));
    frame.show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let (ring, _) = ui.allocate_exact_size(egui::Vec2::splat(30.0), egui::Sense::hover());
                theme::countdown(ui, ui.painter(), ring.center(), left, fraction);
                ui.label(egui::RichText::new("clears in").color(p.muted));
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
            let urgency = theme::urgency(&p, *left);
            let center = egui::pos2(inner.right() - 14.0, rect.center().y);
            theme::countdown(ui, painter, center, *left, *fraction);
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
        self.run_in_background(ctx);
        let screen_locked = self.screen_locked.swap(false, Ordering::Relaxed);
        if screen_locked && (!matches!(self.state, State::Locked) || self.import.is_some() || !self.password.is_empty()) {
            self.lock();
        }
        let idle = self.last_activity.elapsed().map_or(true, |idle| idle >= IDLE_LOCK);
        if (matches!(self.state, State::Unlocked(_)) || self.import.is_some()) && idle {
            self.lock();
        }
        // Wall-clock time, so time spent asleep counts as idle. Checked before new input is counted.
        if ctx.input(|i| !i.events.is_empty()) {
            self.last_activity = SystemTime::now();
        }

        let was_unlocking = matches!(self.state, State::Unlocking { .. });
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
                    self.opening = Some(Instant::now());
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
        // The system's unlock prompt took the keyboard; take it back.
        if was_unlocking && !matches!(self.state, State::Unlocking { .. }) {
            self.background.refocus(ctx);
        }
        let dropped: Vec<_> = ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_owned()).collect());
        if !dropped.is_empty() {
            self.import.get_or_insert_default().read_files(ctx, dropped);
        }
        if let Some(import) = &mut self.import {
            import.poll();
        }
        self.poll_refresh();

        // Often enough for the countdown rings to move smoothly.
        let counting = matches!(self.state, State::Unlocked(_)) || self.clipboard.pending().is_some();
        let delay = if counting && !self.background.hidden() { 100 } else { 500 };
        ctx.request_repaint_after(Duration::from_millis(delay));
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let frame = egui::Frame::central_panel(ui.style()).inner_margin(14);
        egui::CentralPanel::default().frame(frame).show(ui, |ui| {
            if let Some((label, left, fraction)) = self.clipboard.pending() {
                clipboard_strip(ui, &label, left, fraction);
            }
            let unlocked = matches!(self.state, State::Unlocked(_));
            let mut reloaded = None;
            // How far open the padlock is, while it is moving.
            let done = |at: Instant| Some(at.elapsed().as_secs_f32() / PADLOCK.as_secs_f32()).filter(|&t| t < 1.0);
            let open = self.opening.and_then(done).or_else(|| self.closing.and_then(done).map(|t| 1.0 - t));
            if let Some(open) = open {
                Self::padlock_view(ui, open);
                ui.ctx().request_repaint();
            } else if self.background.settings.is_some() {
                self.settings_view(ui);
            } else if let Some(import) = self.import.as_mut().filter(|i| unlocked || !i.waiting_for_unlock) {
                match import.show(ui, &self.clipboard, unlocked.then_some(self.logins.as_slice())) {
                    import_view::Event::None => {}
                    import_view::Event::Close => self.import = None,
                    import_view::Event::Reloaded(loaded) => reloaded = Some(loaded),
                }
                if let Some(loaded) = reloaded {
                    self.say(Tone::Warning, loaded.warning);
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

/// The icon for the running app. macOS takes it from the app bundle, which an empty icon
/// leaves alone; without one, eframe would put its own in the Dock.
fn window_icon() -> egui::IconData {
    if cfg!(target_os = "macos") {
        return egui::IconData::default();
    }
    image::load_from_memory(include_bytes!("../packaging/authizi.png"))
        .map(|picture| {
            let picture = picture.into_rgba8();
            let (width, height) = picture.dimensions();
            egui::IconData { rgba: picture.into_raw(), width, height }
        })
        .unwrap_or_default()
}

fn main() -> eframe::Result {
    let start_hidden = std::env::args().any(|arg| arg == autostart::HIDDEN);
    let dir = settings::dir();
    // While it lives in the tray, opening it again shows that copy instead of starting another.
    let _lock = match dir.as_deref().map(window::claim) {
        Some(window::Instance::Only(lock)) => lock,
        Some(window::Instance::Another) => match dir.as_deref() {
            Some(dir) if settings::load(dir).in_tray() => {
                if !start_hidden {
                    window::ask_to_show(dir);
                }
                return Ok(());
            }
            _ => None,
        },
        None => None,
    };
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([420.0, 600.0])
            .with_min_inner_size([340.0, 300.0])
            .with_icon(window_icon()),
        ..Default::default()
    };
    eframe::run_native("Authizi", options, Box::new(|cc| {
        theme::install(&cc.egui_ctx);
        // Keeps the window out of screenshots and screen sharing where the system allows.
        // Left off in debug builds, so the demo can still be captured.
        if !cfg!(debug_assertions) {
            cc.egui_ctx.send_viewport_cmd(egui::ViewportCommand::ContentProtected(true));
        }
        let mut app = App::new();
        app.screen_locked = screen_lock::watch(cc.egui_ctx.clone());
        app.background = background::Background::start(&cc.egui_ctx, dir, start_hidden);
        Ok(Box::new(app))
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Draws the unlock screen with `events` as input, a tenth of a second later.
    fn frame(app: &mut App, ctx: &egui::Context, time: &mut f64, events: Vec<egui::Event>) {
        *time += 0.1;
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(420.0, 600.0));
        let input = egui::RawInput { time: Some(*time), focused: true, screen_rect: Some(screen), events, ..Default::default() };
        let mut output = ctx.run_ui(input, |ui| {
            egui::CentralPanel::default().show(ui, |ui| app.locked_view(ui));
        });
        output.textures_delta.clear();
    }

    fn key(key: egui::Key, modifiers: egui::Modifiers) -> egui::Event {
        egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers }
    }

    /// Tabs until typed text lands in the password field.
    fn focus_password(app: &mut App, ctx: &egui::Context, time: &mut f64) {
        for _ in 0..8 {
            frame(app, ctx, time, vec![key(egui::Key::Tab, Default::default())]);
            frame(app, ctx, time, vec![egui::Event::Text("x".into())]);
            if app.password.ends_with('x') {
                frame(app, ctx, time, vec![key(egui::Key::Backspace, Default::default())]);
                return;
            }
        }
        panic!("password field not reached");
    }

    #[test]
    fn undo_does_not_bring_the_password_back() {
        let (mut app, ctx, mut time) = (App::new(), egui::Context::default(), 0.0);
        theme::install(&ctx);
        frame(&mut app, &ctx, &mut time, vec![]);
        focus_password(&mut app, &ctx, &mut time);
        frame(&mut app, &ctx, &mut time, vec![egui::Event::Text("made-up".into())]);
        assert_eq!(app.password.as_str(), "made-up");
        // Long enough for egui to record an undo point.
        for _ in 0..20 {
            frame(&mut app, &ctx, &mut time, vec![]);
        }
        app.state = State::Unlocked(Vec::new());
        app.lock();
        assert!(app.password.is_empty());

        focus_password(&mut app, &ctx, &mut time);
        for _ in 0..6 {
            frame(&mut app, &ctx, &mut time, vec![key(egui::Key::Z, egui::Modifiers::COMMAND)]);
            assert!(app.password.is_empty());
        }
    }

    /// Where `label` was drawn.
    fn find_text(shape: &egui::Shape, label: &str) -> Option<egui::Pos2> {
        match shape {
            egui::Shape::Text(text) if text.galley.text().contains(label) => Some(text.visual_bounding_rect().center()),
            egui::Shape::Vec(shapes) => shapes.iter().find_map(|shape| find_text(shape, label)),
            _ => None,
        }
    }

    #[test]
    fn a_click_opens_settings() {
        let (mut app, ctx, mut time) = (App::new(), egui::Context::default(), 0.0);
        theme::install(&ctx);
        let mut draw = |app: &mut App, events| {
            time += 0.1;
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(420.0, 600.0));
            let input = egui::RawInput { time: Some(time), focused: true, screen_rect: Some(screen), events, ..Default::default() };
            let mut output = ctx.run_ui(input, |ui| {
                egui::CentralPanel::default().show(ui, |ui| app.locked_view(ui));
            });
            output.textures_delta.clear();
            output.shapes
        };
        draw(&mut app, vec![]);
        let shapes = draw(&mut app, vec![]);
        let at = shapes.iter().find_map(|s| find_text(&s.shape, "Settings")).expect("no Settings link");
        let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        draw(&mut app, vec![egui::Event::PointerMoved(at)]);
        draw(&mut app, vec![button(true)]);
        draw(&mut app, vec![button(false)]);
        assert!(app.background.settings.is_some());
    }
}
