function Resolve-GpgExecutablePath([object]$Command) {
    if ($Command -is [System.IO.FileInfo]) {
        $path = $Command.FullName
    } elseif ($Command.PSObject.Properties['Source']) {
        $path = [string]$Command.Source
    } elseif ($Command.PSObject.Properties['Path']) {
        $path = [string]$Command.Path
    } else {
        $path = ''
    }

    if (-not $path) {
        throw 'GnuPG was discovered but its executable path could not be resolved.'
    }
    return $path
}

function Assert-RcloneKeyFingerprint([object[]]$Output, [string]$ExpectedFingerprint) {
    $fingerprints = @(
        $Output | ForEach-Object { $_.ToString() } |
            Where-Object { $_ -like 'fpr:*' } |
            ForEach-Object { ($_ -split ':')[9] }
    )
    if ($fingerprints -notcontains $ExpectedFingerprint) {
        throw "The imported rclone signing key did not match the pinned fingerprint $ExpectedFingerprint."
    }
}

function Assert-RcloneSignatureStatus([object[]]$Output, [string]$ExpectedFingerprint) {
    $validSignatures = @(
        $Output | ForEach-Object { $_.ToString() } |
            Where-Object { $_ -match '^\[GNUPG:\]\s+VALIDSIG\s+' }
    )
    if ($validSignatures.Count -ne 1) {
        throw 'GnuPG did not report exactly one valid rclone release signature.'
    }

    $fields = $validSignatures[0] -split '\s+'
    $signerFingerprint = $fields[2]
    $primaryFingerprint = if ($fields.Count -gt 11) { $fields[11] } else { '' }
    if ($signerFingerprint -ine $ExpectedFingerprint -and
        $primaryFingerprint -ine $ExpectedFingerprint) {
        throw "The rclone checksum signature was not made by the pinned key $ExpectedFingerprint."
    }
}

function Get-RcloneChecksum([string]$ManifestPath, [string]$AssetName) {
    $escapedAsset = [Regex]::Escape($AssetName)
    $checksumRows = @(
        Get-Content -LiteralPath $ManifestPath |
            Where-Object { $_ -match "^\s*([0-9a-fA-F]{64})\s+\*?$escapedAsset\s*$" }
    )
    if ($checksumRows.Count -ne 1) {
        throw "The signed rclone checksum file did not contain exactly one entry for '$AssetName'."
    }
    return [Regex]::Match($checksumRows[0], '^\s*([0-9a-fA-F]{64})').Groups[1].Value.ToUpperInvariant()
}

function Assert-RcloneArchiveHash([string]$ArchivePath, [string]$ExpectedHash) {
    $actualHash = (Get-FileHash -LiteralPath $ArchivePath -Algorithm SHA256).Hash
    if ($actualHash -ine $ExpectedHash) {
        throw "The rclone archive SHA-256 did not match its signed checksum ($actualHash)."
    }
    return $actualHash
}

Export-ModuleMember -Function Resolve-GpgExecutablePath, Assert-RcloneKeyFingerprint,
    Assert-RcloneSignatureStatus, Get-RcloneChecksum, Assert-RcloneArchiveHash
