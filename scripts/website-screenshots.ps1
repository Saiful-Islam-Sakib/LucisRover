# Captures website screenshots from the real app using a generic, owned sample folder.
#   scripts\website-screenshots.ps1 [-Scenes main,dual] [-Out website\assets\screenshots]
#                                   [-DebugBuild] [-Renderer wgpu|glow]
# The website images are 1800x1140: run it on a display at 150% scaling.
# Each scene uses a fresh configuration; no personal folders are shown. The sample is
# exposed on a temporary SUBST drive letter (R-W) that is removed afterwards.
[CmdletBinding()]
param(
    [string[]]$Scenes,
    [string]$Out = (Join-Path $PSScriptRoot '..\website\assets\screenshots'),
    [switch]$DebugBuild,
    [ValidateSet('glow', 'wgpu')][string]$Renderer = 'wgpu'
)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing
Add-Type -AssemblyName System.IO.Compression
Add-Type -AssemblyName System.IO.Compression.FileSystem
Add-Type -AssemblyName System.Windows.Forms
$exe = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot ("..\target\" + $(if ($DebugBuild) { 'debug' } else { 'release' }) + '\LucisRover.exe')))
if (-not (Test-Path -LiteralPath $exe)) { throw "Build the app first: $exe" }
$Out = [IO.Path]::GetFullPath($Out)
New-Item -ItemType Directory -Force -Path $Out | Out-Null
# Keep the sample under the repository so captured paths contain no user-profile name.
$base = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot ('..\target\website-' + [Guid]::NewGuid().ToString('N').Substring(0, 8))))
New-Item -ItemType Directory -Force -Path (Join-Path $base 'drive') | Out-Null
# A temporary drive letter keeps unrelated folders on this PC out of the navigation tree.
$letter = [char[]]([int][char]'R'..[int][char]'W') | Where-Object { -not (Test-Path "$($_):\") } | Select-Object -First 1
if (-not $letter) { throw 'No free temporary drive letter (R-W) is available.' }
$drive = "$($letter):"
subst $drive (Join-Path $base 'drive')
if ($LASTEXITCODE) { throw "Could not create temporary drive $drive." }
$root = "$drive\Demo"
# Park the pointer so hover tooltips do not appear in captures.
$screen = [Windows.Forms.Screen]::PrimaryScreen.Bounds
[Windows.Forms.Cursor]::Position = [Drawing.Point]::new($screen.Right - 1, $screen.Bottom - 1)

function Write-Text([string]$Path, [string]$Text) {
    New-Item -ItemType Directory -Force -Path (Split-Path -Parent $Path) | Out-Null
    [IO.File]::WriteAllText($Path, $Text)
}

function Write-Picture([string]$Path, [string]$Color, [int]$Seed) {
    New-Item -ItemType Directory -Force -Path (Split-Path -Parent $Path) | Out-Null
    $bmp = [Drawing.Bitmap]::new(640, 400)
    $g = [Drawing.Graphics]::FromImage($bmp)
    try {
        $c = [Drawing.ColorTranslator]::FromHtml($Color)
        $brush = [Drawing.Drawing2D.LinearGradientBrush]::new([Drawing.Point]::new(0, 0), [Drawing.Point]::new(640, 400), $c, [Drawing.Color]::FromArgb(20, 24, 33))
        $g.FillRectangle($brush, 0, 0, 640, 400)
        $brush.Dispose()
        $hill = [Drawing.SolidBrush]::new([Drawing.Color]::FromArgb(70, 0, 0, 0))
        $g.FillEllipse($hill, -120 + $Seed * 20, 260, 560, 300)
        $g.FillEllipse($hill, 260 - $Seed * 10, 290, 620, 260)
        $hill.Dispose()
        $sun = [Drawing.SolidBrush]::new([Drawing.Color]::FromArgb(110, 255, 255, 255))
        $g.FillEllipse($sun, 380 - $Seed * 15, 60, 150, 150)
        $sun.Dispose()
    } finally { $g.Dispose() }
    $bmp.Save($Path, [Drawing.Imaging.ImageFormat]::Png)
    $bmp.Dispose()
}

try {
    $projects = Join-Path $root 'Projects'
    $photos = Join-Path $root 'Photos'
    $backup = Join-Path $root 'Backups\Projects (October)'
    foreach ($f in @('Design', 'Documents', 'Music', 'Source', 'Videos')) {
        New-Item -ItemType Directory -Force -Path (Join-Path $projects $f) | Out-Null
    }
    $readme = "# Atlas`n`nA sample project used for Lucis Rover screenshots.`n`n## Highlights`n`n- Tabs and dual panes`n- Quick Look previews`n- Safe, undoable operations`n- Fast search across folders`n"
    $notes = "Meeting notes - November`n`n- Review the release checklist`n- Update the website screenshots`n- Plan the next sprint`n- Share the budget summary`n"
    $mainRs = "use std::fs;`n`n/// Prints every entry in a folder.`nfn main() -> std::io::Result<()> {`n    let greeting = `"Hello from Lucis Rover`";`n    println!(`"{greeting}`");`n    for entry in fs::read_dir(`".`")? {`n        println!(`"{}`", entry?.path().display());`n    }`n    Ok(())`n}`n"
    $text = @{
        'README.md' = $readme
        'notes.txt' = $notes
        'budget.csv' = "Month,Planned,Actual`nJanuary,1200,1140`nFebruary,1250,1310`nMarch,1300,1275`nApril,1320,1298`n"
        'main.rs' = $mainRs
        'config.json' = "{`n  `"theme`": `"dark`",`n  `"tabs`": 3,`n  `"preview`": true`n}`n"
        'Source\lib.rs' = "pub fn add(a: i32, b: i32) -> i32 {`n    a + b`n}`n"
        'Source\app.rs' = "mod lib;`n`nfn run() {}`n"
        'Documents\plan.txt' = "Quarterly plan`n`n1. Ship the installer`n2. Publish the website`n"
        'Documents\report-q3.txt' = "Q3 report`n" + ('Revenue grew steadily across all regions. ' * 60)
        'Documents\report-q4.txt' = "Q4 report`n" + ('Customer satisfaction remained high this quarter. ' * 80)
        'Music\playlist.m3u' = "#EXTM3U`ntrack-01.mp3`ntrack-02.mp3`n"
        'Videos\storyboard.txt' = "Scene 1: opening shot`n" * 40
    }
    foreach ($k in $text.Keys) { Write-Text (Join-Path $projects $k) $text[$k] }
    # A slightly older copy of the project for folder/file comparison.
    $older = @{
        'README.md' = "# Atlas`n`nA sample project used for Lucis Rover screenshots.`n`n## Highlights`n`n- Tabs and dual panes`n- Safe operations`n"
        'notes.txt' = "Meeting notes - October`n`n- Review the release checklist`n- Draft the website`n- Share the budget summary`n"
        'budget.csv' = $text['budget.csv']
        'main.rs' = $mainRs
        'Source\lib.rs' = $text['Source\lib.rs']
        'Documents\plan.txt' = "Quarterly plan`n`n1. Ship the installer`n"
        'old-draft.txt' = "Draft that was removed later.`n"
    }
    foreach ($k in $older.Keys) { Write-Text (Join-Path $backup $k) $older[$k] }

    $colors = @('#4F8EF7', '#F2994A', '#27AE60', '#9B51E0', '#EB5757', '#2D9CDB', '#F2C94C', '#56CCF2')
    for ($i = 0; $i -lt $colors.Count; $i++) {
        Write-Picture (Join-Path $photos ("IMG_20{0:D2}.png" -f ($i + 1))) $colors[$i] $i
    }
    Copy-Item (Join-Path $photos 'IMG_2001.png') (Join-Path $projects 'cover.png')
    Copy-Item (Join-Path $photos 'IMG_2001.png') (Join-Path $projects 'Design\mockup-01.png')
    Copy-Item (Join-Path $photos 'IMG_2002.png') (Join-Path $projects 'Design\mockup-02.png')
    # Exact copies for the duplicate finder.
    $dupes = Join-Path $root 'Photos\Imported'
    New-Item -ItemType Directory -Force -Path $dupes | Out-Null
    Copy-Item (Join-Path $photos 'IMG_2001.png') (Join-Path $dupes 'IMG_2001 (1).png')
    Copy-Item (Join-Path $photos 'IMG_2003.png') (Join-Path $dupes 'IMG_2003 copy.png')
    Copy-Item (Join-Path $photos 'IMG_2005.png') (Join-Path $dupes 'holiday.png')

    $zip = [IO.Compression.ZipFile]::Open((Join-Path $projects 'release-assets.zip'), [IO.Compression.ZipArchiveMode]::Create)
    try {
        foreach ($n in @('docs/guide.md', 'docs/changelog.md', 'images/logo.png', 'images/banner.png', 'readme.txt', 'LICENSE')) {
            $w = [IO.StreamWriter]::new($zip.CreateEntry($n).Open()); try { $w.Write("Sample archive member $n`n" * 20) } finally { $w.Dispose() }
        }
    } finally { $zip.Dispose() }
    $fixed = [datetime]::new(2026, 11, 20, 10, 30, 0)
    $earlier = [datetime]::new(2026, 10, 14, 16, 5, 0)
    Get-ChildItem -LiteralPath $projects, $photos -Recurse | ForEach-Object { $_.LastWriteTime = $fixed }
    Get-ChildItem -LiteralPath $backup -Recurse | ForEach-Object { $_.LastWriteTime = $earlier }
    (Get-Item -LiteralPath (Join-Path $backup 'budget.csv')).LastWriteTime = $fixed
    (Get-Item -LiteralPath (Join-Path $backup 'main.rs')).LastWriteTime = $fixed
    (Get-Item -LiteralPath (Join-Path $backup 'Source\lib.rs')).LastWriteTime = $fixed

    # Settings dialog navigation, in logical points at the 1200x760 window.
    $settingsNav = @{ files = '320,261'; views = '320,301'; behavior = '320,341'; shortcuts = '320,381'
                      search = '320,421'; plugins = '320,501'; components = '320,541'; updates = '320,581' }
    # Files in Projects listed in name order after the five folders.
    $file = @{ budget = 6; config = 7; cover = 8; main = 9; notes = 10; readme = 11; zip = 12 }
    function Select-Item([int]$Index) { (@('down') * $Index) -join '|' }
    function Palette([string]$Command) { "ctrl+shift+p|text:$Command|enter" }

    $all = [ordered]@{
        'main'       = @{ keys = (Select-Item $file.readme) + '|alt+shift+p' }
        'dual'       = @{ right = $backup; keys = 'ctrl+backslash' }
        'icons'      = @{ left = $photos; view = 'LargeIcons' }
        'columns'    = @{ view = 'Columns'; keys = 'down|down|down|down|right' }
        'palette'    = @{ keys = 'ctrl+shift+p' }
        'settings'   = @{ keys = 'ctrl+comma' }
        'light'      = @{ keys = (Select-Item $file.main) + '|alt+shift+p'; settings = @{ theme = 'Light' } }
        'contrast'   = @{ settings = @{ theme = 'Dark'; palette = 'HighContrast' } }
        'archive'    = @{ keys = (Select-Item $file.zip) + '|' + (Palette 'Browse archive in tab') }
        'quicklook'  = @{ keys = (Select-Item $file.main) + '|space' }
        'search'     = @{ keys = 'ctrl+shift+f|text:budget|enter' }
        'duplicates' = @{ left = $photos; keys = Palette 'Find duplicate files' }
        'diskusage'  = @{ keys = Palette 'Disk usage' }
        'sunburst'   = @{ keys = (Palette 'Disk usage') + '|move:1144,154|click:1144,154'; delay = 4500 }
        'compare'    = @{ right = $backup; keys = 'ctrl+backslash|' + (Palette 'Compare split panes') }
        'checksums'  = @{ keys = (Select-Item $file.readme) + '|' + (Palette 'Checksums') }
        'rename'     = @{ left = $photos; keys = 'down|ctrl+a|ctrl+shift+F2|text:IMG_20|tab|text:Trip-' }
        'properties' = @{ keys = (Select-Item $file.main) + '|alt+enter' }
        'conflict'   = @{ right = $backup; keys = 'ctrl+backslash|' + (Select-Item $file.readme) + '|' + (Palette 'Copy to the other pane') }
        # Shows the permanent-delete confirmation only (Shift+Delete never uses the Recycle Bin);
        # the snapshot exits before it is confirmed, and the fixture guard verifies nothing changed.
        'delete'     = @{ keys = (Select-Item $file.notes) + '|shift+delete' }
        # A PowerShell profile's banner and prompt can show user and PC names: replace the prompt
        # and clear the screen before listing.
        'terminal'   = @{ keys = 'ctrl+backtick|' + ((@('move:5,5') * 40) -join '|') + '|text:function prompt { ''PS '' + $PWD.Path + ''> '' }; Clear-Host|enter|' + ((@('move:5,5') * 3) -join '|') + '|text:Get-ChildItem -Name|enter'; delay = 5000 }
        'storage'    = @{ keys = Palette 'Open storage dashboard'; cropHeight = 1050 }
        'cloud'      = @{ keys = Palette 'Add cloud connection' }
        'mapdrive'   = @{ keys = Palette 'Map network drive' }
        'shortcuts'  = @{ keys = "ctrl+comma|click:$($settingsNav.shortcuts)" }
        'plugins'    = @{ keys = "ctrl+comma|click:$($settingsNav.plugins)|move:790,244|click:790,244"; delay = 5000 }
        'components' = @{ keys = "ctrl+comma|click:$($settingsNav.components)" }
        'updates'    = @{ keys = "ctrl+comma|click:$($settingsNav.updates)" }
    }
    # Scenes must only display state. Any change to the disposable fixture or the user's Recycle
    # Bin stops the run, so a scene can never silently delete, recycle, copy or rename data.
    $fixtureRoot = Join-Path $base 'drive'
    function Get-FixtureState {
        (Get-ChildItem -LiteralPath $fixtureRoot -Recurse -Force | Sort-Object FullName | ForEach-Object {
            $rel = $_.FullName.Substring($fixtureRoot.Length)
            if ($_.PSIsContainer) { "D $rel" } else { "F $rel $((Get-FileHash -LiteralPath $_.FullName -Algorithm SHA256).Hash)" }
        }) -join "`n"
    }
    function Get-RecycleBinCount { (New-Object -ComObject Shell.Application).Namespace(10).Items().Count }
    $fixtureState = Get-FixtureState
    $binCount = Get-RecycleBinCount
    $selected = if ($Scenes) { $Scenes } else { $all.Keys }
    foreach ($scene in $selected) {
        if (-not $all.Contains($scene)) { throw "Unknown scene $scene" }
        $s = $all[$scene]
        $left = if ($s.left) { $s.left } else { $projects }
        $right = if ($s.right) { $s.right } else { $photos }
        $config = Join-Path $base "config-$scene"
        New-Item -ItemType Directory -Path $config | Out-Null
        $settings = [ordered]@{ git_status = $false; content_index = $false; remember_views = $false; index_enabled = $false
            default_view = $(if ($s.view) { $s.view } else { 'Details' }); index_admin = $false; everything_ipc = $false
            windows_search = $false; folder_sizes = $false; update_check = 'Manual'; theme = 'Dark' }
        if ($s.settings) { foreach ($k in $s.settings.Keys) { $settings[$k] = $s.settings[$k] } }
        $settings | ConvertTo-Json | Set-Content (Join-Path $config 'settings.json')
        @{ version = 1; sides = @(@{ tabs = @($right); active = 0 }, @{ tabs = @($right); active = 0 }) } |
            ConvertTo-Json -Depth 6 | Set-Content (Join-Path $config 'session.json')
        $bmpPath = Join-Path $base "$scene.bmp"
        $start = [Diagnostics.ProcessStartInfo]::new($exe)
        $start.UseShellExecute = $false
        $start.WorkingDirectory = $base
        $start.Arguments = "`"$left`""
        $start.Environment['LUCIS_ROVER_CONFIG_DIR'] = $config
        $start.Environment['LUCIS_ROVER_RENDERER'] = $Renderer
        # Tool windows open as their own OS windows; the capture is one frame of the main window.
        $start.Environment['LUCIS_ROVER_SNAPSHOT_EMBED'] = '1'
        $start.Environment['LUCIS_ROVER_SNAPSHOT'] = $bmpPath
        $start.Environment['LUCIS_ROVER_SNAPSHOT_DELAY'] = $(if ($s.delay) { "$($s.delay)" } else { '3500' })
        $start.Environment['LUCIS_ROVER_TEST_KEYS'] = "$($s['keys'])"
        if ($s.scene) { $start.Environment['LUCIS_ROVER_TEST_SCENE'] = $s.scene }
        $p = [Diagnostics.Process]::Start($start)
        try {
            if (-not $p.WaitForExit(120000)) { throw "$scene timed out" }
        } finally {
            if (-not $p.HasExited) { Stop-Process -Id $p.Id; $p.WaitForExit() }
            $p.Dispose()
        }
        if ((Get-FixtureState) -ne $fixtureState) { throw "Scene '$scene' changed the sample files; stopping." }
        if ((Get-RecycleBinCount) -ne $binCount) { throw "The Recycle Bin changed during scene '$scene'; stopping. Review it manually." }
        if (-not (Test-Path -LiteralPath $bmpPath)) { Write-Warning "$scene produced no screenshot"; continue }
        $b = [Drawing.Bitmap]::new($bmpPath)
        if ($s.cropHeight) {
            # Removes rows that would show host-specific paths (for example drive aliases).
            $c = $b.Clone([Drawing.Rectangle]::new(0, 0, $b.Width, [Math]::Min($b.Height, $s.cropHeight)), $b.PixelFormat)
            $b.Dispose(); $b = $c
        }
        $codec = [Drawing.Imaging.ImageCodecInfo]::GetImageEncoders() | Where-Object MimeType -eq 'image/jpeg'
        $params = [Drawing.Imaging.EncoderParameters]::new(1)
        $params.Param[0] = [Drawing.Imaging.EncoderParameter]::new([Drawing.Imaging.Encoder]::Quality, [long]88)
        try { $b.Save((Join-Path $Out "$scene.jpg"), $codec, $params) } finally { $b.Dispose(); $params.Dispose() }
        Write-Output "$scene -> $(Join-Path $Out "$scene.jpg")"
    }
} finally {
    if ($drive) { subst $drive /d }
    Remove-Item -LiteralPath $base -Recurse -Force -ErrorAction SilentlyContinue
}
