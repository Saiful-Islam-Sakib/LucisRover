$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$installer = Join-Path $root 'installer\lucis-rover.iss'
$packaging = Join-Path $PSScriptRoot 'package.ps1'
$verificationModule = Join-Path $PSScriptRoot 'rclone-verification.psm1'
$installerText = Get-Content -LiteralPath $installer -Raw
$packagingText = Get-Content -LiteralPath $packaging -Raw
$verificationText = Get-Content -LiteralPath $verificationModule -Raw
$noticesPath = Join-Path $root 'THIRD-PARTY-NOTICES.md'
$noticesGenerator = Join-Path $PSScriptRoot 'generate-third-party-notices.ps1'

function Assert-Contains(
    [string]$Text,
    [string]$Pattern,
    [string]$Message,
    [switch]$Not
) {
    $matched = $Text -match $Pattern
    if ($matched -eq [bool]$Not) {
        throw $Message
    }
}

Assert-Contains $installerText 'Name: "everything".*Flags: unchecked' 'Everything must be optional by default.'
Assert-Contains $installerText 'Name: "git".*Flags: unchecked' 'Git must be optional by default.'
Assert-Contains $installerText 'Name: "cloud".*Flags: unchecked' 'Cloud must be optional by default.'
$taskSelection = [regex]::Match(
    $installerText,
    '(?s)procedure UpdateTask\(.*?(?=procedure UpdateCloudTask)'
)
if (-not $taskSelection.Success) {
    throw 'The optional task state-selection routine could not be found.'
}
Assert-Contains $taskSelection.Value `
    'csInstalled, csUnknown, csFailed:\s+begin\s+WizardForm\.TasksList\.Checked\[I\] := False;\s+WizardForm\.TasksList\.ItemEnabled\[I\] := False;' `
    'Detected or unverifiable optional components must be disabled and left unchanged.'
Assert-Contains $taskSelection.Value `
    'csMissing:\s+begin\s+WizardForm\.TasksList\.ItemEnabled\[I\] := True;\s+if FirstVisit or WasUnavailable then\s+WizardForm\.TasksList\.Checked\[I\] := True;' `
    'Missing optional components must be selected on first visit.'
$cloudTaskSelection = [regex]::Match(
    $installerText,
    '(?s)procedure UpdateCloudTask\(.*?(?=procedure RefreshOptionalTasks)'
)
if (-not $cloudTaskSelection.Success) {
    throw 'The Cloud task state-selection routine could not be found.'
}
Assert-Contains $cloudTaskSelection.Value `
    'CanInstall := \(PreviousRcloneState = csMissing\) or \(PreviousWinFspState = csMissing\);' `
    'Cloud must be enabled only when a verifiably missing prerequisite can be installed.'
Assert-Contains $cloudTaskSelection.Value `
    'if FirstVisit or WasUnavailable then\s+WizardForm\.TasksList\.Checked\[I\] := CanInstall' `
    'Cloud must be selected on first visit only when a prerequisite is missing.'
Assert-Contains $installerText `
    'if WizardSilent then begin\s+Log\(''Silent setup does not install optional software without visible user choices\.''\);\s+Exit;\s+end;' `
    'Silent setup must not install optional software.'
