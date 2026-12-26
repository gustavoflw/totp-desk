//! The screen that lists the keys found in QR code images.
use crate::camera::{Camera, Seen};
use crate::import::{Collection, Found, QrText, read_file, read_image};
use crate::matching::{Match, find};
use crate::totp::parse_key;
use crate::vault::{self, Change, Login, Saved, Target};
use crate::{Clipboard, SYSTEM_UNLOCK, grouped, password_field, theme};
use eframe::egui;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::mpsc;
use std::thread;
use std::time::{SystemTime, UNIX_EPOCH};
use zeroize::{Zeroize, Zeroizing};

type Scan = Result<Vec<QrText>, &'static str>;

/// Where the person wants a key to go.
#[derive(Clone, Default, PartialEq)]
enum Destination {
    #[default]
    Nowhere,
    /// The id of a login.
    Login(String),
    New,
}

#[derive(Clone, Default)]
struct Choice {
    destination: Destination,
    /// Agreed to replace a different key.
    replace: bool,
}

/// What became of one change: what it was and whether it worked.
type Outcome = (String, Result<(), String>);

#[derive(Default)]
enum Screen {
    #[default]
    List,
    /// Choosing the login for the key at this position.
    Pick { key: usize, search: String },
    Confirm,
    Saving(mpsc::Receiver<Result<Saved, String>>, Vec<String>),
    Done(Vec<Outcome>),
}

pub enum Event {
    None,
    Close,
    /// The vault was read again after saving.
    Reloaded(vault::Loaded),
}

#[derive(Default)]
pub struct ImportView {
    screen: Screen,
    /// What the person chose, by key position. Absent means the suggestion stands.
    choices: HashMap<usize, Choice>,
    password: Zeroizing<String>,
    /// Set while the unlock screen is showing on the way to saving.
    pub waiting_for_unlock: bool,
    collection: Collection,
    revealed: HashSet<usize>,
    reading: Option<mpsc::Receiver<Vec<Scan>>>,
    camera: Option<Camera>,
    message: String,
    failed: bool,
}

impl ImportView {
    /// Called when the window is hidden: the camera goes off and keys are covered again.
    pub fn hide(&mut self) {
        self.camera = None;
        self.revealed.clear();
        self.password.zeroize();
    }

    pub fn read_files(&mut self, ctx: &egui::Context, paths: Vec<PathBuf>) {
        if !paths.is_empty() {
            self.start(ctx, move || paths.iter().map(|path| read_file(path)).collect());
        }
    }

    fn paste(&mut self, ctx: &egui::Context) {
        let pasted = arboard::Clipboard::new().and_then(|mut board| board.get_image());
        let image = pasted.ok().and_then(|data| {
            image::RgbaImage::from_raw(data.width as u32, data.height as u32, data.bytes.into_owned())
        });
        match image {
            Some(image) => self.start(ctx, move || vec![Ok(read_image(&image.into()))]),
            None => self.say(true, "There is no image in the clipboard."),
        }
    }

    /// Reads in the background, so a large photo does not freeze the window.
    fn start(&mut self, ctx: &egui::Context, work: impl FnOnce() -> Vec<Scan> + Send + 'static) {
        if self.reading.is_some() {
            return;
        }
        let (send, receive) = mpsc::channel();
        let ctx = ctx.clone();
        thread::spawn(move || {
            let _ = send.send(work());
            ctx.request_repaint();
        });
        self.reading = Some(receive);
        self.say(false, "Reading…");
    }

    fn say(&mut self, failed: bool, message: impl Into<String>) {
        self.failed = failed;
        self.message = message.into();
    }

    pub fn poll(&mut self) {
        // The camera is only on while its picture is on screen.
        if !matches!(self.screen, Screen::List) || self.waiting_for_unlock {
            self.camera = None;
        }
        while let Some(seen) = self.camera.as_ref().and_then(Camera::next) {
            match seen {
                Seen::Code(text) => {
                    let before = self.collection.keys.len();
                    self.take(vec![Ok(vec![text])]);
                    // Got everything there was to get: make room for the keys.
                    let complete = self.collection.batches.iter().all(|b| b.seen.len() as u64 >= b.size);
                    if self.collection.keys.len() > before && complete {
                        self.camera = None;
                    }
                }
                Seen::Failed(reason) => {
                    self.camera = None;
                    self.say(true, reason);
                }
            }
        }
        let Some(receive) = &self.reading else { return };
        let scans = match receive.try_recv() {
            Ok(scans) => scans,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => vec![Err("Could not read that image.")],
        };
        self.reading = None;
        self.take(scans);
    }

