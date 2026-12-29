<#
.SYNOPSIS
Writes the WinGet manifests for a published release into dist\winget\<version>.

.DESCRIPTION
Fills the templates in packaging\winget with the version, the release date and the installer's
SHA-256 from that release's SHA256SUMS.txt (downloaded with gh). Nothing is submitted: see
docs\WINGET.md for publishing. Runs `winget validate` when WinGet is installed.

.EXAMPLE
./scripts/winget-manifest.ps1 -Version 0.1.3
#>
param(
    [Parameter(Mandatory)][ValidatePattern('^\d+\.\d+\.\d+$')][string]$Version,
    [string]$Repository = 'Saiful-Islam-Sakib/LucisRover'
)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
$tag = "v$Version"
$setup = "LucisRover-$Version-setup.exe"

$release = gh release view $tag --repo $Repository --json publishedAt,isPrerelease | ConvertFrom-Json
if ($release.isPrerelease) { throw "$tag is a pre-release; WinGet gets final releases only." }
$work = Join-Path ([IO.Path]::GetTempPath()) "lucis-winget-$([guid]::NewGuid())"
New-Item -ItemType Directory $work | Out-Null
try {
    gh release download $tag --repo $Repository --pattern SHA256SUMS.txt --dir $work
    $line = Get-Content (Join-Path $work 'SHA256SUMS.txt') | Where-Object { $_ -match "^([0-9a-fA-F]{64})\s+\*?$([regex]::Escape($setup))$" } | Select-Object -First 1
    if (-not $line) { throw "SHA256SUMS.txt in $tag has no entry for $setup." }
    $sha = $Matches[1].ToUpperInvariant()
} finally { Remove-Item -Recurse -Force $work }

$out = Join-Path $root "dist\winget\$Version"
New-Item -ItemType Directory -Force $out | Out-Null
$date = ([datetime]$release.publishedAt).ToString('yyyy-MM-dd')
foreach ($template in Get-ChildItem (Join-Path $root 'packaging\winget') -Filter *.yaml) {
    $text = (Get-Content $template.FullName -Raw) -replace '(?m)^# Template:.*\r?\n', ''
    $text = $text.Replace('{{VERSION}}', $Version).Replace('{{SHA256}}', $sha).Replace('{{RELEASE_DATE}}', $date)
    if ($text -match '\{\{') { throw "$($template.Name) still has a placeholder." }
    [IO.File]::WriteAllText((Join-Path $out $template.Name), $text, (New-Object Text.UTF8Encoding $false))
}
if (Get-Command winget -ErrorAction SilentlyContinue) { winget validate --manifest $out }
"Wrote $out"
