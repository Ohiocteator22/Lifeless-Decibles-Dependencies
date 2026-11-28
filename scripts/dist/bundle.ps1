# Windows release bundling for Decibles (mirrors build-ide.yml).
# Usage: pwsh scripts/dist/bundle.ps1 [-Profile release] [-Out dist]

param(
    [string]$Profile = "release",
    [string]$Out = "dist"
)

$ErrorActionPreference = "Stop"
Set-Location (Join-Path $PSScriptRoot "..\..")   # workspace root

$bin = "target/$Profile/decibles.exe"
if (-not (Test-Path $bin)) {
    Write-Host "building decibles-app ($Profile)..."
    cargo build -p decibles-app --$Profile
}

$stage = Join-Path $Out "stage-decibles"
if (Test-Path $stage) { Remove-Item -Recurse -Force $stage }
New-Item -ItemType Directory -Force $stage | Out-Null
Copy-Item $bin "$stage/decibles.exe"
if (Test-Path README.md) { Copy-Item README.md $stage/ }
Get-ChildItem -Path . -Filter "LICENSE*" -ErrorAction SilentlyContinue |
    ForEach-Object { Copy-Item $_.FullName $stage/ }

$archive = Join-Path $Out "decibles-x86_64-pc-windows-msvc.zip"
if (Test-Path $archive) { Remove-Item -Force $archive }
Compress-Archive -Path "$stage/*" -DestinationPath $archive
Remove-Item -Recurse -Force $stage

$hash = (Get-FileHash $archive -Algorithm SHA256).Hash.ToLower()
"$hash  $(Split-Path $archive -Leaf)" | Out-File -Encoding ascii "$archive.sha256"
Write-Host "bundled $archive"
