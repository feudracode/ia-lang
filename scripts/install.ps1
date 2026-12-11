# Permanent installer for the IA (.ia) compiler, static native runtime, and `.ia` file association.
$ErrorActionPreference = "Stop"

$Repo = "feudracode/ia-lang"
$BinDir = Join-Path $env:LOCALAPPDATA "ia\bin"
New-Item -ItemType Directory -Force -Path $BinDir | Out-Null

$LocalExe = Join-Path $PSScriptRoot "..\target\release\ia.exe"
$LocalLib = Join-Path $PSScriptRoot "..\target\release\ia_rt_native.lib"

if (Test-Path $LocalExe) {
    Write-Host "Installing local release build from $LocalExe..."
    Copy-Item $LocalExe (Join-Path $BinDir "ia.exe") -Force
    if (Test-Path $LocalLib) {
        Copy-Item $LocalLib (Join-Path $BinDir "ia_rt_native.lib") -Force
    }
} else {
    Write-Host "Fetching latest IA release from GitHub ($Repo)..."
    $Rel = Invoke-RestMethod "https://api.github.com/repos/$Repo/releases/latest"
    $Asset = $Rel.assets | Where-Object { $_.name -match "ia-.*-windows-x86_64\.zip$" } | Select-Object -First 1
    if (-not $Asset) {
        throw "Could not find windows-x86_64 release asset in $Repo."
    }
    $ZipPath = Join-Path $env:TEMP "ia-latest-win.zip"
    $ExtractDir = Join-Path $env:TEMP "ia-latest-win"
    Invoke-WebRequest -Uri $Asset.browser_download_url -OutFile $ZipPath
    if (Test-Path $ExtractDir) { Remove-Item $ExtractDir -Recurse -Force }
    Expand-Archive -Path $ZipPath -DestinationPath $ExtractDir -Force
    Get-ChildItem $ExtractDir -Filter "ia.exe" -Recurse | Select-Object -First 1 | ForEach-Object {
        Copy-Item $_.FullName (Join-Path $BinDir "ia.exe") -Force
    }
    Get-ChildItem $ExtractDir -Filter "ia_rt_native.lib" -Recurse | Select-Object -First 1 | ForEach-Object {
        Copy-Item $_.FullName (Join-Path $BinDir "ia_rt_native.lib") -Force
    }
    Remove-Item $ZipPath -Force -ErrorAction SilentlyContinue
    Remove-Item $ExtractDir -Recurse -Force -ErrorAction SilentlyContinue
}

& (Join-Path $BinDir "ia.exe") self-install
Write-Host "Done! Open a new terminal and run: ia --help"
