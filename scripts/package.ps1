# Сборка ZIP-архива для проверки на чистой Windows.
#   .\scripts\package.ps1            # dist\fh-<версия>-x86_64-pc-windows-msvc.zip
#   .\scripts\package.ps1 -OutDir D:\dist
param(
    [string]$OutDir = "dist"
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
Push-Location $root
try {
    cargo build --release --workspace
    if ($LASTEXITCODE -ne 0) { throw "cargo build --release завершился с ошибкой" }

    $exe = Join-Path $root "target\release\fh.exe"
    if (-not (Test-Path $exe)) { throw "не найден бинарь: $exe" }

    $version = (& $exe --version).Trim() -replace "^fh\s+", ""
    $name = "fh-$version-x86_64-pc-windows-msvc"

    $out = Join-Path $root $OutDir
    New-Item -ItemType Directory -Force -Path $out | Out-Null

    $stage = Join-Path ([System.IO.Path]::GetTempPath()) $name
    if (Test-Path $stage) { Remove-Item $stage -Recurse -Force }
    New-Item -ItemType Directory -Force -Path $stage | Out-Null

    Copy-Item $exe $stage
    foreach ($doc in @("README.md", "LICENSE", "NOTICE", "PLAN.md", "PROJECT_MAP.md", "AGENTS.md")) {
        if (Test-Path (Join-Path $root $doc)) { Copy-Item (Join-Path $root $doc) $stage }
    }
    Copy-Item (Join-Path $root "docs") (Join-Path $stage "docs") -Recurse -ErrorAction SilentlyContinue

    $zip = Join-Path $out "$name.zip"
    if (Test-Path $zip) { Remove-Item $zip -Force }
    Compress-Archive -Path (Join-Path $stage "*") -DestinationPath $zip -Force
    Remove-Item $stage -Recurse -Force

    $size = [math]::Round((Get-Item $zip).Length / 1MB, 1)
    Write-Output "готово: $zip ($size МБ)"
} finally {
    Pop-Location
}
