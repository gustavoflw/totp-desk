//! Keeping to one running copy, and what macOS needs to hide and bring back a window.
use crate::tray::{Command, Sends};
use std::fs::File;
use std::path::Path;
use std::thread;
use std::time::Duration;

/// Asks the running copy to show itself.
const SHOW: &str = "show";

pub enum Instance {
    /// This is the only copy. The lock lasts as long as the file is held.
    Only(Option<File>),
    Another,
}

pub fn claim(dir: &Path) -> Instance {
    let file = std::fs::create_dir_all(dir).and_then(|()| File::create(dir.join("instance.lock")));
    match file.as_ref().map(File::try_lock) {
        Ok(Err(std::fs::TryLockError::WouldBlock)) => Instance::Another,
        Ok(Ok(())) => Instance::Only(file.ok()),
        _ => Instance::Only(None),
    }
}

pub fn ask_to_show(dir: &Path) {
    let _ = std::fs::write(dir.join(SHOW), "");
}

/// Passes on requests from copies started later.
pub fn watch_for_others(dir: &Path, sends: Sends) {
    let request = dir.join(SHOW);
    let _ = std::fs::remove_file(&request);
    thread::spawn(move || {
        loop {
            if std::fs::remove_file(&request).is_ok() {
                sends.send(Command::Show);
            }
            thread::sleep(Duration::from_millis(500));
        }
    });
}

#[cfg(target_os = "macos")]
mod mac {
    use super::{Command, Sends};
    use objc2::runtime::{AnyClass, AnyObject, Bool, Imp, Sel};
    use objc2::{MainThreadMarker, sel};
    use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy, NSWindowCollectionBehavior};
    use std::sync::OnceLock;

    static REOPEN: OnceLock<Sends> = OnceLock::new();

    /// Opening the app again from Finder or Spotlight does not start a second copy;
    /// macOS tells the running one instead.
    unsafe extern "C-unwind" fn reopen(_: &AnyObject, _: Sel, _: &AnyObject, _: Bool) -> Bool {
        if let Some(sends) = REOPEN.get() {
            sends.send(Command::Show);
        }
        Bool::YES
    }

    /// The window library owns the application delegate, so the method is added to it.
    pub fn on_reopen(sends: Sends) {
        let Some(mtm) = MainThreadMarker::new() else { return };
        let Some(delegate) = NSApplication::sharedApplication(mtm).delegate() else { return };
        let _ = REOPEN.set(sends);
        let delegate: &AnyObject = (*delegate).as_ref();
        let class: *const AnyClass = delegate.class();
        let method: unsafe extern "C-unwind" fn(&AnyObject, Sel, &AnyObject, Bool) -> Bool = reopen;
        // SAFETY: the types string matches the function: it returns a BOOL and takes the
        // object, the selector, the application and a BOOL.
        unsafe {
            let method = std::mem::transmute::<unsafe extern "C-unwind" fn(&AnyObject, Sel, &AnyObject, Bool) -> Bool, Imp>(method);
            let types = if cfg!(target_arch = "aarch64") { c"B@:@B" } else { c"c@:@c" };
            objc2::ffi::class_addMethod(class.cast_mut(), sel!(applicationShouldHandleReopen:hasVisibleWindows:), method, types.as_ptr());
        }
    }

    /// Brings the app forward, so that typing goes to it.
    pub fn activate() {
        let Some(mtm) = MainThreadMarker::new() else { return };
        #[allow(deprecated)] // the replacement needs macOS 14
        NSApplication::sharedApplication(mtm).activateIgnoringOtherApps(true);
    }

    /// Lets the attached window open on whichever desktop is in front, full screen ones too.
    pub fn follow_desktop(follow: bool) {
        let Some(mtm) = MainThreadMarker::new() else { return };
        let behaviour = if follow {
            NSWindowCollectionBehavior::MoveToActiveSpace | NSWindowCollectionBehavior::FullScreenAuxiliary
        } else {
            NSWindowCollectionBehavior::Default
        };
        for window in NSApplication::sharedApplication(mtm).windows() {
            // The status icon's own window cannot take the keyboard; leave it alone.
            if window.canBecomeKeyWindow() {
                window.setCollectionBehavior(behaviour);
            }
        }
    }

    /// Makes the window see-through while it is not yet where it belongs.
    pub fn veil(veiled: bool) {
        let Some(mtm) = MainThreadMarker::new() else { return };
        for window in NSApplication::sharedApplication(mtm).windows() {
            if window.canBecomeKeyWindow() {
                window.setAlphaValue(if veiled { 0.0 } else { 1.0 });
            }
        }
    }

    /// Without a Dock icon, the app lives in the menu bar alone.
    pub fn show_in_dock(shown: bool) {
        let Some(mtm) = MainThreadMarker::new() else { return };
        let app = NSApplication::sharedApplication(mtm);
        let policy = if shown { NSApplicationActivationPolicy::Regular } else { NSApplicationActivationPolicy::Accessory };
        // Setting it again takes the keyboard away a moment later.
        if app.activationPolicy() != policy {
            app.setActivationPolicy(policy);
        }
    }
}

#[cfg(target_os = "macos")]
pub use mac::{activate, follow_desktop, on_reopen, show_in_dock, veil};

#[cfg(not(target_os = "macos"))]
pub fn activate() {}

#[cfg(not(target_os = "macos"))]
pub fn follow_desktop(_: bool) {}

#[cfg(not(target_os = "macos"))]
pub fn on_reopen(_: Sends) {}

#[cfg(not(target_os = "macos"))]
pub fn show_in_dock(_: bool) {}

#[cfg(not(target_os = "macos"))]
pub fn veil(_: bool) {}
