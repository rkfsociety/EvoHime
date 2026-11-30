#Requires -Version 7.0
param(
  # Только показать, что будет удалено, без изменения файлов.
  [switch]$DryRun
)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

# Обрезает release-notes/<модуль>.md до секции текущей версии из
# release-versions/<модуль>.md. Старые секции никогда не используются:
# module-release.ps1 переносит в релиз только секцию итоговой версии, а сами
# релизы модулей на GitHub остаются только свежие.

$repoRoot = Split-Path -Parent $PSScriptRoot
$manifest = Get-Content -LiteralPath (Join-Path $repoRoot 'modules.manifest.json') -Raw | ConvertFrom-Json

$trimmed = 0
$kept = 0
$missing = 0

foreach ($mod in $manifest.modules) {
  $id = [string]$mod.id
  $versionPath = Join-Path $repoRoot ([string]$mod.version_file)
  if (-not (Test-Path -LiteralPath $versionPath -PathType Leaf)) { continue }
  $version = (Get-Content -LiteralPath $versionPath -Raw).Trim()
  if ($version -notmatch '^\d+\.\d+\.\d+$') { continue }

  $notesPath = Join-Path $repoRoot "release-notes/$id.md"
  if (-not (Test-Path -LiteralPath $notesPath -PathType Leaf)) { continue }

  $lines = @(Get-Content -LiteralPath $notesPath)
  $headerIndex = -1
  for ($i = 0; $i -lt $lines.Count; $i++) {
    if ($lines[$i] -match "^##\s+$([regex]::Escape($version))\s*$") {
      $headerIndex = $i
      break
    }
  }
  if ($headerIndex -lt 0) {
    Write-Warning "release-notes/$id.md has no '## $version' section; skipped."
    continue
  }

  # Секция текущей версии идёт до следующего заголовка (или конца файла);
  # всё остальное — история прошлых версий, которая нигде не используется.
  $endIndex = $lines.Count
  for ($i = $headerIndex + 1; $i -lt $lines.Count; $i++) {
    if ($lines[$i] -match '^##\s') {
      $endIndex = $i
      break
    }
  }

  $after = (($lines[$headerIndex..($endIndex - 1)] -join "`n")).TrimEnd() + "`n"
  $before = (Get-Content -LiteralPath $notesPath -Raw)
  if ($before -eq $after) {
    $kept++
    continue
  }

  $removedCount = @($lines | Where-Object { $_ -match '^##\s+\d+\.\d+\.\d+\s*$' }).Count - 1
  if ($DryRun) {
    Write-Host ("dry-run: release-notes/{0}.md would drop {1} stale version section(s), keeping only '## {2}'." -f $id, $removedCount, $version)
  } else {
    Set-Content -LiteralPath $notesPath -Value $after -Encoding utf8NoBOM -NoNewline
    Write-Host ("trimmed: release-notes/{0}.md -> {1} stale version section(s) removed, kept '## {2}'." -f $id, $removedCount, $version)
  }
  $trimmed++
}

$mode = if ($DryRun) { 'dry-run' } else { 'done' }
Write-Host ("release-notes trim {0}: {1} file(s) trimmed, {2} already current, {3} without the current version section." -f $mode, $trimmed, $kept, $missing)
