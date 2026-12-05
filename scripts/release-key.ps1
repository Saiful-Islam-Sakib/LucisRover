# Creates the Ed25519 key pair that signs updates (run once per project).
#
# The private key goes OUTSIDE the repository (default: %USERPROFILE%\.myproject\release.key);
# keep it secret and backed up: losing it means installed copies can't verify new updates and
# users have to reinstall. The public key is written to crates\myproject\update-key.pub, which
# is committed so every build can verify updates.
param([string]$KeyFile = (Join-Path $env:USERPROFILE '.myproject\release.key'))
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
New-Item -ItemType Directory -Force (Split-Path -Parent $KeyFile) | Out-Null
cargo run -q --release -p myproject-release --manifest-path (Join-Path $root 'Cargo.toml') -- keygen $KeyFile (Join-Path $root 'crates\myproject\update-key.pub')
if ($LASTEXITCODE) { throw 'keygen failed' }
# Only the current user may read the private key.
icacls $KeyFile /inheritance:r /grant:r "$($env:USERNAME):(R,W)" | Out-Null
Write-Host 'Commit crates\myproject\update-key.pub and rebuild; never commit the .key file.'
