#Requires -Version 5.1
<#
.SYNOPSIS
    Устанавливает Freehand Rust и делает команду `free` доступной из любого каталога.
.DESCRIPTION
    Одна команда в PowerShell:

        irm https://raw.githubusercontent.com/Ydjin1984/freehand-rs/main/scripts/install.ps1 | iex

    Скрипт берёт релизный архив с GitHub, распаковывает free.exe (и fh.exe — тот же
    бинарь под старым именем), кладёт их в %LOCALAPPDATA%\FreeHand\bin и дописывает
    этот каталог в пользовательский PATH. Новый терминал после этого видит `free`.

    Параметры при запуске файлом:

        .\scripts\install.ps1                       # последний релиз с GitHub
        .\scripts\install.ps1 -FromBuild            # уже собранный target\release
        .\scripts\install.ps1 -Version v1.2.0       # конкретный тег
        .\scripts\install.ps1 -InstallDir D:\bin    # другой каталог

    При запуске через `iex` параметры не передать — задайте переменные
    окружения FREE_INSTALL_DIR, FREE_VERSION или FREE_REPO.
.EXAMPLE
    irm https://raw.githubusercontent.com/Ydjin1984/freehand-rs/main/scripts/install.ps1 | iex
.EXAMPLE
    .\scripts\install.ps1 -FromBuild
#>
[CmdletBinding()]
param(
    [string]$Repo = $(if ($env:FREE_REPO) { $env:FREE_REPO } else { 'Ydjin1984/freehand-rs' }),
    [string]$Version = $(if ($env:FREE_VERSION) { $env:FREE_VERSION } else { 'latest' }),
    [string]$InstallDir = $(if ($env:FREE_INSTALL_DIR) { $env:FREE_INSTALL_DIR } else { Join-Path $env:LOCALAPPDATA 'FreeHand\bin' }),
    [string]$BuildDir = (Join-Path (Get-Location) 'target\release'),
    [switch]$FromBuild,
    [switch]$NoPath,
    [switch]$Force
)

$ErrorActionPreference = 'Stop'
$AssetName = 'free-windows-x86_64.zip'
$ProgressPreference = 'SilentlyContinue'

function Write-Step([string]$Text) { Write-Host "→ $Text" -ForegroundColor Cyan }
function Write-Ok([string]$Text) { Write-Host "✓ $Text" -ForegroundColor Green }
function Write-Warn([string]$Text) { Write-Host "! $Text" -ForegroundColor Yellow }

function Test-Sha256 {
    param([string]$File, [string]$Expected)

    if (-not $Expected) { return }
    $actual = (Get-FileHash -Path $File -Algorithm SHA256).Hash.ToLower()
    if ($actual -ne $Expected.ToLower()) { throw "SHA256 не совпал: ожидался $Expected, получен $actual" }
    Write-Ok 'Контрольная сумма SHA256 совпала'
}

function Get-ReleaseZip {
    param([string]$Repo, [string]$Version, [string]$Asset, [string]$Destination)

    $dir = Split-Path -Parent $Destination
    if (-not (Test-Path $dir)) { New-Item -ItemType Directory -Path $dir -Force | Out-Null }
    $tag = if ($Version -eq 'latest') { $null } elseif ($Version.StartsWith('v')) { $Version } else { "v$Version" }

    # Приватный репозиторий отдаёт 404 на прямую ссылку, поэтому сначала пробуем gh:
    # он скачивает через API с токеном залогиненного пользователя.
    $gh = Get-Command gh -ErrorAction SilentlyContinue
    if ($gh) {
        & gh auth status *> $null
        if ($LASTEXITCODE -eq 0) {
            $what = if ($tag) { $tag } else { 'latest' }
            Write-Step "Скачиваю через gh: $Repo $what"
            $args = @('release', 'download')
            if ($tag) { $args += $tag }
            $args += @('--repo', $Repo, '--pattern', $Asset, '--dir', $dir, '--clobber')
            & gh @args
            $downloaded = Join-Path $dir $Asset
            if ($LASTEXITCODE -eq 0 -and (Test-Path $downloaded)) {
                if ($downloaded -ne $Destination) { Move-Item -Path $downloaded -Destination $Destination -Force }
                $sum = $null
                $sumArgs = @('release', 'download')
                if ($tag) { $sumArgs += $tag }
                $sumArgs += @('--repo', $Repo, '--pattern', "$Asset.sha256", '--dir', $dir, '--clobber')
                & gh @sumArgs *> $null
                $sumFile = Join-Path $dir "$Asset.sha256"
                if ($LASTEXITCODE -eq 0 -and (Test-Path $sumFile)) {
                    $sum = (Get-Content $sumFile -Raw).Trim().Split(' ')[0]
                    Remove-Item $sumFile -Force -ErrorAction SilentlyContinue
                }
                Test-Sha256 -File $Destination -Expected $sum
                return
            }
            Write-Warn 'gh не смог скачать архив — пробую прямую ссылку'
        }
    }

    $base = if ($Version -eq 'latest') {
        "https://github.com/$Repo/releases/latest/download"
    } else {
        "https://github.com/$Repo/releases/download/$tag"
    }
    $url = "$base/$Asset"
    Write-Step "Скачиваю $url"
    try {
        Invoke-WebRequest -Uri $url -OutFile $Destination -UseBasicParsing -ErrorAction Stop
    } catch {
        throw "Не удалось скачать $url. Для приватного репозитория выполните gh auth login или задайте -Version с gh в PATH. $($_.Exception.Message)"
    }

    # Контрольная сумма необязательна: если релиз её выложил — сверяем.
    $sum = $null
    try {
        $raw = (Invoke-WebRequest -Uri "$base/$Asset.sha256" -UseBasicParsing -ErrorAction Stop).Content
        # Octet-stream приходит байтами, текст — строкой.
        if ($raw -is [byte[]]) { $raw = [System.Text.Encoding]::UTF8.GetString($raw) }
        $sum = $raw.Trim().Split(' ')[0]
    } catch {
        Write-Warn 'Контрольной суммы в релизе нет — пропускаю проверку'
    }
    Test-Sha256 -File $Destination -Expected $sum
}

