$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$workflow = Get-Content -LiteralPath (Join-Path $root '.github/workflows/installer.yml') -Raw
$publisher = Get-Content -LiteralPath (Join-Path $root 'scripts/publish-installer-release.ps1') -Raw
$shared = Get-Content -LiteralPath (Join-Path $root 'scripts/publish-versioned-release.ps1') -Raw
$retire = Get-Content -LiteralPath (Join-Path $root 'scripts/retire-versioned-releases.ps1') -Raw
$compatible = Get-Content -LiteralPath (Join-Path $root 'scripts/publish-compatible-manifest.ps1') -Raw
foreach ($marker in @('module-updater-v$updaterVersion', 'build-installer-source.ps1', 'EvoHime.iss', 'installer-content.tests.ps1', 'cancel-in-progress: false')) {
    if (-not $workflow.Contains($marker)) { throw "Installer workflow misses $marker" }
}
foreach ($marker in @('installer-v$Version', 'publish-versioned-release.ps1', 'retire-versioned-releases.ps1', 'gh release download $Tag')) {
    if (-not $publisher.Contains($marker)) { throw "Installer publisher misses $marker" }
}
foreach ($marker in @('--draft', '--draft=false', 'Get-FileHash', 'Refusing version rollback')) {
    if (-not $shared.Contains($marker)) { throw "Shared publisher misses $marker" }
}
if (-not $retire.Contains('--cleanup-tag') -or -not $retire.Contains('$keepVersion')) { throw 'Version retention missing.' }
if (-not $compatible.Contains('Refusing compatible set rollback')) { throw 'Compatible set rollback guard missing.' }
$iss = Get-Content -LiteralPath (Join-Path $root 'installer/EvoHime.iss') -Raw
if ($iss -notmatch 'updater\\EvoHimeUpdater\.exe') { throw 'Installer updater missing.' }
