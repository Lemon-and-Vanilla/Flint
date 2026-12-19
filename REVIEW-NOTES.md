# Dragging a detached tab back (Dec 19, 2026)

- A single tab starts moving its window after the normal 5 DIP drag threshold,
  including from maximized. Tabs in a group still reorder before tearing off.
- During a native move, Flint keeps the original grab point under the cursor.
  The drop marker and final insertion use the pointer position. A compatible
  tab strip wins over Windows snapping at the top edge. Elsewhere Windows
  keeps its usual window placement. Escape while dragging cancels the join.
- Checked with the release tests and a temporary build using simulated pointer
  positions and real WebView2 windows. Four rounds each with top and side tabs
  kept the tab in the intended slot with the same controller.
- Also checked the release build with Windows mouse input in a clean test
  profile. Tore out the middle tab, grabbed it again and dragged it 41 px
  right and 64 px down. The window moved exactly that far. Dropping it on
  the other window restored the original order with the middle tab active.
  The Windows snap preview at the screen edge still needs a hands-on check.

# Dragging tabs out (Dec 18, 2026)

Tabs can be dragged like in other browsers (`flint/src/tabdrag.rs`):
- Along the strip the tab now follows the pointer (before, it only jumped once the
  pointer passed the next tab's middle, which felt like no dragging at all).
- Pulled out of the strip (30 DIP below it, 40 to the side; with tabs on the side,
  40 to the right of the sidebar) it becomes its own window under the pointer, at
  the old window's normal size. The page moves with it (SetParentWindow): no reload.
  Windows then carries that window while the button is held, so a screen edge
  snaps it to half the screen. A window's only tab carries the window itself.
- Carried over another Flint window's tabs (same private/normal kind), a blue marker
  shows where it lands; letting go there moves the tab in and closes the carried
  window. Snapped (size changed) it stays apart.
- Found while testing: after a tear-off the two windows could keep taking the
  focus from each other (flicker, half a core busy). A page now only takes focus
  when its window is the active one (others get it when activated), and a late
  WM_SETFOCUS that focus has already left does nothing.
- The carry only starts when the real button is held and the pointer is where the
  drag is, so a drag from a test or remote tool never takes over the mouse.
- Fixed after a fresh review: dropping onto a monitor with other scaling now joins
  (its resize isn't taken for a snap); a carry asked for after the button was let go
  ends at once instead of sticking the window to the pointer; the marker follows
  where the window is going, not where it was; a marker can't stay behind when the
  carried window closes; a new page is only re-parented if its tab moved.
  Left as is: Esc during the carry still joins if the window ends over a strip
  (rare); a tab whose new window can't be created is lost (window creation
  failing at all); the new window takes the old one's pixel size even on a screen
  with other scaling.
Checked in test copies (posted mouse messages, second monitor): reorder, tear-off
with tabs on top and on the side, drop back between two tabs, 10 tear-off/drop
rounds with no CPU left busy, a page marker kept through all of it, session saved
with both windows, keyboard focus in the page on start and tab click.
Not checked: a real mouse drag (the carry itself, snapping, the marker while
carried; the marker was seen with a test switch), private windows (same code,
private flag carried; joining only between windows of the same kind).

# Profiles (Dec 17, 2026)

Separate profiles (for example School and Personal), each with its own history,
bookmarks, passwords, sign-ins, settings and extensions, open side by side.
- Each profile is a data folder and its own flint.exe process (one per folder, as
  before). The first profile is the original folder; others are in its
  `Profiles\<id>` folder. Names and colours: `profiles.json` in the first folder.
- `flint.exe --profile <id>` opens one. A deleted profile's shortcut opens the first.
- Toolbar: a circle with the profile's initial in its colour (can be hidden under
  Toolbar buttons). Its menu switches profile, adds one, or opens Manage profiles.
- Settings > Profiles: add (opens it in a new window, with a copy of the saved
  passwords and nothing else), rename, change colour, open, delete (asks first;
  the folder goes to the Recycle Bin; not the first one or an open one).
