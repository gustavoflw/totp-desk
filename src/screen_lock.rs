//! Notices when the computer's screen is locked, so the vault can be locked with it.
use eframe::egui;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

/// Watches from its own thread, because a hidden window may not be running at all.
/// The returned flag is set when the screen locks and stays set until the app reads it.
pub fn watch(ctx: egui::Context) -> Arc<AtomicBool> {
    let seen = Arc::new(AtomicBool::new(false));
    let flag = seen.clone();
    thread::spawn(move || {
        loop {
            if locked() {
                flag.store(true, Ordering::Relaxed);
                ctx.request_repaint();
            }
            thread::sleep(Duration::from_secs(1));
        }
    });
    seen
}

#[cfg(target_os = "macos")]
fn locked() -> bool {
    use std::ffi::{c_char, c_void};

    type Ref = *const c_void;
    const UTF8: u32 = 0x0800_0100;

    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGSessionCopyCurrentDictionary() -> Ref;
    }
    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        static kCFBooleanFalse: Ref;
        fn CFStringCreateWithCString(allocator: Ref, text: *const c_char, encoding: u32) -> Ref;
        fn CFDictionaryGetValue(dictionary: Ref, key: Ref) -> Ref;
        fn CFRelease(object: Ref);
    }

    // SAFETY: the dictionary and the key are checked for null and released once. The
    // value belongs to the dictionary and is only compared while that is alive.
    unsafe {
        let session = CGSessionCopyCurrentDictionary();
        if session.is_null() {
            return false;
        }
        let key = CFStringCreateWithCString(std::ptr::null(), c"CGSSessionScreenIsLocked".as_ptr(), UTF8);
        let mut locked = false;
        if !key.is_null() {
            // Only there while the screen is locked.
            let value = CFDictionaryGetValue(session, key);
            locked = !value.is_null() && value != kCFBooleanFalse;
            CFRelease(key);
        }
        CFRelease(session);
        locked
    }
}

/// While locked, the desktop taking input is one this program may not open.
/// A User Account Control prompt on its own desktop counts too.
#[cfg(windows)]
fn locked() -> bool {
    use std::ffi::c_void;

    const DESKTOP_SWITCHDESKTOP: u32 = 0x0100;

    #[link(name = "user32")]
    unsafe extern "system" {
        fn OpenInputDesktop(flags: u32, inherit: i32, access: u32) -> *mut c_void;
        fn CloseDesktop(desktop: *mut c_void) -> i32;
    }

    // SAFETY: the handle is checked for null and closed once.
    unsafe {
        let desktop = OpenInputDesktop(0, 0, DESKTOP_SWITCHDESKTOP);
        if desktop.is_null() {
            return true;
        }
        CloseDesktop(desktop);
        false
    }
}

/// Asks systemd's login manager. Only desktops that report the lock to it are noticed.
#[cfg(all(unix, not(target_os = "macos")))]
fn locked() -> bool {
    let session = std::env::var("XDG_SESSION_ID").unwrap_or_else(|_| "auto".into());
    std::process::Command::new("loginctl")
        .args(["show-session", &session, "--property=LockedHint", "--value"])
        .output()
        .is_ok_and(|out| out.stdout.starts_with(b"yes"))
}
