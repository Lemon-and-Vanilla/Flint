# Downloads the pinned uBlock Origin Lite release (Flint's built-in ad blocker)
# and unpacks it into flint/resources/extensions/ubol. Verifies the SHA-256.
$ErrorActionPreference = 'Stop'
$version = '2026.1214.1444'
$sha256  = 'F7A048E07853A3E6604454F90AC7A2C9D81F6141A17795C46B9DF02581A0BD02'
$url     = "https://github.com/uBlockOrigin/uBOL-home/releases/download/$version/uBOLite_$version.edge.zip"
$root    = Split-Path -Parent $PSScriptRoot
$dest    = Join-Path $root 'flint\resources\extensions\ubol'
$zip     = Join-Path ([IO.Path]::GetTempPath()) "ubol-$version.zip"
if (-not (Test-Path $zip) -or (Get-FileHash $zip -Algorithm SHA256).Hash -ne $sha256) {
    Invoke-WebRequest -Uri $url -OutFile $zip -UseBasicParsing
}
if ((Get-FileHash $zip -Algorithm SHA256).Hash -ne $sha256) { throw "Checksum mismatch for $zip" }
if (Test-Path $dest) { Remove-Item -Recurse -Force $dest }
Expand-Archive -Path $zip -DestinationPath $dest
Set-Content -Path (Join-Path $dest 'FLINT_VERSION') -Value $version -NoNewline
"uBlock Origin Lite $version unpacked to $dest"
