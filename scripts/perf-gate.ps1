# Coarse performance regression gate: builds an owned fixture of empty files, runs the index
# benchmark (walk, cache write/read, query + sort) and fails when a stage exceeds its budget.
# Budgets are deliberately ~10-25x the local baselines in docs/PERF.md, so only order-of-
# magnitude regressions fail on slower CI machines; they are not performance guarantees.
param(
    [int]$Files = 100000,
    [double]$WalkMs = 5000,
    [double]$CacheWriteMs = 1500,
    [double]$CacheReadMs = 1500,
    [double]$QueryMs = 2000,
    [switch]$Release
)

$ErrorActionPreference = "Stop"
$manifest = Join-Path $PSScriptRoot "..\Cargo.toml"
$root = Join-Path $env:TEMP "lucis-rover-perf-fixture"
$marker = Join-Path $root ".lucis-perf-owned"
if (Test-Path -LiteralPath $root) {
    if (-not (Test-Path -LiteralPath $marker)) { throw "$root exists and is not an owned perf fixture" }
    Remove-Item -LiteralPath $root -Recurse -Force
}
$fixture = Join-Path $root "files"
New-Item -ItemType Directory -Force $fixture | Out-Null
[IO.File]::WriteAllText($marker, "")
for ($i = 0; $i -lt $Files; $i++) {
    [IO.File]::Create((Join-Path $fixture ("file-{0:D6}.txt" -f $i))).Dispose()
}

function Get-Ms([string]$text) {
    $m = [regex]::Match($text, "([\d.]+)(ns|µs|us|ms|s)\b")
    if (-not $m.Success) { throw "No duration in: $text" }
    $v = [double]$m.Groups[1].Value
    switch ($m.Groups[2].Value) { "ns" { $v / 1e6 } { $_ -in "µs", "us" } { $v / 1e3 } "ms" { $v } "s" { $v * 1e3 } }
}

try {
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
    Remove-Item -LiteralPath $root -Recurse -Force -ErrorAction SilentlyContinue
}
if ($failures) {
    $failures | ForEach-Object { Write-Output "FAIL $_" }
    exit 1
}
exit 0
