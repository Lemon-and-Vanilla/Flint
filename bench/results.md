# Speed test results

Medians of repeated runs. "Second screen" means the test window opened on a second
monitor through a restored window position (about 15 ms slower to show than the main
screen); compare like with like.

## Start-up (`bench-startup.ps1`, example.com)

| Date | Build | Setup | Runs | Window shown | First page view | Page loaded | PC load |
| --- | --- | --- | --- | --- | --- | --- | --- |
| 2026-12-16 | f884402 | main screen, 4 s pause (too short, see README) | 7 | 23.8 ms | 2333 ms | 2382 ms | 4% |
| 2026-12-16 | f884402 | second screen, 12 s pause | 3 | 39.3 ms | 247.6 ms | 299.0 ms | 3% |
| 2026-12-16 | speed pass | second screen, 40 restored tabs | 3 | 34.1 ms | 248.8 ms | 300.0 ms | 7% |
| 2026-12-17 | speed pass (02a0cd1) | second screen | 7 | 34.0 ms (33.1 to 35.4) | 250.1 ms | 302.5 ms | 9% |

## Idle

| Date | Build | What | Result |
| --- | --- | --- | --- |
| 2026-12-16 | speed pass | flint.exe CPU over 30 s, one page open | 0 ms (none measurable) |
| 2026-12-16 | speed pass | flint.exe memory, one page open | 36 MB |

## Address bar (`typing_speed_with_big_history` test, 100,000 pages, worst case)

`cargo test -p flint --release -- --ignored --nocapture typing_speed`

| Date | Build | One key (median of 15, 3 runs) |
| --- | --- | --- |
| 2026-12-17 | before (two searches per key) | 40.9 to 42.5 ms |
| 2026-12-17 | 792ac09 (one search per key) | 20.4 ms |
