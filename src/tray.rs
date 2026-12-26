//! The icon in the menu bar or system tray, and its menu.
use eframe::egui;
use std::sync::mpsc::Sender;

#[derive(Clone, Copy)]
pub enum Command {
    Show,
    /// The icon itself was clicked, at this point on screen where the system says.
    Clicked(Option<(f32, f32)>),
    Lock,
    Quit,
}

/// Sends a command to the app and wakes it, even while its window is hidden.
#[derive(Clone)]
pub struct Sends {
    send: Sender<Command>,
    ctx: egui::Context,
}

impl Sends {
    pub fn new(send: Sender<Command>, ctx: egui::Context) -> Self {
        Self { send, ctx }
    }

    pub fn send(&self, command: Command) {
        let _ = self.send.send(command);
        self.ctx.request_repaint();
    }
}

const ITEMS: [(&str, &str, Command); 3] = [
    ("show", "Open Authizi", Command::Show),
    ("lock", "Lock", Command::Lock),
    ("quit", "Quit Authizi", Command::Quit),
];

#[cfg(any(target_os = "macos", windows))]
mod system {
    use super::{Command, ITEMS, Sends};
    use tray_icon::menu::{Menu, MenuEvent, MenuItem};
    use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

    /// Removed from the tray when dropped.
    pub struct Tray(TrayIcon);

    /// Call once: the libraries take one handler for the life of the program.
    pub fn listen(sends: Sends) {
        let clicks = sends.clone();
        TrayIconEvent::set_event_handler(Some(move |event| {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = event {
                clicks.send(Command::Clicked(None));
            }
        }));
        MenuEvent::set_event_handler(Some(std::sync::Arc::new(move |event: MenuEvent| {
            if let Some(&(.., command)) = ITEMS.iter().find(|(id, ..)| event.id.0 == *id) {
                sends.send(command);
            }
        })));
    }

    /// A padlock drawn as a mask, which macOS colours to suit the menu bar.
    #[cfg(target_os = "macos")]
    fn icon() -> Option<Icon> {
        const SIDE: u32 = 36;
        let mut rgba = vec![0; (SIDE * SIDE * 4) as usize];
        for y in 0..SIDE {
            for x in 0..SIDE {
                let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
                let ring = (fx - 18.0).hypot(fy - 13.0);
                let shackle = (6.0..=9.5).contains(&ring) && fy <= 13.0;
                let legs = (6.0..=9.5).contains(&(fx - 18.0).abs()) && (13.0..=17.0).contains(&fy);
                let body = (6.0..=30.0).contains(&fx) && (16.0..=33.0).contains(&fy);
                let hole = (fx - 18.0).hypot(fy - 23.0) <= 3.0 || (fx - 18.0).abs() <= 1.5 && (23.0..=28.0).contains(&fy);
                if shackle || legs || body && !hole {
                    rgba[((y * SIDE + x) * 4 + 3) as usize] = 255;
                }
            }
        }
        Icon::from_rgba(rgba, SIDE, SIDE).ok()
    }

    #[cfg(windows)]
    fn icon() -> Option<Icon> {
        let picture = image::load_from_memory(include_bytes!("../packaging/authizi.png")).ok()?;
        let picture = picture.resize(32, 32, image::imageops::FilterType::Lanczos3).into_rgba8();
        let (width, height) = picture.dimensions();
        Icon::from_rgba(picture.into_raw(), width, height).ok()
    }

    impl Tray {
        /// Must be called on the main thread, once the app is running.
        /// When attached, a left click opens the window and the menu is on the right button.
        pub fn new(_: &Sends, attached: bool) -> Result<Self, String> {
            let menu = Menu::new();
            for (id, label, _) in ITEMS {
                menu.append(&MenuItem::with_id(id, label, true, None)).map_err(|e| e.to_string())?;
            }
            let icon = icon().ok_or("Could not draw the icon")?;
            let builder = TrayIconBuilder::new()
                .with_menu(Box::new(menu))
                .with_tooltip("Authizi")
                .with_menu_on_left_click(cfg!(target_os = "macos") && !attached);
            #[cfg(target_os = "macos")]
            let builder = builder.with_icon_templated(icon);
            #[cfg(windows)]
            let builder = builder.with_icon(icon);
            builder.build().map(Self).map_err(|e| e.to_string())
        }

