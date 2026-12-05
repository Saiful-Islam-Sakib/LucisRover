# Creates update signing keys (two levels, see docs\UPDATES.md).
#
# First run: creates the ROOT key (its public half goes to crates\myproject\update-key.pub and
# is built into the app), then release key #1. Every later run ROTATES the release key: a new
# key #N+1, certified by the root key. Installed copies that see #N+1 refuse older keys.
#
#   %USERPROFILE%\.myproject\root.key      root private key: keep OFFLINE and backed up; only
#                                          needed to rotate the release key
#   %USERPROFILE%\.myproject\release.key   release private key: signs packages (GitHub secret
#                                          RELEASE_KEY); a rotated key is kept as release-<N>.key
#   release\release-key.pub, release\release-cert.json   public, committed
param(
    [string]$RootKey = (Join-Path $env:USERPROFILE '.myproject\root.key'),
    [string]$ReleaseKey = (Join-Path $env:USERPROFILE '.myproject\release.key')
)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$tool = Join-Path $root 'target\release\myproject-release.exe'
cargo build -q --release -p myproject-release --manifest-path (Join-Path $root 'Cargo.toml')
if ($LASTEXITCODE) { throw 'build failed' }

function Protect($file) { icacls $file /inheritance:r /grant:r "$($env:USERNAME):(R,W)" | Out-Null }

$pub = Join-Path $root 'crates\myproject\update-key.pub'
if (-not (Test-Path $RootKey)) {
    if ((Get-Content $pub -Raw -EA SilentlyContinue)) {
        throw "$pub already holds a root public key, but $RootKey is missing. Restore root.key from your backup; making a new root key would break updates for installed copies."
    }
    New-Item -ItemType Directory -Force (Split-Path -Parent $RootKey) | Out-Null
    & $tool keygen $RootKey $pub
    if ($LASTEXITCODE) { throw 'keygen failed' }
    Protect $RootKey
}

$dir = Join-Path $root 'release'
New-Item -ItemType Directory -Force $dir | Out-Null
$cert = Join-Path $dir 'release-cert.json'
$serial = 1
if (Test-Path $cert) { $serial = [int](Get-Content $cert -Raw | ConvertFrom-Json).serial + 1 }
if (Test-Path $ReleaseKey) {
    $old = Join-Path (Split-Path -Parent $ReleaseKey) "release-$($serial - 1).key"
    Move-Item $ReleaseKey $old
    Write-Host "Retired release key moved to $old"
}
New-Item -ItemType Directory -Force (Split-Path -Parent $ReleaseKey) | Out-Null
$relPub = Join-Path $dir 'release-key.pub'
Remove-Item $relPub -EA SilentlyContinue
& $tool keygen $ReleaseKey $relPub
if ($LASTEXITCODE) { throw 'keygen failed' }
Protect $ReleaseKey
& $tool certify $RootKey $relPub $serial $cert
if ($LASTEXITCODE) { throw 'certify failed' }

Write-Host ''
Write-Host "Release key #$serial is ready. Next:"
Write-Host '  1. Commit release\release-cert.json, release\release-key.pub (and update-key.pub on the first run).'
Write-Host "  2. Update the GitHub secret: Get-Content '$ReleaseKey' -Raw | gh secret set RELEASE_KEY"
Write-Host "  3. Move $RootKey to offline storage (keep a backup); it's only needed for the next rotation."
