# Captures website screenshots from the real app using a generic, owned sample folder.
#   scripts\website-screenshots.ps1 [-Out website\assets\screenshots] [-DebugBuild] [-Renderer wgpu|glow]
# Each scene uses a fresh configuration; no personal folders are shown. The sample is
# exposed on a temporary SUBST drive letter (R-W) that is removed afterwards.
[CmdletBinding()]
param(
    [string]$Out = (Join-Path $PSScriptRoot '..\website\assets\screenshots'),
    [switch]$DebugBuild,
    [ValidateSet('glow', 'wgpu')][string]$Renderer = 'wgpu'
)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing
Add-Type -AssemblyName System.IO.Compression.FileSystem
$exe = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot ("..\target\" + $(if ($DebugBuild) { 'debug' } else { 'release' }) + '\LucisRover.exe')))
if (-not (Test-Path -LiteralPath $exe)) { throw "Build the app first: $exe" }
$Out = [IO.Path]::GetFullPath($Out)
New-Item -ItemType Directory -Force -Path $Out | Out-Null
# Keep the sample under the repository so captured paths contain no user-profile name.
$base = Join-Path $PSScriptRoot ('..\target\website-' + [Guid]::NewGuid().ToString('N').Substring(0, 8))
$base = [IO.Path]::GetFullPath($base)
New-Item -ItemType Directory -Force -Path $base | Out-Null
# A temporary drive letter keeps unrelated folders on this PC out of the navigation tree.
$letter = [char[]]([int][char]'R'..[int][char]'W') | Where-Object { -not (Test-Path "$($_):\") } | Select-Object -First 1
if (-not $letter) { throw 'No free temporary drive letter (R-W) is available.' }
$drive = "$($letter):"
New-Item -ItemType Directory -Force -Path (Join-Path $base 'drive') | Out-Null
subst $drive (Join-Path $base 'drive')
if ($LASTEXITCODE) { throw "Could not create temporary drive $drive." }
$root = "$drive\Demo"
Add-Type -AssemblyName System.Windows.Forms
# Park the pointer so hover tooltips do not appear in captures.
[Windows.Forms.Cursor]::Position = [Drawing.Point]::new([Windows.Forms.Screen]::PrimaryScreen.Bounds.Right - 1, [Windows.Forms.Screen]::PrimaryScreen.Bounds.Bottom - 1)
try {
    $projects = Join-Path $root 'Projects'
    $photos = Join-Path $root 'Photos'
    $folders = @('Design', 'Documents', 'Music', 'Source', 'Videos')
    foreach ($f in $folders) { New-Item -ItemType Directory -Force -Path (Join-Path $projects $f) | Out-Null }
    New-Item -ItemType Directory -Force -Path $photos | Out-Null
    $text = @{
        'README.md' = "# Atlas`n`nA sample project used for Lucis Rover screenshots.`n`n- Tabs and dual panes`n- Quick Look previews`n- Safe, undoable operations`n"
        'notes.txt' = "Meeting notes`n- Review the release checklist`n- Update the website screenshots`n"
        'budget.csv' = "Month,Planned,Actual`nJanuary,1200,1140`nFebruary,1250,1310`nMarch,1300,1275`n"
        'main.rs' = "fn main() {`n    let greeting = `"Hello from Lucis Rover`";`n    println!(`"{greeting}`");`n}`n"
        'config.json' = "{`n  `"theme`": `"dark`",`n  `"tabs`": 3,`n  `"preview`": true`n}`n"
        'Source\lib.rs' = "pub fn add(a: i32, b: i32) -> i32 {`n    a + b`n}`n"
        'Documents\plan.txt' = "Quarterly plan`n"
    }
    foreach ($k in $text.Keys) { [IO.File]::WriteAllText((Join-Path $projects $k), $text[$k]) }
    $colors = @('#4F8EF7', '#F2994A', '#27AE60', '#9B51E0', '#EB5757', '#2D9CDB')
    for ($i = 0; $i -lt $colors.Count; $i++) {
        $bmp = [Drawing.Bitmap]::new(640, 400)
        $g = [Drawing.Graphics]::FromImage($bmp)
        try {
            $c = [Drawing.ColorTranslator]::FromHtml($colors[$i])
            $brush = [Drawing.Drawing2D.LinearGradientBrush]::new([Drawing.Point]::new(0, 0), [Drawing.Point]::new(640, 400), $c, [Drawing.Color]::FromArgb(20, 24, 33))
            $g.FillRectangle($brush, 0, 0, 640, 400)
            $g.FillEllipse([Drawing.SolidBrush]::new([Drawing.Color]::FromArgb(90, 255, 255, 255)), 380, 60, 180, 180)
            $brush.Dispose()
        } finally { $g.Dispose() }
        $name = "landscape-0$($i + 1).png"
        $bmp.Save((Join-Path $photos $name), [Drawing.Imaging.ImageFormat]::Png)
        if ($i -eq 0) { Copy-Item (Join-Path $photos $name) (Join-Path $projects 'cover.png') }
        if ($i -lt 2) { Copy-Item (Join-Path $photos $name) (Join-Path $projects "Design\mockup-0$($i + 1).png") }
        $bmp.Dispose()
    }
    $zip = [IO.Compression.ZipFile]::Open((Join-Path $projects 'release-assets.zip'), [IO.Compression.ZipArchiveMode]::Create)
    try {
        foreach ($n in @('docs/guide.md', 'docs/changelog.md', 'images/logo.png', 'readme.txt')) {
            $w = [IO.StreamWriter]::new($zip.CreateEntry($n).Open()); try { $w.Write("Sample archive member $n") } finally { $w.Dispose() }
        }
    } finally { $zip.Dispose() }
    $fixed = [datetime]::new(2026, 11, 20, 10, 30, 0)
    Get-ChildItem -LiteralPath $projects, $photos -Recurse | ForEach-Object { $_.LastWriteTime = $fixed }

    $scenes = [ordered]@{
        'main'     = @{ left = $projects; right = $photos; keys = 'down|down|down|down|down|down|down|down|alt+shift+p'; view = 'Details' }
        'dual'     = @{ left = $projects; right = $photos; keys = 'ctrl+backslash'; view = 'Details' }
        'icons'    = @{ left = $photos; right = $projects; keys = ''; view = 'LargeIcons' }
        'palette'  = @{ left = $projects; right = $photos; keys = 'ctrl+shift+p'; view = 'Details' }
        'settings' = @{ left = $projects; right = $photos; keys = 'ctrl+comma'; view = 'Details' }
        'archive'  = @{ left = $projects; right = $photos; keys = 'end|ctrl+shift+p|text:Browse archive in tab|enter'; view = 'Details' }
    }
    foreach ($scene in $scenes.Keys) {
        $s = $scenes[$scene]
        $config = Join-Path $base "config-$scene"
        New-Item -ItemType Directory -Path $config | Out-Null
        @{ git_status = $false; content_index = $false; remember_views = $false; index_enabled = $false
           default_view = $s.view; index_admin = $false; everything_ipc = $false; windows_search = $false
           folder_sizes = $false; update_check = 'Manual' } | ConvertTo-Json | Set-Content (Join-Path $config 'settings.json')
        @{ version = 1; sides = @(@{ tabs = @($s.right); active = 0 }, @{ tabs = @($s.right); active = 0 }) } |
            ConvertTo-Json -Depth 6 | Set-Content (Join-Path $config 'session.json')
        $bmpPath = Join-Path $base "$scene.bmp"
        $start = [Diagnostics.ProcessStartInfo]::new($exe)
        $start.UseShellExecute = $false
        $start.WorkingDirectory = $base
        $start.Arguments = "`"$($s.left)`""
        $start.Environment['LUCIS_ROVER_CONFIG_DIR'] = $config
        $start.Environment['LUCIS_ROVER_RENDERER'] = $Renderer
        $start.Environment['LUCIS_ROVER_SNAPSHOT'] = $bmpPath
        $start.Environment['LUCIS_ROVER_SNAPSHOT_DELAY'] = '3500'
        $start.Environment['LUCIS_ROVER_TEST_KEYS'] = $s.keys
        $p = [Diagnostics.Process]::Start($start)
        try {
            if (-not $p.WaitForExit(90000)) { throw "$scene timed out" }
        } finally {
            if (-not $p.HasExited) { Stop-Process -Id $p.Id; $p.WaitForExit() }
            $p.Dispose()
        }
        if (-not (Test-Path -LiteralPath $bmpPath)) { throw "$scene produced no screenshot" }
        $b = [Drawing.Bitmap]::new($bmpPath)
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
