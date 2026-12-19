# Browser Plan

A fast, lightweight Windows browser for daily use by you and a few friends.

## Your answers (the requirements)

| Topic | Decision |
|---|---|
| Goal | Daily driver: every real website must work |
| Engine | Reuse an existing engine; we optimize everything around it |
| Platform | Windows (11) only |
| Who codes | Claude writes all the code; you test, decide, and give feedback |
| Coming from | Brave / Opera / Arc |
| "Fast" means | Instant startup, low RAM, fast page loads, and a snappy UI (all four) |
| Typical tabs | 1–10 |
| PC | High-end |
| Must-haves | Ad/tracker blocking, Chrome extensions, import from your current browser, sync (later) |
| Interface | Customizable: switch between top tabs, vertical tabs, minimal; themes |
| Privacy | Not the top priority, but no telemetry and trackers blocked |
| Extras | Tab sleeping, command palette (Ctrl+K) |
| Extensions you rely on | Password manager → **built into the browser** instead |
| Password unlock | Windows Hello (PIN / fingerprint / face) |
| Sync | Not in version 1 |
| Search | Google by default |
| Users | You and friends: needs an installer and auto-updates |
| Approach | Fast core first, then add features one at a time while measuring speed |
| Password import conflicts | The password already saved in Flint wins; the file's differing one is skipped and counted |
| Pop-ups | Pop-ups a page opens without a click are blocked by default, with a bar to open them anyway; a Settings switch turns this off |
| Passwords in private windows | Flint asks before saving (also for a password it suggested); nothing is saved without a Save click |

---

## The core technical choice

**Engine: Microsoft WebView2** (the Chromium engine that Edge uses, built into Windows 11).

Why this is the fastest realistic option for you:
- **Every site works.** It's the same engine as Chrome, Edge, and Brave, and it gets security updates automatically through Windows.
- **Tiny download and fast startup.** The engine is already installed and usually already loaded in memory by Windows. Our browser is just a small app (a few MB) instead of a 150 MB+ Chromium copy.
- **Built-in hooks for what we need.** WebView2 has official APIs for:
  - putting background tabs into low-memory mode and suspending them (tab sleeping)
  - loading Chrome extensions
  - private (InPrivate) profiles
  - downloads, permissions, printing, and DevTools

**Shell (everything around the page): Rust, with a native Windows UI.**
- Rust compiles to fast native code with no garbage-collection pauses and very low memory use.
- The tab strip, address bar, and command palette are drawn with Windows' own graphics stack (Direct2D / DirectWrite / DirectComposition), not a web page. That keeps the UI instant and the shell's own memory around 20–30 MB.
- Internal pages (Settings, History, Passwords, Downloads) are simple built-in HTML pages, like `chrome://settings`.

**Alternatives considered and rejected**
- *Electron* has better extension support but bundles a second full copy of Chromium: slower startup and more RAM.
- *Forking Chromium* gives the most control, but builds take hours, need 100 GB+, and every Chromium update has to be merged by hand.
- *Writing an engine from scratch* means most modern sites wouldn't work for years.

---

## Speed strategy (how we make it fast, and prove it)

