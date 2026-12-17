# Coarse performance regression gate: builds an owned fixture of empty files, runs the index
# benchmark (walk, cache write/read, query + sort) and fails when a stage exceeds its budget.
# Budgets are deliberately ~10-25x the local baselines in docs/PERF.md, so only order-of-
# magnitude regressions fail on slower CI machines; they are not performance guarantees.
[CmdletBinding()]
param(
    [ValidateRange(1, 1000000)]
    [int]$Files = 100000,
    [ValidateRange(0, 3600000)]
    [double]$WalkMs = 5000,
    [ValidateRange(0, 3600000)]
    [double]$CacheWriteMs = 1500,
    [ValidateRange(0, 3600000)]
    [double]$CacheReadMs = 1500,
    [ValidateRange(0, 3600000)]
    [double]$QueryMs = 2000,
    [switch]$Release
)

$ErrorActionPreference = "Stop"
$manifest = Join-Path $PSScriptRoot "..\Cargo.toml"
$root = Join-Path $env:TEMP ("lucis-rover-perf-fixture-" + [Guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Path $root | Out-Null
$fixture = Join-Path $root "files"

function Get-Ms([string]$text) {
    $m = [regex]::Match($text, "([\d.]+)(ns|µs|us|ms|s)\b")
    if (-not $m.Success) { throw "No duration in: $text" }
    $v = [double]::Parse($m.Groups[1].Value, [Globalization.CultureInfo]::InvariantCulture)
    switch ($m.Groups[2].Value) { "ns" { $v / 1e6 } { $_ -in "µs", "us" } { $v / 1e3 } "ms" { $v } "s" { $v * 1e3 } }
}

try {
    New-Item -ItemType Directory -Path $fixture | Out-Null
    Add-Type -TypeDefinition @'
using System.IO;
using System.Threading.Tasks;

public static class PerfFixture {
    public static void Create(string root, int files) {
        Parallel.For(0, files, i => {
            using (var file = File.Create(Path.Combine(root, string.Format("file-{0:D6}.txt", i)))) { }
        });
    }
}
'@
    [PerfFixture]::Create($fixture, $Files)
    $cargo = @("run", "--quiet", "--manifest-path", $manifest, "-p", "lucis-rover-index", "--example", "bench")
    if ($Release) { $cargo += "--release" }
    $output = & cargo @cargo -- "$fixture\" "ext:txt" 2>&1 | ForEach-Object { "$_" }
    if ($LASTEXITCODE -ne 0) { $output; throw "Benchmark failed (exit $LASTEXITCODE)" }
    $output | ForEach-Object { Write-Output $_ }

    $failures = @()
    $indexed = $output | Where-Object { $_ -match "^indexed (\d+) items in (.+)$" } | Select-Object -First 1
    if (-not $indexed) { throw "No index result" }
    $count = [int]([regex]::Match($indexed, "^indexed (\d+)").Groups[1].Value)
    if ($count -ne $Files + 1) { $failures += "indexed $count items, expected $($Files + 1)" }
    $checks = @(
        @{ Name = "walk"; Line = $indexed; Budget = $WalkMs },
        @{ Name = "cache write"; Line = ($output | Where-Object { $_ -like "saved cache*" }); Budget = $CacheWriteMs },
        @{ Name = "cache read"; Line = ($output | Where-Object { $_ -like "loaded cache*" }); Budget = $CacheReadMs }
    )
    $query = $output | Where-Object { $_ -like '"ext:txt"*' } | Select-Object -First 1
    if (-not $query) { throw "No query result" }
    $checks += @{ Name = "query + sort"; Line = ($query -split "\+sort")[1]; Budget = $QueryMs }
    if ($query -notmatch ": $Files results") { $failures += "query returned the wrong count: $query" }
    foreach ($c in $checks) {
        $ms = Get-Ms ($c.Line -split " in ")[-1]
        Write-Output ("{0}: {1:N1} ms (budget {2} ms)" -f $c.Name, $ms, $c.Budget)
        if ($ms -gt $c.Budget) { $failures += "$($c.Name) took $([math]::Round($ms)) ms" }
    }
}
finally {
    Remove-Item -LiteralPath $root -Recurse -Force
}
if ($failures) {
    $failures | ForEach-Object { Write-Output "FAIL $_" }
    exit 1
}
exit 0