Assert-Contains $installerText 'Name: "longpaths".*Check: LongPathsOff' 'The independent long-path option must remain conditional.'
Assert-Contains $installerText 'DetectEverything|DetectGit|DetectRclone|DetectWinFsp' 'Setup must detect each optional component.'
Assert-Contains $installerText 'install --exact --id .* --source winget' 'Optional installations must use exact WinGet package IDs and source.'
Assert-Contains $installerText 'voidtools\.Everything' 'The Everything WinGet package ID changed unexpectedly.'
Assert-Contains $installerText 'Git\.Git' 'The Git WinGet package ID changed unexpectedly.'
Assert-Contains $installerText 'WinFsp\.WinFsp' 'The WinFsp WinGet package ID changed unexpectedly.'
Assert-Contains $installerText 'uninsneveruninstall' 'The bundled rclone payload must survive uninstall.'
Assert-Contains $installerText 'rclone-LICENSE\.txt' 'The bundled rclone license notice is missing.'
Assert-Contains $installerText 'RclonePayloadDecisionMade and RclonePayloadDecision' 'The rclone license should only be staged with a newly bundled binary.'
Assert-Contains $installerText 'onlyifdoesntexist' 'Optional files must not replace existing files.'
Assert-Contains $installerText 'Name: "wsl"' 'Setup must not offer WSL installation.' -Not
Assert-Contains $installerText 'Name: "\{app\}\\tools"' 'Uninstall must not recursively remove the tools directory.' -Not
Assert-Contains $packagingText 'FBF737ECE9F8AB18604BD2AC93935E02FF3B54FA' 'The pinned rclone signing fingerprint is missing.'
Assert-Contains $packagingText 'Resolve-GpgExecutablePath' 'The GnuPG executable must have a resolved path.'
Assert-Contains $packagingText 'SHA256SUMS' 'The signed rclone checksum manifest is missing.'
Assert-Contains $packagingText 'Copy-Item LICENSE, NOTICE, THIRD-PARTY-NOTICES\.md' `
    'Release app packages must include the project license and third-party notices.'
if (-not (Test-Path -LiteralPath $noticesPath -PathType Leaf)) {
    throw 'The offline third-party notice bundle is missing.'
}
$noticesText = Get-Content -LiteralPath $noticesPath -Raw
Assert-Contains $noticesText 'Third-party software notices' 'The offline notice bundle has an invalid heading.'
Assert-Contains $noticesText 'SPDX identifier: `MPL-2\.0`' 'The MPL-2.0 notice is missing.'
Assert-Contains $noticesText 'SPDX identifier: `Ubuntu-font-1\.0`' 'The Ubuntu font notice is missing.'
Assert-Contains $noticesText 'SPDX identifier: `bzip2-1\.0\.6`' 'The bzip2 notice is missing.'
if (-not (Test-Path -LiteralPath $noticesGenerator -PathType Leaf)) {
    throw 'The reproducible third-party notice generator is missing.'
}
$noticesGeneratorText = Get-Content -LiteralPath $noticesGenerator -Raw
Assert-Contains $noticesGeneratorText '--offline' 'Notice regeneration must not fetch third-party sources.'
Assert-Contains $noticesGeneratorText '--locked' 'Notice regeneration must use the committed dependency lockfile.'
Assert-Contains $verificationText '\[System\.IO\.FileInfo\]' 'The GnuPG fallback must support a resolved FileInfo path.'
Assert-Contains $verificationText '\$Command\.FullName' 'The GnuPG fallback must use the resolved executable path.'

$parserTokens = $null
$parseErrors = $null
[void][System.Management.Automation.Language.Parser]::ParseFile(
    $packaging, [ref]$parserTokens, [ref]$parseErrors
)
if ($parseErrors.Count -gt 0) {
    throw "PowerShell packaging parser errors: $($parseErrors -join '; ')"
}

Import-Module $verificationModule -Force
function Assert-Throws([scriptblock]$Action, [string]$Message) {
    try {
        & $Action | Out-Null
    } catch {
        return
    }
    throw $Message
}

$verificationFixture = Join-Path $env:TEMP "lucis-rclone-verification-test-$([Guid]::NewGuid().ToString('N'))"
New-Item -ItemType Directory -Force $verificationFixture | Out-Null
try {
    $fingerprint = 'FBF737ECE9F8AB18604BD2AC93935E02FF3B54FA'
    $otherFingerprint = 'AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA'
    Assert-RcloneKeyFingerprint @("fpr:::::::::$fingerprint") $fingerprint
    Assert-Throws { Assert-RcloneKeyFingerprint @("fpr:::::::::$otherFingerprint") $fingerprint } `
        'The key fingerprint check accepted an unpinned key.'

    $validSignature = "[GNUPG:] VALIDSIG $fingerprint 2026-01-01 1 0 4 0 1 8 00 $fingerprint"
    Assert-RcloneSignatureStatus @($validSignature) $fingerprint
    $wrongSignature = "[GNUPG:] VALIDSIG $otherFingerprint 2026-01-01 1 0 4 0 1 8 00 $otherFingerprint"
    Assert-Throws { Assert-RcloneSignatureStatus @($wrongSignature) $fingerprint } `
        'The signature check accepted an unpinned signer.'

    $archive = Join-Path $verificationFixture 'archive.zip'
    $manifest = Join-Path $verificationFixture 'SHA256SUMS'
    [IO.File]::WriteAllText($archive, 'original archive bytes')
    $hash = (Get-FileHash -LiteralPath $archive -Algorithm SHA256).Hash
    [IO.File]::WriteAllText($manifest, "$hash  *rclone-test-windows-amd64.zip")
    if ((Get-RcloneChecksum $manifest 'rclone-test-windows-amd64.zip') -ne $hash) {
        throw 'The signed checksum entry was not parsed correctly.'
    }
    [void](Assert-RcloneArchiveHash $archive $hash)
    [IO.File]::WriteAllText($manifest, "$hash  *another-asset.zip")
    Assert-Throws { Get-RcloneChecksum $manifest 'rclone-test-windows-amd64.zip' } `
        'The checksum parser accepted a missing asset entry.'
    [IO.File]::WriteAllText($archive, 'altered archive bytes')
    Assert-Throws { Assert-RcloneArchiveHash $archive $hash } `
        'The archive hash check accepted altered bytes.'

    $gpgFile = Join-Path $verificationFixture 'gpg.exe'
    [IO.File]::WriteAllText($gpgFile, 'stand-in executable')
    $resolvedGpg = Resolve-GpgExecutablePath (Get-Item -LiteralPath $gpgFile)
    if (-not (Test-Path -LiteralPath $resolvedGpg) -or
        (Get-FileHash -LiteralPath $resolvedGpg).Hash -ne (Get-FileHash -LiteralPath $gpgFile).Hash) {
        throw 'The GnuPG FileInfo fallback resolved an incorrect executable path.'
    }
}
finally {
    Remove-Item -LiteralPath $verificationFixture -Recurse -Force
}

$isccCandidates = @(
    $env:ISCC,
    (Join-Path $env:LOCALAPPDATA 'Programs\Inno Setup 6\ISCC.exe'),
    (Join-Path ${env:ProgramFiles(x86)} 'Inno Setup 6\ISCC.exe'),
    (Join-Path $env:ProgramFiles 'Inno Setup 6\ISCC.exe')
) | Where-Object { $_ -and (Test-Path -LiteralPath $_) }
$iscc = $isccCandidates | Select-Object -First 1
if (-not $iscc) {
    throw 'Inno Setup 6 is required. Set ISCC or install Inno Setup 6 before running this check.'
}

$fixture = Join-Path $env:TEMP "lucis-rover-installer-test-$([Guid]::NewGuid().ToString('N'))"
$stage = Join-Path $fixture 'stage'
$output = Join-Path $fixture 'output'
New-Item -ItemType Directory -Force `
    (Join-Path $stage 'app'), (Join-Path $stage 'tools'), $output | Out-Null