### Startup
- The window and UI paint immediately in native code, while the engine starts in parallel. You see the browser before the engine has finished loading.
- Session restore loads **only the active tab**. Other tabs appear in the strip but load only when clicked.
- Optional "preload at sign-in" setting (like Edge's Startup Boost), off by default.

### RAM
- All tabs share one engine environment.
- Background tabs drop to the engine's low-memory mode right away. After a few minutes idle they're **suspended** (frozen); after longer they're **discarded** (fully unloaded, reloads on click). The timings are adjustable, and you can pin tabs to exempt them.
- No bundled extras that run in the background: no crypto wallet, VPN, news feed, or telemetry.

### Page loads
- **Built-in ad/tracker blocker** running inside the engine's network layer, using the same filter lists as uBlock Origin / Brave. Blocking ads typically cuts page weight and load time substantially.
- Preconnect to a site while you're typing its address, and preload the top suggestion.
- Modern network features (HTTP/3, speculation rules) stay on.

### Snappy UI
- Native drawing, no animations unless you turn them on, and keyboard shortcuts for everything.
- Command palette (Ctrl+K) searches tabs, history, bookmarks, and actions instantly from a local index.

### Measuring it (the "performance budget")
We build a small benchmark tool in Phase 0 and run it after every feature. A feature that breaks the budget gets fixed before we move on.

| Metric | Target (to confirm in Phase 0 against Brave on your PC) |
|---|---|
| Click icon → window visible | < 100 ms |
| Click icon → can type in address bar | < 250 ms |
| Shell RAM (excluding web pages) | < 30 MB |
| Total RAM with 10 typical tabs | Noticeably lower than Brave |
| Keypress → address bar update | < 16 ms (one screen frame) |
| Speedometer 3 score | Same as Edge (same engine) |

---

## Phases

### Phase 0: Setup and feasibility checks ✅ done (results in PHASE0-RESULTS.md)
Install the tools (Rust, Visual Studio Build Tools, Git) and set up version control so nothing is ever lost. Then build a bare-bones test window and **check the risky things before building on them**:
1. **Google sign-in** works inside WebView2. Google sometimes blocks "embedded" browsers, so this has to be checked first.
2. **Netflix / Spotify / Disney+** play (DRM video support).
3. A Chrome Web Store extension loads and runs.
4. The ad-blocking approach works at full speed.
5. Startup time and RAM baseline compared with Brave on your PC.

If any check fails, we adjust the plan before writing the real browser.

### Phase 1: Fast core (usable daily) ✅ done (results in PHASE1-RESULTS.md)
- Reuse the running engine when reopening, to avoid the ~4 s quick-reopen delay found in Phase 0
- Window with Windows 11 styling (Mica background, dark/light following Windows, accent color)
- Top tab strip: new, close, reorder, pin, reopen closed tab (Ctrl+Shift+T)
- Address bar: Google search, URL detection, suggestions from history
- Back / forward / reload, zoom, fullscreen, find in page (Ctrl+F)
- Downloads (with a downloads list), printing, DevTools (F12)
- Session restore
- **Ad/tracker blocker** with a per-site on/off toggle
- **Tab sleeping**
- Site permission prompts (camera, mic, location, notifications)
- All the standard keyboard shortcuts you're used to

### Phase 2: Daily-driver essentials ✅ (done; see PHASE2-RESULTS.md)
Your choices: build import + bookmarks first; import from Opera GX, Chrome and Edge; bookmarks bar always shown; saved passwords fill in automatically.
- ✅ Bookmarks bar (always shown, Ctrl+Shift+B hides it), star button / Ctrl+D, bookmarks in address bar suggestions
- ✅ Site icons saved per site (bookmarks and restored tabs show the right icon)
- ✅ Window buttons: Windows' own minimize / maximize / close (fixes the doubled icons; adds Snap Layouts)
- ✅ Bookmark manager (flint://bookmarks, Ctrl+Shift+O): rename, move by dragging, folders, delete, search
- ✅ History page (flint://history, Ctrl+H): search, delete entries, clear all
- ✅ **Import from Opera GX / Chrome / Edge:** bookmarks, history and site icons, directly, even while that browser is open. Passwords come in through the browser's "export passwords" file (those browsers lock their saved passwords to themselves)
- ✅ **Built-in password manager:** offers to save logins, **fills them in automatically**, suggests strong passwords, encrypted with your Windows account, **Windows Hello** before showing or copying a saved password (flint://passwords)
- ✅ **Command palette (Ctrl+K):** open tabs, commands, bookmarks and history in one list
- ✅ Settings page (flint://settings): search engine, bookmarks bar, startup, tab sleeping timings, password options, import, clear browsing data
- ✅ Private windows (Ctrl+Shift+N): nothing saved, "Private" badge, ad blocker still on

### Phase 3: Customization ✅ done (see PHASE3-RESULTS.md)
Your choices: vertical tabs sidebar as an option next to top tabs (no ultra-minimal mode); colors follow Windows by default, plus preset themes and a custom accent color; toolbar buttons can be shown or hidden; compact mode as an option.
- Layout switcher: top tabs / **vertical tabs** sidebar
- Themes: follow Windows (default), light / dark override, presets, custom accent color
- Compact or comfortable density
- Show or hide toolbar buttons

### Phase 4: Extensions ✅ done (see PHASE4-RESULTS.md)
- Install from the Chrome Web Store (WebView2 can't install from the store directly, so we build a one-click helper)
- Extensions menu: enable, disable, remove, pin to toolbar
- Test popular extensions and keep a "known to work" list. Note: extensions that control the browser itself (tab managers) may not fully work. Simple ones (Dark Reader, translators, Grammarly, video speed) should.

### Phase 5: Sharing with friends — mostly done (see PHASE5-RESULTS.md)
- ✅ Installer (a single setup .exe, no admin prompt)
- ✅ Auto-updates: on from 1.0.1, from the newest GitHub release; the update file is signed with the owner's key (scripts\make-update-key.ps1); quiet install on close. Tested for real Dec 18: the owner's 1.0.1 found, downloaded and installed 1.0.2 from GitHub, then cleaned up
- ✅ Extension updates, docked side panels, extension shortcuts (see OVERNIGHT-RESULTS.md)
- ✅ Crash reports: saved on the PC; after a crash Flint offers to share (nothing sent automatically)
- ✅ Code signing: skipped for now (friends see the "Windows protected your PC" warning once)
- ✅ Default browser registration, "Open with" for .html and .pdf, Uninstall in Installed apps

### Later (after version 1)
- Sync (likely encrypted through OneDrive, which needs no server)
- Split view, reader mode, other features as you want them

---

## Known limitations of this approach
- **Extensions are partial.** Most simple extensions work; some deep ones won't. This is why the password manager is built in.
- **Windows only**, by design. Mac or Linux later would need a different engine.
- **Engine updates come from Microsoft.** That's good for security, but we can't change how the engine itself renders pages, so raw page speed is the same as Edge. We win on ads blocked, memory, startup, and UI.
- Google sign-in and DRM video are the two unknowns that Phase 0 settles.

## How we'll work together
- I write the code, build it, run it, and measure it. You use it and tell me what feels slow or wrong.
- After each phase you get a version to try as your daily browser, and we fix whatever bugs you before moving on.
- The code lives in this folder with full version history, so anything can be undone.

## Name ideas (pick one, or suggest your own)
- **Kestrel**: the fastest hovering bird
- **Flint**: small, hard, sparks fast
- **Mako**: the fastest shark
- **Glide**: smooth and effortless
- **Nimbus**: light and airy

Default look: dark mode following Windows, Mica background, your Windows accent color, and a clean, compact layout.