    /// Adds what was read and says how it went.
    fn take(&mut self, scans: Vec<Scan>) {
        let (mut new, mut codes, mut problem) = (0, 0, None);
        for scan in scans {
            match scan {
                Ok(texts) if texts.is_empty() => problem = Some("No QR code found. Try a sharper or closer picture."),
                Ok(texts) => {
                    for text in texts {
                        match self.collection.add(&text) {
                            Ok(added) => {
                                new += added;
                                codes += 1;
                            }
                            Err(reason) => problem = Some(reason),
                        }
                    }
                }
                Err(reason) => problem = Some(reason),
            }
        }
        match problem {
            Some(problem) => self.say(true, problem),
            None if new == 0 && codes > 0 => self.say(false, "Those keys are already listed."),
            None => self.say(false, format!("Added {new} {}.", if new == 1 { "key" } else { "keys" })),
        }
    }

    /// Draws the screen. `logins` is None while the vault is locked.
    pub fn show(&mut self, ui: &mut egui::Ui, clipboard: &Clipboard, logins: Option<&[Login]>) -> Event {
        match &self.screen {
            Screen::List => self.list(ui, clipboard, logins),
            Screen::Pick { .. } => {
                self.pick(ui, logins.unwrap_or_default());
                Event::None
            }
            Screen::Confirm => {
                self.confirm(ui, logins.unwrap_or_default());
                Event::None
            }
            Screen::Saving(..) => self.saving(ui),
            Screen::Done(..) => {
                self.done(ui);
                Event::None
            }
        }
    }

    /// The person's choice for a key, or the suggestion if there is no doubt.
    fn choice(&self, index: usize, logins: &[Login]) -> Choice {
        if let Some(choice) = self.choices.get(&index) {
            return choice.clone();
        }
        let destination = match find(&self.collection.keys[index], logins) {
            Match::Candidates { preselect: Some(at), .. } if !self.taken(&logins[at].id, index) => {
                Destination::Login(logins[at].id.clone())
            }
            _ => Destination::Nowhere,
        };
        Choice { destination, replace: false }
    }

    /// Whether another key was explicitly given this login. One login holds one key.
    fn taken(&self, id: &str, by_other_than: usize) -> bool {
        self.choices
            .iter()
            .any(|(&index, c)| index != by_other_than && matches!(&c.destination, Destination::Login(other) if other == id))
    }

    /// The changes that are ready to save, each with a sentence describing it.
    fn plan(&self, logins: &[Login]) -> Vec<(String, Change)> {
        let mut used = HashSet::new();
        let mut plan = Vec::new();
        for (index, found) in self.collection.keys.iter().enumerate() {
            let Ok(key) = &found.key else { continue };
            if matches!(find(found, logins), Match::Saved(_)) {
                continue;
            }
            let choice = self.choice(index, logins);
            let (text, target) = match &choice.destination {
                Destination::Nowhere => continue,
                Destination::New => {
                    let name = new_name(found);
                    let text = format!("Create the login “{name}” for {}", found.account);
                    (text, Target::New { name, username: found.account.clone() })
                }
                Destination::Login(id) => {
                    let Some(login) = logins.iter().find(|l| &l.id == id) else { continue };
                    if (login.totp.is_some() && !choice.replace) || !used.insert(id.clone()) {
                        continue;
                    }
                    let verb = if login.totp.is_some() { "Replace the key on" } else { "Add the key to" };
                    let text = format!("{verb} {}", describe(login));
                    (text, Target::Existing { id: id.clone(), revision: login.revision.clone() })
                }
            };
            let link = key.link(&found.issuer, &found.account, &found.secret);
            plan.push((text, Change { target, key: link, replace: choice.replace }));
        }
        plan
    }

