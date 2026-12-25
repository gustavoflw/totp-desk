# TOTP Desk

Shows the 2FA codes for logins in your Bitwarden vault that have an **Authenticator key**.

## Needs
- Rust (`brew install rust`, or rustup on Windows)
- Bitwarden CLI (`bw`), already logged in with `bw login`
- For Touch ID / Windows Hello: the Bitwarden desktop app. Otherwise use your master password.

## Mac
    ./scripts/bundle-mac.sh
    open "target/TOTP Desk.app"

Drag the app to Applications if you like.

## Windows (not built or tested yet)
    cargo build --release

Run `target\release\totp-desk.exe`. Use the standalone `bw.exe` download on your PATH, or set `BW_PATH` to it.
The npm-installed `bw.cmd` is not supported.

## Demo and tests (Mac)
    BW_PATH=demo/fake-bw.sh cargo run    # made-up data, master password: demo
    cargo test

## What it does with secrets
- Keeps names, usernames and authenticator keys in memory. Passwords are discarded after loading,
  though not overwritten in memory.
- Writes nothing to disk itself.
- Locks after 5 minutes without input in its window (time asleep counts). It does not lock
  the moment your screen locks.
- Clears a copied code from the clipboard after 30 seconds and on quit. Clipboard history tools
  may still keep it.
