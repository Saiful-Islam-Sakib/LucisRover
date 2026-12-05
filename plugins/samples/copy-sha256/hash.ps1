param([Parameter(ValueFromRemainingArguments)] [string[]] $Paths)
$ErrorActionPreference = 'Stop'
# Plain .NET so it works even when PowerShell modules can't be loaded.
$sha = [System.Security.Cryptography.SHA256]::Create()
foreach ($p in $Paths) {
    $f = [System.IO.File]::OpenRead($p)
    try { $bytes = $sha.ComputeHash($f) } finally { $f.Dispose() }
    $h = ([System.BitConverter]::ToString($bytes) -replace '-', '').ToLowerInvariant()
    if ($Paths.Count -gt 1) { "$h  $([System.IO.Path]::GetFileName($p))" } else { $h }
}