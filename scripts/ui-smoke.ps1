# Asserts the actual renderer, resulting scene, listing count and idle/stable captures.
# Runs only against owned fixtures and fresh per-scene configurations.
# Reference comparisons additionally require matching host, DPI, theme and fixture paths.
[CmdletBinding()]
param(
    [ValidateNotNullOrEmpty()]
    [string]$Out = (Join-Path $env:TEMP ("lucis-rover-ui-smoke-" + [Guid]::NewGuid().ToString("N"))),
    [string]$Reference = "",
    [switch]$Release,
    [ValidateSet("glow", "wgpu")]
    [string]$Renderer = "glow",
    [ValidatePattern('^\d+x\d+$')]
    [string]$Viewport = "1200x760",
    [ValidateNotNullOrEmpty()]
    [ValidateSet("main", "main-narrow", "palette", "settings", "about", "about-narrow", "dual", "dual-narrow", "goto", "markdown", "table", "table-raw", "archive", "archive-folder", "archive-restore", "archive-navigation", "archive-reopen", "archive-leave", "archive-workspace", "columns", "cloud", "activity", "reopen", "window", "window-routing", "sidebar-recent", "sidebar-rail", "recycle-bin", "search-files", "restore-defaults", "search-star")]
    [string[]]$Scenes = @("main", "main-narrow", "palette", "settings", "about", "about-narrow", "dual", "dual-narrow", "goto", "markdown", "table", "table-raw", "archive", "archive-folder", "archive-restore", "archive-navigation", "archive-reopen", "archive-leave", "archive-workspace", "columns", "cloud", "activity", "reopen", "window", "window-routing", "sidebar-recent", "sidebar-rail", "recycle-bin", "search-files", "restore-defaults", "search-star"),
    [ValidateRange(1, 600)]
    [int]$TimeoutSeconds = 60,
    [ValidateRange(0, 255)]
    [int]$ChannelTolerance = 0,
    [ValidateRange(0, 100)]
    [double]$MaxChangedPercent = 0.0
)

