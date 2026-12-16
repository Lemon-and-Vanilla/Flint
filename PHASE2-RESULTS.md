# Phase 2 results: daily-driver essentials

Everything planned for Phase 2 is in Flint now. Speed is unchanged from Phase 1: the window appears in about **31 ms** and the first page is loaded in about **0.35 s** from a cold start. The program grew from 2.3 MB to 2.7 MB.

## What's new

| Feature | How to get there | What it does |
|---|---|---|
| Bookmarks bar | Always shown (Ctrl+Shift+B hides it) | Star button / Ctrl+D bookmarks a page. Folders, "»" overflow and "Other bookmarks" open as menus. |
| Import | Bookmarks bar hint, Settings, or the menu | Bookmarks, history and site icons from Opera GX, Chrome (each profile) and Edge, in about 0.1 s, even while that browser is open. |
| Bookmark manager | Menu › Bookmarks, Ctrl+Shift+O | Folder tree, rename and edit, drag to reorder or into folders, add bookmarks and folders, delete, search. Changes show on the bar right away. |
| History | Menu › History, Ctrl+H | Grouped by day with site icons, search, delete one or several, clear all. |
| Passwords | Key button in the address bar, Menu › Passwords | Offers to save after you sign in ("Save password for site?" bar with Save / Never). Fills saved logins in automatically. Suggests a strong password on sign-up forms and saves it for you. Remembers the username on two-step sign-ins. |
| Password page | flint://passwords | Search, show or copy (asks for Windows Hello), edit, delete, add by hand, import from a .csv file, "never save" list, Lock button. |
| Settings | Menu › Settings | Search engine (Google, Bing, DuckDuckGo, Brave Search, Startpage, Ecosia), bookmarks bar, reopen last tabs, tab sleeping timings, password options, import, clear browsing data. |
| Command palette | Ctrl+K | One box for open tabs (in any window), Flint commands, bookmarks and history. |
| Private windows | Ctrl+Shift+N | Saves no history, cookies, site icons, passwords or session. A purple "Private" badge sits next to the window buttons. The ad blocker works there too. |

## How passwords are protected
- Saved in `passwords.dat` in Flint's profile folder, encrypted with your Windows account (the same protection Chrome and Edge use). Another Windows user, or someone who copies the file to another PC, can't read it.
- Showing or copying a password asks for Windows Hello (PIN, fingerprint or face). After that, passwords stay unlocked for 5 minutes, or until you click Lock.
- Copied passwords are kept out of Windows' clipboard history and cloud clipboard.
- Automatic filling only fills a website's own saved logins, and only into fields you can see. If you'd like a Windows Hello check before every fill, there's a switch for that in Settings.

## Getting your passwords over from Opera GX, Chrome or Edge
Those browsers keep their passwords locked to themselves, so Flint can't read them directly. Export them from the old browser, then use **Import from a file…** on the Passwords page. The steps are written on that page. Delete the exported .csv file afterwards, because it isn't encrypted.

## Tested
- Settings: changing the search engine changed where address-bar searches go (tested with DuckDuckGo, then set back to Google).
- History page: listed visits with saved site icons; search and delete worked.
- Bookmark manager: add folder, move, rename and delete all worked, and the bar updated live.
- Passwords on a local test sign-in page:
  - The save bar appeared and saving worked.
  - Revisiting filled the email and password automatically.
  - The key menu listed the saved login.
  - "Suggest a strong password" filled a 16-character password into both boxes on a sign-up form, and it was saved without asking.
  - CSV import added 2 test logins.
- Windows Hello: the "Making sure it's you" prompt appears when showing a password. Windows' security prompt can't be clicked by automation, so I couldn't test cancelling or approving it myself. Please try it once.
- Private window: the badge shows, the ad blocker was added to the private profile, the visit wasn't saved to history, and the window wasn't saved in the session.
- Command palette: lists tabs and commands; typing filters them; Enter runs a command.
- Unit tests: 6 pass (bookmarks, passwords and encryption, CSV reading, password generator, Windows Hello waiting, URLs).

## Things to know
- **Ctrl+K** now opens Flint's palette even on sites that use Ctrl+K themselves (GitHub, Slack, Discord search). Say the word if you'd rather it used a different shortcut.
- In a private window, the shield button's per-site on/off still changes the normal profile's setting, not the private one.
- Imported passwords come only from the exported .csv file (see above). Passkeys keep working through Windows Hello as before.
