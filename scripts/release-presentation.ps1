# Human-facing release metadata. Technical tags and manifest schemas stay fixed.
function Get-EvoHimeModuleLabel {
    param([Parameter(Mandatory)] [string]$Module)
    $labels = @{
        'shell-host' = 'Оболочка Windows'; 'ui-bundle' = 'Интерфейс приложения'
        'core' = 'Ядро агента'; 'core-assets' = 'Системные материалы'
        'supervisor' = 'Диспетчер процессов'; 'cli' = 'Командный клиент'
        'analysis-worker' = 'Аналитический модуль'; 'listener' = 'Голосовой модуль'
        'listener-runtime' = 'Распознавание речи'; 'transaction' = 'Безопасная замена файлов'
        'verifier' = 'Проверка целостности'; 'updater' = 'Центр обновлений'
        'hive' = 'Улей'; 'evals' = 'Оценка моделей'; 'media-voice' = 'Изображения и голос'
        'research' = 'Поиск и браузер'; 'remote-a2a' = 'Удалённые агенты'
        'ambient' = 'Фоновые задачи'; 'computer-use' = 'Управление компьютером'
        'workflow-engine' = 'Рабочие сценарии'; 'rag-memory' = 'Поиск и память'
        'tools-workspace' = 'Файлы и Git'; 'tools-exec' = 'Выполнение команд'
        'model-adapters' = 'Адаптеры моделей'; 'model-router' = 'Маршрутизация моделей'
        'installer' = 'Установщик Windows'; 'compatibility' = 'Совместимость компонентов'
    }
    if ($labels.ContainsKey($Module)) { return $labels[$Module] }
    return $Module
}

function Get-EvoHimeReleaseTitle {
    param(
        [Parameter(Mandatory)] [string]$Module,
        [Parameter(Mandatory)] [ValidatePattern('^\d+\.\d+\.\d+$')] [string]$Version
    )
    return "EvoHime · $(Get-EvoHimeModuleLabel $Module) · v$Version"
}

function New-EvoHimeModuleReleaseNotes {
    param(
        [Parameter(Mandatory)] [string]$Module,
        [Parameter(Mandatory)] [ValidatePattern('^\d+\.\d+\.\d+$')] [string]$Version,
        [AllowEmptyString()] [string]$Summary = '',
        [string[]]$Changes = @(),
        [AllowEmptyString()] [string]$Artifact = '',
        [long]$Size = 0,
        [AllowEmptyString()] [string]$Sha256 = '',
        [AllowEmptyString()] [string]$RunUrl = ''
    )
    $lines = [System.Collections.Generic.List[string]]::new()
    $lines.Add('## Что нового')
    foreach ($change in $Changes) {
        if ([string]::IsNullOrWhiteSpace($change)) { continue }
        $text = ($change.Trim() -replace '^[-*•]\s+', '')
        $lines.Add("- $text")
    }
    if ($lines.Count -eq 1) { $lines.Add('- Обновлён комплект поставки компонента.') }
    $lines.Add('')
    $lines.Add('## Назначение')
    $lines.Add($(if ($Summary.Trim()) { $Summary.Trim() } else { Get-EvoHimeModuleLabel $Module }))
    $lines.Add('Этот компонент обновляется через центр обновлений EvoHime; для новой установки используйте актуальный установщик Windows.')
    $lines.Add('')
    $lines.Add('## Файлы и проверка')
    $lines.Add(('- Версия: `{0}`' -f $Version))
    if ($Artifact -and $Size -gt 0) {
        $lines.Add(('- Файл: `{0}` ({1} байт)' -f $Artifact, $Size))
    }
    if ($Sha256 -match '^[a-fA-F0-9]{64}$') {
        $lines.Add(('- SHA-256: `{0}`' -f $Sha256))
    }
    if ($RunUrl -match '^https://github\.com/[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+/actions/runs/\d+$') {
        $lines.Add("- [Проверки и сборка GitHub Actions]($RunUrl)")
    }
    return ($lines -join "`n") + "`n"
}

