//! Living in the tray: the window that hangs from the icon or hides behind it, the
//! tray's commands, and settings.
use crate::tray::{self, Command, Sends, Tray};
use crate::settings::{self, Settings};
use crate::{App, State, autostart, theme, window};
use eframe::egui;
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// How many frames to wait for the icon before giving up on hanging the window from it.
const PLACING: u8 = 40;

/// Just after opening, macOS may hand the keyboard back to the app that had it. For this long
/// it is taken again, and losing it does not count as a click elsewhere.
const SETTLING: Duration = Duration::from_millis(700);
use zeroize::Zeroize;

#[derive(Default)]
pub struct Background {
    /// Where settings are kept. None in tests, which change nothing on the computer.
    dir: Option<PathBuf>,
    sends: Option<(Sends, mpsc::Receiver<Command>)>,
    tray: Option<Tray>,
    /// The settings screen, while it is open.
    pub settings: Option<Screen>,
    chosen: Settings,
    /// Frames left before hiding a window that should not have opened.
    hide_in: u8,
    /// Frames left before moving the window to the icon, which takes a moment to appear.
    place_in: u8,
    /// Where the icon was last clicked, on systems that say only then.
    clicked_at: Option<(f32, f32)>,
    /// Whether the window has had the keyboard since it settled.
    had_focus: bool,
    /// When the attached window was last opened.
    opened: Option<Instant>,
    /// When clicking elsewhere last put the window away.
    dismissed: Option<Instant>,
    hidden: bool,
    quitting: bool,
}

/// What the settings screen shows.
pub struct Screen {
    autostart: bool,
    problem: String,
}

impl Background {
    pub fn start(ctx: &egui::Context, dir: Option<PathBuf>, start_hidden: bool) -> Self {
        let (send, receive) = mpsc::channel();
        let sends = Sends::new(send, ctx.clone());
        tray::listen(sends.clone());
        window::on_reopen(sends.clone());
        let mut this = Self { dir, ..Self::default() };
        if let Some(dir) = &this.dir {
            window::watch_for_others(dir, sends.clone());
            this.chosen = settings::load(dir);
            if this.chosen.in_tray() {
                this.tray = Tray::new(&sends, this.chosen.attached).ok();
            }
        }
        // Only hide if there is an icon to bring the window back with.
        if start_hidden && this.tray.is_some() {
            this.hide_in = 2;
        }
        this.place_in = PLACING;
        // Before the window is up, so that it does not lose the keyboard later.
        window::show_in_dock(!this.attached());
        // The window opens in the middle of the screen before it can be moved to the icon.
        window::veil(this.attached());
        this.sends = Some((sends, receive));
        this
    }

    pub fn hidden(&self) -> bool {
        self.hidden
    }

    /// Whether the window hangs from the icon. Without an icon it is an ordinary window.
    pub fn attached(&self) -> bool {
        self.chosen.attached && self.tray.is_some()
    }

    fn choose(&mut self, chosen: Settings) -> Result<(), String> {
        let (Some(dir), Some((sends, _))) = (&self.dir, &self.sends) else { return Err("Settings cannot be saved".into()) };
        // The old icon goes first: how it answers a click depends on the choice.
        self.tray = None;
        if chosen.in_tray() {
            self.tray = Some(Tray::new(sends, chosen.attached)?);
        }
        self.chosen = chosen;
        settings::save(dir, chosen)
    }

    /// Gives the window the look of the mode it is in.
    fn dress(&self, ctx: &egui::Context) {
        let attached = self.attached();
        let level = if attached { egui::WindowLevel::AlwaysOnTop } else { egui::WindowLevel::Normal };
        ctx.send_viewport_cmd(egui::ViewportCommand::Decorations(!attached));
        ctx.send_viewport_cmd(egui::ViewportCommand::Resizable(!attached));
        ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(level));
        window::follow_desktop(attached);
        window::show_in_dock(!attached && !self.hidden);
    }

    /// Moves an attached window to its icon. False if the icon is not there to hang from yet.
    fn place(&self, ctx: &egui::Context) -> bool {
        let Some(tray) = self.tray.as_ref().filter(|_| self.attached()) else { return true };
        let (size, screen, scale) = ctx.input(|i| {
            let view = i.viewport();
            let size = view.inner_rect.map_or(egui::vec2(420.0, 600.0), |r| r.size());
            (size, view.monitor_size.unwrap_or(egui::vec2(1920.0, 1080.0)), i.pixels_per_point)
        });
        let Some((x, y)) = tray.place((size.x, size.y), (screen.x, screen.y), scale).or(self.clicked_at) else { return false };
        ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(egui::pos2(x, y)));
        true
    }

    pub fn refocus(&self, ctx: &egui::Context) {
        if self.attached() && !self.hidden {
            window::activate();
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        }
    }

    pub fn open_settings(&mut self) {
        self.settings = Some(Screen { autostart: autostart::enabled(), problem: String::new() });
    }
}

