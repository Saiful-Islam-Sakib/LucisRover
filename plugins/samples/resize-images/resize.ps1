param([Parameter(ValueFromRemainingArguments)] [string[]] $Paths)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing
$n = 0
foreach ($p in $Paths) {
    $img = [System.Drawing.Image]::FromFile($p)
    try {
        $w = [Math]::Max(1, [int]($img.Width / 2)); $h = [Math]::Max(1, [int]($img.Height / 2))
        $bmp = New-Object System.Drawing.Bitmap $w, $h
        $g = [System.Drawing.Graphics]::FromImage($bmp)
        $g.InterpolationMode = 'HighQualityBicubic'
        $g.DrawImage($img, 0, 0, $w, $h)
        $g.Dispose()
        $dir = Split-Path -Parent $p
        $out = Join-Path $dir ("{0}-50%{1}" -f [IO.Path]::GetFileNameWithoutExtension($p), [IO.Path]::GetExtension($p))
        $bmp.Save($out, $img.RawFormat)
        $bmp.Dispose()
        $n++
    } finally { $img.Dispose() }
}
"Made $n half-size copies"