# Checks the static website before it is deployed: every local link and asset (href/src) must
# resolve to a file in website/, and every #fragment must match an id on the target page.
# External links (http, https, mailto) are not fetched. Runs on Windows and on the Linux Pages runner.
#Requires -Version 7
param([string]$Root = (Join-Path $PSScriptRoot '..' 'website'))
$ErrorActionPreference = 'Stop'

$Root = [IO.Path]::GetFullPath($Root)
# Pages serves the site under /LucisRover/; absolute links in 404.html use that prefix.
$sitePrefix = '/LucisRover/'
$pages = Get-ChildItem -LiteralPath $Root -Recurse -File -Filter *.html
$ids = @{}
foreach ($page in $pages) {
    $html = Get-Content -LiteralPath $page.FullName -Raw
    $ids[$page.FullName] = [Collections.Generic.HashSet[string]]::new(
        [string[]]([regex]::Matches($html, '\sid="([^"]+)"') | ForEach-Object { $_.Groups[1].Value })
    )
}

$problems = [Collections.Generic.List[string]]::new()
$checked = 0
foreach ($page in $pages) {
    $html = Get-Content -LiteralPath $page.FullName -Raw
    $relativePage = [IO.Path]::GetRelativePath($Root, $page.FullName)
    foreach ($match in [regex]::Matches($html, '\s(?:href|src)="([^"]*)"')) {
        $link = [Net.WebUtility]::HtmlDecode($match.Groups[1].Value)
        if ($link -match '^(?:[a-z][a-z0-9+.-]*:|//)') { continue }
        $checked++
        $path, $fragment = $link -split '#', 2
        $path = ($path -split '\?', 2)[0]

        if ($path -eq '') {
            $target = $page.FullName
        } else {
            if ($path.StartsWith($sitePrefix)) {
                $base = $Root; $path = $path.Substring($sitePrefix.Length)
            } elseif ($path.StartsWith('/')) {
                $problems.Add("${relativePage}: '$link' is root-relative; use a relative path or $sitePrefix")
                continue
            } else {
                $base = $page.DirectoryName
            }
            $target = [IO.Path]::GetFullPath((Join-Path $base ([Uri]::UnescapeDataString($path))))
            if (Test-Path -LiteralPath $target -PathType Container) { $target = Join-Path $target 'index.html' }
            if (-not $target.StartsWith($Root, [StringComparison]::OrdinalIgnoreCase)) {
                $problems.Add("${relativePage}: '$link' points outside the website")
                continue
            }
            if (-not (Test-Path -LiteralPath $target -PathType Leaf)) {
                $problems.Add("${relativePage}: '$link' does not exist")
                continue
            }
        }
        if ($fragment -and $ids.ContainsKey($target) -and -not $ids[$target].Contains($fragment)) {
            $problems.Add("${relativePage}: '$link' has no element with id '$fragment'")
        }
    }
}

if ($problems.Count) {
    $problems | ForEach-Object { Write-Host "::error::$_" }
    throw "Website check failed: $($problems.Count) broken link(s)."
}
Write-Host "Website check passed: $checked local links and assets across $($pages.Count) pages."
