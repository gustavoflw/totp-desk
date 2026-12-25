//! The screen that lists the keys found in QR code images.
use crate::import::{Collection, Found, QrText, read_file, read_image};
use crate::{Clipboard, grouped, theme};
use eframe::egui;
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::mpsc;
use std::thread;
use std::time::{SystemTime, UNIX_EPOCH};

type Scan = Result<Vec<QrText>, &'static str>;

#[derive(Default)]
pub struct ImportView {
    collection: Collection,
    revealed: HashSet<usize>,
    reading: Option<mpsc::Receiver<Vec<Scan>>>,
    message: String,
    failed: bool,
}

impl ImportView {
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
        let Some(receive) = &self.reading else { return };
        let scans = match receive.try_recv() {
            Ok(scans) => scans,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => vec![Err("Could not read that image.")],
        };
        self.reading = None;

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

    /// Draws the screen. Returns true when it should close.
    pub fn show(&mut self, ui: &mut egui::Ui, clipboard: &Clipboard) -> bool {
        let p = theme::palette(ui);
        let mut close = false;
        ui.horizontal(|ui| {
            close = ui.button("Back").clicked();
            ui.label(egui::RichText::new("Import from QR code").size(18.0).color(p.text));
        });

        ui.add_enabled_ui(self.reading.is_none(), |ui| {
            ui.horizontal(|ui| {
                let choose = egui::RichText::new("Choose images…").color(p.on_accent);
                if ui.add(egui::Button::new(choose).fill(p.accent)).clicked() {
                    let picked = rfd::FileDialog::new()
                        .add_filter("Images", &["png", "jpg", "jpeg", "webp", "gif", "bmp"])
                        .pick_files();
                    self.read_files(ui.ctx(), picked.unwrap_or_default());
                }
                if ui.button("Paste image").clicked() {
                    self.paste(ui.ctx());
                }
            });
        });
        ui.label(egui::RichText::new("You can also drop images on this window.").small().color(p.muted));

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
            return close;
        }
        ui.label(
            egui::RichText::new("Nothing is saved. These images contain your keys, so delete them when you are done.")
                .small()
                .color(p.warning),
        );

        let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            for (index, found) in self.collection.keys.iter().enumerate() {
                let shown = self.revealed.contains(&index);
                match card(ui, found, now, shown) {
                    Some(Action::Toggle) => {
                        if !self.revealed.remove(&index) {
                            self.revealed.insert(index);
                        }
                    }
                    Some(Action::Copy) => {
                        let name = if found.issuer.is_empty() { &found.account } else { &found.issuer };
                        let copied = clipboard.copy(&found.secret, &format!("key for {name}"));
                        self.failed = !copied;
                        self.message = if copied { String::new() } else { "Could not use the clipboard.".into() };
                    }
                    None => {}
                }
            }
        });
        close
    }
}

enum Action {
    Toggle,
    Copy,
}

fn card(ui: &mut egui::Ui, found: &Found, now: u64, shown: bool) -> Option<Action> {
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
                });
            }
            Err(reason) => {
                ui.label(egui::RichText::new(*reason).color(p.danger));
            }
        }
        if shown {
            ui.add(egui::Label::new(egui::RichText::new(found.secret.as_str()).monospace().color(p.text)).wrap());
        }
        ui.horizontal(|ui| {
            if ui.button(if shown { "Hide key" } else { "Show key" }).clicked() {
                action = Some(Action::Toggle);
            }
            if ui.button("Copy key").clicked() {
                action = Some(Action::Copy);
            }
        });
    });
    action
}
