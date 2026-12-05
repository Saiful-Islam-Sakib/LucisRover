# Builds the WebAssembly sample plugins and copies the .wasm files next to their plugin.toml.
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$env:CARGO_TARGET_DIR = Join-Path $root 'target\plugins'
foreach ($n in 'image-size', 'hex-view') {
    $dir = Join-Path $root "plugins\samples\$n"
    cargo build -q --release --target wasm32-unknown-unknown --manifest-path (Join-Path $dir 'Cargo.toml')
    if ($LASTEXITCODE) { throw "build of $n failed" }
    $file = $n.Replace('-', '_') + '.wasm'
    Copy-Item (Join-Path $env:CARGO_TARGET_DIR "wasm32-unknown-unknown\release\$file") (Join-Path $dir $file) -Force
}