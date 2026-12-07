<#
.SYNOPSIS
Собирает один или несколько опубликованных модулей EvoHime локально.

.EXAMPLE
pwsh -NoProfile -File .\scripts\build-module.ps1 -Module hive

.EXAMPLE
pwsh -NoProfile -File .\scripts\build-module.ps1 -Module core,ui-bundle -Configuration Release
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory)] [string[]]$Module,
    [ValidateSet('Debug', 'Release')] [string]$Configuration = 'Debug',
    [string]$OutputRoot = (Join-Path $PSScriptRoot '..\.evohime-native\local-modules'),
    [ValidateSet('small', 'base', 'tiny')] [string[]]$ListenerRungs = @('tiny'),
    [switch]$SourceOnly
)

$ErrorActionPreference = 'Stop'
if ($PSVersionTable.PSVersion.Major -lt 7) {
    throw 'Нужен PowerShell 7 или новее. Run: pwsh -NoProfile -File .\scripts\build-module.ps1 -Module hive'
}

$repoRoot = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
$scriptsRoot = Join-Path $repoRoot 'scripts'
$electronRoot = Join-Path $repoRoot 'desktop\evohime-electron'
. (Join-Path $scriptsRoot 'ensure-electron-deps.ps1')

$outputCandidate = if ([System.IO.Path]::IsPathRooted($OutputRoot)) {
    $OutputRoot
} else {
    Join-Path $repoRoot $OutputRoot
}
$resolvedOutputRoot = [System.IO.Path]::GetFullPath($outputCandidate)
if ($resolvedOutputRoot.TrimEnd('\', '/') -eq $repoRoot.TrimEnd('\', '/')) {
    throw 'OutputRoot нельзя указывать в корень репозитория.'
}

$manifestPath = Join-Path $repoRoot 'modules.manifest.json'
$manifest = Get-Content -LiteralPath $manifestPath -Raw | ConvertFrom-Json
$knownModules = @($manifest.modules | ForEach-Object { ([string]$_.id).ToLowerInvariant() })

# Cargo package/bin pairs mirror the package inputs in the module workflows.
$cargoRecipes = @{
    'core' = @{ Package = 'evohime-core'; Binary = 'evohime-core' }
    'supervisor' = @{ Package = 'evohime-supervisor'; Binary = 'evohime-supervisor' }
    'analysis-worker' = @{ Package = 'evohime-supervisor'; Binary = 'evohime-analysis-worker' }
    'cli' = @{ Package = 'evohime-cli'; Binary = 'eva' }
    'listener' = @{ Package = 'evohime-listener'; Binary = 'evohime-listener' }
    'transaction' = @{ Package = 'evohime-updater'; Binary = 'evohime-transaction' }
    'verifier' = @{ Package = 'evohime-receipts'; Binary = 'evohime-verify' }
    'hive' = @{ Package = 'evohime-hive'; Binary = 'evohime-hive-daemon' }
    'evals' = @{ Package = 'evohime-evals-service'; Binary = 'evohime-evals' }
    'media-voice' = @{ Package = 'evohime-media-voice'; Binary = 'evohime-media-voice' }
    'research' = @{ Package = 'evohime-research'; Binary = 'evohime-research' }
    'remote-a2a' = @{ Package = 'evohime-remote'; Binary = 'evohime-remote' }
    'ambient' = @{ Package = 'evohime-ambient'; Binary = 'evohime-ambient' }
    'computer-use' = @{ Package = 'evohime-computer-use'; Binary = 'evohime-computer-use' }
    'workflow-engine' = @{ Package = 'evohime-workflow'; Binary = 'evohime-workflow' }
    'rag-memory' = @{ Package = 'evohime-rag-memory'; Binary = 'evohime-rag-memory' }
    'tools-workspace' = @{ Package = 'evohime-tools-workspace'; Binary = 'evohime-tools-workspace' }
    'tools-exec' = @{ Package = 'evohime-tools-exec'; Binary = 'evohime-tools-exec' }
    'model-adapters' = @{ Package = 'evohime-model-adapters'; Binary = 'evohime-model-adapters' }
    'model-router' = @{ Package = 'evohime-model-router'; Binary = 'evohime-model-router' }
}
$customRecipes = @('core-assets', 'listener-runtime', 'ui-bundle', 'shell-host', 'updater', 'installer')
$unmappedModules = @($knownModules | Where-Object {
    -not $cargoRecipes.ContainsKey($_) -and $_ -notin $customRecipes
})
if ($unmappedModules.Count -gt 0) {
    throw "Для модулей из modules.manifest.json не заданы локальные рецепты: $($unmappedModules -join ', ')"
}

function Invoke-ProjectBuildCommand {
    param([string]$Command, [string[]]$Arguments, [string]$WorkingDirectory = $repoRoot)
    Invoke-LocalBuildCommand -Command $Command -Arguments $Arguments -WorkingDirectory $WorkingDirectory
}

function Get-ModuleOutputDirectory {
    param([string]$ModuleId)
    $path = Join-Path $resolvedOutputRoot $ModuleId
    New-Item -ItemType Directory -Force -Path $path | Out-Null
    return $path
}

function Compress-ModuleDirectory {
    param([string]$SourceDirectory, [string]$DestinationArchive)
    if (-not (Test-Path -LiteralPath $SourceDirectory -PathType Container)) {
        throw "Каталог результатов сборки не найден: $SourceDirectory"
    }
    $destinationDirectory = Split-Path -Parent $DestinationArchive
    New-Item -ItemType Directory -Force -Path $destinationDirectory | Out-Null
    if (Test-Path -LiteralPath $DestinationArchive -PathType Leaf) {
        Remove-Item -LiteralPath $DestinationArchive -Force
    }
    Compress-Archive -Path (Join-Path $SourceDirectory '*') -DestinationPath $DestinationArchive -CompressionLevel Optimal
}

function Build-CargoModule {
    param([string]$ModuleId, [hashtable]$Recipe)
    $arguments = @('build', '--locked', '-p', $Recipe.Package, '--bin', $Recipe.Binary)
    if ($Configuration -eq 'Release') { $arguments += '--release' }
    Invoke-ProjectBuildCommand -Command 'cargo' -Arguments $arguments

    $profile = $Configuration.ToLowerInvariant()
    $binaryName = if ($env:OS -eq 'Windows_NT') { "$($Recipe.Binary).exe" } else { $Recipe.Binary }
    $builtBinary = Join-Path $repoRoot "target\$profile\$binaryName"
    if (-not (Test-Path -LiteralPath $builtBinary -PathType Leaf)) {
        throw "Cargo завершился успешно, но артефакт не найден: $builtBinary"
    }

    $moduleOutput = Get-ModuleOutputDirectory -ModuleId $ModuleId
    $copyPath = Join-Path $moduleOutput $binaryName
    Copy-Item -LiteralPath $builtBinary -Destination $copyPath -Force
    Write-Output "Собран модуль '$ModuleId': $copyPath"
}

foreach ($rawModule in $Module) {
    $moduleId = $rawModule.Trim().ToLowerInvariant()
    if ($knownModules -notcontains $moduleId) {
        throw "Неизвестный модуль '$rawModule'. Проверь modules.manifest.json."
    }

    if ($cargoRecipes.ContainsKey($moduleId)) {
        Build-CargoModule -ModuleId $moduleId -Recipe $cargoRecipes[$moduleId]
        continue
    }

    $moduleOutput = Get-ModuleOutputDirectory -ModuleId $moduleId
    switch ($moduleId) {
        'core-assets' {
            $manifestPath = Join-Path $repoRoot 'assets\core-assets\manifest.json'
            if (-not (Test-Path -LiteralPath $manifestPath -PathType Leaf)) {
                throw "Не найден манифест core-assets: $manifestPath"
            }
            $assetsManifest = Get-Content -LiteralPath $manifestPath -Raw | ConvertFrom-Json
            if ($assetsManifest.schema -ne 'evohime.core-assets.v1') {
                throw "Неожиданная схема core-assets: $($assetsManifest.schema)"
            }
            $archive = Join-Path $moduleOutput 'core-assets.zip'
            if (Test-Path -LiteralPath $archive -PathType Leaf) { Remove-Item -LiteralPath $archive -Force }
            Compress-Archive -Path (Join-Path $repoRoot 'assets\core-assets\*') -DestinationPath $archive -CompressionLevel Optimal
            Write-Output "Собран модуль '$moduleId': $archive"
        }
        'listener-runtime' {
            $listenerOutput = Join-Path $moduleOutput 'runtime'
            & (Join-Path $scriptsRoot 'build-listener-runtime.ps1') -OutputPath $listenerOutput -Rungs $ListenerRungs
            Write-Output "Собран модуль '$moduleId': $listenerOutput (rungs: $($ListenerRungs -join ', '))"
        }
        'ui-bundle' {
            Ensure-ElectronDependencies -ElectronRoot $electronRoot
            Invoke-ProjectBuildCommand -Command 'npm' -Arguments @('run', 'build') -WorkingDirectory $electronRoot
            $archive = Join-Path $moduleOutput 'ui-bundle.zip'
            Compress-ModuleDirectory -SourceDirectory (Join-Path $electronRoot 'out\ui-bundle') -DestinationArchive $archive
            Write-Output "Собран модуль '$moduleId': $archive"
        }
        'shell-host' {
            Ensure-ElectronDependencies -ElectronRoot $electronRoot
            Invoke-ProjectBuildCommand -Command 'npm' -Arguments @('run', 'build') -WorkingDirectory $electronRoot
            Invoke-ProjectBuildCommand -Command 'npm' -Arguments @('run', 'package:from-build') -WorkingDirectory $electronRoot
            $archive = Join-Path $moduleOutput 'shell-host.zip'
            Compress-ModuleDirectory -SourceDirectory (Join-Path $electronRoot 'release\win-unpacked') -DestinationArchive $archive
            Write-Output "Собран модуль '$moduleId': $archive"
        }
        'updater' {
            $updaterRecipe = @{ Package = 'evohime-update-agent'; Binary = 'evohime-updater' }
            Build-CargoModule -ModuleId $moduleId -Recipe $updaterRecipe
            Ensure-ElectronDependencies -ElectronRoot $electronRoot
            Invoke-ProjectBuildCommand -Command 'npm' -Arguments @('run', 'build:updater') -WorkingDirectory $electronRoot
            Invoke-ProjectBuildCommand -Command 'npm' -Arguments @('run', 'package:updater:from-build') -WorkingDirectory $electronRoot

            $profile = $Configuration.ToLowerInvariant()
            $binaryName = if ($env:OS -eq 'Windows_NT') { 'evohime-updater.exe' } else { 'evohime-updater' }
            $binaryPath = Join-Path $repoRoot "target\$profile\$binaryName"
            if (-not (Test-Path -LiteralPath $binaryPath -PathType Leaf)) { throw "Updater executable не найден: $binaryPath" }
            $updaterUi = Join-Path $electronRoot 'release-updater\win-unpacked'
            if (-not (Test-Path -LiteralPath (Join-Path $updaterUi 'EvoHimeUpdater.exe') -PathType Leaf)) {
                throw "Electron updater package не найден: $updaterUi"
            }

            $packageStage = Join-Path ([System.IO.Path]::GetTempPath()) "evohime-updater-module-$([guid]::NewGuid().ToString('N'))"
            try {
                $packageUpdaterUi = Join-Path $packageStage 'updater'
                New-Item -ItemType Directory -Force -Path $packageUpdaterUi | Out-Null
                Copy-Item -LiteralPath $binaryPath -Destination (Join-Path $packageStage $binaryName) -Force
                Get-ChildItem -LiteralPath $updaterUi -Force | Copy-Item -Destination $packageUpdaterUi -Recurse -Force
                $archive = Join-Path $moduleOutput 'updater.zip'
                Compress-ModuleDirectory -SourceDirectory $packageStage -DestinationArchive $archive
                Write-Output "Собран модуль '$moduleId': $archive"
            }
            finally {
                if (Test-Path -LiteralPath $packageStage -PathType Container) {
                    Remove-Item -LiteralPath $packageStage -Recurse -Force
                }
            }
        }
        'installer' {
            $updaterArchive = Join-Path $resolvedOutputRoot 'updater\updater.zip'
            if (-not (Test-Path -LiteralPath $updaterArchive -PathType Leaf)) {
                Write-Host 'Installer зависит от updater; сначала собираю локальный модуль updater Release.'
                & $PSCommandPath -Module updater -Configuration Release -OutputRoot $resolvedOutputRoot
            }
            if (-not (Test-Path -LiteralPath $updaterArchive -PathType Leaf)) {
                throw "Для installer нужен updater archive: $updaterArchive"
            }

            $updaterVersion = (Get-Content -LiteralPath (Join-Path $repoRoot 'release-versions\updater.txt') -Raw).Trim()
            $sourcePath = Join-Path $moduleOutput 'installer-source'
            & (Join-Path $scriptsRoot 'build-installer-source.ps1') -UpdaterArchivePath $updaterArchive -OutputPath $sourcePath -UpdaterVersion $updaterVersion
            if ($SourceOnly) {
                Write-Output "Собран installer source: $sourcePath"
                continue
            }

            $iscc = Get-Command 'ISCC.exe' -ErrorAction SilentlyContinue
            if (-not $iscc) {
                $programFilesX86 = [Environment]::GetFolderPath('ProgramFilesX86')
                $candidate = Join-Path $programFilesX86 'Inno Setup 6\ISCC.exe'
                if (Test-Path -LiteralPath $candidate -PathType Leaf) { $iscc = Get-Item -LiteralPath $candidate }
            }
            if (-not $iscc) {
                throw "Installer source собран: $sourcePath. Для Setup.exe установи Inno Setup 6 или повтори с -SourceOnly."
            }

            $setupOutput = Join-Path $moduleOutput 'output'
            New-Item -ItemType Directory -Force -Path $setupOutput | Out-Null
            $installerVersion = (Get-Content -LiteralPath (Join-Path $repoRoot 'release-versions\installer.txt') -Raw).Trim()
            Invoke-ProjectBuildCommand -Command $iscc.Source -Arguments @(
                "/O$setupOutput",
                "/DSourceDir=$sourcePath",
                "/DAppVersion=$installerVersion",
                (Join-Path $repoRoot 'installer\EvoHime.iss')
            ) -WorkingDirectory $repoRoot
            Write-Output "Собран модуль '$moduleId': $(Join-Path $setupOutput 'EvoHime-Setup.exe')"
        }
        default { throw "Для модуля '$moduleId' пока нет локального рецепта сборки." }
    }
}
