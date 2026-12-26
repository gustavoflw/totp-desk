<div align="center">

# 🔐 Authizi

**Your Bitwarden 2FA codes, one click away. A desktop alternative to phone authenticator apps.**

A small native app written in Rust.

![License: MIT](https://img.shields.io/badge/license-MIT-blue)
![Rust](https://img.shields.io/badge/rust-2024-orange)
![Platform](https://img.shields.io/badge/platform-macOS%20%7C%20Windows%20%7C%20Linux-lightgrey)

<img src="docs/screenshot.jpg" width="900" alt="Authizi with made-up demo accounts: the unlock screen, the list of codes and the Google Authenticator import">

</div>

> [!NOTE]
> Unofficial project, not made or endorsed by Bitwarden. The Windows and Linux builds pass CI but have not been tried on a real desktop.

## Why this exists

The free Bitwarden plan lets you keep your passwords, but it does not generate 2FA codes for them. That is a
Premium feature. So the codes end up in a phone app, and every login means reaching for the phone.

Authizi fills that gap for personal use: it reads the **Authenticator key** you saved in your own vault,
through the official Bitwarden CLI, and calculates the code on your computer.

If you want autofill, mobile support and a maintained product, [Bitwarden Premium](https://bitwarden.com/pricing/)
is worth paying for, and it supports the people who build Bitwarden.

## Features

- 🔓 Unlock with your master password, or through the Bitwarden desktop app (Touch ID on macOS, Windows Hello on Windows, system authentication on Linux)
- 🔎 Search, then click to copy (or press Enter for the first match)
- 🔄 Refresh from Bitwarden after adding or changing a login
- ⏱️ Live countdown for each code
- 🧹 Clipboard cleared after 30 seconds, with a countdown on screen
- 📷 Import from Google Authenticator (or a website's 2FA setup code) by camera or from an image
- 🔒 Auto-lock after 5 minutes, and when the screen locks
- 📌 Hangs from the menu bar (macOS) or system tray (Windows) icon, or works as an ordinary window, and can start when you log in

## Importing from Google Authenticator

In Google Authenticator, open the menu and choose **Transfer accounts > Export accounts**. In Authizi, click
**Import**, then **Use camera**, or choose, paste or drop a picture of the QR code. A website's 2FA setup code works
the same way. Authizi lists the keys it finds with their current codes.

With the vault unlocked, it suggests which Bitwarden login each key belongs to. Nothing is written until you
review the changes, unlock again and confirm:

- A login is preselected only when its website and username both match and nothing else does.
- A login that already has a different key is left alone unless you choose to replace it. The old key is then
  kept on the item, in a hidden field named *Previous authenticator key*.
- If Authizi cannot sync, or the item changed since it was loaded, nothing is written to it.

You can also create a new login, or copy a key and paste it into Bitwarden yourself. The images contain your
keys: delete them when you are done. Camera scanning has not been tried on Windows or Linux.

## Download

Builds are published on the [Releases page](https://github.com/gwinlabs/authizi/releases).
If it is empty, no release has been published yet: build from source below.

| Platform | File |
|---|---|
| macOS (Apple Silicon and Intel) | `authizi-macos-universal.dmg` |
| Windows (x64) | `authizi-windows-x64.exe` |
| Linux (x86_64) | `authizi-linux-x86_64.AppImage` |

The builds are not signed by a registered developer:

- **macOS:** drag Authizi onto the Applications folder, open it once, then allow it under System Settings > Privacy & Security > Open Anyway.
- **Windows:** if SmartScreen warns, choose More info > Run anyway.
- **Linux:** run `chmod +x authizi-linux-x86_64.AppImage` first.

## Running in the tray

On macOS and Windows the window hangs from its icon: click the icon to open it, and click elsewhere or press
Escape to put it away. It stays open while unlocking or importing. Right-click the icon for the menu.

Turn **Attach the window** off in Settings for an ordinary window, which can optionally keep running behind the icon
when closed. On Linux the ordinary window is the default, because most desktops do not let an app place its own window.

With **Start when I log in** on, Authizi starts locked, and out of sight if it has an icon.
Started this way it does not see your shell's `PATH`: it finds `bw` in the usual Homebrew folders, but not one
installed elsewhere, such as through nvm. On Linux the tray needs a desktop that shows status icons (GNOME needs an
extension), and the tray has not been tried on Windows or Linux.

## Getting started

You need:

- The [Bitwarden CLI](https://bitwarden.com/help/cli/), already logged in with `bw login`
- Optional, for unlocking without typing your password: the Bitwarden desktop app
- To build from source: [Rust](https://rustup.rs) (or `brew install rust`)

Then add an **Authenticator key** to a login in Bitwarden.

### macOS

```sh
git clone https://github.com/gwinlabs/authizi.git
cd authizi
./scripts/bundle-mac.sh
open "target/Authizi.app"
```

### Windows (untested)

```sh
cargo build --release
```

Run `target\release\authizi.exe`. Put the standalone `bw.exe` on your `PATH`, or set `BW_PATH` to it.
The npm-installed `bw.cmd` is not supported.

### Linux

```sh
cargo build --release
./target/release/authizi
```

## Security

| | |
|---|---|
| **In memory** | Names, usernames and authenticator keys. Passwords are skipped while loading. The buffers holding the CLI's output are wiped, but copies made by the UI and by parsing while saving may not be. |
| **On disk** | Nothing secret. A settings file for the tray choice, a lock file so only one copy sits in the tray, and, if you turn on starting at login, one entry telling your system to do so. |
| **Your vault** | Changed only when you confirm an import. |
| **CLI session** | The CLI is locked again after each load or save, which also ends a `bw` session you have open in a terminal. Quitting in the middle of one can leave it unlocked. |
| **Camera and images** | Read on your computer; camera pictures are not saved. Imported keys stay in memory until you press Back or the app locks. |
| **Network** | None of its own. The Bitwarden CLI syncs your vault. |
| **In the tray** | Closing the window hides it and turns off the camera. An unlocked vault stays unlocked until it locks as usual. |
| **Locking** | After 5 minutes without input in the window, including time asleep, and when the screen locks. On Linux, only if your desktop reports the lock to systemd. |
| **Clipboard** | Cleared after 30 seconds and on quit. History tools are asked not to keep it, but not all of them listen. |
| **Screen capture** | The window asks to be left out of screenshots and sharing. Newer macOS capture tools ignore this, and Linux has no such option. |
| **Finding `bw`** | From `BW_PATH`, then `PATH`. Anyone who can change those for the app can have it run their program instead. |

Keeping passwords and 2FA keys in one vault is convenient, but anyone who gets into it has both.
Use a strong master password, and keep your Bitwarden account's own recovery code somewhere else.

This code has not had a security audit.

## Development

```sh
cargo test                           # RFC 6238 test values and a fake CLI
BW_PATH=demo/fake-bw.sh cargo run    # made-up data, master password: demo
# Add FAKE_BW_EXTRA=1 for logins that match the sample accounts of a QR export.
```

## License

[MIT](LICENSE)
