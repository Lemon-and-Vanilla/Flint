# Flint start-up speed test. Launches a test copy of Flint several times in bench mode
# (it opens one page, writes its timings to the log and quits), then prints the median
# and the spread of each milestone. Never uses the real profile.
#
#   powershell -NoProfile -ExecutionPolicy Bypass -File bench\bench-startup.ps1
#   ... -Runs 9 -Url https://example.com -Exe <path to flint.exe> -DataDir <test folder>
param(
    [int]$Runs = 7,
    [string]$Url = 'https://example.com',
    # The build folder comes from CARGO_TARGET_DIR; without it, cargo's default (Flint\target).
    [string]$Exe = (Join-Path $(if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $PSScriptRoot '..\target' }) 'release\flint.exe'),
    [string]$DataDir = (Join-Path $env:TEMP 'flint-bench'),
    [int]$PauseSecs = 12,
    [int]$RestoreTabs = 1   # tabs in the restored window (they stay asleep until clicked)
)
$ErrorActionPreference = 'Stop'
if (-not (Test-Path $Exe)) { throw "No flint.exe at $Exe (build first, or pass -Exe)." }
New-Item -ItemType Directory -Force $DataDir | Out-Null
$log = Join-Path $DataDir 'flint.log'

# Put the test window on a second screen, if there is one, so the PC stays usable.
# Bench mode never saves the session, so this file stays as written.
Add-Type -AssemblyName System.Windows.Forms
$screen = [System.Windows.Forms.Screen]::AllScreens | Where-Object { -not $_.Primary } | Select-Object -First 1
$session = Join-Path $DataDir 'session.json'
if ($screen) {
    $b = $screen.WorkingArea
    $rect = @(($b.X + 40), ($b.Y + 40), [math]::Min(1280, $b.Width - 80), [math]::Min(800, $b.Height - 80))
    @{ version = 1; windows = @(@{ rect = $rect; maximized = $false; active = 0;
        tabs = @(1..$RestoreTabs | ForEach-Object { @{ url = "https://example.com/?tab=$_"; title = "Bench tab $_"; pinned = $false } }) }) } |
        ConvertTo-Json -Depth 5 | Set-Content -Encoding ascii $session
} elseif (Test-Path $session) { Remove-Item $session }

# How busy is the PC? Numbers from a busy machine are noisy.
$cpu = (Get-Counter '\Processor(_Total)\% Processor Time' -SampleInterval 1 -MaxSamples 3).CounterSamples.CookedValue |
    Measure-Object -Average
"PC load before the test: {0:N0}% CPU" -f $cpu.Average
if ($cpu.Average -gt 15) { 'Warning: the PC is busy; these numbers will be noisy.' }

# One warm-up run (first launch after a build loads files from disk), not counted.
$results = @()
for ($i = 0; $i -le $Runs; $i++) {
    $before = if (Test-Path $log) { (Get-Content $log).Count } else { 0 }
    $p = Start-Process -FilePath $Exe -ArgumentList @('--bench', '--data-dir', $DataDir, $Url) -PassThru
    if (-not $p.WaitForExit(30000)) { Stop-Process -Id $p.Id -Force; throw "Run $i timed out." }
    $line = Get-Content $log | Select-Object -Skip $before | Where-Object { $_ -match 'BENCH (\{.*\})' } | Select-Object -Last 1
    if (-not $line) { throw "Run $i wrote no BENCH line to $log." }
    $null = $line -match 'BENCH (\{.*\})'
    if ($i -gt 0) { $results += ($Matches[1] | ConvertFrom-Json) }
    Start-Sleep -Seconds $PauseSecs   # let the engine finish shutting down before the next launch
}

function Get-Stats([double[]]$v) {
    $s = $v | Sort-Object
    $mid = [int][math]::Floor($s.Count / 2)
    $median = if ($s.Count % 2) { $s[$mid] } else { ($s[$mid - 1] + $s[$mid]) / 2 }
    [pscustomobject]@{ Median = [math]::Round($median, 1); Min = [math]::Round($s[0], 1); Max = [math]::Round($s[-1], 1) }
}
"`n$Runs runs, page: $Url, exe: $([math]::Round((Get-Item $Exe).Length / 1MB, 2)) MB"
foreach ($k in 'window_shown', 'engine_ready', 'first_tab_ready', 'page_loaded') {
    $st = Get-Stats ($results | ForEach-Object { $_.$k })
    '{0,-16} median {1,7} ms   (min {2}, max {3})' -f $k, $st.Median, $st.Min, $st.Max
}
