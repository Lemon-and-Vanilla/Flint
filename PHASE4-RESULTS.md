# Phase 4 results: extensions

Flint can now install extensions from the Chrome Web Store. The window still appears in about **28 ms**. With four extensions on, pages finish loading about 0.1 seconds later, mostly from Dark Reader recoloring each page. That's normal extension overhead.

## How it works for you

| What | Where | What it does |
|---|---|---|
| Add an extension | Any extension's page on the Chrome Web Store | A bar appears above the page: **Add "…" to Flint?** Click **Add to Flint** and it installs in about a second. Ignore the store's own "Add to Chrome" button. |
| Its button | Next to the address bar | New extensions get a toolbar button. Click it to open the extension's popup under the button. Extensions with a side panel (like Claude) open a tall panel instead. The panel stays open while you use the page and closes when you click the button again or press Esc. |
| Puzzle-piece button | Next to the shield | Lists every extension (click one to open it), a **Pin to toolbar** submenu, **Manage extensions**, and a link to the Web Store. |
| Right-click a button | Any extension button | Open, Options, Unpin, Allow in private windows, Turn off, Remove. |
| Extensions page | Menu › Extensions, the puzzle menu, or type "extensions" in the command palette | Each extension with switches for **On**, **Button on the toolbar** and **Allow in private windows**, plus Options and Remove. |
| Private windows | Off for every extension unless you switch it on | See "Not working yet" below. |

If you don't want the puzzle-piece button, you can hide it in Settings › Toolbar buttons.

## Known to work

Each of these was installed through the "Add to Flint" bar and tested in a test copy of Flint.

| Extension | Result |
|---|---|
| **Dark Reader** 4.9 | ✅ Works. Darkens pages. The popup recognizes the current site, and its per-site on/off switch works. |
| **Video Speed Controller** 0.11 | ✅ Works. The speed badge appears on YouTube videos and the keyboard shortcuts change the speed. |
| **SponsorBlock** 6.1 | ✅ Works. The popup recognizes the YouTube video you're on. |
| **Claude** 1.0 | 🟡 Installs, and its panel opens under its button and asks you to log in. I didn't log in to your account, so chatting, and Claude controlling tabs, are untested. Controlling tabs may only partly work. |

Some of these extensions open a welcome page right after installing, just as they do in Chrome.

## What Flint does behind the scenes

The engine Flint is built on can run Chrome extensions, but it has no toolbar, popups or side panels for them. It also treats each tab and popup as its own window, so extensions couldn't tell which page you were looking at. Flint fixes this by adding a small compatibility script to each extension when it installs it. With it, Dark Reader's per-site switch and SponsorBlock's popup work, and so do button clicks for extensions without a popup and Claude's side panel.

## Not working yet
- **Extensions in private windows.** Flint adds the allowed extensions to private windows and their buttons appear, but this version of the engine doesn't run them on private pages. The built-in ad blocker does still work in private windows.
- **Store button**: the Web Store's own "Add to Chrome" / "Remove from Chrome" buttons don't do anything useful. Use Flint's bar to add and the Extensions page to remove.
- **Updates**: extensions don't update themselves yet. To update one, remove it and add it again from the store. Automatic updates fit best with Phase 5's update system.
- **Extension keyboard shortcuts** that an extension registers with the browser (not ones that work inside pages, like Video Speed Controller's) don't fire yet.
- Side panels float over the right side of the page instead of pushing the page over.
