# Flint

A fast, private web browser for Windows 11. It runs on Microsoft's WebView2
(the engine inside Edge) and draws its own window with Direct2D, so it opens in
a few hundredths of a second.

What it has: tabs (top or side), tab sleeping, a command palette (Ctrl+K),
bookmarks, history, a built-in ad blocker, a password manager unlocked with
Windows Hello, private windows that save nothing, and extensions from the
Chrome Web Store.

## Installing

Run `Flint Setup <version>.exe`. It needs the WebView2 runtime, which Windows 11
already includes.

## Building

You need Rust (https://rustup.rs). From this folder:

```
cargo build -p flint --release
```

The browser is `target\release\flint.exe` (or under `CARGO_TARGET_DIR` if that's
set). `scripts\build-setup.ps1` makes the installer, and `cargo test -p flint
--release` runs the tests.

## Where things are

- `PLAN.md`: the plan and the choices behind it.
- `REVIEW-NOTES.md`: the latest review, and what's left to do.
- `bench\`: speed tests.
- `CLAUDE.md`: a map of the code.
