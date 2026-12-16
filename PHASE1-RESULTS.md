# Phase 1 results: Flint's fast core

Flint is a 2.3 MB program (plus the built-in ad blocker) that runs on Microsoft's WebView2 engine (the same engine as Edge). Its interface is drawn natively.

## Speed (release build, this PC)

| Measure | Flint | Phase 0 test app | Opera GX |
|---|---|---|---|
| Window on screen | **30 ms** | 26 ms | ~4.7 s (fresh profile) |
| First page fully loaded (cold start) | **~0.37 s** | 0.28 s (no extensions) | — |
| Opening a link while Flint is running | **~0.12 s** (handed to the open window) | — | — |
| Reopening within 8 s of closing | instant (engine kept warm) | ~4.4 s | — |

The window is drawn on the CPU instead of the GPU. Starting the GPU cost ~170 ms at launch; the CPU draws the tab strip in well under 1 ms.

## Memory: the same 10 sites as Phase 0, with the real ad blocker (uBlock Origin Lite)

| Setup | Total RAM |
|---|---|
| Opera GX (Phase 0, no blocker) | 2,640 MB |
| Flint, all 10 tabs loaded | **1,303 MB** |
| Flint, background tabs asleep | **546 MB** (79% less than Opera GX) |
| Flint, after old tabs unload | **525 MB** |

## What works
- Tabs: new, close, reorder by dragging, pin, mute, duplicate, reopen closed (Ctrl+Shift+T), middle-click to close
- Address bar: Google search, URL detection, inline completion from history, suggestion list
- Back/forward/reload, zoom, full screen (F11), find in page (Ctrl+F), print, downloads panel (Ctrl+J), DevTools (F12)
- Session restore: tabs come back on restart, and only the visible tab loads
- Ad blocker: installed automatically on first run. The shield button turns blocking off or on per site, and the choice is remembered. "Ad blocker settings" opens its dashboard.
- Tab sleeping: hidden tabs use less memory at once, freeze after 5 min, and unload after 30 min. Pinned tabs and tabs playing audio are never unloaded.
- One Flint process: a second launch passes its links to the open window
- Windows 11 look: Mica title bar, dark/light following Windows, accent color, dark menus

## Known issues / to check
- Reddit showed a "Prove your humanity" check in a fresh test profile. Watch whether it happens in daily use (it may be the fresh profile, the ad blocker, or the engine's user-agent).
- Tabs restored from a previous session show a generic globe icon until opened (site icons aren't saved yet).
- Site permission prompts (camera, mic, location) use the engine's built-in prompt; not yet tested.