$ErrorActionPreference = "Stop"
$Renderer = $Renderer.ToLowerInvariant()
$Scenes = @($Scenes | ForEach-Object { $_.ToLowerInvariant() })
if ($Viewport -notmatch '^(?<width>\d+)x(?<height>\d+)$') {
    throw "Invalid viewport '$Viewport'; expected WIDTHxHEIGHT."
}
$viewportWidth = [int]$Matches.width
$viewportHeight = [int]$Matches.height
if ($viewportWidth -lt 640 -or $viewportWidth -gt 7680 -or
    $viewportHeight -lt 400 -or $viewportHeight -gt 4320) {
    throw "Viewport $Viewport is outside supported bounds."
}
$Viewport = "${viewportWidth}x${viewportHeight}"
$exe = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot ("..\target\" + $(if ($Release) { "release" } else { "debug" }) + "\LucisRover.exe")))
if (-not (Test-Path -LiteralPath $exe -PathType Leaf)) { throw "Build the app first: $exe" }
$Out = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Out)
$root = Join-Path $env:TEMP ("lucis-rover-ui-fixture-" + [Guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Path $root | Out-Null
$failures = @()
try {
    $fixture = Join-Path $root "fixture"
    New-Item -ItemType Directory -Path $fixture | Out-Null
    New-Item -ItemType Directory -Path (Join-Path $fixture "sub") | Out-Null
    Set-Content -NoNewline -LiteralPath (Join-Path $fixture "left.txt") -Value "hello from the smoke fixture`n"
    Set-Content -NoNewline -LiteralPath (Join-Path $fixture "right.rs") -Value 'fn main() {}'
    $fixed = [datetime]::new(2026, 1, 2, 3, 4, 0)
    Get-ChildItem -LiteralPath $fixture | ForEach-Object { $_.LastWriteTime = $fixed }
    $markdownFixture = Join-Path $root "documents"
    New-Item -ItemType Directory -Path $markdownFixture | Out-Null
    @'
# Markdown preview

This is **formatted** and ~~crossed out~~.

- [x] Opened in Quick Look

| Name | Status |
|---|---|
| Markdown | Ready |

![Remote example](https://example.invalid/fixture.png)
'@ | Set-Content -LiteralPath (Join-Path $markdownFixture "readme.md")
    (Get-Item -LiteralPath (Join-Path $markdownFixture "readme.md")).LastWriteTime = $fixed
    $tableFixture = Join-Path $root "tables"
    New-Item -ItemType Directory -Path $tableFixture | Out-Null
    $rows = @("name,city,note") + (1..45 | ForEach-Object { "Item $_,City $($_ % 7),""Line one$([char]10)line two""" })
    [IO.File]::WriteAllText((Join-Path $tableFixture "data.csv"), ($rows -join "`r`n") + "`r`n")
    (Get-Item -LiteralPath (Join-Path $tableFixture "data.csv")).LastWriteTime = $fixed
    $archiveHost = Join-Path $root "archives"
    New-Item -ItemType Directory -Path $archiveHost | Out-Null
    $archivePath = Join-Path $archiveHost "sample.zip"
    $zip = [IO.Compression.ZipFile]::Open($archivePath, [IO.Compression.ZipArchiveMode]::Create)
    try {
        foreach ($name in @("docs/nested.txt", "empty/", "readme.txt")) {
            $entry = $zip.CreateEntry($name)
            if (-not $name.EndsWith("/")) {
                $writer = [IO.StreamWriter]::new($entry.Open())
                try { $writer.Write("Owned archive fixture: $name") }
                finally { $writer.Dispose() }
            }
        }
    } finally { $zip.Dispose() }
    $archiveHash = (Get-FileHash -LiteralPath $archivePath -Algorithm SHA256).Hash
    New-Item -ItemType Directory -Force -Path $Out | Out-Null
    Add-Type -AssemblyName System.Drawing

    $scripts = @{
        main = ""
        "main-narrow" = ""
        palette = "ctrl+shift+p|text:settings"
        settings = "ctrl+comma"
        about = "ctrl+comma"
        "about-narrow" = "ctrl+comma"
        dual = "ctrl+backslash|ctrl+l|text:$fixture|enter"
        "dual-narrow" = "ctrl+backslash|ctrl+l|text:$fixture|enter"
        goto = "ctrl+p|text:sub"
        markdown = "home|space"
        table = "home|space"
        "table-raw" = "home|space|click:129,159"
        archive = "home|ctrl+shift+p|text:Browse archive in tab|enter"
        "archive-folder" = "home|ctrl+shift+p|text:Browse archive in tab|enter|enter"
        "archive-restore" = ""
        "archive-navigation" = "home|ctrl+shift+p|text:Browse archive in tab|enter|enter|alt+left|alt+right"
        "archive-reopen" = "home|ctrl+shift+p|text:Browse archive in tab|enter|enter|ctrl+w|ctrl+shift+t"
        "archive-leave" = "home|ctrl+shift+p|text:Browse archive in tab|enter|alt+up"
        "archive-workspace" = "alt+shift+1"
        columns = ""
        cloud = "ctrl+shift+p|text:Add cloud connection|enter|click:373,342"
        activity = "ctrl+shift+p|text:Show activity|enter"
        reopen = "ctrl+comma|text:Opening Lucis Rover again"
        window = "ctrl+n"
        # Settings opened from the second window must draw there, not in the main one.
        "window-routing" = "ctrl+n|window|ctrl+comma"
        # Hovering the RECENT heading shows its clear button.
        "sidebar-recent" = "move:100,471"
        # The shortcut collapses the sidebar to its rail of icons.
        "sidebar-rail" = "ctrl+shift+b"
        # Opens the page only (it starts there). Never press keys that restore, delete or
        # empty: this is the user's real Recycle Bin, listed read-only.
        "recycle-bin" = ""
        # Search in files shows its one text hit as a results page in the file list.
        "search-files" = "ctrl+shift+f|tab|text:hello|enter"
        # Opens the Restore defaults confirmation only; never confirms it.
        "restore-defaults" = "ctrl+comma|click:208,641|move:500,300"
        # A search in the box shows the save star; hovers it, never saves.
        "search-star" = "ctrl+f|text:*|enter|move:853,72"
    }
    foreach ($scene in $Scenes) {
        $isArchive = $scene.StartsWith("archive")
        $startFolder = if ($scene -eq "recycle-bin") { "::{645FF040-5081-101B-9F08-00AA002F954E}" } elseif ($isArchive) { $archiveHost } elseif ($scene -eq "markdown") { $markdownFixture } elseif ($scene -like "table*") { $tableFixture } else { $fixture }
        $expectedScene = if ($scene -like "about*") { "about" } elseif ($scene -in "reopen", "window-routing", "restore-defaults") { "settings" } elseif ($scene -eq "archive-leave") { "main" } elseif ($scene -eq "table-raw") { "table" } elseif ($scene -eq "dual-narrow") { "dual" } elseif ($scene -in "main-narrow", "columns", "cloud", "activity", "window", "sidebar-recent", "sidebar-rail", "recycle-bin", "search-files") { "main" } elseif ($isArchive) { "archive" } else { $scene }
        $expectedScene = if ($scene -like "about*") { "about" } elseif ($scene -in "reopen", "window-routing", "restore-defaults") { "settings" } elseif ($scene -eq "archive-leave") { "main" } elseif ($scene -eq "table-raw") { "table" } elseif ($scene -eq "dual-narrow") { "dual" } elseif ($scene -in "main-narrow", "columns", "cloud", "activity", "window", "sidebar-recent", "sidebar-rail", "recycle-bin", "search-files", "search-star") { "main" } elseif ($isArchive) { "archive" } else { $scene }
        $expectedViewport = if ($scene -in "about-narrow", "dual-narrow", "main-narrow") { "640x400" } else { $Viewport }
        $expectedMember = if ($scene -eq "archive") { "" } else { "docs" }
        $config = Join-Path $root "config-$scene"
        New-Item -ItemType Directory -Path $config | Out-Null
        $settings = @{
            git_status = $false
            content_index = $false
            remember_views = $false
            index_enabled = $false
            default_view = "Details"
            index_admin = $false
            everything_ipc = $false
            windows_search = $false
            folder_sizes = $false
        }
        if ($scene -eq "columns") {
            # Chosen Details columns, including ones read in the background.
            $settings.detail_columns = @(
                @{ column = "Modified"; width = 150 },
                @{ column = "Created"; width = 150 },
                @{ column = "Attributes"; width = 80 },
                @{ column = "Extension"; width = 80 },
                @{ column = "Owner"; width = 120 },
                @{ column = "Size"; width = 90 }
            )
        }
        $settings | ConvertTo-Json -Depth 4 | Set-Content -LiteralPath (Join-Path $config "settings.json")
        $session = @{
            version = 1
            sides = @(
                @{ tabs = @($startFolder); active = 0 },
                @{ tabs = @($fixture); active = 0 }
            )
        }
        if ($scene -eq "sidebar-recent") {
            $session.recent = @($markdownFixture, $tableFixture)
        }
        if ($scene -eq "archive-restore") {
            $session.sides[0].archives = @(@{ container = $archivePath; member = "docs" })
        }
        if ($scene -eq "archive-workspace") {
            @{
                version = 1
                list = @(@{
                    name = "Owned archive workspace"
                    layout = @{
                        sides = @(@{
                            tabs = @(@{ path = $archiveHost; archive = @{ container = $archivePath; member = "docs" } })
                            active = 0
                        })
                    }
                })
            } | ConvertTo-Json -Depth 10 | Set-Content -LiteralPath (Join-Path $config "workspaces.json")
        }
        $session | ConvertTo-Json -Depth 8 | Set-Content -LiteralPath (Join-Path $config "session.json")
        $bmp = Join-Path $Out "$scene.bmp"
        $png = Join-Path $Out "$scene.png"
        $report = Join-Path $Out "$scene.report.txt"
        foreach ($path in @($bmp, $png, $report)) {
            if (Test-Path -LiteralPath $path) { Remove-Item -LiteralPath $path }
        }

        # Child-only environment overrides preserve the invoking shell's configuration.
        $start = [Diagnostics.ProcessStartInfo]::new($exe)
        $start.UseShellExecute = $false
        $start.WorkingDirectory = $fixture
        $start.Arguments = if ($isArchive) { "" } else { "`"$startFolder`"" }
        $start.Environment["LUCIS_ROVER_CONFIG_DIR"] = $config
        $start.Environment["LUCIS_ROVER_RENDERER"] = $Renderer
        $start.Environment["LUCIS_ROVER_SNAPSHOT"] = $bmp
        $start.Environment["LUCIS_ROVER_SNAPSHOT_DELAY"] = "3000"
        $start.Environment["LUCIS_ROVER_TEST_KEYS"] = $scripts[$scene]
        $start.Environment["LUCIS_ROVER_TEST_SCENE"] = $expectedScene
        $start.Environment["LUCIS_ROVER_TEST_VIEWPORT"] = $expectedViewport
        $expectedEntries = if ($scene -eq "recycle-bin") { 0 } elseif ($scene -eq "search-files") { 1 } elseif ($scene -like "dual*") { 6 } elseif ($scene -eq "markdown" -or $scene -like "table*" -or ($isArchive -and $scene -ne "archive")) { 1 } else { 3 }
        $start.Environment["LUCIS_ROVER_TEST_ENTRIES"] = "$expectedEntries"
        $p = [Diagnostics.Process]::Start($start)
        $problems = @()
        try {
            if (-not $p.WaitForExit($TimeoutSeconds * 1000)) {
                $problems += "timed out"
            } elseif ($p.ExitCode -ne 0) {
                $problems += "exit code $($p.ExitCode)"
            }
        }
        finally {
            if (-not $p.HasExited) {
                Stop-Process -Id $p.Id
                $p.WaitForExit()
            }
            $p.Dispose()
        }
        if (-not (Test-Path -LiteralPath $report)) {
            $problems += "no harness report"
        } else {
            $fields = @{}
            foreach ($line in Get-Content -LiteralPath $report) {
                $k, $v = $line -split "=", 2
                $fields[$k] = $v
            }
            if ($fields.error) { $problems += "harness error: $($fields.error)" }
            if ($fields.steps -notmatch '^\d+$' -or $fields.injected -ne $fields.steps) {
                $problems += "missing or incomplete scripted steps"
            }
            if ($fields.renderer -ne $Renderer) { $problems += "expected renderer $Renderer, observed $($fields.renderer)" }
            if ($fields.scene -ne $expectedScene) { $problems += "expected scene $expectedScene, observed $($fields.scene)" }
            $expectedDialogs = if ($scene -eq "window-routing") { "window" } elseif ($scene -in "settings", "reopen") { "main" } else { $null }
            if ($expectedDialogs -and $fields.dialogs -ne $expectedDialogs) { $problems += "expected dialogs in the $expectedDialogs window, observed $($fields.dialogs)" }
            if ($fields.viewport -ne $expectedViewport) { $problems += "expected viewport $expectedViewport, observed $($fields.viewport)" }
            if ($fields.entries -ne "$expectedEntries") { $problems += "expected $expectedEntries entries, observed $($fields.entries)" }
            if ($fields.idle -ne "true") { $problems += "listing or icon work never finished" }
            if ($fields.stable -ne "true") { $problems += "frames never settled after $($fields.attempts) captures" }
        }
        if ($isArchive) {
            $savedPath = Join-Path $config "session.json"
            Copy-Item -LiteralPath $savedPath -Destination (Join-Path $Out "$scene.session.json")
            $saved = Get-Content -LiteralPath $savedPath -Raw | ConvertFrom-Json
            $active = $saved.sides[0].active
            $location = if ($saved.sides[0].archives) { $saved.sides[0].archives[$active] } else { $null }
            if ($scene -eq "archive-leave") {
                if ($location -or $saved.sides[0].tabs[$active] -cne $archiveHost) {
                    $problems += "Up did not leave the archive for its containing filesystem folder"
                }
            } elseif ($location.container -cne $archivePath -or $location.member -cne $expectedMember) {
                $problems += "archive location was not preserved in the active tab (observed $($location | ConvertTo-Json -Compress))"
            }
            if ((Get-FileHash -LiteralPath $archivePath -Algorithm SHA256).Hash -ne $archiveHash) {
                $problems += "archive bytes changed"
            }
            if (@(Get-ChildItem -LiteralPath $archiveHost -Force).Count -ne 1) {
                $problems += "browsing created unexpected output beside the archive"
            }
        }
        if (Test-Path -LiteralPath $bmp) {
            $b = [Drawing.Bitmap]::new($bmp)
            try { $b.Save($png, [Drawing.Imaging.ImageFormat]::Png) }
            finally { $b.Dispose() }
            Remove-Item -LiteralPath $bmp
        } else {
            $problems += "no image"
        }
        if (-not $problems -and $Reference) {
            $expected = Join-Path $Reference "$scene.png"
            if (Test-Path -LiteralPath $expected) {
                & (Join-Path $PSScriptRoot "screenshot-diff.ps1") -Expected $expected -Actual $png `
                    -ChannelTolerance $ChannelTolerance -MaxChangedPercent $MaxChangedPercent
                if ($LASTEXITCODE -ne 0) { $problems += "differs from reference" }
            } else {
                $problems += "missing reference $expected"
            }
        }
        if ($problems) { $failures += "${scene}: " + ($problems -join "; ") }
        else { Write-Output "${scene}: ok (renderer=$Renderer entries=$expectedEntries shot=$png)" }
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
