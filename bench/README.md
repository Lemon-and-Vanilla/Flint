# Flint speed tests

Repeatable measurements, so a change that makes Flint slower shows up. Run them on a
quiet PC (no game, video or build running); the script warns when the PC is busy.

## Start-up: `bench-startup.ps1`

Launches a test copy of Flint in bench mode several times. Each run opens one page,
writes its timings to the test profile's log and quits. Prints the median, fastest
and slowest time for each step:

| Step | What it means |
| --- | --- |
| `window_shown` | Flint's window is on screen |
| `engine_ready` | the Edge engine has started |
| `first_tab_ready` | the first tab's page view exists |
| `page_loaded` | the page has finished loading |

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File bench\bench-startup.ps1
```

Options: `-Runs 7` (how many counted runs; one extra warm-up run is not counted),
`-Url https://example.com`, `-Exe <flint.exe>` (default: the release build in
`CARGO_TARGET_DIR`), `-DataDir <test folder>` (default: a `flint-bench` folder in TEMP;
never the real profile), `-PauseSecs 12`.

- With a second screen, the test window opens there, so the main screen stays free.
- Keep the pause between runs at about 12 s. The engine takes several seconds to shut
  down after Flint quits; with a 4 s pause each launch waited for it, and pages seemed
  to take 2.3 s instead of 0.25 s.
- The window opens about 15 ms later on the second-screen setup than on the main
  screen (it goes through the restore-session path; the exact cause isn't measured
  yet). Compare results only with results
  taken the same way.

Results are recorded in `results.md`.