    fn list(&mut self, ui: &mut egui::Ui, clipboard: &Clipboard, logins: Option<&[Login]>) -> Event {
        let p = theme::palette(ui);
        let mut event = Event::None;
        ui.horizontal(|ui| {
            if ui.button("Back").clicked() {
                event = Event::Close;
            }
            let (mark, _) = ui.allocate_exact_size(egui::Vec2::splat(18.0), egui::Sense::hover());
            theme::authenticator_mark(ui.painter(), mark);
            ui.label(egui::RichText::new("Google Authenticator import").size(18.0).color(p.text));
        });

        // Instructions only until there is something to show.
        if self.collection.keys.is_empty() {
            ui.add(egui::Label::new(egui::RichText::new(
                "In Google Authenticator: menu › Transfer accounts › Export accounts. Scan the QR code it shows. A website's 2FA setup code works too.",
            ).color(p.muted)).wrap());
        }

        ui.add_enabled_ui(self.reading.is_none(), |ui| {
            ui.horizontal(|ui| {
                let choose = egui::RichText::new("Choose images…").color(p.on_accent);
                if ui.add(egui::Button::new((theme::tinted_icon(14.0, p.on_accent, theme::folder), choose)).fill(p.accent)).clicked() {
                    let picked = rfd::FileDialog::new()
                        .add_filter("Images", &["png", "jpg", "jpeg", "webp", "gif", "bmp"])
                        .pick_files();
                    self.read_files(ui.ctx(), picked.unwrap_or_default());
                }
                if ui.add(egui::Button::new((theme::tinted_icon(14.0, p.text, theme::clipboard), "Paste image"))).clicked() {
                    self.paste(ui.ctx());
                }
                let on = self.camera.is_some();
                let camera = theme::tinted_icon(14.0, p.text, theme::camera);
                if ui.add(egui::Button::new((camera, if on { "Stop camera" } else { "Use camera" }))).clicked() {
                    self.camera = (!on).then(|| Camera::start(ui.ctx()));
                    self.say(false, "");
                }
            });
        });
        match &mut self.camera {
            Some(camera) => match camera.preview(ui.ctx()) {
                Some(picture) => {
                    let size = egui::Vec2::from(picture.resolution().map(|side| side as f32));
                    // Smaller while more export codes are wanted and keys are already listed.
                    let height = if self.collection.keys.is_empty() { 240.0 } else { 150.0 };
                    let scale = (ui.available_width() / size.x).min(height / size.y);
                    ui.vertical_centered(|ui| {
                        ui.add(egui::Image::new((picture.id(), size * scale)).corner_radius(10));
                    });
                }
                None => {
                    ui.horizontal(|ui| {
                        ui.add(egui::Spinner::new().color(p.accent));
                        ui.label(egui::RichText::new("Starting the camera…").color(p.muted));
                    });
                }
            },
            None if self.collection.keys.is_empty() => {
                ui.label(egui::RichText::new("You can also drop images on this window.").small().color(p.muted));
            }
            None => {}
        }

        if !self.message.is_empty() {
            let color = if self.failed { p.danger } else { p.muted };
            ui.label(egui::RichText::new(&self.message).color(color));
        }
        for batch in &self.collection.batches {
            let (seen, size) = (batch.seen.len() as u64, batch.size);
            let (text, color) = if seen < size {
                (format!("Export: {seen} of {size} QR codes read. Add the others."), p.warning)
            } else {
                (format!("Export: all {size} QR codes read."), p.accent)
            };
            ui.label(egui::RichText::new(text).color(color));
        }
        if self.collection.keys.is_empty() {
            return event;
        }
        ui.label(
            egui::RichText::new("Export QR codes contain your keys. Delete any saved pictures of them when you are done.")
                .small()
                .color(p.warning),
        );
        match logins {
            Some(logins) => {
                let ready = self.plan(logins).len();
                let label = match ready {
                    0 => "Choose where to save".to_owned(),
                    1 => "Review 1 change".to_owned(),
                    n => format!("Review {n} changes"),
                };
                let button = egui::Button::new(egui::RichText::new(label).color(p.on_accent)).fill(p.accent);
                if ui.add_enabled(ready > 0, button).clicked() {
                    self.screen = Screen::Confirm;
                    self.say(false, "");
                }
            }
            None => {
                if ui.button("Unlock to save them to Bitwarden").clicked() {
                    self.waiting_for_unlock = true;
                }
            }
        }

        let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            let mut actions = Vec::new();
            for (index, found) in self.collection.keys.iter().enumerate() {
                let shown = self.revealed.contains(&index);
                let state = logins.map(|logins| (logins, self.choice(index, logins)));
                if let Some(action) = card(ui, found, now, shown, state) {
                    actions.push((index, action));
                }
            }
            for (index, action) in actions {
                match action {
                    Action::Toggle => {
                        if !self.revealed.remove(&index) {
                            self.revealed.insert(index);
                        }
                    }
                    Action::Copy => {
                        let found = &self.collection.keys[index];
                        let name = new_name(found);
                        let copied = clipboard.copy(&found.secret, &format!("key for {name}"));
                        self.failed = !copied;
                        self.message = if copied { String::new() } else { "Could not use the clipboard.".into() };
                    }
                    Action::Choose => self.screen = Screen::Pick { key: index, search: String::new() },
                    Action::Replace(replace) => {
                        let mut choice = self.choice(index, logins.unwrap_or_default());
                        choice.replace = replace;
                        self.choices.insert(index, choice);
                    }
                }
            }
        });
        event
    }

    fn pick(&mut self, ui: &mut egui::Ui, logins: &[Login]) {
        let p = theme::palette(ui);
        let Screen::Pick { key, search } = &mut self.screen else { return };
        let index = *key;
        let found = &self.collection.keys[index];
        let likely = match find(found, logins) {
            Match::Candidates { likely, .. } => likely,
            Match::Saved(_) => Vec::new(),
        };
        let mut chosen = None;
        let mut back = false;

        ui.horizontal(|ui| {
            back = ui.button("Back").clicked();
            ui.label(egui::RichText::new("Save to which login?").size(18.0).color(p.text));
        });
        ui.horizontal_wrapped(|ui| {
            ui.label(egui::RichText::new(new_name(found)).strong().color(p.accent));
            ui.label(egui::RichText::new(&found.account).color(p.muted));
        });
        ui.add(
            egui::TextEdit::singleline(search)
                .hint_text("Search all logins")
                .margin(egui::Margin::symmetric(10, 8))
                .desired_width(f32::INFINITY),
        );
        ui.horizontal(|ui| {
            let new = egui::RichText::new("+ New login").color(p.on_accent);
            if ui.add(egui::Button::new(new).fill(p.accent)).clicked() {
                chosen = Some(Destination::New);
            }
            if ui.button("Don't save").clicked() {
                chosen = Some(Destination::Nowhere);
            }
        });

        let others: HashSet<&str> = self
            .choices
            .iter()
            .filter_map(|(&i, c)| match &c.destination {
                Destination::Login(id) if i != index => Some(id.as_str()),
                _ => None,
            })
            .collect();
        let account = found.account.trim();
        let same_user = |l: &Login| !account.is_empty() && l.username.trim().eq_ignore_ascii_case(account);
        let query = search.trim().to_lowercase();
        let matches = |i: &usize| {
            let l = &logins[*i];
            format!("{} {} {}", l.name, l.username, l.hosts.join(" ")).to_lowercase().contains(&query)
        };
        // Suggestions for this website first, then everything else.
        let suggested: Vec<usize> = likely.iter().copied().filter(matches).collect();
        let mut rest: Vec<usize> = (0..logins.len()).filter(|i| !likely.contains(i)).filter(matches).collect();
        rest.sort_by_key(|&i| !same_user(&logins[i]));

        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            let groups = [("Suggested for this website", &suggested, true), ("All logins", &rest, false)];
            for (title, group, highlight) in groups {
                if group.is_empty() {
                    continue;
                }
                let color = if highlight { p.accent } else { p.muted };
                ui.add_space(4.0);
                ui.label(egui::RichText::new(title).small().strong().color(color));
                for &i in group {
                    let login = &logins[i];
                    let row = Row {
                        highlight,
                        same_user: same_user(login),
                        taken: others.contains(login.id.as_str()),
                    };
                    if login_row(ui, login, row) {
                        chosen = Some(Destination::Login(login.id.clone()));
                    }
                }
            }
            if suggested.is_empty() && rest.is_empty() {
                ui.label(egui::RichText::new("No logins match that search").color(p.muted));
            }
        });

        if let Some(destination) = chosen {
            self.choices.insert(index, Choice { destination, replace: false });
            back = true;
        }
        if back {
            self.screen = Screen::List;
        }
    }

    fn confirm(&mut self, ui: &mut egui::Ui, logins: &[Login]) {
        let p = theme::palette(ui);
        let plan = self.plan(logins);
        let mut back = plan.is_empty();
        let mut password = None;
        ui.horizontal(|ui| {
            back |= ui.button("Back").clicked();
            ui.label(egui::RichText::new("Save to Bitwarden?").size(18.0).color(p.text));
        });
        egui::ScrollArea::vertical().max_height((ui.available_height() - 170.0).max(80.0)).show(ui, |ui| {
            for (text, _) in &plan {
                ui.label(egui::RichText::new(format!("• {text}")).color(p.text));
            }
        });
        ui.add_space(8.0);
        if self.failed {
            ui.label(egui::RichText::new(&self.message).color(p.danger));
        }
        let size = egui::vec2(ui.available_width(), 36.0);
        let system = egui::RichText::new(format!("{} and save", SYSTEM_UNLOCK.0)).color(p.on_accent);
        if ui.add(egui::Button::new(system).fill(p.accent).min_size(size)).clicked() {
            self.password.zeroize();
            password = Some(Zeroizing::new(String::new()));
        }
        password_field(ui, egui::TextEdit::singleline(&mut *self.password).hint_text("or Bitwarden master password"));
        let save = ui.add_enabled(!self.password.is_empty(), egui::Button::new("Save").min_size(size));
        if save.clicked() {
            password = Some(Zeroizing::new(self.password.as_str().to_owned()));
            self.password.zeroize();
        }

        if let Some(password) = password {
            let (texts, changes): (Vec<String>, Vec<Change>) = plan.into_iter().unzip();
            let (send, receive) = mpsc::channel();
            let ctx = ui.ctx().clone();
            thread::spawn(move || {
                let _ = send.send(vault::save(&password, &changes));
                ctx.request_repaint();
            });
            self.say(false, "");
            self.screen = Screen::Saving(receive, texts);
        } else if back {
            self.password.zeroize();
            self.screen = Screen::List;
        }
    }

    fn saving(&mut self, ui: &mut egui::Ui) -> Event {
        let p = theme::palette(ui);
        ui.vertical_centered(|ui| {
            ui.add_space(80.0);
            ui.add(egui::Spinner::new().color(p.accent));
            ui.label(egui::RichText::new("Saving…").color(p.muted));
        });
        let Screen::Saving(receive, texts) = &mut self.screen else { return Event::None };
        let result = match receive.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return Event::None,
            Err(mpsc::TryRecvError::Disconnected) => Err("Saving stopped. Check Bitwarden before trying again.".into()),
        };
        match result {
            Ok(saved) => {
                let outcomes = std::mem::take(texts).into_iter().zip(saved.results).collect();
                self.choices.clear();
                self.screen = Screen::Done(outcomes);
                saved.loaded.map_or(Event::None, Event::Reloaded)
            }
            // Nothing was written, so the choices are still good.
            Err(error) => {
                self.say(true, error);
                self.screen = Screen::Confirm;
                Event::None
            }
        }
    }

    fn done(&mut self, ui: &mut egui::Ui) {
        let p = theme::palette(ui);
        let Screen::Done(outcomes) = &self.screen else { return };
        ui.label(egui::RichText::new("Result").size(18.0).color(p.text));
        let back = ui.button("Back to the keys").clicked();
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            for (text, result) in outcomes {
                match result {
                    Ok(()) => {
                        ui.label(egui::RichText::new(format!("✔ {text}")).color(p.accent));
                    }
                    Err(reason) => {
                        ui.label(egui::RichText::new(format!("✖ {text}: {reason}")).color(p.danger));
                    }
                }
            }
        });
        if back {
            self.screen = Screen::List;
        }
    }
}

