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
    [ValidateNotNullOrEmpty()]
    [ValidateSet("main", "palette", "settings", "dual", "goto")]
    [string[]]$Scenes = @("main", "palette", "settings", "dual", "goto"),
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
    New-Item -ItemType Directory -Force -Path $Out | Out-Null
    Add-Type -AssemblyName System.Drawing

    $scripts = @{
        main = ""
        palette = "ctrl+shift+p|text:settings"
        settings = "ctrl+comma"
        dual = "ctrl+backslash|ctrl+l|text:$fixture|enter"
        goto = "ctrl+p|text:sub"
    }
    foreach ($scene in $Scenes) {
        $config = Join-Path $root "config-$scene"
        New-Item -ItemType Directory -Path $config | Out-Null
        @{
            git_status = $false
            content_index = $false
            remember_views = $false
            index_enabled = $false
            default_view = "Details"
            index_admin = $false
            everything_ipc = $false
            windows_search = $false
            folder_sizes = $false
        } | ConvertTo-Json | Set-Content -LiteralPath (Join-Path $config "settings.json")
        @{
            version = 1
            sides = @(
                @{ tabs = @($fixture); active = 0 },
                @{ tabs = @($fixture); active = 0 }
            )
        } | ConvertTo-Json -Depth 5 | Set-Content -LiteralPath (Join-Path $config "session.json")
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
        $start.Arguments = "`"$fixture`""
        $start.Environment["LUCIS_ROVER_CONFIG_DIR"] = $config
        $start.Environment["LUCIS_ROVER_RENDERER"] = $Renderer
        $start.Environment["LUCIS_ROVER_SNAPSHOT"] = $bmp
        $start.Environment["LUCIS_ROVER_SNAPSHOT_DELAY"] = "3000"
        $start.Environment["LUCIS_ROVER_TEST_KEYS"] = $scripts[$scene]
        $start.Environment["LUCIS_ROVER_TEST_SCENE"] = $scene
        $expectedEntries = if ($scene -eq "dual") { 6 } else { 3 }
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
            if ($fields.scene -ne $scene) { $problems += "expected scene $scene, observed $($fields.scene)" }
            if ($fields.entries -ne "$expectedEntries") { $problems += "expected $expectedEntries entries, observed $($fields.entries)" }
            if ($fields.idle -ne "true") { $problems += "listing or icon work never finished" }
            if ($fields.stable -ne "true") { $problems += "frames never settled after $($fields.attempts) captures" }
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
