# Sets the app version in crates\lucis-rover\Cargo.toml and its Cargo.lock entry.
#
#   scripts\set-version.ps1 -Version 0.1.2          # release/hotfix branch bump
#   scripts\set-version.ps1 -Version 0.1.2-rc.1     # pre-release build (CI, not committed)
#
# Only the lucis-rover crate carries the product version; other workspace crates stay as they are.
[CmdletBinding()]
param(
    [Parameter(Mandatory)]
    [ValidatePattern('^\d+\.\d+\.\d+(-rc\.\d+)?$')]
    [string]$Version
)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$utf8 = [Text.UTF8Encoding]::new($false)

$toml = Join-Path $root 'crates/lucis-rover/Cargo.toml'
$text = [IO.File]::ReadAllText($toml)
$m = [regex]::Matches($text, '(?m)^version = "[^"]+"')
if ($m.Count -lt 1) { throw "No version line in $toml" }
$text = $text.Substring(0, $m[0].Index) + "version = `"$Version`"" + $text.Substring($m[0].Index + $m[0].Length)
[IO.File]::WriteAllText($toml, $text, $utf8)

$lock = Join-Path $root 'Cargo.lock'
$text = [IO.File]::ReadAllText($lock)
$pattern = '(?m)^(name = "lucis-rover"\r?\nversion = ")[^"]+(")'
if ([regex]::Matches($text, $pattern).Count -ne 1) {
    throw 'Cargo.lock must contain exactly one lucis-rover package entry.'
}
$text = [regex]::Replace($text, $pattern, "`${1}$Version`${2}")
[IO.File]::WriteAllText($lock, $text, $utf8)
Write-Output "Version set to $Version"