struct Row {
    highlight: bool,
    same_user: bool,
    taken: bool,
}

/// One login in the chooser: a coloured initial to find it by, and tags that matter.
fn login_row(ui: &mut egui::Ui, login: &Login, row: Row) -> bool {
    let p = theme::palette(ui);
    let sense = if row.taken { egui::Sense::hover() } else { egui::Sense::click() };
    let (rect, response) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 52.0), sense);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, !row.taken, describe(login)));
    if !ui.is_rect_visible(rect) {
        return response.clicked();
    }
    let active = !row.taken && (response.hovered() || response.has_focus());
    let fill = match (active, row.highlight) {
        (true, _) => p.card_hover,
        (false, true) => p.card.lerp_to_gamma(p.accent, 0.08),
        (false, false) => p.card,
    };
    let border = if active || row.highlight { p.accent.gamma_multiply(if active { 1.0 } else { 0.5 }) } else { p.border };
    let painter = ui.painter();
    painter.rect(rect, 10.0, fill, egui::Stroke::new(1.0, border), egui::StrokeKind::Inside);

    let center = egui::pos2(rect.left() + 28.0, rect.center().y);
    theme::initial(painter, center, &login.name);

    // Tags from the right edge inwards.
    let mut right = rect.right() - 10.0;
    let mut tag = |text: &str, color: egui::Color32| {
        let galley = painter.layout_no_wrap(text.to_owned(), egui::FontId::proportional(11.0), color);
        let size = galley.size() + egui::vec2(12.0, 6.0);
        let pill = egui::Rect::from_min_size(egui::pos2(right - size.x, rect.center().y - size.y / 2.0), size);
        painter.rect_filled(pill, size.y / 2.0, color.gamma_multiply(0.15));
        painter.galley(pill.min + egui::vec2(6.0, 3.0), galley, color);
        right = pill.left() - 6.0;
    };
    if row.taken {
        tag("used by another key", p.muted);
    } else {
        // Amber: choosing this one means replacing a key.
        if login.totp.is_some() {
            tag("has a code", p.warning);
        }
        if row.same_user {
            tag("same user", p.accent);
        }
    }

    let left = rect.left() + 52.0;
    let width = (right - left - 4.0).max(0.0);
    let line = |y: f32, text: &str, size: f32, color: egui::Color32| {
        let mut job = egui::text::LayoutJob::simple_singleline(text.to_owned(), egui::FontId::proportional(size), color);
        job.wrap = egui::text::TextWrapping::truncate_at_width(width);
        let galley = painter.layout_job(job);
        painter.galley(egui::pos2(left, y - galley.size().y / 2.0), galley, color);
    };
    let name_color = if row.taken { p.muted } else { p.text };
    let detail = if login.username.is_empty() { login.hosts.first().map_or("", String::as_str) } else { &login.username };
    if detail.is_empty() {
        line(rect.center().y, &login.name, 15.0, name_color);
    } else {
        line(rect.center().y - 9.0, &login.name, 15.0, name_color);
        line(rect.center().y + 10.0, detail, 12.0, p.muted);
    }

    let clicked = response.clicked();
    if !row.taken {
        response.on_hover_cursor(egui::CursorIcon::PointingHand);
    }
    clicked
}