impl App {
    /// Acts on the tray, and keeps the app running when its window is closed.
    pub fn run_in_background(&mut self, ctx: &egui::Context) {
        while let Some(command) = self.background.sends.as_ref().and_then(|(_, receive)| receive.try_recv().ok()) {
            match command {
                Command::Show => self.show_window(ctx),
                Command::Clicked(at) => {
                    self.background.clicked_at = at.or(self.background.clicked_at);
                    // The click that closes the window may have already dismissed it.
                    let just_dismissed = self.background.dismissed.is_some_and(|at| at.elapsed() < Duration::from_millis(400));
                    if !self.background.attached() {
                        // On macOS this click opens the menu instead.
                        if !cfg!(target_os = "macos") {
                            self.show_window(ctx);
                        }
                    } else if !self.background.hidden {
                        self.hide_window(ctx);
                    } else if !just_dismissed {
                        self.show_window(ctx);
                    }
                }
                Command::Lock => self.lock(),
                Command::Quit => {
                    self.background.quitting = true;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
        }
        if ctx.input(|i| i.viewport().close_requested()) && self.background.tray.is_some() && !self.background.quitting {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.hide_window(ctx);
        }
        if self.background.attached() && !self.background.hidden {
            self.dismiss_if_left(ctx);
        }
        if self.background.place_in > 0 {
            self.background.place_in -= 1;
            if self.background.place_in == PLACING - 2 {
                self.background.dress(ctx);
            } else if self.background.place_in > 1 && self.background.place_in < PLACING - 2 && self.background.place(ctx) {
                // One more frame for the move to happen before the window is revealed.
                self.background.place_in = 1;
            } else if self.background.place_in == 0 {
                window::veil(false);
                self.background.had_focus = false;
                self.background.opened = Some(Instant::now());
                self.background.refocus(ctx);
            }
            ctx.request_repaint_after(Duration::from_millis(50));
        }
        if self.background.hide_in > 0 {
            self.background.hide_in -= 1;
            if self.background.hide_in == 0 {
                self.hide_window(ctx);
            } else {
                ctx.request_repaint();
            }
        }
    }

    /// An attached window goes away on Escape or a click elsewhere, as a menu does. It stays
    /// while something outside it is wanted: an unlock prompt, a file to drop or the camera.
    fn dismiss_if_left(&mut self, ctx: &egui::Context) {
        let (focused, escape) = ctx.input(|i| (i.viewport().focused, i.key_pressed(egui::Key::Escape)));
        if self.background.opened.is_some_and(|at| at.elapsed() < SETTLING) {
            if focused != Some(true) {
                self.background.refocus(ctx);
            }
            ctx.request_repaint_after(Duration::from_millis(100));
        } else if focused == Some(true) {
            self.background.had_focus = true;
        }
        let busy = matches!(self.state, State::Unlocking { .. }) || self.refreshing.is_some() || self.import.is_some();
        let left = self.background.had_focus && focused == Some(false) && !busy;
        if left {
            self.background.dismissed = Some(Instant::now());
        }
        if left || escape {
            self.hide_window(ctx);
        }
    }

    /// Nothing typed or revealed stays behind, and the camera goes off. The vault
    /// stays open until it locks as usual.
    fn hide_window(&mut self, ctx: &egui::Context) {
        self.password.zeroize();
        if let Some(import) = &mut self.import {
            import.hide();
        }
        self.background.hidden = true;
        self.background.had_focus = false;
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
        window::show_in_dock(false);
    }

    fn show_window(&mut self, ctx: &egui::Context) {
        self.background.hidden = false;
        self.background.hide_in = 0;
        window::show_in_dock(!self.background.attached());
        self.background.place(ctx);
        self.background.opened = Some(Instant::now());
        // A window hidden at login may not have been revealed yet.
        if self.background.place_in == 0 {
            window::veil(false);
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
        window::activate();
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        self.focus_search = true;
    }

    pub fn settings_view(&mut self, ui: &mut egui::Ui) {
        let p = theme::palette(ui);
        let mut chosen = self.background.chosen;
        let Some(screen) = &mut self.background.settings else { return };
        let (mut back, mut changed, mut set_autostart) = (false, false, None);
        ui.horizontal(|ui| {
            back = ui.button("Back").clicked();
            ui.label(egui::RichText::new("Settings").size(18.0).color(p.text));
        });
        ui.add_space(12.0);
        let note = |ui: &mut egui::Ui, text: &str| {
            ui.add(egui::Label::new(egui::RichText::new(text).small().color(p.muted)).wrap());
            ui.add_space(12.0);
        };
        let place = if cfg!(target_os = "macos") { "menu bar" } else { "system tray" };
        changed |= ui.checkbox(&mut chosen.attached, format!("Attach the window to the {place}")).changed();
        note(ui, "It drops from the icon when clicked and goes away when you click elsewhere. Right-click the icon for the menu.");
        if !chosen.attached {
            changed |= ui.checkbox(&mut chosen.keep_in_tray, format!("Keep running in the {place} when closed")).changed();
            note(ui, "Closing the window leaves Authizi running behind its icon.");
        }
        let mut autostart = screen.autostart;
        if ui.checkbox(&mut autostart, "Start when I log in").changed() {
            set_autostart = Some(autostart);
        }
        note(ui, "It starts locked, and out of the way if it has an icon.");
        if !screen.problem.is_empty() {
            ui.add(egui::Label::new(egui::RichText::new(&screen.problem).color(p.danger)).wrap());
        }
        ui.add_space(12.0);
        let quit = ui.button("Quit Authizi").clicked();

        if changed {
            let outcome = self.background.choose(chosen);
            self.background.dress(ui.ctx());
            // Let the new icon appear, then hang the window from it.
            self.background.place_in = PLACING;
            self.background.had_focus = false;
            if let Some(screen) = &mut self.background.settings {
                screen.problem = outcome.err().unwrap_or_default();
            }
        }
        if let Some(on) = set_autostart {
            let outcome = autostart::set(on);
            if let Some(screen) = &mut self.background.settings {
                screen.problem = outcome.err().unwrap_or_default();
                screen.autostart = autostart::enabled();
            }
        }
        if quit {
            self.background.quitting = true;
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
        }
        if back {
            self.background.settings = None;
        }
    }
}
