# Regenerates the raster brand assets from the SVG sources in assets\brand:
#   lucis-rover.ico      Windows icon (16-256 px); embedded in the executables and the installer
#   lucis-rover-256.png  window/taskbar icon loaded by the app at runtime
#   website\assets\      logo.svg, favicon.svg (small drawing) and favicon.ico copies for the site
# Sizes up to 24 px use lucis-rover-small.svg, which is drawn for small sizes; larger ones use
# lucis-rover.svg. Rendering uses Microsoft Edge (headless) so no extra tools are needed.
#Requires -Version 7
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing

$brand = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..\assets\brand'))
$sizes = 16, 20, 24, 32, 40, 48, 64, 96, 128, 256
$edge = @(
    "${env:ProgramFiles(x86)}\Microsoft\Edge\Application\msedge.exe",
    "$env:ProgramFiles\Microsoft\Edge\Application\msedge.exe"
) | Where-Object { Test-Path $_ } | Select-Object -First 1
if (-not $edge) { throw 'Microsoft Edge is required to render the SVG sources.' }

$work = Join-Path ([IO.Path]::GetTempPath()) "lucis-rover-brand-$([guid]::NewGuid())"
New-Item -ItemType Directory $work | Out-Null
try {
    # Lay every size out on one transparent page, then crop each from a single screenshot.
    $x = 0
    $tags = foreach ($size in $sizes) {
        $src = if ($size -le 24) { 'lucis-rover-small.svg' } else { 'lucis-rover.svg' }
        $uri = [Uri]::new((Join-Path $brand $src)).AbsoluteUri
        "<img src=`"$uri`" style=`"position:absolute;left:${x}px;top:0;width:${size}px;height:${size}px`">"
        $x += $size + 8
    }
    $page = Join-Path $work 'icons.html'
    Set-Content $page "<!doctype html><html><body style=`"margin:0;background:transparent`">$($tags -join '')</body></html>"
    $shot = Join-Path $work 'icons.png'
    $edgeArgs = @(
        '--headless=new', '--disable-gpu', '--hide-scrollbars', '--force-device-scale-factor=1',
        '--default-background-color=00000000', "--user-data-dir=$(Join-Path $work 'profile')",
        "--window-size=$([Math]::Max($x, 800)),300", "--screenshot=$shot", ([Uri]::new($page).AbsoluteUri)
    )
    $proc = Start-Process $edge $edgeArgs -PassThru -WindowStyle Hidden
    # Headless Edge sometimes lingers after writing the screenshot, so wait for the file.
    $deadline = [DateTime]::UtcNow.AddSeconds(60)
    while (-not $proc.HasExited -and -not (Test-Path $shot) -and [DateTime]::UtcNow -lt $deadline) {
        Start-Sleep -Milliseconds 250
    }
    Start-Sleep -Seconds 1
    if (-not $proc.HasExited) { $proc.Kill($true); [void]$proc.WaitForExit(10000) }
    if (-not (Test-Path $shot)) { throw 'Edge did not write the screenshot.' }

    $sheet = [Drawing.Bitmap]::new($shot)
    $images = @{}
    try {
        $x = 0
        foreach ($size in $sizes) {
            $bmp = $sheet.Clone([Drawing.Rectangle]::new($x, 0, $size, $size), [Drawing.Imaging.PixelFormat]::Format32bppArgb)
            $images[$size] = $bmp
            $x += $size + 8
        }
    } finally { $sheet.Dispose() }

    function Get-PngBytes([Drawing.Bitmap]$bmp) {
        $ms = [IO.MemoryStream]::new()
        $bmp.Save($ms, [Drawing.Imaging.ImageFormat]::Png)
        $ms.ToArray()
    }

    # Classic 32-bit DIB (BGRA rows bottom-up, then a 1-bpp AND mask) for sizes below 256 px,
    # PNG for 256 px, as Windows' own icons do.
    function Get-DibBytes([Drawing.Bitmap]$bmp) {
        $n = $bmp.Width
        $ms = [IO.MemoryStream]::new()
        $w = [IO.BinaryWriter]::new($ms)
        $w.Write([uint32]40); $w.Write([int32]$n); $w.Write([int32]($n * 2))
        $w.Write([uint16]1); $w.Write([uint16]32); $w.Write([uint32]0)
        $w.Write([uint32]($n * $n * 4)); $w.Write([int32]0); $w.Write([int32]0)
        $w.Write([uint32]0); $w.Write([uint32]0)
        for ($y = $n - 1; $y -ge 0; $y--) {
            for ($x = 0; $x -lt $n; $x++) {
                $c = $bmp.GetPixel($x, $y)
                $w.Write([byte]$c.B); $w.Write([byte]$c.G); $w.Write([byte]$c.R); $w.Write([byte]$c.A)
            }
        }
        $stride = [Math]::Ceiling($n / 32) * 4
        for ($y = $n - 1; $y -ge 0; $y--) {
            $row = [byte[]]::new($stride)
            for ($x = 0; $x -lt $n; $x++) {
                if ($bmp.GetPixel($x, $y).A -eq 0) { $row[[Math]::Floor($x / 8)] = $row[[Math]::Floor($x / 8)] -bor (0x80 -shr ($x % 8)) }
            }
            $w.Write($row)
        }
        $w.Flush()
        $ms.ToArray()
    }

    function Get-IcoBytes([int[]]$set) {
        $blobs = foreach ($size in $set) {
            if ($size -ge 256) { , (Get-PngBytes $images[$size]) } else { , (Get-DibBytes $images[$size]) }
        }
        $ico = [IO.MemoryStream]::new()
        $w = [IO.BinaryWriter]::new($ico)
        $w.Write([uint16]0); $w.Write([uint16]1); $w.Write([uint16]$set.Count)
        $offset = 6 + 16 * $set.Count
        for ($i = 0; $i -lt $set.Count; $i++) {
            $dim = if ($set[$i] -ge 256) { 0 } else { $set[$i] }
            $w.Write([byte]$dim); $w.Write([byte]$dim); $w.Write([byte]0); $w.Write([byte]0)
            $w.Write([uint16]1); $w.Write([uint16]32)
            $w.Write([uint32]$blobs[$i].Length); $w.Write([uint32]$offset)
            $offset += $blobs[$i].Length
        }
        foreach ($blob in $blobs) { $w.Write([byte[]]$blob) }
        $w.Flush()
        $ico.ToArray()
    }

    [IO.File]::WriteAllBytes((Join-Path $brand 'lucis-rover.ico'), (Get-IcoBytes $sizes))
    [IO.File]::WriteAllBytes((Join-Path $brand 'lucis-rover-256.png'), (Get-PngBytes $images[256]))

    # GitHub Pages publishes only website\, so it carries its own copies; browsers only need
    # small sizes from favicon.ico.
    $site = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..\website\assets'))
    Copy-Item (Join-Path $brand 'lucis-rover.svg') (Join-Path $site 'logo.svg')
    Copy-Item (Join-Path $brand 'lucis-rover-small.svg') (Join-Path $site 'favicon.svg')
    [IO.File]::WriteAllBytes((Join-Path $site 'favicon.ico'), (Get-IcoBytes 16, 32, 48))
    foreach ($bmp in $images.Values) { $bmp.Dispose() }
    Write-Host "Wrote lucis-rover.ico ($($sizes -join ', ') px) and lucis-rover-256.png to $brand, and the website copies to $site"
} finally {
    Remove-Item $work -Recurse -Force -ErrorAction SilentlyContinue
}
