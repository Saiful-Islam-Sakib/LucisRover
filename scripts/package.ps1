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
Import-Module (Join-Path $PSScriptRoot 'rclone-verification.psm1') -Force
Import-Module (Join-Path $PSScriptRoot 'release-assets.psm1') -Force
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root
$version = (Select-String -Path crates\lucis-rover\Cargo.toml -Pattern '^version = "(.+)"').Matches[0].Groups[1].Value
if (-not (Get-Content crates\lucis-rover\update-key.pub -Raw -EA SilentlyContinue)) {
    throw 'crates\lucis-rover\update-key.pub is empty; initialize the update signing keys before packaging.'
}
if (-not (Test-Path -LiteralPath $KeyFile -PathType Leaf)) {
    throw "Signing key $KeyFile not found. Restore the existing release key; do not rotate keys just to build."
}
if ($Notes) { $Notes = (Resolve-Path -LiteralPath $Notes).Path }
$cert = Join-Path $root 'release\release-cert.json'
$certArgs = @()
if (Test-Path -LiteralPath $cert) { $certArgs = @('--cert', $cert) }

cargo build -q --locked --release -p lucis-rover-release
if ($LASTEXITCODE) { throw 'release signing tool build failed' }
& target\release\lucis-rover-release.exe check-key $KeyFile crates\lucis-rover\update-key.pub @certArgs
if ($LASTEXITCODE) { throw 'The signing key/certificate does not match this app; no package was staged.' }

