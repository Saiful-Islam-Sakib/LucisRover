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
Assert-Contains $installerText 'DirExistsWarning=no' 'Setup replaces the built-in folder warning with its own check.'
Assert-Contains $installerText 'if \(CurPageID = wpSelectDir\) and not WizardSilent then begin\s+Result := ConfirmExistingDir\(WizardDirValue\);' `
    'An existing folder that Lucis Rover never used must still be confirmed.'
Assert-Contains $installerText 'if DirExists\(Dir\) and not UsedByLucisRover\(Dir\) then' `
    'The folder warning must be skipped only for a folder Lucis Rover used.'
Assert-Contains $installerText 'Name: "longpaths".*Check: LongPathsOff' 'The independent long-path option must remain conditional.'
Assert-Contains $installerText 'Name: "longpaths".*Flags: unchecked' 'OS long-path changes must require an explicit selection.'
Assert-Contains $installerText 'LicenseFile=\{#Stage\}\\app\\LICENSE' 'Setup must display the actual project license.'
Assert-Contains $installerText 'Type: filesandordirs; Name: "\{app\}\\downloads"' `
    'Uninstall must not recursively erase downloads.' -Not
# Versions added by in-app updates and their rollback snapshots go with the app (owner, 2026-12-29).
Assert-Contains $installerText 'Type: filesandordirs; Name: "\{app\}\\app"' `
    'Uninstall must remove the versions in-app updates added.'
Assert-Contains $installerText 'DetectEverything|DetectGit|DetectRclone|DetectWinFsp' 'Setup must detect each optional component.'
Assert-Contains $installerText 'install --exact --id .* --source winget' 'Optional installations must use exact WinGet package IDs and source.'
Assert-Contains $installerText 'voidtools\.Everything' 'The Everything WinGet package ID changed unexpectedly.'
Assert-Contains $installerText 'Git\.Git' 'The Git WinGet package ID changed unexpectedly.'
Assert-Contains $installerText 'WinFsp\.WinFsp' 'The WinFsp WinGet package ID changed unexpectedly.'
Assert-Contains $installerText 'uninsneveruninstall' 'The bundled rclone payload is removed only when the user agrees.'
Assert-Contains $installerText '(?s)if UninstallSilent then begin\s+Log\(''Silent uninstall keeps the optional packages\.''\);(?:(?!RemoveBundledRclone).)*?Exit;\s+end;\s+RemoveBundledRclone' `
    'Silent uninstall must not remove optional packages.'
Assert-Contains $installerText 'SetIniString\(InstalledBySetupSection, ComponentName, PackageId' `
    'Only packages that setup installed may be offered for removal.'