fn new_name(found: &Found) -> String {
    let name = if found.issuer.is_empty() { &found.account } else { &found.issuer };
    if name.is_empty() { "Imported key".into() } else { name.clone() }
}

fn describe(login: &Login) -> String {
    if login.username.is_empty() { login.name.clone() } else { format!("{} ({})", login.name, login.username) }
}

enum Action {
    Toggle,
    Copy,
    Choose,
    Replace(bool),
}

/// Where this key would go, when the vault is unlocked.
fn destination(ui: &mut egui::Ui, found: &Found, now: u64, logins: &[Login], choice: &Choice) -> Option<Action> {
    let p = theme::palette(ui);
    let matched = find(found, logins);
    if let Match::Saved(at) = matched {
        ui.label(egui::RichText::new(format!("✔ Already saved in {}", describe(&logins[at]))).color(p.accent));
        return None;
    }
    let mut action = None;
    let login = match &choice.destination {
        Destination::Login(id) => logins.iter().find(|l| &l.id == id),
        _ => None,
    };
    let (text, color) = match (&choice.destination, login, matched) {
        (Destination::New, ..) => (format!("Save to: a new login “{}”", new_name(found)), p.text),
        (_, Some(login), _) => (format!("Save to: {}", describe(login)), p.text),
        (_, _, Match::Candidates { likely, .. }) if likely.len() == 1 => ("1 possible login".into(), p.warning),
        (_, _, Match::Candidates { likely, .. }) if likely.len() > 1 => {
            (format!("{} possible logins", likely.len()), p.warning)
        }
        _ => ("Not being saved".into(), p.muted),
    };
    ui.horizontal(|ui| {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.button("Choose login").clicked() {
                action = Some(Action::Choose);
            }
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.add(egui::Label::new(egui::RichText::new(text).color(color)).wrap());
            });
        });
    });
    if let Some(stored) = login.and_then(|l| l.totp.as_ref()) {
        // Both codes side by side, to test which one the website accepts.
        let current = parse_key(stored).map_or_else(|_| "unreadable".into(), |key| grouped(&key.code(now).0));
        let warning = format!("It already has a different key, whose code is {current}. The scanned code is above.");
        ui.add(egui::Label::new(egui::RichText::new(warning).color(p.warning)).wrap());
        let mut replace = choice.replace;
        if ui.checkbox(&mut replace, "Replace it, keeping the old key on the item").changed() {
            action = Some(Action::Replace(replace));
        }
    }
    action
}