function Stage-RclonePayload([string]$ToolsDirectory) {
    $gpg = Get-Command gpg.exe -ErrorAction SilentlyContinue
    if (-not $gpg) {
        $git = Get-Command git.exe -ErrorAction SilentlyContinue
        if ($git) {
            $gitRoot = Split-Path -Parent (Split-Path -Parent $git.Source)
            $candidate = Join-Path $gitRoot 'usr\bin\gpg.exe'
            if (Test-Path $candidate) { $gpg = Get-Item $candidate }
        }
    }
    if (-not $gpg) {
        throw 'GnuPG is required to verify rclone release signatures. Install GnuPG or use Git for Windows with gpg.exe in usr\bin, then retry. No rclone payload was staged.'
    }
    try { $gpgPath = Resolve-GpgExecutablePath $gpg }
    catch { throw "$($_.Exception.Message) No rclone payload was staged." }

    $fingerprint = 'FBF737ECE9F8AB18604BD2AC93935E02FF3B54FA'
    $work = Join-Path $env:TEMP "lucis-rclone-verify-$PID-$([Guid]::NewGuid().ToString('N'))"
    $gpgHome = Join-Path $work 'gnupg'
    $extract = Join-Path $work 'extract'
    New-Item -ItemType Directory -Force $gpgHome, $extract | Out-Null
    try {
        $headers = @{ Accept = 'application/vnd.github+json' }
        if ($env:GITHUB_TOKEN) { $headers.Authorization = "Bearer $env:GITHUB_TOKEN" }
        $release = Invoke-RestMethod -Headers $headers `
            -Uri 'https://api.github.com/repos/rclone/rclone/releases/latest'
        $tag = [string]$release.tag_name
        if ($tag -notmatch '^v\d+\.\d+\.\d+$' -or $release.draft -or $release.prerelease) {
            throw "The rclone latest-release response has an invalid stable tag: '$tag'."
        }

        $assetName = "rclone-$tag-windows-amd64.zip"
        $asset = @($release.assets | Where-Object name -ceq $assetName)
        if ($asset.Count -ne 1 -or $asset[0].state -ne 'uploaded' -or
            $asset[0].size -le 0 -or $asset[0].size -gt 100MB) {
            throw "The expected rclone release asset '$assetName' is missing or outside the 100 MiB build limit."
        }
        $assetUri = [Uri]$asset[0].browser_download_url
        $expectedPath = "/rclone/rclone/releases/download/$tag/$assetName"
        if ($assetUri.Scheme -ne 'https' -or $assetUri.Host -ne 'github.com' -or
            $assetUri.AbsolutePath -cne $expectedPath) {
            throw "The rclone release asset URL did not match the official repository and tag: $assetUri"
        }
        $checksumAsset = @($release.assets | Where-Object name -ceq 'SHA256SUMS')
        if ($checksumAsset.Count -ne 1 -or $checksumAsset[0].state -ne 'uploaded' -or
            $checksumAsset[0].size -le 0 -or $checksumAsset[0].size -gt 1MB) {
            throw 'The signed rclone SHA256SUMS release asset is missing or outside the 1 MiB build limit.'
        }
        $checksumUri = [Uri]$checksumAsset[0].browser_download_url
        if ($checksumUri.Scheme -ne 'https' -or $checksumUri.Host -ne 'github.com' -or
            $checksumUri.AbsolutePath -cne "/rclone/rclone/releases/download/$tag/SHA256SUMS") {
            throw "The rclone checksum URL did not match the official repository and tag: $checksumUri"
        }

        $zip = Join-Path $work $assetName
        $sums = Join-Path $gpgHome 'SHA256SUMS'
        $clearSums = Join-Path $gpgHome 'SHA256SUMS.verified'
        $signingKey = Join-Path $gpgHome 'rclone-signing-key.asc'
        & curl.exe -fsSL --retry 2 --max-filesize 104857600 -o $zip $assetUri.AbsoluteUri
        if ($LASTEXITCODE -ne 0) { throw "Couldn't download the rclone release asset (curl exit $LASTEXITCODE)." }
        & curl.exe -fsSL --retry 2 --max-filesize 1048576 -o $sums $checksumUri.AbsoluteUri
        if ($LASTEXITCODE -ne 0) { throw "Couldn't download rclone's signed SHA256SUMS (curl exit $LASTEXITCODE)." }
        if ((Get-Item -LiteralPath $zip).Length -ne $asset[0].size) {
            throw "The downloaded rclone archive size did not match the GitHub release metadata."
        }
        & curl.exe -fsSL --retry 2 --connect-timeout 15 --max-time 60 --max-filesize 1048576 `
            -o $signingKey "https://keyserver.ubuntu.com/pks/lookup?op=get&search=0x$fingerprint"
        if ($LASTEXITCODE -ne 0) { throw "Couldn't download the pinned rclone public signing key (curl exit $LASTEXITCODE)." }

        # Relative paths also work with the MSYS GnuPG shipped by Git for Windows.
        Push-Location -LiteralPath $gpgHome
        try {
            $keyOutput = & $gpgPath --batch --no-autostart --homedir . `
                --output rclone-signing-key.gpg --dearmor rclone-signing-key.asc 2>&1
            if ($LASTEXITCODE -ne 0) {
                throw "Couldn't decode the pinned rclone signing key. GnuPG output: $($keyOutput -join ' ')"
            }
            $keyOutput = & $gpgPath --batch --no-autostart --homedir . --no-default-keyring `
                --keyring rclone-signing-key.gpg --with-colons --fingerprint --list-keys $fingerprint 2>&1
            if ($LASTEXITCODE -ne 0) {
                throw "Couldn't inspect the imported rclone signing key. GnuPG output: $($keyOutput -join ' ')"
            }
            Assert-RcloneKeyFingerprint $keyOutput $fingerprint

            $verifyOutput = & $gpgPath --batch --no-autostart --homedir . --no-default-keyring `
                --keyring rclone-signing-key.gpg --status-fd 1 `
                --output SHA256SUMS.verified --decrypt SHA256SUMS 2>&1
            if ($LASTEXITCODE -ne 0) {
                throw "The rclone SHA256SUMS signature did not verify. GnuPG output: $($verifyOutput -join ' ')"
            }
            Assert-RcloneSignatureStatus $verifyOutput $fingerprint
        } finally {
            Pop-Location
        }
        $expectedHash = Get-RcloneChecksum $clearSums $assetName
        $actualHash = Assert-RcloneArchiveHash $zip $expectedHash

        Expand-Archive -LiteralPath $zip -DestinationPath $extract
        $executables = @(Get-ChildItem -LiteralPath $extract -Filter rclone.exe -File -Recurse)
        if ($executables.Count -ne 1) {
            throw "The verified rclone archive must contain exactly one rclone.exe; found $($executables.Count)."
        }

        $license = Join-Path $work 'COPYING'
        $licenseUrl = "https://raw.githubusercontent.com/rclone/rclone/$tag/COPYING"
        & curl.exe -fsSL --retry 2 --max-filesize 1048576 -o $license $licenseUrl
        if ($LASTEXITCODE -ne 0) { throw "Couldn't download the rclone license notice for $tag." }
        if ((Get-Item -LiteralPath $license).Length -gt 1MB) {
            throw 'The downloaded rclone license notice exceeded the 1 MiB limit.'
        }
        $licenseText = Get-Content -LiteralPath $license -Raw
        if ($licenseText -notmatch 'Permission is hereby granted, free of charge') {
            throw "The rclone $tag license file did not match the expected MIT license notice."
        }

        New-Item -ItemType Directory -Force $ToolsDirectory | Out-Null
        Copy-Item -LiteralPath $executables[0].FullName -Destination (Join-Path $ToolsDirectory 'rclone.exe')
        Copy-Item -LiteralPath $license -Destination (Join-Path $ToolsDirectory 'rclone-LICENSE.txt')
        Write-Host "Staged verified rclone $tag ($actualHash); its MIT license notice is included."
    } finally {
        Remove-Item -LiteralPath $work -Recurse -Force -ErrorAction SilentlyContinue
    }
}

