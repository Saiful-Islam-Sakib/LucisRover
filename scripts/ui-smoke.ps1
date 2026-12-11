# Deterministic UI smoke run for CI and local regression.
#
# Each scene starts the built app on an owned fixture folder with an isolated configuration
# (no indexing, Git, Everything or Windows Search), scripts input through the self-snapshot
# harness and asserts:
#   - the process exits with code 0 within the timeout;
#   - the harness report has no error, injected every step and found two identical frames;
#   - a PNG was produced.
# With -Reference <dir>, each PNG is also compared to <dir>\<scene>.png using
# screenshot-diff.ps1 (same machine/DPI only; CI runners have no stable references).
# -Renderer wgpu suits machines without OpenGL 2+ (CI runners use DirectX WARP).
# The dual-pane scene opens the user's home folder in the second pane, so it is a smoke check,
# not a stable reference image. The fixture and configuration are removed afterwards; images
# stay in -Out.
param(
    [string]$Out = (Join-Path $env:TEMP "lucis-rover-ui-smoke"),
    [string]$Reference = "",
    [switch]$Release,
    [int]$TimeoutSeconds = 60,
    [int]$ChannelTolerance = 0,
    [double]$MaxChangedPercent = 0.0
)

$ErrorActionPreference = "Stop"
$exe = Join-Path $PSScriptRoot ("..\target\" + $(if ($Release) { "release" } else { "debug" }) + "\LucisRover.exe")
if (-not (Test-Path $exe)) { throw "Build the app first: $exe" }

$scenes = [ordered]@{
    "main"     = ""
    "palette"  = "ctrl+shift+p|text:settings"
    "settings" = "ctrl+comma"
    "dual"     = "ctrl+backslash"
    "goto"     = "ctrl+p|text:sub"
}

# A fixed, owned root keeps the address bar identical between runs for reference comparison.
$root = Join-Path $env:TEMP "lucis-rover-ui-smoke-fixture"
$marker = Join-Path $root ".lucis-smoke-owned"
if (Test-Path -LiteralPath $root) {
    if (-not (Test-Path -LiteralPath $marker)) { throw "$root exists and is not an owned smoke fixture" }
    Remove-Item -LiteralPath $root -Recurse -Force
}
$fixture = Join-Path $root "fixture"
$config = Join-Path $root "config"
New-Item -ItemType Directory -Force $fixture, $config, $Out | Out-Null
Set-Content -LiteralPath $marker -Value ""
New-Item -ItemType Directory (Join-Path $fixture "sub") | Out-Null
Set-Content -NoNewline -LiteralPath (Join-Path $fixture "left.txt") -Value "hello from the smoke fixture`n"
Set-Content -NoNewline -LiteralPath (Join-Path $fixture "right.rs") -Value "fn main() { println!(`"friend`"); }`n"
$settings = @'
{
  "git_status": false,
  "content_index": false,
  "remember_views": false,
  "index_enabled": false,
  "default_view": "Details",
  "index_admin": false,
  "everything_ipc": false,
  "windows_search": false
}
'@
$fixed = [datetime]::new(2026, 1, 2, 3, 4, 0)
Get-ChildItem -LiteralPath $fixture | ForEach-Object { $_.LastWriteTime = $fixed }

Add-Type -AssemblyName System.Drawing
$failures = @()
try {
    foreach ($scene in $scenes.Keys) {
        $bmp = Join-Path $Out "$scene.bmp"
        $png = Join-Path $Out "$scene.png"
        $report = Join-Path $Out "$scene.report.txt"
        Remove-Item $bmp, $png, $report -ErrorAction SilentlyContinue
        # Each scene starts from a fresh configuration, so saved sessions never leak between scenes.
        Remove-Item -LiteralPath $config -Recurse -Force -ErrorAction SilentlyContinue
        New-Item -ItemType Directory $config | Out-Null
        Set-Content -NoNewline -LiteralPath (Join-Path $config "settings.json") -Value $settings
        $env:LUCIS_ROVER_CONFIG_DIR = $config
        $env:LUCIS_ROVER_SNAPSHOT = $bmp
        $env:LUCIS_ROVER_TEST_KEYS = $scenes[$scene]
        $p = Start-Process $exe -ArgumentList "`"$fixture`"" -PassThru
        if (-not $p.WaitForExit($TimeoutSeconds * 1000)) {
            Stop-Process -Id $p.Id
            $failures += "${scene}: timed out"
            continue
        }
        $problems = @()
        if ($p.ExitCode -ne 0) { $problems += "exit code $($p.ExitCode)" }
        if (-not (Test-Path $report)) {
            $problems += "no harness report"
        } else {
            $fields = @{}
            Get-Content $report | ForEach-Object { $k, $v = $_ -split "=", 2; $fields[$k] = $v }
            if ($fields.error) { $problems += "harness error: $($fields.error)" }
            if ($fields.injected -ne $fields.steps) { $problems += "injected $($fields.injected)/$($fields.steps) steps" }
            if ($fields.idle -ne "true") { $problems += "listing or icon work never finished" }
            if ($fields.stable -ne "true") { $problems += "frames never settled after $($fields.attempts) captures" }
        }
        if (Test-Path $bmp) {
            $b = [Drawing.Bitmap]::new($bmp); $b.Save($png, [Drawing.Imaging.ImageFormat]::Png); $b.Dispose()
            Remove-Item $bmp
        } else {
            $problems += "no image"
        }
        if (-not $problems -and $Reference) {
            $expected = Join-Path $Reference "$scene.png"
            if (Test-Path $expected) {
                & (Join-Path $PSScriptRoot "screenshot-diff.ps1") -Expected $expected -Actual $png `
                    -ChannelTolerance $ChannelTolerance -MaxChangedPercent $MaxChangedPercent
                if ($LASTEXITCODE -ne 0) { $problems += "differs from reference" }
            } else {
                $problems += "missing reference $expected"
            }
        }
        if ($problems) { $failures += "${scene}: " + ($problems -join "; ") }
        else { Write-Output "${scene}: ok ($png)" }
    }
}
finally {
    Remove-Item Env:LUCIS_ROVER_RENDERER, Env:LUCIS_ROVER_SNAPSHOT, Env:LUCIS_ROVER_TEST_KEYS, Env:LUCIS_ROVER_CONFIG_DIR -ErrorAction SilentlyContinue
    Remove-Item -LiteralPath $root -Recurse -Force -ErrorAction SilentlyContinue
}
if ($failures) {
    $failures | ForEach-Object { Write-Output "FAIL $_" }
    exit 1
}