- Installed copy: each profile other than the first has its own taskbar button
  (app ID Flint.Browser.<id>) and pins to the taskbar as that profile.
- Only the first profile checks for updates. Links from other apps open in the
  first profile.
  An update installs when the first profile closes and no other profile is open;
  someone who only ever uses another profile won't get updates (worth fixing once
  updates are switched on).
- Fixed after a fresh review: taskbar pins of other profiles are no longer
  rewritten to the first profile; Uninstall checks every profile is closed; a
  delete moves the folder aside first (refused cleanly while it's still closing)
  and Windows warns before deleting for good; a damaged profiles.json is kept as
  .bad and never saved over; device names like "Con" get a safe folder name.
Checked in test copies: add School (new process, welcome page, passwords copied,
titles "Flint (School)" / "Flint (Personal)"), open it again (new window in the
running School), rename (duplicate names refused), delete after closing it.
Not checked: the toolbar menu by hand, and taskbar grouping/pinning (only the
installed copy gets app IDs).

# New tab page (Dec 17, 2026)

New tabs show flint://newtab: a clock, a box that hands typing to the address bar,
and the eight sites you visit most (one per site, faded over a few weeks; never in
private windows). Hover a site for an x to remove it; "Show removed sites again"
brings them back. Settings > Appearance > "Show the new tab page" turns it off for
a blank page. The page counts as an empty tab everywhere (util::is_blank).
Checked in a test copy: shows on start and after restore, typing on the page goes
to the address bar, remove/restore saved, switch off gives about:blank. Not driven
by hand: a private window (no shortcut can be sent from Claude's shell).

# Ten ideas built (Dec 17, 2026)

All ten ideas from the ponder review below, plus your three decisions, are built,
each checked in a test copy unless noted.

| # | What | How it was checked |
|---|---|---|
| 1 | Password import keeps the password you already had saved | New test |
| 2 | Private windows ask before saving a password, including one Flint suggested | Code traced (needs a real sign-up form) |
| 3 | Pop-ups need a click (Settings > Pop-ups, on by default); a bar says "Blocked a pop-up" with **Open it** | Test copy: blocked, then opened from the bar; a clicked pop-up opened at once |
| 4 | Ctrl+Shift+T also reopens a closed window (whichever closed last) | Code traced (needs real keystrokes) |
| 5 | The page engine restarts itself if it crashes, and reloads your tabs | Test copy: engine process killed, tabs came back, bar shown |
| 6 | A bar says so when bookmarks, passwords, settings or extensions can't be saved | Test copy: locked bookmarks file showed the bar |
| 7 | Undo for removed bookmarks (star, bar menu, Bookmarks page) | Test copy: removed B from A,B,C, Undo put it back in place |
| 8 | A copied password is cleared from the clipboard after a minute (unless you copied something else) | Code read (needs Windows Hello) |
| 9 | Top tabs scroll with the mouse wheel when they don't fit, with an all-tabs list button | Test copy with 80 tabs |
| 10 | Settings > Site permissions lists what you allowed or blocked, with Reset | Test copy (permissions stored with a temporary test build) |
| 11 | Settings > Your data: Back up and Restore | Test copy through the real folder dialog; restore applied on restart; new test |
| 12 | A welcome page the first time Flint opens on a new profile | Test copy: shown once, settings saved, not shown again |

A fresh review of these features found 14 problems; 13 were confirmed and fixed:

- Restore moves your current data into a "before-restore" folder instead of
  deleting it, so a failed step loses nothing and a restore can be undone by hand.
  Items the backup doesn't have are moved aside too, so a restore really restores.
- Closing Flint with a restore waiting now exits at once, so reopening applies it
  (before, reopening within 8 seconds skipped it until some later start).
- A backup that fails part-way is deleted, never left half made. If history can't
  be copied, the backup goes ahead without it and says so.
- A copied password is cleared when Flint exits, not only after a minute.
- The "Blocked a pop-up" bar goes away when the page moves on, and has no
  Open it button for a pop-up with no address.
- Importing passwords into an unreadable passwords file now says so, instead of
  reporting success and saving nothing.
- Ctrl+Shift+T skips closed windows that held only empty tabs.
- Undo doesn't add a bookmark twice if you bookmarked the page again meanwhile.
- Top tabs: the active tab stays in view after resizing or pinning; "+" and the
  all-tabs button no longer run under the Private badge; touchpad scrolling
  moves one tab per notch, not per tiny step.
- The engine restart limit (3) only counts crashes within 10 minutes of each
  other, and extension pop-ups are closed when the engine dies.

Not changed: private windows don't get the "engine restarted" bar (bars skip
private windows on purpose).

# Ponder review (Dec 17, 2026)

You asked for 30 minutes; the run went from 00:33 to about 01:05. Everything is on
the branch `ponder/2026-12-17-0033` (34 commits, one fix each), not merged, not
installed. Your real profile was only read (the log), never changed. Test windows
opened on the second screen.

## Coverage

All 67 files on the list (Flint's code, pages, scripts, installer, build files and
docs) were read in full by five reviewers, each through five lenses: bugs, wrong
logic, mismatches with your plan, rough edges for you, and privacy. Left out on
purpose: the bundled ad blocker (uBlock Origin Lite, someone else's code) and
`spike/` (an old experiment). A sixth reviewer then read every fix from this run,
and found five problems in my own fixes; all are fixed below (#28 to #33).

## What's working

- The real log from your everyday copy shows no errors.
- Private windows: not saved to the session, history or closed-tab list; the
  private profile and ad blocker are reset when the last one closes.
- The "freeze" protections: a locked bookmarks, passwords or extensions file is
  never saved over (settings now too, #7).
- Drawing, screen scaling (DPI), light/dark mode and accent colour, keyboard
  handling and the message loop all checked and found sound.
- iframes inside a web page can't send commands to flint:// pages (ruled out
  below).

## Fixed

| # | Problem | Fix | How it was checked |
|---|---|---|---|
| 1 | Crash reports included web addresses and your Windows username | Both are replaced before the report is written | Test |
| 2 | 192.168.1.1, myserver:2283 or nas.local opened as https (fails) or searched | Home-network addresses open as http | Tests |
| 3 | Opening Flint while it was frozen did nothing at all | A message says it's closing or stuck, and how to fix it | Code traced |
| 4 | Ad-blocker shield could show "off" wrongly in private windows, or record a change the blocker never made | Private windows always show on; only confirmed changes count | Code traced |
| 5 | A password Flint suggested was lost if saving offers were off for the site | It's always saved (see "Decisions I made") | Code traced |
| 6 | A home-server name appeared in docs and tests | Replaced with "myserver" | Search |
| 7 | A settings file locked by antivirus at start-up was replaced by default settings | Left alone for that run; a damaged one is kept as settings.json.bad | Test |
| 8 | A save failed outright if antivirus held the file for a moment, leaving a .tmp file | Three tries over about 100 ms; the .tmp is removed | Test |
| 9 | A window last used on an unplugged monitor reopened off-screen | It opens centred on the main screen | Code traced |
| 10 | Pinned tabs froze after 5 minutes in the background, though the plan says pinned tabs don't sleep | Pinned tabs never freeze | Tests pass; code traced |
| 11 | Links from other apps could open in a private window (no history) | They go to a normal window | Code traced; reviewed |
| 12 | Clearing browsing data could stick on "Clearing..." | It answers, and the page shows the failure | Code traced |
| 13 | Clearing a bookmark's address saved a Google search link | The old address is kept | Code traced |
| 14 | A page that crashes on load reloaded forever | A second crash within 30 s stops at the error page | Reproduced in a test copy, fixed, rechecked |
| 15 | Text left in the address bar stayed after the page moved on | It's replaced, unless you're typing | Code traced |
| 16 | Alt+Tab during a tab drag left the drag stuck to the mouse | Losing the mouse ends the drag | Code traced; reviewed |
| 17 | After several crashes, old crash notices came back one per start | Only the newest is offered | Test |
| 18 | The bookmark star missed x.com when the page was x.com/ | Matched (only for a bare site name, #33) | Test |
| 19 | A late title was filed in history under the next page; huge titles slowed drawing | Filed under the right page; capped at 500 characters | Test copy (#30) |
| 20 | Allowing ads on a site wrote the site's name to the log (even from private windows) | The log no longer names it | Search |
| 21 | Some accent colours came back one shade off | Rounded correctly | Test |
| 22 | Extension names with "&" showed wrongly in menus | Shown as written | Code traced |
| 23 | "Add password" with a bare word saved it for google.com | Needs a website address | Code traced |
| 24 | The speed test failed without CARGO_TARGET_DIR set | Falls back to the default build folder | Path checked |
| 25 | README.md was empty; speed-pass notes said "not merged" | README written; notes corrected | Read |
| 26 | In full screen, Ctrl+T/L typed into a hidden address bar; Ctrl+K did nothing | These leave full screen first | Code traced only (needs a keypress) |
| 27 | History "Show more" skipped pages visited in the same second; ticked rows stayed ticked after a new search | Exact continuation; search clears ticks | Test; History page checked in a test copy |
| 28 | Importing bookmarks twice doubled them | Ones you have are skipped, and the summary says so | Test |
| 29 | (from #2) "10:30" and "16:9" opened as addresses | They're searches again | Tests |
| 30 | (from #19) History could still take the old title at page load | Uses the loaded page's own title | Test copy |
| 31 | (from #3) A Flint that was only closing was called "not responding" after 2 s | Waits about 6 s; message says it may be closing | Code traced |
| 32 | (from #12) If the engine wasn't ready, history was cleared and then an error shown | Checks the engine first | Code traced |
| 33 | (from #18) /docs and /docs/ were treated as the same bookmark | Only bare site names match loosely | Test |
| 34 | The save-retry test had a thin timing margin | Wider margin | Test |

Tests: 16 at the start, 24 now (plus the speed test), all passing.

## Found, not fixed

| # | Problem | When it bites | Status | Why not fixed / effort |
|---|---|---|---|---|
| 1 | Closing a window with other windows open loses its tabs for good (Ctrl+Shift+T restores single tabs only) | Clicking X on the wrong window | Confirmed | Needs a "reopen closed window" feature; 1 to 2 hours |
| 2 | The engine dying leaves blank windows until Flint is restarted | Rare WebView2 crash | Confirmed | Auto-recover is a feature (already on the "next" list) |
| 3 | 60+ tabs on the top strip run off the window; "+" goes off-screen | Many tabs, top layout | Confirmed | Needs a scrolling strip or tab list; design choice |
| 4 | Tab sleeping unloads a background tab with unsent typing | Long forms left in background tabs for 30 min | Likely | Needs a check for edited pages; 1 hour |
| 5 | Removing an extension can leave it running until restart; installs have no time limit | Extension store use | Confirmed by reviewer, not rechecked by me | 1 to 2 hours |
| 6 | Extensions are installed without checking the store's signature | Only matters if the download is tampered with | Confirmed | Security work; 2+ hours |
| 7 | ~~Update feed isn't signed~~ | Fixed Dec 18: feeds are signed (ECDSA P-256), Flint checks the signature before downloading | Fixed | Done |
| 8 | The installer doesn't check that WebView2 is present | Windows 10 or stripped PCs | Confirmed | 30 minutes |
| 9 | Uninstall doesn't check which copy it's removing, or wait for Flint to close fully | Uninstalling within 8 s of closing | Likely | 30 minutes |
| 10 | Pop-ups don't need a click to open and can steal focus | Pushy sites | Confirmed | Product choice: block pop-ups without a click? |
| 11 | Importing passwords from a file overwrites newer saved ones with older ones from the file | Re-importing an old export | Confirmed | Your call: which one should win? |
| 12 | A big import can freeze the window for a moment | Huge histories | Likely | Move to a background thread; 1 hour |
| 13 | Window position isn't saved when Windows shuts down with Flint open | Shutdown, then restart | Likely | Save on shutdown; 30 minutes |
| 14 | Ctrl+N from the second screen opens on the main one, exactly over the old window | Two monitors | Confirmed | Small; open on the current screen |
| 15 | Emoji in tab titles draw in black and white | Sites with emoji titles | Likely | Small rendering change |
| 16 | Crash reports hide the username only when the folder name's case matches exactly, if it has accented letters | Rare | Confirmed | Small |
| 17 | Docs out of date: PHASE4/5 results, the CLAUDE.md map, install script doesn't run --register | Reading the docs | Confirmed | 30 minutes |

## Doesn't match your decisions

- **Pinned tabs and sleeping:** the plan says pinning exempts a tab from sleeping,
  but pinned tabs were still frozen. Fixed (#10).
- **"Private saves nothing" vs a suggested password:** decided: private windows
  ask before saving, also for a suggested password. Built.

## Ideas

All ten are built (see "Ten ideas built" above).

| # | Idea | What it gives you | Size of job |
|---|---|---|---|
| 1 | Reopen closed window (Ctrl+Shift+T and the palette) | No more lost windows (problem #1) | 1 to 2 hours |
| 2 | Engine auto-recover | Flint heals itself after a WebView2 crash | 2 hours |
| 3 | A first-run page for friends | Explains import, the ad blocker and passwords | 1 hour |
| 4 | Site permissions page | See and take back camera, location, notifications | 2 hours |
| 5 | Scrolling tab strip with an "all tabs" list | Many tabs stay usable | 2 hours |
| 6 | "Pop-up blocked" indicator | Know when a site tried to open one | 1 hour |
| 7 | A notice when saving fails | You'd know a change didn't stick | 1 hour |
| 8 | Undo for deleted bookmarks | Mistakes are free | 1 hour |
| 9 | Clear the clipboard a minute after copying a password | Passwords don't linger | 30 minutes |
| 10 | Profile backup and restore | Move to a new PC easily | 2 hours |

## Ruled out

- **iframes commanding flint:// pages:** Flint only listens to the top page's
  messages; frames use a separate channel Flint never opens.
- **Ad blocker not answering "allow ads":** uBlock Origin Lite always replies with
  the new level; only a timeout goes unanswered.

## Decisions I made

- A password you asked Flint to suggest is saved even when saving offers are off
  or the site is set to "never" (normal windows only): you chose to make it, and
  losing it could lock you out of the new account. Easy to reverse if you'd rather
  Flint ask.
- Text pages without a title are filed in history under their shortened address
  (the engine's name for them), as the tab strip already shows.
- Bookmark imports skip links you already have, rather than asking.

## Still untested

- #26 (full screen) needs a real keypress in a test window; I don't press keys on
  your desktop. Try F11, then Ctrl+T.
- The "Flint is still closing" message (#3, #31) would pop up on your main screen,
  so it was checked by reading the code only.
- Off-screen window recovery (#9) needs a monitor unplugged.

## To use the fixes

Nothing was merged or installed. To try them, merge the branch into main, build,
and install as usual once Flint is closed. To undo everything, delete the branch.

# A long look at Flint (Dec 16, 2026)

I read through all of Flint's code (about 14,000 lines), had a second reviewer go
over the core independently, and tried the fixes in test copies. Your real profile
was never touched.

## Fixed today

**Safety**
- **The address bar could show the wrong site.** If a page started going somewhere
  and never arrived (a download link, a link that returns nothing), Flint kept the
  new address while still showing the old page. A rigged page could use this to
  make the key menu offer another site's saved password. Flint now goes back to
  the real address, and password filling always checks the page actually showing.
- **Websites could peek at your history.** Any site could ask Flint for
  `flint://favicon/bank.com` and tell from the answer whether you've been there,
  even from a private window. Only Flint's own pages can load those icons now.
- **Disguised links.** An address like `https://accounts.google.com@evil.example`
  showed as Google in the address bar. User names in addresses are hidden now, so
  it shows `https://evil.example`.
- **Extensions:** a manifest could point Flint at files outside the extension's own
  folder. Now refused.
- **Private windows:** the ad-blocker shield could write down sites you visited
  privately. In private windows it now only shows that blocking is on.

**Your data**
- **Saved files could be wiped.** If passwords, bookmarks or the extension list
  existed but couldn't be read for a moment (antivirus or a sync app holding the
  file), Flint treated them as empty and could save over them. For extensions it
  would even delete every extension's folder. Flint now tries again and, if it
  still can't read the file, leaves it alone.

**Everyday annoyances**
- Opening an `.html`, `.pdf` or `.svg` file from File Explorer searched Google for
  the file's path, which also sent the path to Google. It opens the file now. You
  can also type or paste a path like `C:\Users\...` into the address bar.
- A graphics-driver hiccup (common after sleep) made every open tab reload, losing
  anything you'd typed. Now only a genuinely crashed page reloads.
- Site icons could be saved under the wrong site if you switched pages quickly, and
  an updated icon didn't always replace the old one.
- The loading spinner and the ad blocker could keep two small timers running after
  their window closed. Not dangerous, just wasted battery.
- Reopening Flint within 8 seconds of closing it brought old windows back even with
  "restore tabs" turned off.
- A tab whose page view failed to start stayed blank until restart; it now retries.
- Extension updates are checked every few hours, so Flint still updates them if it
  stays open for days.

## Things I'd look at next (not done)

1. **Recovering from an engine crash.** If WebView2 itself dies, Flint logs it and
   you have to restart Flint. It could restart the engine and reload your tabs by
   itself. This is rare but would be a nice safety net.
2. **Pages that freeze.** *Done (Dec 16):* when the page on screen stops
   responding, Flint asks "Restart this tab?", and every tab's right-click menu has
   **Restart tab**, which works even when Reload doesn't. The cause of the GitHub
   tab that froze on Dec 16 wasn't found: it didn't report itself as unresponsive,
   so if it happens again, check it while it's still stuck.
3. ~~**Update hosting.**~~ Done Dec 18: updates come from the newest GitHub release
   (1.0.1 onwards), signed with your key.
4. **A permissions page.** A page listing the sites you've allowed (camera,
   location, notifications) so you can take permissions back.
5. **Code signing.** Without it, Windows SmartScreen warns your friends when they
   run the installer. It costs money each year, so you skipped it for now.

## What's in good shape

- Startup is fast (window in about 22 ms) and stays that way. Background tabs sleep
  and give their memory back.
- Saved passwords are encrypted with your Windows account. Filling them needs
  Windows Hello if you turn that on, and they only fill on the site they belong to.
- Flint's own pages (Settings, History and so on) only respond to themselves.
  Websites can't send them commands.
- Updates only accept secure downloads and check a fingerprint before installing.

# Speed pass (Dec 16, 2026)

A 30-minute test run of the optimize skill, on branch `optimize/2026-12-16-2348`
(since merged into main and installed). The PC was quiet (3 to 9% CPU) throughout. Test windows
opened on the second screen. Numbers are medians; details are in `bench/results.md`.

## Before and after

| What | Before | After |
| --- | --- | --- |
| Window on screen | 39 ms | 34 ms (same; within noise) |
| First page view ready | 248 ms | 250 ms |
| Page loaded (example.com) | 299 ms | 303 ms |
| One key typed in the address bar, 100,000-page history | 42 ms | 20 ms |
| Flint's own CPU while idle | not measured | 0 (none measurable over 30 s) |
| Flint's own memory, one page | not measured | 36 MB |
| Program size | 3.03 MB | 3.03 MB |

Start-up was already as fast as Flint can make it, and this pass didn't aim to change
it. About 225 ms of the 300 ms page load is the Edge engine building the page view,
which Flint can't speed up. Restoring 40 sleeping tabs adds nothing to start-up.

## What changed

1. **Web addresses no longer go into Flint's log.** Three log lines wrote the page's
   address to the plain-text `flint.log`, private windows included. *(Privacy fix
   found during the review.)*
2. **A page that repeats its title costs nothing.** Every title event wrote to
   history, redrew the tab strip and rewrote the session file within 1.5 s, even
   when the title hadn't changed. Checked in a test copy that titles still update.
3. **The address bar searches your history once per key, not twice.** With a big
   history (100,000 pages, like a large Chrome import), each key you type went from
   42 ms to 20 ms. Your history has 58 pages today, so you won't notice yet.
4. **Tidy-ups:** leftover code with no effect and two misplaced comments.

## Bigger moves, your call

| # | Idea | What it would buy | Cost |
| --- | --- | --- | --- |
| 1 | Make the history search itself faster on big histories | Even at 20 ms per key, a 100,000-page history is the slowest thing about typing. A search index on addresses should make it much faster (an estimate; not measured). | Medium |
| 2 | Let the password-fill script stop watching a page once it has settled | On pages with no login form, the script keeps watching every change to the page for as long as it's open. On busy sites (YouTube, chat apps) that's steady small work. | Small; needs a login test |
| 3 | Resize only the visible tab's page when the window changes size | Every awake tab is resized on each step of a window resize, not just the one on screen. With many awake tabs, resizing gets slower. | Small to medium |
| 4 | Stop the ad blocker's helper page from staying awake | After you use the shield menu once, its hidden helper page is asked about every new site, so it never goes back to sleep. | Small |
| 5 | Clearing history should also clear the saved site icons | The icons folder still lists the sites you visited. *(Privacy, likely; not yet checked fully.)* | Small |

The three read-only reviewers listed more (fewer redraws, caching text sizes for the
bookmarks bar, faster history search after big imports). These are smaller, or not
yet checked.

## Should Flint be in another language?

**Stay with Rust.** Flint's own code shows its window in about 24 to 39 ms, uses no
CPU at rest and about 36 MB of memory. Nearly all the remaining time is inside the
Edge engine, and a different language wouldn't change that. Rust has no runtime to
start and no garbage-collection pauses, so no other language would make Flint's part
meaningfully faster.

## Speed tests

`bench/bench-startup.ps1` (how to run it is in `bench/README.md`). It needs a 12 s
pause between launches: with shorter pauses the previous engine is still shutting
down, and pages seemed to take 2.3 s.

## Still unmeasured

Typing speed in the address bar in Flint itself (only the search was timed), how
smooth resizing is with many awake tabs, and memory with many real sites open.

# Ponder log

One line per area: when it was last reviewed, how thoroughly, and what's open.
The next ponder run reads this first and starts where coverage is oldest.

| Area | Last reviewed | How | Still open |
|---|---|---|---|
| Windows and drawing (app, window, paint, render, theme, shortcuts, palette, main) | Dec 17, 2026 | Read in full + fixes reviewed | Ctrl+N placement; emoji (closed windows and tab overflow done Dec 17) |
| Tabs and pages (tab, omnibox, internal, pages_backend, flint/pages) | Dec 17, 2026 | Read in full + fixes reviewed | Unsent typing in sleeping tabs (pop-ups done Dec 17) |
| Saved data (settings, bookmarks, history, session, favicons, import, passwords) | Dec 17, 2026 | Read in full + fixes reviewed | Big import freezes UI (password import fixed Dec 17) |
| Ad blocker and extensions (blocker, extensions, ext_ui, ext_popup, ext_shim) | Dec 17, 2026 | Read in full | Ghost extension after remove; no install time limit; no signature check |
| Windows integration (updater, winshell, single_instance, crash) | Dec 17, 2026 | Read in full + fixes reviewed | Update feed unsigned; shutdown doesn't save placement |
| Installer, scripts, docs | Dec 17, 2026 | Read in full | WebView2 check; uninstall checks; PHASE4/5 and map out of date |