Write-Host "Building Lucis Rover $version..."
cargo build -q --locked --release -p lucis-rover -p lucis-rover-helper -p lucis-rover-launcher
if ($LASTEXITCODE) { throw 'cargo build failed' }

$dist = Join-Path $root 'dist'
$stage = Join-Path $dist 'stage'
Remove-Item -Recurse -Force $stage -EA SilentlyContinue
New-Item -ItemType Directory "$stage\app", "$stage\tools" | Out-Null
Copy-Item target\release\lucis-rover-launcher.exe "$stage\LucisRover.exe"
Copy-Item target\release\LucisRover.exe, target\release\lucis-rover-helper.exe "$stage\app\"
Copy-Item LICENSE, NOTICE, THIRD-PARTY-NOTICES.md "$stage\app\"
[IO.File]::WriteAllText(
    (Join-Path $stage 'app\version-lifecycle.txt'),
    "Lucis Rover version-use lease v1`n",
    [Text.UTF8Encoding]::new($false)
)

# Update package and its signed manifest.
$pkg = Join-Path $dist "lucis-rover-$version.zip"
Remove-Item $pkg -EA SilentlyContinue
Compress-Archive "$stage\app\*" $pkg
$signArgs = @('sign', $KeyFile, $version, $pkg, (Join-Path $dist 'update.json'))
if ($Notes) { $signArgs += (Resolve-Path $Notes).Path }
$signArgs += $certArgs
& target\release\lucis-rover-release.exe @signArgs
if ($LASTEXITCODE) { throw 'signing failed' }

if (-not $SkipInstaller) {
    Stage-RclonePayload (Join-Path $stage 'tools')
    $iscc = @(
        $env:ISCC,
        "$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe",
        "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe",
        "$env:ProgramFiles\Inno Setup 6\ISCC.exe"
    ) | Where-Object { $_ -and (Test-Path -LiteralPath $_ -PathType Leaf) } | Select-Object -First 1
    if (-not $iscc) { throw 'Inno Setup 6 not found: winget install JRSoftware.InnoSetup' }
    & $iscc /Q "/DAppVersion=$version" "/DStage=$stage" installer\lucis-rover.iss
    if ($LASTEXITCODE) { throw 'installer build failed' }
}
Write-ReleaseChecksums -Directory $dist -Version $version -SkipInstaller:$SkipInstaller
Get-ReleaseAssets -Directory $dist -Version $version -SkipInstaller:$SkipInstaller |
    Format-Table Name, Length
Get-Item -LiteralPath (Join-Path $dist 'SHA256SUMS.txt') | Format-Table Name, Length
