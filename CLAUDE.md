# Flint

A very fast daily-driver browser for Windows 11, built in Rust on Microsoft
WebView2 (the Edge engine), with Direct2D for its own interface. Made for the owner
and their friends. Speed is the top priority, then privacy.

## Where things stand

- `PLAN.md`: the plan, the owner's choices (decisions), and what's left.
- `PHASE0-RESULTS.md` … `PHASE5-RESULTS.md`, `OVERNIGHT-RESULTS.md`: what each
  stage built and how it was tested (progress).
- `REVIEW-NOTES.md`: the latest full review: what was fixed, and the "next" list
  (known issues).

Update these instead of starting new status files.

## Map

| Path | What |
| --- | --- |
| `flint/src/main.rs` | Start: crash reporter, one-Flint-at-a-time check, Windows registration |
| `flint/src/app.rs` | The hub: one `App` holds all state; `run()` is startup and the message loop. Other files extend `App` |
| `flint/src/window.rs`, `paint.rs`, `render.rs` | Browser windows: layout, clicks, drawing |
| `flint/src/tab.rs` | Tabs and their web views; navigation and engine events |
| `flint/src/tabdrag.rs` | Dragging a tab out into its own window, and dropping it onto another window's tabs |
| `flint/src/omnibox.rs`, `palette.rs`, `shortcuts.rs` | Address bar, command palette, keyboard shortcuts |
| `flint/src/internal.rs`, `pages_backend.rs`, `flint/pages/` | flint:// pages (Settings, History, Bookmarks, Passwords, Extensions, Welcome on first run, and the New tab page) |
| `flint/src/settings.rs`, `bookmarks.rs`, `history.rs`, `session.rs`, `favicons.rs`, `import.rs`, `backup.rs` | Saved data (backup.rs: Settings > Back up / Restore) |
| `flint/src/bar.rs` | The info bar under the toolbar (blocked pop-up, undo, engine restarted, couldn't save) |
| `flint/src/passwords.rs`, `passwords_ui.rs`, `hello.rs`, `flint/pages/autofill.js` | Password manager (DPAPI-encrypted, Windows Hello) |
| `flint/src/blocker.rs` | Built-in ad blocker (uBlock Origin Lite) |
| `flint/src/extensions.rs`, `ext_ui.rs`, `ext_popup.rs`, `ext_shim.js` | Chrome Web Store extensions |
| `flint/src/profiles.rs` | Profiles (School / Personal): one data folder and one Flint process each; list in profiles.json |
| `flint/src/updater.rs`, `winshell.rs`, `single_instance.rs`, `crash.rs` | Updates, Windows integration, single instance, crash reports |
| `setup/` | The installer ("Flint Setup.exe"); carries a packed copy of Flint |
| `scripts/` | `build-setup.ps1` (make the installer), `fetch-ubol.ps1` (get the ad blocker) |
| `spike/` | The first speed experiment; not part of Flint |

## Rules

- **Speed is a feature.** Don't add work at startup or on every page. Window
  appears in about 22 ms; keep it there.
- **Keep the machine light.** Build at low priority with 2 jobs
  (`CARGO_BUILD_JOBS=2`); run one test copy of Flint at a time.
- **Build folder:** comes from `CARGO_TARGET_DIR`; set it before cargo, or the
  build lands inside the (synced) project folder. After the project folder moves
  or is renamed, delete `<build folder>\release\build\flint-*` before building,
  or build scripts keep the old path.
- Run `scripts\build-setup.ps1` from inside the `Flint` folder (`cd` there first).
  Started elsewhere it isn't found; passed as a full path through `cmd`, the spaces
  in the folder path break the quoting.
- **Never test on the real profile.** Test copies get `--data-dir <test folder>`.
  Reading the real profile to debug is fine; changing it is not.
- **Install only through the owner's terminal and only while Flint is closed.**
  Claude's own shell sees a private copy of the registry (the Claude app's), so
  installs and default-browser checks from it are wrong. After any install test
  from Claude's shell, check that private registry doesn't point at a test copy.
- **Never** allow camera or microphone access, enter credentials, or trigger
  Windows Hello on the owner's behalf.
- Stop only processes you started, by their id.
- Keep each file's existing line endings when editing (some files use CRLF,
  some LF).

## Checking work

- `cargo test -p flint --release` must pass.
- For anything visible, open it in a test copy (DevTools port via
  `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=--remote-debugging-port=9333`) and see it
  work, not just compile.

## Working with the owner

This repo is **public**: anyone can read the code and its whole history.

- The owner is not a programmer. Claude writes all the code. Explain in plain
  language, and ask product questions, not implementation questions.
- Commit and push finished work without asking. Commit messages explain the why.
- Never put personal details in shared files: no Windows username, home paths,
  email addresses, device or home-server names, and no hints of where the owner
  lives or studies (city, school, school web addresses, favourite teams), in
  tests and examples too. Those go in `CLAUDE.local.md` (git-ignored) or
  Claude's own memory. Commits use the GitHub no-reply email address.

## How work gets done

- The repo is used from two PCs and several sessions. Run `git pull` before
  starting work, and again before pushing.
- The main session plans, does the building, and checks results. Code changes
  are made one at a time in the main session, not by parallel workers.
- Use agents for reading, not writing: `finder` for "where is X / what calls Y",
  `reviewer` for an independent read of a change. Give it the code, not your
  conclusion. (Both live in the user-level `~/.claude/agents`.)
- Every task has a **Done when:** check that can be run or seen.
- Never pass on an agent's findings unchecked.
- At the end of a session with real work in it, run the `reflect` skill.