fn card(
    ui: &mut egui::Ui,
    found: &Found,
    now: u64,
    shown: bool,
    vault: Option<(&[Login], Choice)>,
) -> Option<Action> {
    let p = theme::palette(ui);
    let mut action = None;
    let frame = egui::Frame::new()
        .fill(p.card)
        .stroke(egui::Stroke::new(1.0, p.border))
        .corner_radius(10)
        .inner_margin(egui::Margin::symmetric(14, 10));
    frame.show(ui, |ui| {
        ui.set_width(ui.available_width());
        let title = if found.issuer.is_empty() { &found.account } else { &found.issuer };
        let title = if title.is_empty() { "(no name)" } else { title };
        ui.add(egui::Label::new(egui::RichText::new(title).size(15.0).color(p.text)).truncate());
        if !found.issuer.is_empty() && !found.account.is_empty() {
            ui.add(egui::Label::new(egui::RichText::new(&found.account).small().color(p.muted)).truncate());
        }
        let buttons = |ui: &mut egui::Ui, action: &mut Option<Action>| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Copy key").clicked() {
                    *action = Some(Action::Copy);
                }
                if ui.button(if shown { "Hide key" } else { "Show key" }).clicked() {
                    *action = Some(Action::Toggle);
                }
            });
        };
        match &found.key {
            Ok(key) => {
                // The current code lets you compare with the app the key came from.
                let (code, left) = key.code(now);
                let color = match left {
                    0..=5 => p.danger,
                    6..=10 => p.warning,
                    _ => p.text,
                };
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new(grouped(&code)).monospace().size(20.0).color(color));
                    ui.label(egui::RichText::new(format!("{left}s")).small().color(p.muted));
                    buttons(ui, &mut action);
                });
            }
            Err(reason) => {
                ui.label(egui::RichText::new(*reason).color(p.danger));
                ui.horizontal(|ui| buttons(ui, &mut action));
            }
        }
        if shown {
            ui.add(egui::Label::new(egui::RichText::new(found.secret.as_str()).monospace().color(p.text)).wrap());
        }
        if let (Ok(_), Some((logins, choice))) = (&found.key, &vault) {
            ui.separator();
            if let Some(chosen) = destination(ui, found, now, logins, choice) {
                action = Some(chosen);
            }
        }
    });
    action
}
