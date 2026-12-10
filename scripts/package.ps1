# Builds a release: the installer, plus the signed update package for in-app updates.
#
#   scripts\package.ps1 [-Notes notes.txt] [-KeyFile path] [-SkipInstaller]
#
# Output in dist\:
#   LucisRover-<version>-setup.exe   first-time installer (Inno Setup)
#   lucis-rover-<version>.zip         update package (what the app downloads)
#   update.json                     signed manifest; publish it next to the zip, e.g. as assets
#                                   of a GitHub release, or in the folder/URL set as update source
param(
    [string]$Notes,
    [string]$KeyFile = (Join-Path $env:USERPROFILE '.lucis-rover\release.key'),
    [switch]$SkipInstaller
)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root
$version = (Select-String -Path crates\lucis-rover\Cargo.toml -Pattern '^version = "(.+)"').Matches[0].Groups[1].Value
if (-not (Get-Content crates\lucis-rover\update-key.pub -Raw -EA SilentlyContinue)) {
    Write-Warning 'crates\lucis-rover\update-key.pub is empty: this build will not be able to install updates. Run scripts\release-key.ps1 first.'
}
if (-not (Test-Path $KeyFile)) { throw "Signing key $KeyFile not found. Run scripts\release-key.ps1 first." }

Write-Host "Building Lucis Rover $version..."
cargo build -q --release -p lucis-rover -p lucis-rover-helper -p lucis-rover-launcher -p lucis-rover-release
if ($LASTEXITCODE) { throw 'cargo build failed' }

$dist = Join-Path $root 'dist'
$stage = Join-Path $dist 'stage'
Remove-Item -Recurse -Force $stage -EA SilentlyContinue
New-Item -ItemType Directory "$stage\app", "$stage\tools" | Out-Null
Copy-Item target\release\lucis-rover-launcher.exe "$stage\LucisRover.exe"
Copy-Item target\release\LucisRover.exe, target\release\lucis-rover-helper.exe "$stage\app\"
[IO.File]::WriteAllText(
    (Join-Path $stage 'app\version-lifecycle.txt'),
    "Lucis Rover version-use lease v1`n",
    [Text.UTF8Encoding]::new($false)
)

# rclone is shipped in tools\ (cloud drives); cached in dist\cache between builds.
$cache = Join-Path $dist 'cache'
New-Item -ItemType Directory -Force $cache | Out-Null
$rclone = Join-Path $cache 'rclone.exe'
if (-not (Test-Path $rclone)) {
    Write-Host 'Downloading rclone...'
    $zip = Join-Path $cache 'rclone.zip'
    $auth = if ($env:GITHUB_TOKEN) { @('-H', "Authorization: Bearer $env:GITHUB_TOKEN") } else { @() }
    $rel = curl.exe -fsSL @auth https://api.github.com/repos/rclone/rclone/releases/latest | ConvertFrom-Json
    $url = ($rel.assets | Where-Object name -like '*-windows-amd64.zip' | Select-Object -First 1).browser_download_url
    if (-not $url) { throw 'rclone release not found' }
    curl.exe -fsSL -o $zip $url
    if ($LASTEXITCODE) { throw 'rclone download failed' }
    $x = Join-Path $cache 'rclone-x'
    Expand-Archive $zip $x -Force
    Copy-Item (Get-ChildItem $x -Recurse -Filter rclone.exe | Select-Object -First 1).FullName $rclone
    Remove-Item -Recurse -Force $zip, $x
}
Copy-Item $rclone "$stage\tools\"

# Update package and its signed manifest.
$pkg = Join-Path $dist "lucis-rover-$version.zip"
Remove-Item $pkg -EA SilentlyContinue
Compress-Archive "$stage\app\*" $pkg
$signArgs = @('sign', $KeyFile, $version, $pkg, (Join-Path $dist 'update.json'))
if ($Notes) { $signArgs += (Resolve-Path $Notes).Path }
$cert = Join-Path $root 'release\release-cert.json'
if (Test-Path $cert) { $signArgs += @('--cert', $cert) }
else { Write-Warning 'release\release-cert.json not found: signing with the key directly (it must be the root key).' }
& target\release\lucis-rover-release.exe @signArgs
if ($LASTEXITCODE) { throw 'signing failed' }

if (-not $SkipInstaller) {
    $iscc = @(
        "$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe",
        "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe",
        "$env:ProgramFiles\Inno Setup 6\ISCC.exe"
    ) | Where-Object { Test-Path $_ } | Select-Object -First 1
    if (-not $iscc) { throw 'Inno Setup 6 not found: winget install JRSoftware.InnoSetup' }
    & $iscc /Q "/DAppVersion=$version" "/DStage=$stage" installer\lucis-rover.iss
    if ($LASTEXITCODE) { throw 'installer build failed' }
}
Get-ChildItem $dist -File | Format-Table Name, Length
