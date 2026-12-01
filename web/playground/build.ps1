$ErrorActionPreference = "Stop"
$root = Resolve-Path (Join-Path $PSScriptRoot "..\..")
Push-Location $root
try {
    cargo build --profile playground --target wasm32-unknown-unknown -p ia-playground-wasm
    Copy-Item "target\wasm32-unknown-unknown\playground\ia_playground_wasm.wasm" "web\playground\ia_playground_wasm.wasm" -Force
    Get-Item "web\playground\ia_playground_wasm.wasm" | Select-Object Name, Length
} finally {
    Pop-Location
}
