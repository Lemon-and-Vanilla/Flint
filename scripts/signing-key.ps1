# Keeps the key that signs Flint updates safe, the same way Clipper's key is kept.
#   -Lock             once: lock the key so only your Windows account on this PC can use it, make a
#                     password-protected backup, then remove the unlocked copy
#   -Restore <file>   put the key back from that backup (a new or reset PC; asks for the backup's password)
# build-setup.ps1 signs with the locked key. Keep a copy of the backup away from this PC.
# Without the key, installed copies of Flint can never update themselves again.
param([switch]$Lock, [string]$Restore,
      [string]$KeyFile = $(if ($env:FLINT_UPDATE_KEY) { $env:FLINT_UPDATE_KEY } else { Join-Path $env:USERPROFILE '.flint-keys\update-signing.key' }))
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Security
$name = "Flint's update key"
$locked = "$KeyFile.locked"
$backup = Join-Path (Split-Path $KeyFile) 'update-key-backup.bin'

function Ask-Password([string]$prompt) {
    if ($env:KEY_TEST_PASSWORD) { return $env:KEY_TEST_PASSWORD }      # tests only
    $secure = Read-Host -AsSecureString $prompt
    $p = [Runtime.InteropServices.Marshal]::SecureStringToBSTR($secure)
    try { [Runtime.InteropServices.Marshal]::PtrToStringBSTR($p) } finally { [Runtime.InteropServices.Marshal]::ZeroFreeBSTR($p) }
}
# The backup: AES-256 with a key made from the password (PBKDF2, SHA-256, 600,000 rounds), and an HMAC so a wrong
# password is noticed. The same format as Clipper's backup.
function Keys([string]$password, [byte[]]$salt) {
    $d = New-Object Security.Cryptography.Rfc2898DeriveBytes($password, $salt, 600000, [Security.Cryptography.HashAlgorithmName]::SHA256)
    , $d.GetBytes(64)
}
function Write-Backup([byte[]]$key, [string]$password) {
    $salt = New-Object byte[] 16; $iv = New-Object byte[] 16
    $rng = [Security.Cryptography.RandomNumberGenerator]::Create(); $rng.GetBytes($salt); $rng.GetBytes($iv)
    $k = Keys $password $salt
    $aes = [Security.Cryptography.Aes]::Create(); $aes.Key = $k[0..31]; $aes.IV = $iv
    $secret = $aes.CreateEncryptor().TransformFinalBlock($key, 0, $key.Length)
    $mac = (New-Object Security.Cryptography.HMACSHA256 (, [byte[]]$k[32..63])).ComputeHash([byte[]]($salt + $iv + $secret))
    [IO.File]::WriteAllBytes($backup, [byte[]]($salt + $iv + $mac + $secret))
}
function Read-Backup([string]$file, [string]$password) {
    $all = [IO.File]::ReadAllBytes($file)
    $salt = [byte[]]$all[0..15]; $iv = [byte[]]$all[16..31]; $mac = [byte[]]$all[32..63]; $secret = [byte[]]$all[64..($all.Length - 1)]
    $k = Keys $password $salt
    $check = (New-Object Security.Cryptography.HMACSHA256 (, [byte[]]$k[32..63])).ComputeHash([byte[]]($salt + $iv + $secret))
    if ([Convert]::ToBase64String($check) -ne [Convert]::ToBase64String($mac)) { throw "That isn't the backup's password (or the file is damaged)." }
    $aes = [Security.Cryptography.Aes]::Create(); $aes.Key = $k[0..31]; $aes.IV = $iv
    , $aes.CreateDecryptor().TransformFinalBlock($secret, 0, $secret.Length)
}
function Save-Locked([byte[]]$key) { [IO.File]::WriteAllBytes($locked, [Security.Cryptography.ProtectedData]::Protect($key, $null, 'CurrentUser')) }
function Read-Locked { , [Security.Cryptography.ProtectedData]::Unprotect([IO.File]::ReadAllBytes($locked), $null, 'CurrentUser') }
function Same([byte[]]$a, [byte[]]$b) { [Convert]::ToBase64String($a) -eq [Convert]::ToBase64String($b) }

if ($Lock) {
    if (Test-Path $locked) { throw "$name is already locked ($locked)." }
    if (-not (Test-Path $KeyFile)) { throw "No key at $KeyFile." }
    if (Test-Path $backup) { throw "There is already a backup at $backup. Move it away first." }
    $key = [IO.File]::ReadAllBytes($KeyFile)
    $password = Ask-Password 'Choose a password for the backup (at least 12 characters; save it in your password manager)'
    if ($password.Length -lt 12) { throw 'That password is too short. Nothing changed. Run this again.' }
    if ((Ask-Password 'Type it again') -ne $password) { throw "The two passwords didn't match. Nothing changed. Run this again." }
    Write-Backup $key $password
    Save-Locked $key
    # The unlocked copy goes only once the locked copy and the backup both give back exactly the same key.
    if (-not ((Same (Read-Locked) $key) -and (Same (Read-Backup $backup $password) $key))) {
        Remove-Item $locked, $backup
        throw 'Checking the locked copy or the backup failed. Nothing changed.'
    }
    Remove-Item $KeyFile
    @"
$name
$('=' * $name.Length)
$(Split-Path -Leaf $locked)   the key itself. It only works for this Windows account on this PC.
update-key-backup.bin   a copy protected by the password you chose. Keep a copy of this file away
                        from this PC (a USB stick, your password manager), and the password too.

On a new or reset PC, copy the backup over and run, from the project folder:
    powershell -NoProfile -ExecutionPolicy Bypass -File scripts\signing-key.ps1 -Restore "<the backup file>"
Never send the key, the backup's password or this folder to anyone.
"@ | Set-Content -Encoding UTF8 (Join-Path (Split-Path $KeyFile) 'README.txt')
    Write-Output "Locked $name and made the backup: $backup"
    Write-Output 'Now copy that backup file somewhere safe away from this PC.'
}
elseif ($Restore) {
    if (Test-Path $locked) { throw "There is already a key at $locked." }
    $key = Read-Backup $Restore (Ask-Password "The backup's password")
    New-Item -ItemType Directory -Force (Split-Path $KeyFile) | Out-Null
    Save-Locked $key
    Write-Output "$name is back, locked to this Windows account: $locked"
}
else { Write-Output 'Use -Lock (once) or -Restore <backup file>.' }