function Install-FromZip {
    param([string]$Zip, [string]$InstallDir, [switch]$Force)

    $tmp = Join-Path ([System.IO.Path]::GetTempPath()) ("freehand-" + [guid]::NewGuid().ToString('n'))
    New-Item -ItemType Directory -Path $tmp | Out-Null
    try {
        Expand-Archive -Path $Zip -DestinationPath $tmp -Force
        $found = @(Get-ChildItem -Path $tmp -Recurse -Filter 'free.exe')
        if ($found.Count -eq 0) { throw "В архиве нет free.exe" }
        Copy-Binaries -SourceDir $found[0].DirectoryName -InstallDir $InstallDir -Force:$Force
    } finally {
        Remove-Item -Path $tmp -Recurse -Force -ErrorAction SilentlyContinue
    }
}

function Copy-Binaries {
    param([string]$SourceDir, [string]$InstallDir, [switch]$Force)

    New-Item -ItemType Directory -Path $InstallDir -Force | Out-Null
    foreach ($name in @('free.exe', 'fh.exe')) {
        $from = Join-Path $SourceDir $name
        if (-not (Test-Path $from)) {
            if ($name -eq 'free.exe') { throw "Нет $from" }
            continue
        }
        $to = Join-Path $InstallDir $name
        if ((Test-Path $to) -and -not $Force) {
            $running = Get-Process -Name ([System.IO.Path]::GetFileNameWithoutExtension($name)) -ErrorAction SilentlyContinue
            if ($running) { throw "$to занят запущенным процессом — закройте его или добавьте -Force" }
        }
        Copy-Item -Path $from -Destination $to -Force
        Write-Ok "Установлен $to"
    }
}

function Add-ToUserPath {
    param([string]$Dir)

    $userPath = [Environment]::GetEnvironmentVariable('Path', 'User')
    if (-not $userPath) { $userPath = '' }
    $parts = $userPath.Split(';', [System.StringSplitOptions]::RemoveEmptyEntries)
    $already = $parts | Where-Object { $_.TrimEnd('\') -ieq $Dir.TrimEnd('\') }
    if (-not $already) {
        $newPath = if ($userPath.TrimEnd(';')) { "$($userPath.TrimEnd(';'));$Dir" } else { $Dir }
        [Environment]::SetEnvironmentVariable('Path', $newPath, 'User')
        Write-Ok "Каталог $Dir добавлен в PATH пользователя"
    } else {
        Write-Ok "Каталог $Dir уже есть в PATH пользователя"
    }
    if ($env:Path -notlike "*$Dir*") { $env:Path = "$Dir;$env:Path" }
}

Write-Host ''
Write-Host '  free — Freehand Rust' -ForegroundColor White
Write-Host ''

if ($FromBuild) {
    $src = (Resolve-Path $BuildDir).Path
    Write-Step "Ставлю из локальной сборки: $src"
    if (-not (Test-Path (Join-Path $src 'free.exe'))) {
        throw "В $src нет free.exe — сначала выполните: cargo build --release"
    }
    Copy-Binaries -SourceDir $src -InstallDir $InstallDir -Force:$Force
} else {
    $zip = Join-Path ([System.IO.Path]::GetTempPath()) ("freehand-" + [guid]::NewGuid().ToString('n') + '.zip')
    try {
        Get-ReleaseZip -Repo $Repo -Version $Version -Asset $AssetName -Destination $zip
        Install-FromZip -Zip $zip -InstallDir $InstallDir -Force:$Force
    } finally {
        Remove-Item -Path $zip -Force -ErrorAction SilentlyContinue
    }
}

if (-not $NoPath) { Add-ToUserPath -Dir $InstallDir }

$exe = Join-Path $InstallDir 'free.exe'
Write-Step 'Проверяю установку'
$version = & $exe --version
Write-Ok "Установлено: $version"

Write-Host ''
Write-Host '  Готово. Откройте новый терминал и наберите:' -ForegroundColor White
Write-Host '      free              # интерфейс' -ForegroundColor Gray
Write-Host '      free --help       # команды' -ForegroundColor Gray
Write-Host '      free doctor       # проверка окружения' -ForegroundColor Gray
Write-Host ''
