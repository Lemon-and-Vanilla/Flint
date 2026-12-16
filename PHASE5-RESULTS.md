# Phase 5 results: sharing with friends

## What's new
- **Flint Setup** (`dist\Flint Setup 0.1.0.exe`, 15.5 MB). Build it with
  `scripts\build-setup.ps1`. One file carrying Flint and its ad blocker. It installs for
  the current user only (no admin prompt) to `%LOCALAPPDATA%\Programs\Flint` in about
  a second, registers Flint with Windows, and opens it. Running a newer setup over an
  old install updates it; browsing data is never touched. Unsigned, so Windows shows
  "Windows protected your PC" (More info → Run anyway) the first time.
- **Windows integration** (`flint.exe --register`, done by setup; refreshed by Flint
  itself if the install moves or the version changes):
  - Start menu entry with its own app ID (Flint.Browser), and version info on the
    program file so Windows shows the name "Flint".
  - Installed apps entry with Uninstall. Uninstall asks whether to also delete
    browsing data (default: keep it).
  - Browser registration for http/https, .htm/.html/.xhtml/.pdf/.svg/.webp.
    Flint now shows in "Open with" for web pages and PDFs.
- **Settings → Default browser**: "Make default…" opens Windows Settings, where one
  click on "Set default" finishes it (Windows doesn't let apps make themselves the
  default). Once Flint is the default, the button is hidden.
- **Crash reports**: if Flint crashes, it saves a short report in
  `<profile>\crashes` (what went wrong, where, Flint and Windows versions, last log
  lines; no browsing data). On the next start a bar says "Flint closed unexpectedly"
  with **Share report**, which opens an email with the report filled in and copies the
  full text. Nothing is sent automatically. Set `FLINT_TEST_CRASH=1` to test it.
- **Bookmark icons**: icons are now kept per site *and port*. Different apps on one
  machine (homeserver, homeserver:2283, homeserver:8080) each keep their own icon.

## Checked
- Sandbox install (fake AppData folder): ~1 s, ad blocker installs on first start,
  registry and Start menu entries correct; reinstall over it works (update path).
- Crash on purpose → report written → next start shows the bar → dismiss marks it done.
  A real crash found during testing (below) was caught and reported by the crash reporter.
- Uninstall: removes program folder, registrations and Start menu entry; keeps or deletes
  browsing data as chosen.
- Startup speed unchanged: window on screen in ~27 ms.

## Fixed along the way
- Pressing "Make default…" crashed Flint (stack overflow): Windows' shell work, run from
  inside the browser's message handling, re-entered Flint too deeply. That work now runs
  on its own helper thread.

## Not done / known issues
- **Auto-updates** are not built yet: they need a public download place (a public
  GitHub repo for releases, or making the code repo public). Setup already supports
  quiet updates (`--silent`), so this is the remaining piece.
- Windows' Default apps page didn't list Flint during sandbox testing, because Claude's
  test shell writes the user registry into a private copy Windows Settings never sees.
  With the real install (run from the user's terminal) it works: Settings opens straight
  to "Flint → Make Flint your default browser → Set default".
