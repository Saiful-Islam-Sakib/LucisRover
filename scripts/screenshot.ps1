# UI smoke test: launches the app on a folder; the app captures its own frame (LUCIS_ROVER_SNAPSHOT,
# needed because PrintWindow can't capture OpenGL), exits, and this converts the BMP to PNG.
# -Keys scripts input before the capture (LUCIS_ROVER_TEST_KEYS), steps separated by "|":
#   "ctrl+p|text:prog fi|down|enter"   (key names as in egui::Key::from_name)
# Set LUCIS_ROVER_CONFIG_DIR to keep tests away from your real session.
param(
    [string]$Folder = "C:\Windows\System32",
    [string]$Out = "$env:TEMP\lucis-rover-shot.png",
    [switch]$Release,
    [string]$Keys = ""
)
$exe = Join-Path $PSScriptRoot ("..\target\" + ($(if ($Release) { "release" } else { "debug" })) + "\LucisRover.exe")
$bmpPath = [IO.Path]::ChangeExtension($Out, ".bmp")
Remove-Item $bmpPath -ErrorAction SilentlyContinue
$env:LUCIS_ROVER_SNAPSHOT = $bmpPath
$env:LUCIS_ROVER_TEST_KEYS = $Keys
$p = Start-Process $exe -ArgumentList "`"$Folder`"" -PassThru
Start-Sleep -Milliseconds 2500
$p.Refresh()
$mem = "privateMB=$([math]::Round($p.PrivateMemorySize64/1MB)) workingSetMB=$([math]::Round($p.WorkingSet64/1MB))"
if (-not $p.WaitForExit(30000)) { Stop-Process -Id $p.Id; Write-Output "TIMEOUT $mem"; exit 1 }
if ($p.ExitCode -ne 0) { Write-Output "APP FAILED exit=$($p.ExitCode) $mem"; exit 1 }
if (-not (Test-Path $bmpPath)) { Write-Output "NO SNAPSHOT exit=$($p.ExitCode) $mem"; exit 1 }
Add-Type -AssemblyName System.Drawing
$b = [Drawing.Bitmap]::new($bmpPath); $b.Save($Out, [Drawing.Imaging.ImageFormat]::Png); $b.Dispose()
Remove-Item $bmpPath
Write-Output "pid=$($p.Id) exit=$($p.ExitCode) $mem shot=$Out"
