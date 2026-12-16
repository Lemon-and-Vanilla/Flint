# Installs (or updates) Flint for everyday use:
#   - copies the latest release build and the ad blocker to %LOCALAPPDATA%\Programs\Flint
#   - adds "Flint" to the Start menu
# Your browsing data lives separately in %LOCALAPPDATA%\Flint\User Data and is kept.
param(
    [string]$Build = ''
)
$ErrorActionPreference = 'Stop'
$repo = Split-Path $PSScriptRoot
if (-not $Build) {
    $target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $repo 'target' }
    $Build = Join-Path $target 'release\flint.exe'
}
$ubol = Join-Path $repo 'flint\resources\extensions\ubol'
$dest = Join-Path $env:LOCALAPPDATA 'Programs\Flint'

if (-not (Test-Path $Build)) { throw "Flint build not found at $Build" }
if (-not (Test-Path (Join-Path $ubol 'manifest.json'))) { throw "Ad blocker files missing; run scripts\fetch-ubol.ps1 first" }

$running = Get-Process flint -ErrorAction SilentlyContinue | Where-Object { $_.Path -like "$dest*" }
if ($running) { throw "Flint is open. Close it (and wait a few seconds), then run this again." }

New-Item -ItemType Directory -Force $dest | Out-Null
Copy-Item $Build (Join-Path $dest 'flint.exe') -Force
$extDest = Join-Path $dest 'extensions\ubol'
if (Test-Path $extDest) { Remove-Item $extDest -Recurse -Force }
New-Item -ItemType Directory -Force (Split-Path $extDest) | Out-Null
Copy-Item $ubol $extDest -Recurse

$lnk = Join-Path ([Environment]::GetFolderPath('Programs')) 'Flint.lnk'
$shell = New-Object -ComObject WScript.Shell
$s = $shell.CreateShortcut($lnk)
$s.TargetPath = Join-Path $dest 'flint.exe'
$s.WorkingDirectory = $dest
$s.Description = 'Flint browser'
$s.Save()

"Flint installed to $dest"
"Start menu shortcut: $lnk"