try {
    [IO.File]::WriteAllText((Join-Path $stage 'LucisRover.exe'), 'stand-in launcher')
    [IO.File]::WriteAllText((Join-Path $stage 'app\LucisRover.exe'), 'stand-in app')
    Copy-Item -LiteralPath (Join-Path $root 'LICENSE') (Join-Path $stage 'app\LICENSE')
    Copy-Item -LiteralPath (Join-Path $root 'NOTICE') (Join-Path $stage 'app\NOTICE')
    Copy-Item -LiteralPath $noticesPath (Join-Path $stage 'app\THIRD-PARTY-NOTICES.md')
    [IO.File]::WriteAllText((Join-Path $stage 'tools\rclone.exe'), 'stand-in rclone')
    [IO.File]::WriteAllText(
        (Join-Path $stage 'tools\rclone-LICENSE.txt'),
        'Permission is hereby granted, free of charge'
    )

    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $updatePackage = Join-Path $fixture 'update.zip'
    Compress-Archive -Path (Join-Path $stage 'app\*') -DestinationPath $updatePackage
    $archive = [IO.Compression.ZipFile]::OpenRead($updatePackage)
    $hasher = [Security.Cryptography.SHA256]::Create()
    try {
        foreach ($name in @('LICENSE', 'NOTICE', 'THIRD-PARTY-NOTICES.md')) {
            $entry = $archive.GetEntry($name)
            if (-not $entry) {
                throw "The update package is missing $name."
            }
            $stream = $entry.Open()
            $contents = [IO.MemoryStream]::new()
            try {
                $stream.CopyTo($contents)
                $actualHash = [BitConverter]::ToString(
                    $hasher.ComputeHash($contents.ToArray())
                ).Replace('-', '')
            } finally {
                $contents.Dispose()
                $stream.Dispose()
            }
            $expectedHash = (Get-FileHash -LiteralPath (Join-Path $stage "app\$name") -Algorithm SHA256).Hash
            if ($actualHash -ne $expectedHash) {
                throw "The update package changed the contents of $name."
            }
        }
    } finally {
        $hasher.Dispose()
        $archive.Dispose()
    }

    & $iscc /Q '/DAppVersion=0.0.0-test' "/DStage=$stage" "/O$output" $installer
    if ($LASTEXITCODE -ne 0) {
        throw "Inno Setup compilation failed with exit code $LASTEXITCODE."
    }
    $setup = Join-Path $output 'LucisRover-0.0.0-test-setup.exe'
    if (-not (Test-Path -LiteralPath $setup) -or (Get-Item -LiteralPath $setup).Length -le 0) {
        throw 'Inno Setup did not produce the expected installer artifact.'
    }
    Write-Output "Installer checks passed; compiled stand-in artifact is $((Get-Item -LiteralPath $setup).Length) bytes."
}
finally {
    if (Test-Path -LiteralPath $fixture) {
        Remove-Item -LiteralPath $fixture -Recurse -Force
    }
}