Assert-Contains $installerText 'uninstall --exact --id .* --source winget' 'Package removal must use the exact WinGet package ID.'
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
    [IO.File]::WriteAllText((Join-Path $stage 'app\lucis-rover-helper.exe'), 'stand-in helper')
    [IO.File]::WriteAllText(
        (Join-Path $stage 'app\version-lifecycle.txt'), "Lucis Rover version-use lease v1`n"
    )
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

    Import-Module (Join-Path $PSScriptRoot 'release-assets.psm1') -Force
    $releaseFixture = Join-Path $fixture 'dist'
    New-Item -ItemType Directory -Path $releaseFixture | Out-Null
    $releasePackage = Join-Path $releaseFixture 'lucis-rover-1.2.3.zip'
    Copy-Item -LiteralPath $updatePackage -Destination $releasePackage
    Copy-Item -LiteralPath $setup -Destination (Join-Path $releaseFixture 'LucisRover-1.2.3-setup.exe')
    [IO.File]::WriteAllText((Join-Path $releaseFixture 'LucisRover-0.0.1-setup.exe'), 'stale artifact')
    $manifestPath = Join-Path $releaseFixture 'update.json'
    $manifest = @{
        version = '1.2.3'; url = 'lucis-rover-1.2.3.zip'
        sha256 = (Get-FileHash -LiteralPath $releasePackage -Algorithm SHA256).Hash
        signature = ('a' * 128)
    }
    $manifest | ConvertTo-Json | Set-Content -LiteralPath $manifestPath
    $assets = @(Get-ReleaseAssets -Directory $releaseFixture -Version '1.2.3')
    if ($assets.Count -ne 3 -or $assets.Name -contains 'LucisRover-0.0.1-setup.exe') {
        throw 'Release selection included stale/unexpected assets.'
    }
    Write-ReleaseChecksums -Directory $releaseFixture -Version '1.2.3'
    $checksums = @(Get-Content -LiteralPath (Join-Path $releaseFixture 'SHA256SUMS.txt'))
    if ($checksums.Count -ne 3) { throw 'The release checksum list has the wrong asset count.' }
    foreach ($asset in $assets) {
        $expected = (Get-FileHash -LiteralPath $asset.FullName -Algorithm SHA256).Hash.ToLowerInvariant() +
            '  ' + $asset.Name
        if ($checksums -cnotcontains $expected) { throw "Missing or incorrect checksum: $($asset.Name)" }
    }
    $manifest.version = '1.2.4'
    $manifest | ConvertTo-Json | Set-Content -LiteralPath $manifestPath
    Assert-Throws { Get-ReleaseAssets -Directory $releaseFixture -Version '1.2.3' } `
        'Release publication accepted a different manifest version.'
    $manifest.version = '1.2.3'
    $manifest.sha256 = ('0' * 64)
    $manifest | ConvertTo-Json | Set-Content -LiteralPath $manifestPath
    Assert-Throws { Get-ReleaseAssets -Directory $releaseFixture -Version '1.2.3' } `
        'Release publication accepted a corrupted/mismatched package.'
    $manifest.sha256 = (Get-FileHash -LiteralPath $releasePackage -Algorithm SHA256).Hash
    $manifest | ConvertTo-Json | Set-Content -LiteralPath $manifestPath
    $zip = [IO.Compression.ZipFile]::Open($releasePackage, [IO.Compression.ZipArchiveMode]::Update)
    try { $zip.GetEntry('lucis-rover-helper.exe').Delete() } finally { $zip.Dispose() }
    $manifest.sha256 = (Get-FileHash -LiteralPath $releasePackage -Algorithm SHA256).Hash
    $manifest | ConvertTo-Json | Set-Content -LiteralPath $manifestPath
    Assert-Throws { Get-ReleaseAssets -Directory $releaseFixture -Version '1.2.3' } `
        'Release publication accepted an incomplete update ZIP.'

    $workflowText = Get-Content -LiteralPath (Join-Path $root '.github\workflows\release.yml') -Raw
    $versionStep = [regex]::Match(
        $workflowText,
        '(?s)- name: Version\r?\n.*?        run: \|\r?\n(?<body>.*?)(?=\r?\n      - )'
    )
    if (-not $versionStep.Success) { throw 'The release workflow Version step was not found.' }
    $versionScript = [scriptblock]::Create(
        [regex]::Replace($versionStep.Groups['body'].Value, '(?m)^          ', '')
    )
    $gitFixture = Join-Path $fixture 'git'
    New-Item -ItemType Directory -Path (Join-Path $gitFixture 'crates\lucis-rover'), (Join-Path $gitFixture 'scripts') | Out-Null
    $fixtureToml = Join-Path $gitFixture 'crates\lucis-rover\Cargo.toml'
    $fixtureLock = Join-Path $gitFixture 'Cargo.lock'
    [IO.File]::WriteAllText($fixtureToml, "[package]`nname = `"lucis-rover`"`nversion = `"1.2.3`"`n")
    [IO.File]::WriteAllText($fixtureLock, "[[package]]`nname = `"lucis-rover`"`nversion = `"1.2.3`"`n")
    [IO.File]::WriteAllText((Join-Path $gitFixture 'crates\lucis-rover\update-key.pub'), 'public test fixture')
    Copy-Item -LiteralPath (Join-Path $PSScriptRoot 'set-version.ps1') -Destination (Join-Path $gitFixture 'scripts')
    $environment = @{}
    foreach ($name in @(
        'EVENT_NAME', 'REF_TYPE', 'REF_NAME', 'GITHUB_OUTPUT', 'GITHUB_RUN_ID', 'GITHUB_SHA',
        'RUNNER_TEMP', 'GITHUB_STEP_SUMMARY', 'GITHUB_REPOSITORY',
        'RELEASE_VERSION', 'RELEASE_TAG', 'RELEASE_PRERELEASE'
    )) {
        $environment[$name] = [Environment]::GetEnvironmentVariable($name)
    }
    function Invoke-FixtureGit {
        & git @args
        if ($LASTEXITCODE) { throw "Release fixture git command failed: $args" }
    }
    # Runs the workflow's Version step and returns its outputs plus the versions it built with.
    function Invoke-Version([string]$Event, [string]$RefType, [string]$RefName, [string]$Sha) {
        $env:EVENT_NAME = $Event
        $env:REF_TYPE = $RefType
        $env:REF_NAME = $RefName
        $env:GITHUB_SHA = $Sha
        $env:GITHUB_OUTPUT = Join-Path $fixture "version-output-$([Guid]::NewGuid().ToString('N'))"
        try {
            & $versionScript | Out-Null
            $result = @{
                cargo = [IO.File]::ReadAllText($fixtureToml)
                lock = [IO.File]::ReadAllText($fixtureLock)
            }
            foreach ($line in Get-Content -LiteralPath $env:GITHUB_OUTPUT) {
                $key, $value = $line -split '=', 2
                $result[$key] = $value
            }
            $result
        } finally {
            Invoke-FixtureGit checkout --quiet -- .
        }
    }
    Push-Location $gitFixture
    try {
        Invoke-FixtureGit init --quiet --initial-branch=master
        Invoke-FixtureGit config user.name 'Release test'
        Invoke-FixtureGit config user.email 'release-test@example.invalid'
        Invoke-FixtureGit add .
        Invoke-FixtureGit commit --quiet -m 'Initial fixture'
        $master = Invoke-FixtureGit rev-parse HEAD
        Invoke-FixtureGit update-ref refs/remotes/origin/master $master
        $env:GITHUB_RUN_ID = '12345'

        $stable = Invoke-Version 'push' 'tag' 'v1.2.3' $master
        if ($stable.version -ne '1.2.3' -or $stable.tag -ne 'v1.2.3' -or
            $stable.prerelease -ne 'false' -or $stable.create_tag -ne 'false') {
            throw 'A stable tag on master was not released as v1.2.3.'
        }
        Assert-Throws { Invoke-Version 'push' 'tag' 'v1.2.4' $master } 'A tag that does not match the Cargo version was accepted.'
        Assert-Throws { Invoke-Version 'push' 'branch' 'master' $master } 'An ordinary branch push started a release.'

        Invoke-FixtureGit switch --quiet -c release/1.2.3
        [IO.File]::WriteAllText((Join-Path $gitFixture 'candidate.txt'), 'candidate')
        Invoke-FixtureGit add .
        Invoke-FixtureGit commit --quiet -m 'Candidate change'
        $candidate = Invoke-FixtureGit rev-parse HEAD
        Assert-Throws { Invoke-Version 'push' 'tag' 'v1.2.3' $candidate } 'A stable tag off master was accepted.'
        $pushed = Invoke-Version 'push' 'tag' 'v1.2.3-rc.4' $candidate
        if ($pushed.version -ne '1.2.3-rc.4' -or $pushed.prerelease -ne 'true' -or $pushed.create_tag -ne 'false') {
            throw 'A pushed RC tag was not built as a pre-release.'
        }
        Assert-Contains $pushed.cargo 'version = "1\.2\.3-rc\.4"' 'The RC build did not carry its full version.'
        Assert-Contains $pushed.lock 'version = "1\.2\.3-rc\.4"' 'The RC build did not update Cargo.lock.'
        Assert-Contains ([IO.File]::ReadAllText($fixtureToml)) 'version = "1\.2\.3"' 'The fixture version was not restored.'

        $first = Invoke-Version 'workflow_dispatch' 'branch' 'release/1.2.3' $candidate
        if ($first.tag -ne 'v1.2.3-rc.1' -or $first.prerelease -ne 'true' -or $first.create_tag -ne 'true') {
            throw 'The first release candidate was not numbered rc.1.'
        }
        Invoke-FixtureGit tag -a v1.2.3-rc.1 $candidate -m 'rc' -m 'Lucis-Rover-Release-Run: 999'
        $second = Invoke-Version 'workflow_dispatch' 'branch' 'release/1.2.3' $candidate
        if ($second.tag -ne 'v1.2.3-rc.2' -or $second.create_tag -ne 'true') {
            throw 'A new release candidate reused another run''s tag.'
        }
        Invoke-FixtureGit tag -a v1.2.3-rc.2 $candidate -m 'rc' -m "Lucis-Rover-Release-Run: $env:GITHUB_RUN_ID"
        $rerun = Invoke-Version 'workflow_dispatch' 'branch' 'release/1.2.3' $candidate
        if ($rerun.tag -ne 'v1.2.3-rc.2' -or $rerun.create_tag -ne 'false') {
            throw 'A workflow rerun did not reuse the RC tag it created.'
        }
        Invoke-FixtureGit tag -a v1.2.3-rc.10 $candidate -m 'rc' -m 'Lucis-Rover-Release-Run: 998'
        $next = Invoke-Version 'workflow_dispatch' 'branch' 'release/1.2.3' $candidate
        if ($next.tag -ne 'v1.2.3-rc.11') { throw 'Release candidate numbers were not compared numerically.' }
        Assert-Throws { Invoke-Version 'workflow_dispatch' 'branch' 'hotfix/1.2.4' $candidate } `
            'Build RC accepted a branch that does not match the Cargo version.'
        Assert-Throws { Invoke-Version 'workflow_dispatch' 'branch' 'dev' $candidate } `
            'Build RC ran outside a release/hotfix branch.'
        Invoke-FixtureGit tag v1.2.3 $master
        Assert-Throws { Invoke-Version 'workflow_dispatch' 'branch' 'release/1.2.3' $candidate } `
            'A release candidate was built for an already released version.'

        Copy-Item -LiteralPath $updatePackage -Destination $releasePackage -Force
        $manifest.sha256 = (Get-FileHash -LiteralPath $releasePackage -Algorithm SHA256).Hash
        $manifest | ConvertTo-Json | Set-Content -LiteralPath $manifestPath
        Write-ReleaseChecksums -Directory $releaseFixture -Version '1.2.3'
        [IO.File]::WriteAllText((Join-Path $releaseFixture 'notes.md'), 'Release fixture')
        $publishStep = [regex]::Match(
            $workflowText,
            '(?s)- name: Publish GitHub release\r?\n.*?        run: \|\r?\n(?<body>.*)\z'
        )
        if (-not $publishStep.Success) { throw 'The release publication step was not found.' }
        $publishBody = [regex]::Replace($publishStep.Groups['body'].Value, '(?m)^          ', '')
        $publishScript = [scriptblock]::Create($publishBody)
        $env:RELEASE_VERSION = '1.2.3'
        $env:RELEASE_TAG = 'v1.2.3'
        $env:RELEASE_PRERELEASE = 'false'
        New-Item -ItemType Directory -Path (Join-Path $fixture 'scripts') | Out-Null
        Copy-Item -LiteralPath (Join-Path $PSScriptRoot 'release-assets.psm1') -Destination (Join-Path $fixture 'scripts')
        $env:RUNNER_TEMP = Join-Path $fixture 'runner'
        $env:GITHUB_STEP_SUMMARY = Join-Path $fixture 'summary'
        $env:GITHUB_REPOSITORY = 'fixture/repository'
        New-Item -ItemType Directory -Path $env:RUNNER_TEMP | Out-Null
        $publication = [pscustomobject]@{
            Published = $false; Corrupt = $false; ExistingPublished = $false; Uploaded = @(); EditArgs = @(); CreateArgs = @()
        }
        Set-Location $fixture
        & {
            function gh {
                $global:LASTEXITCODE = 0
                if ($args[0] -ne 'release') { throw 'Unexpected mocked GitHub command.' }
                switch ($args[1]) {
                    'list' {
                        if ($publication.ExistingPublished) { '[{"tagName":"v1.2.3","isDraft":false}]' }
                        else { '[]' }
                    }
                    'create' { $publication.CreateArgs = @($args) }
                    'upload' {
                        $publication.Uploaded = @($args | Select-Object -Skip 3 | Where-Object { $_ -ne '--clobber' })
                    }
                    'download' {
                        foreach ($file in $publication.Uploaded) {
                            Copy-Item -LiteralPath $file -Destination $args[4]
                        }
                        if ($publication.Corrupt) {
                            [IO.File]::AppendAllText((Join-Path $args[4] 'update.json'), 'altered readback')
                        }
                    }
                    'edit' { $publication.Published = $true; $publication.EditArgs = @($args) }
                    default { throw "Unexpected mocked release command: $args" }
                }
            }
            & $publishScript
            if (-not $publication.Published -or $publication.Uploaded.Count -ne 4 -or
                $publication.Uploaded -match '0\.0\.1') { throw 'Release publication selected incorrect assets.' }
            if ($publication.EditArgs -notcontains '--latest' -or $publication.EditArgs -contains '--prerelease') {
                throw 'A stable release was not published as the latest release.'
            }
            Remove-Item -LiteralPath (Join-Path $env:RUNNER_TEMP 'release-readback') -Recurse -Force
            $publication.Published = $false
            $publication.Corrupt = $true
            Assert-Throws { & $publishScript } 'Release publication accepted altered downloaded assets.'
            if ($publication.Published) { throw 'A readback mismatch still published the release.' }
            $publication.ExistingPublished = $true
            $publication.Uploaded = @()
            Assert-Throws { & $publishScript } 'Release publication replaced a published version.'
            if ($publication.Uploaded.Count) { throw 'Published release assets were uploaded again.' }

            $rcVersion = '1.2.3-rc.1'
            Remove-Item -LiteralPath (Join-Path $env:RUNNER_TEMP 'release-readback') -Recurse -Force -ErrorAction SilentlyContinue
            Copy-Item -LiteralPath $releasePackage -Destination (Join-Path $releaseFixture "lucis-rover-$rcVersion.zip")
            Copy-Item -LiteralPath (Join-Path $releaseFixture 'LucisRover-1.2.3-setup.exe') `
                -Destination (Join-Path $releaseFixture "LucisRover-$rcVersion-setup.exe")
            $manifest.version = $rcVersion
            $manifest.url = "lucis-rover-$rcVersion.zip"
            $manifest | ConvertTo-Json | Set-Content -LiteralPath $manifestPath
            Write-ReleaseChecksums -Directory $releaseFixture -Version $rcVersion
            $env:RELEASE_VERSION = $rcVersion
            $env:RELEASE_TAG = "v$rcVersion"
            $env:RELEASE_PRERELEASE = 'true'
            $publication.ExistingPublished = $false
            $publication.Corrupt = $false
            $publication.Published = $false
            & $publishScript
            if (-not $publication.Published -or $publication.CreateArgs -notcontains '--prerelease' -or
                $publication.EditArgs -notcontains '--prerelease' -or
                $publication.EditArgs -notcontains '--latest=false' -or
                $publication.EditArgs -contains '--latest') {
                throw 'A release candidate was not published as a pre-release.'
            }
        }
    } finally {
        Pop-Location
        foreach ($name in $environment.Keys) {
            [Environment]::SetEnvironmentVariable($name, $environment[$name])
        }
    }

    Write-Output "Installer checks passed; compiled stand-in artifact is $((Get-Item -LiteralPath $setup).Length) bytes."
}
finally {
    if (Test-Path -LiteralPath $fixture) {
        Remove-Item -LiteralPath $fixture -Recurse -Force
    }
}
