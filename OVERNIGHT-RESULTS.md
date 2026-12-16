# Overnight work (16 Dec 2026)

This was the lighter plan. Builds ran at low priority on 2 cores, with one test copy of Flint open at a time.

The new Flint is installed on your PC. It was installed quietly, so no window opened. Everything is committed and pushed to your private GitHub repo.

## Done

### 1. Automatic updates
Flint can now keep itself up to date:
- It checks for a new version twice a day, starting 20 seconds after launch.
- It downloads the new version in the background and checks it hasn't been tampered with.
- It installs the update quietly when you close Flint, so the next time you open it you're on the new version.
- Settings → About now has an **Updates** line and a **Check now** button.

**Tested** with a fake "0.1.1" served from this computer. The whole cycle worked: download, check, install on close, then tidy-up on the next start.

**Still off**, because there's no public place to download updates from yet. Turning it on is one line of code once you pick a place (see "Left for you").

The version number shown in Windows ("Installed apps", file properties) now always matches Flint's real version.

### 2. Extension updates
Once a day, a minute after launch, Flint asks the Chrome Web Store whether your extensions have newer versions. New versions are downloaded in the background and put in place the next time Flint starts. Extensions keep their settings.

**Tested** on the test copy with your four extensions. It found a real update, Video Speed Controller 0.11.2 → 0.12.0, and Dark Reader's settings survived the swap.

### 3. Side panels make room
Extension side panels (like Claude's) used to float over the page. Now they're docked on the right and the page shrinks to fit. Each panel has a header with the extension's name and a close button.

The panel moves and resizes with the window, and never takes more than half of it. Opening another extension's popup no longer closes it.

### 4. Extension keyboard shortcuts
Extensions' own shortcuts now work:
- **Dark Reader:** Alt+Shift+D turns it on or off; Alt+Shift+A toggles the current site.
- **Claude:** Ctrl+E opens or closes its side panel.

They work whether you're on a page, in the address bar, or inside a popup or side panel. Flint's essential shortcuts (Ctrl+T, Ctrl+W, Ctrl+Tab and so on) can't be taken over. The Extensions page now lists each extension's shortcuts.

**Fixed along the way:** the engine kept running an old cached copy of each extension's background code. Flint now makes the engine reload an extension whenever its files change, and its settings and on/off state are kept.

### 5. Camera, microphone and location prompts
These already work: the engine shows its own "example.com wants to…" box with Block / Allow. I only looked at the boxes and never clicked Allow, so your camera and microphone were never switched on.

## Speed
The window still appears in about 22 ms, and a page loads in about 0.3 s. Tests all pass (14).

## Left for you
- **Public download place for updates.** Updates stay off until there is one. GitHub Releases on a public repo is the easiest; your current repo is private, so it can't serve downloads. Once you pick a place, I'll switch updates on.
- **Code signing.** Still skipped, as you chose. Windows may warn about the setup file when a friend downloads it.
- **Site permissions page (idea).** There's no page yet to review or reset the camera, microphone and location choices you've made for each site. Worth adding if you want it.
- **Later features:** sync, split view, reader mode.
