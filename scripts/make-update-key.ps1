# Makes the private key that signs Flint updates. Run once, ever: Flint only installs
# updates signed with this key, so a new key means everyone reinstalls by hand once.
#
# The key is saved outside the project (it must never be committed). Then run
# scripts\signing-key.ps1 -Lock to lock it and make its backup. FLINT_UPDATE_KEY overrides the place.
# Prints the public half, which goes in flint\src\updater.rs (UPDATE_PUBLIC_KEY).
$ErrorActionPreference = 'Stop'
$keyFile = if ($env:FLINT_UPDATE_KEY) { $env:FLINT_UPDATE_KEY } else { Join-Path $env:USERPROFILE '.flint-keys\update-signing.key' }
if (Test-Path $keyFile) { throw "A signing key already exists at $keyFile. Not replacing it." }

$params = New-Object Security.Cryptography.CngKeyCreationParameters
$params.ExportPolicy = [Security.Cryptography.CngExportPolicies]::AllowPlaintextExport
$key = [Security.Cryptography.CngKey]::Create([Security.Cryptography.CngAlgorithm]::ECDsaP256, $null, $params)
New-Item -ItemType Directory -Force (Split-Path $keyFile) | Out-Null
[IO.File]::WriteAllBytes($keyFile, $key.Export([Security.Cryptography.CngKeyBlobFormat]::EccPrivateBlob))
$public = $key.Export([Security.Cryptography.CngKeyBlobFormat]::EccPublicBlob)
"Signing key saved to $keyFile. Now run scripts\signing-key.ps1 -Lock."
"Public key: $(($public | ForEach-Object { $_.ToString('x2') }) -join '')"
