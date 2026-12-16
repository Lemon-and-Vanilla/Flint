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
