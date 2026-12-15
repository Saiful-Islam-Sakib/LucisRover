$ErrorActionPreference = 'Stop'

$root = Split-Path -Parent $PSScriptRoot
$cargoAbout = Get-Command cargo-about -ErrorAction SilentlyContinue
if (-not $cargoAbout) {
    throw 'Install cargo-about 0.9.3 with its CLI feature to regenerate notices; release users do not need it.'
}
$cargoAboutVersion = & $cargoAbout.Source --version
if ($LASTEXITCODE -ne 0 -or $cargoAboutVersion.Trim() -ne 'cargo-about 0.9.3') {
    throw "Expected cargo-about 0.9.3; found $cargoAboutVersion."
}

$target = 'x86_64-pc-windows-msvc'
$manifests = @(
    'crates\lucis-rover\Cargo.toml',
    'crates\lucis-rover-helper\Cargo.toml',
    'crates\lucis-rover-launcher\Cargo.toml'
)
$temporaryRoot = Join-Path ([IO.Path]::GetTempPath()) "lucis-rover-about-$([Guid]::NewGuid().ToString('N'))"
New-Item -ItemType Directory -Path $temporaryRoot | Out-Null

try {
    $licenses = @{}
    $utf8 = [Text.UTF8Encoding]::new($false)
    $sha256 = [Security.Cryptography.SHA256]::Create()
    try {
        foreach ($manifest in $manifests) {
            $manifestPath = Join-Path $root $manifest
            $reportPath = Join-Path $temporaryRoot "$([IO.Path]::GetFileName((Split-Path -Parent $manifestPath))).json"
            & $cargoAbout.Source generate `
                --manifest-path $manifestPath `
                --target $target `
                --offline `
                --locked `
                --fail `
                --format json `
                --output-file $reportPath
            if ($LASTEXITCODE -ne 0) {
                throw "cargo-about failed for $manifest."
            }

            $report = Get-Content -LiteralPath $reportPath -Raw | ConvertFrom-Json
            foreach ($license in $report.licenses) {
                if ([string]::IsNullOrWhiteSpace($license.text)) {
                    throw "License text is empty for $($license.id) in $manifest."
                }

                $hash = [Convert]::ToHexString(
                    $sha256.ComputeHash($utf8.GetBytes([string]$license.text))
                )
                $key = "$($license.id)|$hash"
                if (-not $licenses.ContainsKey($key)) {
                    $licenses[$key] = @{
                        Id = [string]$license.id
                        Name = [string]$license.name
                        Text = [string]$license.text
                        Packages = @{}
                    }
                } elseif ($licenses[$key].Text -cne [string]$license.text) {
                    throw "License-text hash collision for $($license.id)."
                }

                foreach ($entry in $license.used_by) {
                    $package = $entry.crate
                    $packageKey = "$($package.name) $($package.version)"
                    $licenses[$key].Packages[$packageKey] = $true
                }
            }
        }
    } finally {
        $sha256.Dispose()
    }

    if ($licenses.Count -eq 0) {
        throw 'cargo-about returned no license texts.'
    }

    $builder = [Text.StringBuilder]::new()
    [void]$builder.AppendLine('# Third-party software notices')
    [void]$builder.AppendLine()
    [void]$builder.AppendLine(
        "These notices cover the Windows x64 MSVC release dependency graphs for Lucis Rover, its helper, and its launcher. The reports are generated from the locked Cargo manifests; build-only entries may also appear."
    )
    [void]$builder.AppendLine(
        'The license texts below are grouped only when both the SPDX identifier and the exact text match. Package attribution and required license terms are retained.'
    )
    [void]$builder.AppendLine()

    $keys = [string[]]@($licenses.Keys)
    [Array]::Sort($keys, [StringComparer]::Ordinal)
    foreach ($key in $keys) {
        $license = $licenses[$key]
        [void]$builder.AppendLine("## $($license.Name)")
        [void]$builder.AppendLine()
        [void]$builder.AppendLine("SPDX identifier: ``$($license.Id)``")
        [void]$builder.AppendLine()
        [void]$builder.AppendLine('Used by:')
        $packages = [string[]]@($license.Packages.Keys)
        [Array]::Sort($packages, [StringComparer]::Ordinal)
        foreach ($package in $packages) {
            [void]$builder.AppendLine("- $package")
        }
        [void]$builder.AppendLine()
        [void]$builder.AppendLine('````text')
        [void]$builder.Append($license.Text)
        if (-not $license.Text.EndsWith("`n", [StringComparison]::Ordinal)) {
            [void]$builder.AppendLine()
        }
        [void]$builder.AppendLine('````')
        [void]$builder.AppendLine()
    }

    $outputPath = Join-Path $root 'THIRD-PARTY-NOTICES.md'
    [IO.File]::WriteAllText($outputPath, $builder.ToString(), $utf8)
    Write-Host "Wrote $($licenses.Count) exact-text license groups to THIRD-PARTY-NOTICES.md."
} finally {
    Remove-Item -LiteralPath $temporaryRoot -Recurse -Force
}
