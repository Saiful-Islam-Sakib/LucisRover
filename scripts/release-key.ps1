# Creates update signing keys (two levels, see docs\UPDATES.md).
#
# First run: creates the ROOT key (its public half goes to crates\lucis-rover\update-key.pub and
# is built into the app), then release key #1. Every later run ROTATES the release key: a new
# key #N+1, certified by the root key. Installed copies that see #N+1 refuse older keys.
# Afterwards it commits on a feature/release-key-<N> branch, pushes it and opens a pull request
# into dev (needs the GitHub CLI signed in; otherwise it prints the steps). It does not change
# the RELEASE_KEY secret: that must happen when the new certificate reaches master.
#
#   %USERPROFILE%\.lucis-rover\root.key      root private key: keep OFFLINE and backed up; only
#                                          needed to rotate the release key
#   %USERPROFILE%\.lucis-rover\release.key   release private key: signs packages (GitHub secret
#                                          RELEASE_KEY); a rotated key is kept as release-<N>.key
#   release\release-key.pub, release\release-cert.json   public, committed
param(
    [string]$RootKey = (Join-Path $env:USERPROFILE '.lucis-rover\root.key'),
    [string]$ReleaseKey = (Join-Path $env:USERPROFILE '.lucis-rover\release.key'),
    # Don't print the reminder to publish a release after rotating.
    [switch]$NoPublish
)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$tool = Join-Path $root 'target\release\lucis-rover-release.exe'
cargo build -q --release -p lucis-rover-release --manifest-path (Join-Path $root 'Cargo.toml')
if ($LASTEXITCODE) { throw 'build failed' }

function Protect($file) { icacls $file /inheritance:r /grant:r "$($env:USERNAME):(R,W,D)" | Out-Null }

$pub = Join-Path $root 'crates\lucis-rover\update-key.pub'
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

# Finish the job: commit the public files on a branch, update the CI secret, open a pull request.
Set-Location $root
$keyBranch = "feature/release-key-$serial"
git switch -q -c $keyBranch
if ($LASTEXITCODE) { throw "Could not create branch $keyBranch" }
git add release\release-cert.json release\release-key.pub crates\lucis-rover\update-key.pub
git commit -q -m "Release key #$serial" -m 'Co-authored-by: Copilot <223556219+Copilot@users.noreply.github.com>'
if ($LASTEXITCODE) { throw 'git commit failed' }
Write-Host "Committed release key #$serial on $keyBranch."

$ErrorActionPreference = 'Continue'  # native stderr must not abort these probes
$remote = git remote | Select-Object -First 1
$gh = Get-Command gh -ErrorAction SilentlyContinue
$ghOk = $false
if ($gh -and $remote) { gh auth status *> $null; $ghOk = $LASTEXITCODE -eq 0 }
$ErrorActionPreference = 'Stop'
if (-not $ghOk) {
    Write-Host ''
    Write-Host 'GitHub CLI not signed in or no git remote; finish by hand:'
    Write-Host "  git push -u origin $keyBranch   (then open a pull request into dev)"
} else {
    git push -q -u $remote $keyBranch
    if ($LASTEXITCODE) { throw 'git push failed' }
    gh pr create --base dev --head $keyBranch --title "Release key #$serial" `
        --body "Certified release key #$serial (public files only)."
    if ($LASTEXITCODE) { throw 'Opening the pull request failed' }
}
# The RELEASE_KEY secret must change together with the certificate: setting it now would make
# every release and hotfix built from the older certificate fail its key check.
Write-Host ''
Write-Host "Update the RELEASE_KEY secret once release key #$serial is on a release branch (merge the pull"
Write-Host 'request into dev, then Start release), before building its release candidates:'
Write-Host "  Get-Content '$ReleaseKey' -Raw | gh secret set RELEASE_KEY"
if ($serial -gt 1 -and -not $NoPublish) {
    Write-Host "Installed copies keep trusting key #$($serial - 1) until a release signed with key #$serial is published."
}
Write-Host ''
Write-Host "Move $RootKey to offline storage (keep a backup); it's only needed for the next rotation."