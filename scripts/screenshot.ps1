# UI smoke test: launches the app on a folder; the app captures its own frame (MYPROJECT_SNAPSHOT,
# needed because PrintWindow can't capture OpenGL), exits, and this converts the BMP to PNG.
param([string]$Folder = "C:\Windows\System32", [string]$Out = "$env:TEMP\myproject-shot.png", [switch]$Release)
$exe = Join-Path $PSScriptRoot ("..\target\" + ($(if ($Release) { "release" } else { "debug" })) + "\myproject.exe")
$bmpPath = [IO.Path]::ChangeExtension($Out, ".bmp")
Remove-Item $bmpPath -ErrorAction SilentlyContinue
$env:MYPROJECT_SNAPSHOT = $bmpPath
$p = Start-Process $exe -ArgumentList "`"$Folder`"" -PassThru
Start-Sleep -Milliseconds 2500
$p.Refresh()
$mem = "privateMB=$([math]::Round($p.PrivateMemorySize64/1MB)) workingSetMB=$([math]::Round($p.WorkingSet64/1MB))"
if (-not $p.WaitForExit(20000)) { Stop-Process -Id $p.Id; Write-Output "TIMEOUT $mem"; exit 1 }
if (-not (Test-Path $bmpPath)) { Write-Output "NO SNAPSHOT exit=$($p.ExitCode) $mem"; exit 1 }
Add-Type -AssemblyName System.Drawing
$b = [Drawing.Bitmap]::new($bmpPath); $b.Save($Out, [Drawing.Imaging.ImageFormat]::Png); $b.Dispose()
Remove-Item $bmpPath
Write-Output "pid=$($p.Id) $mem shot=$Out"
