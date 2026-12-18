function Get-ReleaseAssets {
    param(
        [Parameter(Mandatory)][string]$Directory,
        [Parameter(Mandatory)][ValidatePattern('^\d+\.\d+\.\d+(-rc\.\d+)?$')][string]$Version,
        [switch]$SkipInstaller
    )
    $ErrorActionPreference = 'Stop'
    $Directory = (Resolve-Path -LiteralPath $Directory -ErrorAction Stop).ProviderPath
    $names = @("lucis-rover-$Version.zip", 'update.json')
    if (-not $SkipInstaller) { $names += "LucisRover-$Version-setup.exe" }
    $assets = @($names | ForEach-Object {
        $path = Join-Path $Directory $_
        $file = Get-Item -LiteralPath $path -ErrorAction Stop
        if ($file.PSIsContainer -or $file.Length -eq 0) {
            throw "Release asset is empty or not a file: $path"
        }
        $file
    })
    $manifest = Get-Content -LiteralPath (Join-Path $Directory 'update.json') -Raw |
        ConvertFrom-Json -ErrorAction Stop
    $packageName = "lucis-rover-$Version.zip"
    if ($manifest.version -cne $Version -or $manifest.url -cne $packageName) {
        throw 'The update manifest does not match the requested release version/package.'
    }
    $package = Join-Path $Directory $packageName
    $hash = (Get-FileHash -LiteralPath $package -Algorithm SHA256).Hash
    if ($manifest.sha256 -notmatch '^[0-9a-fA-F]{64}$' -or
        $manifest.sha256 -ine $hash -or
        $manifest.signature -notmatch '^[0-9a-fA-F]{128}$') {
        throw 'The update manifest has an invalid package hash or signature encoding.'
    }
    $archive = [IO.Compression.ZipFile]::OpenRead($package)
    try {
        $required = @(
            'LucisRover.exe', 'lucis-rover-helper.exe', 'version-lifecycle.txt',
            'LICENSE', 'NOTICE', 'THIRD-PARTY-NOTICES.md'
        )
        foreach ($name in $required) {
            $entries = @($archive.Entries | Where-Object FullName -CEQ $name)
            if ($entries.Count -ne 1 -or $entries[0].Length -eq 0) {
                throw "The update ZIP must contain exactly one nonempty root entry: $name"
            }
        }
        if ($archive.Entries.Count -ne $required.Count) {
            throw 'The update ZIP contains unexpected files; release publication was stopped.'
        }
    } finally {
        $archive.Dispose()
    }
    return $assets
}

function Write-ReleaseChecksums {
    param(
        [Parameter(Mandatory)][string]$Directory,
        [Parameter(Mandatory)][string]$Version,
        [switch]$SkipInstaller
    )
    $Directory = (Resolve-Path -LiteralPath $Directory -ErrorAction Stop).ProviderPath
    $assets = @(Get-ReleaseAssets -Directory $Directory -Version $Version -SkipInstaller:$SkipInstaller)
    $lines = @($assets | Sort-Object Name | ForEach-Object {
        $hash = (Get-FileHash -LiteralPath $_.FullName -Algorithm SHA256).Hash.ToLowerInvariant()
        "$hash  $($_.Name)"
    })
    [IO.File]::WriteAllText(
        (Join-Path $Directory 'SHA256SUMS.txt'),
        ($lines -join "`n") + "`n",
        [Text.UTF8Encoding]::new($false)
    )
}

Export-ModuleMember -Function Get-ReleaseAssets, Write-ReleaseChecksums
