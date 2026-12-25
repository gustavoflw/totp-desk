<div align="center">

# 🔐 TOTP Desk

**Your Bitwarden 2FA codes, one click away on your desktop.**

A small native app written in Rust.

![License: MIT](https://img.shields.io/badge/license-MIT-blue)
![Rust](https://img.shields.io/badge/rust-2024-orange)
![Platform](https://img.shields.io/badge/platform-macOS%20%7C%20Windows%20(untested)-lightgrey)

<img src="docs/screenshot.jpg" width="360" alt="TOTP Desk listing codes for made-up demo accounts">

</div>

> [!NOTE]
> Unofficial project, not made or endorsed by Bitwarden. The Windows version has not been built or tested yet.

## Why this exists

The free Bitwarden plan lets you keep your passwords, but it does not generate 2FA codes for them. That is a
Premium feature. So the codes end up in a phone app, and every login means reaching for the phone.

TOTP Desk fills that gap for personal use: it reads the **Authenticator key** you saved in your own vault,
through the official Bitwarden CLI, and calculates the code on your computer.

If you want autofill, mobile support and a maintained product, [Bitwarden Premium](https://bitwarden.com/pricing/)
is worth paying for, and it supports the people who build Bitwarden.

## Features

- 🔓 Unlock with your master password, or with Touch ID / Windows Hello through the Bitwarden desktop app
- 🔎 Search, then click to copy (or press Enter for the first match)
- ⏱️ Live countdown for each code
- 🧹 Clipboard cleared after 30 seconds
- 🔒 Auto-lock after 5 minutes

## Getting started

You need:

- [Rust](https://rustup.rs) (or `brew install rust`)
- The [Bitwarden CLI](https://bitwarden.com/help/cli/), already logged in with `bw login`
- Optional, for Touch ID / Windows Hello: the Bitwarden desktop app

Then add an **Authenticator key** to a login in Bitwarden.

### macOS

```sh
git clone https://github.com/gustavoflw/totp-desk.git
cd totp-desk
./scripts/bundle-mac.sh
open "target/TOTP Desk.app"
```

### Windows (untested)

```sh
cargo build --release
```

Run `target\release\totp-desk.exe`. Put the standalone `bw.exe` on your `PATH`, or set `BW_PATH` to it.
The npm-installed `bw.cmd` is not supported.

## Security

| | |
|---|---|
| **In memory** | Names, usernames and authenticator keys. Passwords are discarded after loading, though not overwritten. |
| **On disk** | The app writes nothing itself. |
| **Network** | None of its own. The Bitwarden CLI syncs your vault. |
| **Locking** | After 5 minutes without input in the window, including time asleep. It does **not** lock the moment your screen locks. |
| **Clipboard** | Cleared after 30 seconds and on quit. Clipboard history tools may still keep a copy. |

Keeping passwords and 2FA keys in one vault is convenient, but anyone who gets into it has both.
Use a strong master password, and keep your Bitwarden account's own recovery code somewhere else.

This code has not had a security audit.

## Development

```sh
cargo test                           # RFC 6238 test values and a fake CLI
BW_PATH=demo/fake-bw.sh cargo run    # made-up data, master password: demo
```

## License

[MIT](LICENSE)
