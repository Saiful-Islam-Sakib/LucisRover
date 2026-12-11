param(
    [Parameter(Mandatory)]
    [string]$Expected,
    [Parameter(Mandatory)]
    [string]$Actual,
    [ValidateRange(0, 255)]
    [int]$ChannelTolerance = 8,
    [ValidateRange(0, 100)]
    [double]$MaxChangedPercent = 0.1
)

$ErrorActionPreference = "Stop"
Add-Type -AssemblyName System.Drawing
if (-not ("ScreenshotDiff" -as [type])) {
    $references = @([Drawing.Bitmap].Assembly.Location)
    $references += [Drawing.Bitmap].Assembly.GetReferencedAssemblies() |
        ForEach-Object { Join-Path $PSHOME ($_.Name + ".dll") } |
        Where-Object { Test-Path $_ }
    Add-Type -ReferencedAssemblies $references -TypeDefinition @'
using System;
using System.Drawing;

public static class ScreenshotDiff
{
    public static long CountChangedPixels(string expected, string actual, int tolerance)
    {
        using (var left = new Bitmap(expected))
        using (var right = new Bitmap(actual))
        {
            if (left.Width != right.Width || left.Height != right.Height)
                throw new ArgumentException(
                    string.Format("Image dimensions differ: {0}x{1} vs {2}x{3}",
                        left.Width, left.Height, right.Width, right.Height));

            long changed = 0;
            for (int y = 0; y < left.Height; y++)
            for (int x = 0; x < left.Width; x++)
            {
                var a = left.GetPixel(x, y);
                var b = right.GetPixel(x, y);
                if (Math.Abs(a.R - b.R) > tolerance ||
                    Math.Abs(a.G - b.G) > tolerance ||
                    Math.Abs(a.B - b.B) > tolerance)
                    changed++;
            }
            return changed;
        }
    }
}
'@
}

$changed = [ScreenshotDiff]::CountChangedPixels($Expected, $Actual, $ChannelTolerance)
$image = [Drawing.Bitmap]::new($Expected)
try {
    $total = [long]$image.Width * [long]$image.Height
}
finally {
    $image.Dispose()
}
$percent = 100.0 * $changed / $total
Write-Output ("Changed pixels: {0}/{1} ({2:N4}%), channel tolerance: {3}, limit: {4:N4}%" -f `
    $changed, $total, $percent, $ChannelTolerance, $MaxChangedPercent)
if ($percent -gt $MaxChangedPercent) {
    exit 1
}
exit 0
