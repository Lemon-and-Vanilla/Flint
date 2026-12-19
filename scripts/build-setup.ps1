# Builds "Flint Setup <version>.exe" in the dist folder: one file that installs Flint
# (with its ad blocker) for whoever runs it. Send that file to friends.
#
# It also writes dist\flint-update.json, the update feed Flint checks, signed with the
# update key (locked by scripts\signing-key.ps1). To publish an update, make a GitHub release
# tagged v<version> and upload both files. -DownloadUrl points the feed somewhere else.
param([string]$DownloadUrl = '')
$ErrorActionPreference = 'Stop'
$repo = Split-Path $PSScriptRoot
$keyFile = $(if ($env:FLINT_UPDATE_KEY) { $env:FLINT_UPDATE_KEY } else { Join-Path $env:USERPROFILE '.flint-keys\update-signing.key' }) + '.locked'
if (-not (Test-Path $keyFile)) { throw "Locked update key not found at $keyFile. On a new PC, put it back from its backup with scripts\signing-key.ps1 -Restore <backup> (don't make a new one: Flint only trusts the original)." }
# Build files go where CARGO_TARGET_DIR says (set it to keep them out of a synced
# folder), otherwise into the project's own "target" folder.
$target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $repo 'target' }
$ubol = Join-Path $repo 'flint\resources\extensions\ubol'
if (-not (Test-Path (Join-Path $ubol 'manifest.json'))) { throw "Ad blocker files missing; run scripts\fetch-ubol.ps1 first" }

$env:PATH = "$env:USERPROFILE\.cargo\bin;$env:PATH"
Push-Location $repo
try {
    cargo build -p flint --release
    if ($LASTEXITCODE -ne 0) { throw 'Building Flint failed' }

    # What setup carries: flint.exe and the ad blocker.
    $stage = Join-Path $target 'setup-payload'
    if (Test-Path $stage) { Remove-Item $stage -Recurse -Force }
    New-Item -ItemType Directory -Force (Join-Path $stage 'extensions') | Out-Null
    Copy-Item (Join-Path $target 'release\flint.exe') $stage
    Copy-Item $ubol (Join-Path $stage 'extensions\ubol') -Recurse
    $zip = Join-Path $target 'flint-payload.zip'
    if (Test-Path $zip) { Remove-Item $zip -Force }
    & "$env:SystemRoot\System32\tar.exe" -a -c -f $zip -C $stage flint.exe extensions
    if ($LASTEXITCODE -ne 0) { throw 'Packing failed' }

    $env:FLINT_PAYLOAD = $zip
    cargo build -p flint-setup --release
    if ($LASTEXITCODE -ne 0) { throw 'Building setup failed' }
    Remove-Item Env:FLINT_PAYLOAD

    $version = (Select-String -Path (Join-Path $repo 'flint\Cargo.toml') -Pattern '^version = "(.+)"').Matches[0].Groups[1].Value
    $dist = Join-Path $repo 'dist'
    New-Item -ItemType Directory -Force $dist | Out-Null
    $out = Join-Path $dist "Flint Setup $version.exe"
    Copy-Item (Join-Path $target 'release\flint-setup.exe') $out -Force
    "Built $out ($([math]::Round((Get-Item $out).Length / 1MB, 1)) MB)"

    # The update feed: which version is newest, where to get it, and its checksum.
    # GitHub stores "Flint Setup 1.0.1.exe" as "Flint.Setup.1.0.1.exe".
    $name = "Flint.Setup.$version.exe"
    if (-not $DownloadUrl) { $DownloadUrl = "https://github.com/Lemon-and-Vanilla/Flint/releases/download/v$version" }
    $sha = (Get-FileHash $out -Algorithm SHA256).Hash.ToLower()
    Add-Type -AssemblyName System.Security
    $key = [Security.Cryptography.CngKey]::Import([Security.Cryptography.ProtectedData]::Unprotect([IO.File]::ReadAllBytes($keyFile), $null, 'CurrentUser'), [Security.Cryptography.CngKeyBlobFormat]::EccPrivateBlob)
    $sig = (New-Object Security.Cryptography.ECDsaCng $key).SignData([Text.Encoding]::UTF8.GetBytes("flint-update`n$version`n$sha"))
    $feed = [ordered]@{
        version = $version
        url     = $DownloadUrl.TrimEnd('/') + '/' + $name
        sha256  = $sha
        sig     = ($sig | ForEach-Object { $_.ToString('x2') }) -join ''
    }
    $feedFile = Join-Path $dist 'flint-update.json'
    [IO.File]::WriteAllText($feedFile, ($feed | ConvertTo-Json))
    "Wrote $feedFile"
} finally {
    Pop-Location
}