function Assert-EvoHimeReleasePresentationEdit {
    param([Parameter(Mandatory)]$Before, [Parameter(Mandatory)]$After,
          [Parameter(Mandatory)][string]$Title, [Parameter(Mandatory)][string]$Body)
    if ($Before.id -ne $After.id -or $Before.tag_name -ne $After.tag_name -or
        $Before.target_commitish -ne $After.target_commitish -or
        $Before.draft -ne $After.draft -or $Before.prerelease -ne $After.prerelease -or
        $Title -cne $After.name -or $Body.TrimEnd() -cne ([string]$After.body).TrimEnd()) {
        throw "Release presentation edit did not preserve identity: $($Before.tag_name)"
    }
    $beforeAssets = @($Before.assets | ForEach-Object { "$($_.id):$($_.name):$($_.size):$($_.digest)" } | Sort-Object)
    $afterAssets = @($After.assets | ForEach-Object { "$($_.id):$($_.name):$($_.size):$($_.digest)" } | Sort-Object)
    if (($beforeAssets -join '|') -cne ($afterAssets -join '|')) {
        throw "Release asset metadata changed: $($Before.tag_name)"
    }
}

# Only refresh metadata for components already proven by the compatible
# manifest. Never recreate, delete, retag or upload assets to a release here.
function Update-EvoHimeCompatibleReleasePresentation {
    param(
        [Parameter(Mandatory)][string]$Repository,
        [Parameter(Mandatory)]$Manifest
    )
    $rows = @(Invoke-GhWithRetry -FailureMessage 'Cannot list releases for presentation refresh.' -Command {
        gh api --paginate "repos/$Repository/releases?per_page=100" --jq '.[] | @json'
    })
    $byTag = @{}
    foreach ($line in (($rows | ForEach-Object { $_ }) -join "`n") -split "`r?`n") {
        if ([string]::IsNullOrWhiteSpace($line)) { continue }
        $entry = $line | ConvertFrom-Json
        if ($entry.tag_name) { $byTag[[string]$entry.tag_name] = $entry }
    }
    foreach ($component in $Manifest.components) {
        $module = [string]$component.id
        $version = [string]$component.version
        $tag = [string]$component.release_tag
        if ($module -notmatch '^[a-z0-9][a-z0-9-]*$' -or
            $version -notmatch '^\d+\.\d+\.\d+$' -or $tag -cne "module-$module-v$version") {
            throw 'Invalid component release identity for presentation refresh.'
        }
        $release = $byTag[$tag]
        if ($null -eq $release) { throw "Cannot find compatible release: $tag" }
        if ($release.tag_name -cne $tag -or $release.draft -or $release.prerelease -or
            -not ($release.assets | Where-Object name -eq $component.manifest_asset)) {
            throw "Release metadata is not compatible: $tag"
        }
        if ($component.artifact) {
            $artifact = @($release.assets | Where-Object name -eq $component.artifact)
            if ($artifact.Count -ne 1 -or $artifact[0].size -ne [long]$component.size -or
                ($artifact[0].digest -and $artifact[0].digest -ne "sha256:$($component.sha256)")) {
                throw "Release artifact identity mismatch: $tag"
            }
        }
        $runUrl = ''
        $runMatch = [regex]::Match([string]$release.body,
            "https://github\.com/$([regex]::Escape($Repository))/actions/runs/\d+")
        if ($runMatch.Success) { $runUrl = $runMatch.Value }
        $title = Get-EvoHimeReleaseTitle -Module $module -Version $version
        $body = New-EvoHimeModuleReleaseNotes -Module $module -Version $version -Summary ([string]$component.summary) `
            -Changes @($component.changes) -Artifact ([string]$component.artifact) -Size ([long]$component.size) `
            -Sha256 ([string]$component.sha256) -RunUrl $runUrl
        if ($release.name -ceq $title -and ([string]$release.body).TrimEnd() -ceq $body.TrimEnd()) { continue }
        $request = Join-Path $env:RUNNER_TEMP ("release-presentation-" + [guid]::NewGuid().ToString('N') + '.json')
        try {
            @{ name = $title; body = $body } | ConvertTo-Json -Depth 3 | Set-Content -LiteralPath $request -Encoding utf8NoBOM
            $edited = @(Invoke-GhWithRetry -FailureMessage "Cannot update release presentation $tag." -Command {
                gh api --method PATCH "repos/$Repository/releases/$($release.id)" --input $request
            })
            $updated = ($edited -join "`n") | ConvertFrom-Json
            Assert-EvoHimeReleasePresentationEdit -Before $release -After $updated -Title $title -Body $body
            Write-Host "Updated release presentation: $tag"
        } finally {
            Remove-Item -LiteralPath $request -Force -ErrorAction SilentlyContinue
        }
    }
}
