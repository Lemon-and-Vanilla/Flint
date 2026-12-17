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
3. **Update hosting.** Automatic updates are built but switched off until there's a
   public place to download them from. This needs your decision.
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
