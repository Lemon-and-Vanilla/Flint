# Phase 0 results

Tested 2026-12-15 on your PC (i5-13600KF, 32 GB RAM, Windows 11), WebView2 engine version 158.

The test app is in `spike/`. It's a bare window with an address bar, not the real browser.

## Feasibility checks

| Check | Result |
|---|---|
| Netflix / Spotify-style DRM video | ✅ **Works.** Widevine (used by Netflix, Spotify, Disney+) and PlayReady are both supported. |
| Chrome extensions load | ✅ **Works.** A Manifest V3 extension loaded, and its code ran inside pages. |
| Ad blocking inside the engine | ✅ **Works** at full engine speed, using the same rule system as uBlock Origin Lite. |
| Google sign-in | ✅ **Works.** You signed in normally in the test window. |

## Speed measurements

### Startup (example.com, optimized build)
| Milestone | Time after you click |
|---|---|
| Window visible | **~26 ms** |
| Engine ready | ~33 ms |
| First tab ready | ~215 ms |
| Page fully loaded | **~283 ms** |

For comparison, a fresh Opera GX test profile took ~4.7 s until its window appeared. That's a rough number, measured with a fresh profile, but the gap is large.

**Issue found:** reopening within about 2 seconds of closing makes startup wait ~4.4 s, because the previous engine is still shutting down. **Fix in Phase 1:** keep one running instance and reuse it.

### Memory: 10 real sites
(Google, YouTube, Wikipedia, Reddit, GitHub, Amazon, CNN, Weather.com, Twitch, BBC)

| Setup | Total RAM (Task Manager "Memory") |
|---|---|
| Opera GX (fresh profile, no ad blocker) | 2,640 MB, 74 processes |
| Ours, no ad blocker | 2,196 MB |
| Ours, with test ad blocker | 1,246 MB |
| Ours, blocker + background tabs asleep | **618 MB** (77% less than Opera GX) |

Our own code (the shell) used **2–3 MB**. Everything else is the engine and the web pages.

### Page loads with vs. without the test blocker (~90 ad domains)
| Site | Without | With |
|---|---|---|
| weather.com | 3.3–4.0 s, 431 requests | **0.6 s**, 282 requests |
| speedtest.net | 170 requests, 54–60 MB page memory | **28 requests, 24 MB** |
| cnn.com | 1.5 s, 188 requests | 1.5 s, 146–177 requests |

Real filter lists (tens of thousands of rules instead of ~90) should improve cnn.com-type sites further.

## Things to watch
- The engine identifies itself to sites as "Microsoft Edge WebView2". Google sign-in accepted it. Keep an eye out for any other site that treats this as an embedded app.
- YouTube reported one failed navigation during the memory test, with the blocker on. To check in Phase 1 with real filter lists.

## Verdict
All Phase 0 checks passed. WebView2 is confirmed as the engine. Next is Phase 1 (fast core).
