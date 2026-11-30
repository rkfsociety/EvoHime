#Requires -Version 7
<#
.SYNOPSIS
Очистка логов и трейсов установленной EvoHime.

.DESCRIPTION
Удаляет логи (logs\, включая model-trace), журнал транзакций обновления
(update-state\) и локальные бэкапы базы. Базы данных (events.db, hive.db),
настройки (shell\), runtime и tools не затрагиваются.

.PARAMETER DryRun
Показать, что будет удалено, без удаления.

.PARAMETER IncludeDatabaseBackups
Дополнительно удалить events.db.bak и hive.db.pre-migrate.bak.

.EXAMPLE
pwsh -File .\scripts\clean-installer-logs.ps1 -DryRun
#>
[CmdletBinding()]
param(
    [switch]$DryRun,
    [switch]$IncludeDatabaseBackups
)

$ErrorActionPreference = 'Stop'

$dataDir = Join-Path $env:LOCALAPPDATA 'EvoHime'
if (-not (Test-Path -LiteralPath $dataDir)) {
    Write-Output "Каталог данных не найден: $dataDir"
    exit 0
}

# Каталоги, удаляемые целиком
$logDirs = @(
    'logs',
    'update-state'
)

# Файлы, удаляемые по имени
$logFiles = @(
    'logs\*.jsonl'
)

$targets = @()
foreach ($dir in $logDirs) {
    $path = Join-Path $dataDir $dir
    if (Test-Path -LiteralPath $path) {
        $targets += Get-ChildItem -LiteralPath $path -Force -Recurse -File
    }
}

$targets += Get-ChildItem -LiteralPath $dataDir -File -Filter '*.jsonl' -Force -ErrorAction SilentlyContinue

if ($IncludeDatabaseBackups) {
    $targets += Get-ChildItem -LiteralPath $dataDir -File -Filter '*.bak' -Force -ErrorAction SilentlyContinue
}

# Дедупликация по полному пути
$targets = @($targets | Sort-Object FullName -Unique)

if ($targets.Count -eq 0) {
    Write-Output 'Логи и трейсы не найдены — чистить нечего.'
    exit 0
}

$totalBytes = ($targets | Measure-Object -Property Length -Sum).Sum
Write-Output ('Найдено {0} файл(ов), {1:N1} МБ:' -f $targets.Count, ($totalBytes / 1MB))
foreach ($t in $targets) {
    Write-Output ('  {0}  ({1:N0} КБ)' -f $t.FullName.Substring($dataDir.Length + 1), ($t.Length / 1KB))
}

if ($DryRun) {
    Write-Output 'DryRun: ничего не удалено.'
    exit 0
}

# Проверка: не запущена ли установленная Ева — её файлы могут быть заняты
$running = Get-Process -ErrorAction SilentlyContinue | Where-Object { $_.Path -like "$dataDir*" }
if ($running) {
    Write-Warning 'EvoHime запущена. Логи могут быть заняты; сначала останови приложение.'
    $running | Select-Object ProcessName, Id | Format-Table | Out-String | Write-Warning
    exit 1
}

$removed = 0
$failed = 0
foreach ($t in $targets) {
    try {
        Remove-Item -LiteralPath $t.FullName -Force
        $removed++
    } catch {
        $failed++
        Write-Warning "Не удалось удалить $($t.FullName): $($_.Exception.Message)"
    }
}

# Убрать опустевшие подкаталоги (например, logs\2026-11-30)
foreach ($dir in $logDirs) {
    $path = Join-Path $dataDir $dir
    if (Test-Path -LiteralPath $path) {
        Get-ChildItem -LiteralPath $path -Directory -Recurse -Force |
            Sort-Object FullName -Descending |
            Where-Object { -not (Get-ChildItem -LiteralPath $_.FullName -Force) } |
            Remove-Item -Force
    }
}

$freedBytes = ($targets | Where-Object { -not (Test-Path -LiteralPath $_.FullName) } | Measure-Object -Property Length -Sum).Sum
Write-Output ('Удалено {0} из {1} файл(ов), освобождено {2:N1} МБ.' -f $removed, $targets.Count, ($freedBytes / 1MB))
if ($failed -gt 0) {
    Write-Warning "Не удалено: $failed. Возможно, файлы заняты запущенным приложением."
    exit 1
}