        /// Where a window of this size goes to hang from the icon, centred under it.
        #[cfg(target_os = "macos")]
        pub fn place(&self, (width, _): (f32, f32), _screen: (f32, f32), _scale: f32) -> Option<(f32, f32)> {
            use objc2::MainThreadMarker;
            use objc2_app_kit::NSScreen;

            let mtm = MainThreadMarker::new()?;
            let window = self.0.ns_status_item()?.button(mtm)?.window()?;
            let icon = window.frame();
            let screen = window.screen()?.visibleFrame();
            // AppKit counts upwards from the bottom of the first screen.
            let first = NSScreen::screens(mtm).firstObject()?.frame().size.height;
            // A new icon sits at the bottom left until the menu bar has made room for it.
            if icon.origin.x <= 0.0 && icon.origin.y <= 0.0 {
                return None;
            }
            let width = f64::from(width);
            let right = (screen.origin.x + screen.size.width - width).max(screen.origin.x);
            let x = (icon.origin.x + (icon.size.width - width) / 2.0).clamp(screen.origin.x, right);
            // The bottom of the menu bar. The icon's own height on screen is not to be trusted
            // while the bar is still making room for it, so it counts only if the bar hides itself.
            let frame = window.screen()?.frame();
            let below_bar = screen.origin.y + screen.size.height;
            let bottom = if below_bar < frame.origin.y + frame.size.height { below_bar } else { icon.origin.y };
            Some((x as f32, (first - bottom) as f32))
        }

        /// The taskbar is usually at the bottom, so the window goes above the icon there.
        #[cfg(windows)]
        pub fn place(&self, (width, height): (f32, f32), screen: (f32, f32), scale: f32) -> Option<(f32, f32)> {
            let icon = self.0.rect()?;
            let (x, y) = (icon.position.x as f32 / scale, icon.position.y as f32 / scale);
            let (icon_width, icon_height) = (icon.size.width as f32 / scale, icon.size.height as f32 / scale);
            let left = (x + (icon_width - width) / 2.0).min(screen.0 - width).max(0.0);
            let top = if y > screen.1 / 2.0 { y - height - 4.0 } else { y + icon_height + 4.0 };
            Some((left, top))
        }
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
mod system {
    use super::{Command, ITEMS, Sends};
    use ksni::blocking::TrayMethods;

    struct Item(Sends);

    impl ksni::Tray for Item {
        fn id(&self) -> String {
            "authizi".into()
        }

        fn title(&self) -> String {
            "Authizi".into()
        }

        fn icon_pixmap(&self) -> Vec<ksni::Icon> {
            let Ok(picture) = image::load_from_memory(include_bytes!("../packaging/authizi.png")) else {
                return Vec::new();
            };
            let picture = picture.resize(64, 64, image::imageops::FilterType::Lanczos3).into_rgba8();
            let (width, height) = (picture.width() as i32, picture.height() as i32);
            let mut data = picture.into_raw();
            data.chunks_exact_mut(4).for_each(|pixel| pixel.rotate_right(1)); // RGBA to ARGB
            vec![ksni::Icon { width, height, data }]
        }

        fn activate(&mut self, x: i32, y: i32, _token: Option<String>) {
            self.0.send(Command::Clicked(Some((x as f32, y as f32))));
        }

        fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
            ITEMS
                .iter()
                .map(|&(_, label, command)| {
                    ksni::menu::StandardItem {
                        label: label.into(),
                        activate: Box::new(move |item: &mut Self, _| item.0.send(command)),
                        ..Default::default()
                    }
                    .into()
                })
                .collect()
        }
    }

    /// Removed from the tray when dropped.
    pub struct Tray(ksni::blocking::Handle<Item>, Sends);

    pub fn listen(_: Sends) {}

    impl Tray {
        /// The click is where it is, so there is nothing to ask for here.
        pub fn place(&self, _size: (f32, f32), _screen: (f32, f32), _scale: f32) -> Option<(f32, f32)> {
            None
        }

        pub fn new(sends: &Sends, _attached: bool) -> Result<Self, String> {
            let handle = Item(sends.clone()).spawn().map_err(|e| format!("This desktop has no tray: {e}"))?;
            Ok(Self(handle, sends.clone()))
        }
    }

    impl Drop for Tray {
        fn drop(&mut self) {
            self.0.shutdown().wait();
        }
    }
}

pub use system::{Tray, listen};
