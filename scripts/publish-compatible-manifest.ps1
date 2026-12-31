[CmdletBinding()]
param(
    [switch]$GenerateOnly,
    [switch]$PublishOnly,
    [switch]$AllowIncomplete
)

$ErrorActionPreference = 'Stop'
if ($GenerateOnly -and $PublishOnly) {
    throw 'Параметры -GenerateOnly и -PublishOnly нельзя использовать одновременно.'
}
if ($AllowIncomplete -and -not $GenerateOnly) { throw 'AllowIncomplete разрешён только при генерации.' }
if (-not $env:GH_TOKEN) { throw 'GH_TOKEN is required.' }
if (-not $env:GITHUB_REPOSITORY) { throw 'GITHUB_REPOSITORY is required.' }

. (Join-Path $PSScriptRoot 'gh-retry.ps1')
. (Join-Path $PSScriptRoot 'compatible-manifest-contract.ps1')
. (Join-Path $PSScriptRoot 'release-presentation.ps1')

$output = Join-Path $env:RUNNER_TEMP 'evohime.compatible.json'

$modulesManifestPath = Join-Path $PSScriptRoot '..\modules.manifest.json'
if (-not (Test-Path -LiteralPath $modulesManifestPath -PathType Leaf)) {
    throw "Не найден modules.manifest.json: $modulesManifestPath"
}
$modulesManifest = Get-Content -LiteralPath $modulesManifestPath -Raw -Encoding utf8 | ConvertFrom-Json
$moduleIds = @($modulesManifest.modules | Where-Object { $_.id -ne 'installer' } | ForEach-Object { [string]$_.id })
if ($moduleIds.Count -eq 0) {
    throw 'В modules.manifest.json не найдено ни одного модуля.'
}
$expectedVersions = @{}
foreach ($module in $moduleIds) {
    if ($module -notmatch '^[a-z0-9-]+$' -or $expectedVersions.ContainsKey($module)) {
        throw "Некорректный или дублирующийся модуль в modules.manifest.json: $module"
    }
    $versionFile = Join-Path $PSScriptRoot "..\release-versions\$module.txt"
    if (-not (Test-Path -LiteralPath $versionFile -PathType Leaf)) { throw "Не найден файл версии модуля: $module" }
    $expected = (Get-Content -LiteralPath $versionFile -Raw -Encoding utf8).Trim()
    if ($null -eq (Parse-Version $expected)) { throw "Некорректная ожидаемая версия ${module}: $expected" }
    $expectedVersions[$module] = $expected
}

if (-not $PublishOnly) {
# Never reuse a previous generation on a deferred automatic invocation.
if (Test-Path -LiteralPath $output -PathType Leaf) { Remove-Item -LiteralPath $output -Force }
$releasePages = Invoke-WithRetry -FailureMessage 'Не удалось получить список модульных релизов.' -Command {
    $rawPages = Invoke-GhRaw -Command {
        gh api --paginate --slurp "repos/$env:GITHUB_REPOSITORY/releases?per_page=100"
    }
    $jsonText = ($rawPages | ForEach-Object { "$_" }) -join "`n"
    if ([string]::IsNullOrWhiteSpace($jsonText)) {
        throw 'Пустой ответ GitHub API при получении списка релизов.'
    }
    return ,@($jsonText | ConvertFrom-Json)
}
function Flatten-ReleasePages($value) {
    foreach ($item in @($value)) {
        if ($item -is [System.Array]) {
            Flatten-ReleasePages $item
        } elseif ($null -ne $item) {
            $item
        }
    }
}
$releases = @(Flatten-ReleasePages $releasePages)

function Get-ModuleRelease([string]$module) {
    $expected = [string]$expectedVersions[$module]
    $selected = Select-ExactModuleRelease -Module $module -ExpectedVersion $expected -Releases $releases
    if ($null -ne $selected) { return $selected }
    # Publication may not yet be visible in the paginated list. Query only the
    # exact tag; allow a genuine not-found response, not a network/API error.
    $tag = "module-$module-v$expected"
    $directJson = Invoke-GhWithRetry -AllowNotFound -FailureMessage "Не удалось проверить точную версию $tag." -Command {
        gh api "repos/$env:GITHUB_REPOSITORY/releases/tags/$tag"
    }
    if ($null -eq $directJson) { $global:LASTEXITCODE = 0; return $null }
    $directRelease = ($directJson | Out-String) | ConvertFrom-Json
    if ($null -eq $directRelease -or [string]$directRelease.tag_name -cne $tag) {
        throw "GitHub API вернул неверный релиз для $tag."
    }
    return (Select-ExactModuleRelease -Module $module -ExpectedVersion $expected -Releases @($directRelease))
}

$selectedReleases = @{}
$missing = [System.Collections.Generic.List[string]]::new()
foreach ($module in $moduleIds) {
    $exact = Get-ModuleRelease $module
    if ($null -eq $exact) {
        [void]$missing.Add("module-$module-v$($expectedVersions[$module])")
    } else {
        $selectedReleases[$module] = $exact
    }
}
if ($missing.Count -gt 0) {
    $reason = "Совместимый комплект ещё не готов: отсутствуют точные релизы $($missing -join ', '). Предыдущий комплект сохранён."
    if ($AllowIncomplete) {
        Write-Warning $reason
        if ($env:GITHUB_OUTPUT) { 'ready=false' >> $env:GITHUB_OUTPUT }
        $global:LASTEXITCODE = 0
        return
    }
    throw $reason
}

function Get-Asset($release, [string]$name) {
    $asset = @($release.assets | Where-Object { $_.name -eq $name }) | Select-Object -First 1
    if ($null -eq $asset) { throw "В релизе $($release.tag_name) отсутствует asset $name." }
    return $asset
}

function Read-AssetJson($asset) {
    $headers = @{
        Authorization = "Bearer $env:GH_TOKEN"
        Accept = 'application/octet-stream'
        'X-GitHub-Api-Version' = '2022-11-28'
        'User-Agent' = 'EvoHime-compatible-manifest'
    }
    return Invoke-WithRetry -FailureMessage "Не удалось загрузить asset $($asset.name)." -Command {
        Invoke-RestMethod -Uri $asset.url -Headers $headers
    }
}

function Normalize-StringArray($value, [string]$field, [string]$module) {
    $result = [System.Collections.Generic.List[string]]::new()
    # Не даём PowerShell развернуть пустой результат функции в $null.
    # Коллекция возвращается одним pipeline-объектом, а в JSON превращается
    # в настоящий [] даже при отсутствии исходного поля.
    if ($null -eq $value) { return ,$result }
    foreach ($item in @($value)) {
        if ($null -eq $item) {
            throw "Некорректное поле $field в manifest модуля ${module}: null-элемент недопустим."
        }
        if ($item -isnot [string]) {
            throw "Некорректное поле $field в manifest модуля ${module}: ожидался массив строк."
        }
        [void]$result.Add([string]$item)
    }
    return ,$result
}

$components = foreach ($module in $moduleIds) {
    $release = $selectedReleases[$module]
    $manifestAssetName = if ($module -eq 'listener-runtime') { 'listener-runtime.json' } else { "$module.manifest.json" }
    $manifestAsset = Get-Asset $release $manifestAssetName
    $moduleManifest = Read-AssetJson $manifestAsset
    if ($moduleManifest.module -ne $module -or [string]$moduleManifest.version -cne [string]$expectedVersions[$module] -or $null -eq (Parse-Version ([string]$moduleManifest.version))) {
        throw "Некорректный manifest модуля $module в релизе $($release.tag_name)."
    }
    if ($module -eq 'listener-runtime') {
        # Both readers need the same schema, role/rung metadata and immutable assets.
        if ($moduleManifest.schema -ne 1 -or $release.tag_name -ne "module-listener-runtime-v$($moduleManifest.version)" -or
            @($moduleManifest.files).Count -eq 0 -or @($moduleManifest.models).Count -eq 0 -or
            @($moduleManifest.files | Where-Object { $_.role -eq 'whisper_dll' }).Count -eq 0) {
            throw 'Некорректная схема или версия listener-runtime.'
        }
        $runtimeNames = [System.Collections.Generic.HashSet[string]]::new([StringComparer]::OrdinalIgnoreCase)
        foreach ($entry in @($moduleManifest.files) + @($moduleManifest.models)) {
            $name = [string]$entry.name
            if ([string]::IsNullOrWhiteSpace($name) -or $name.Length -gt 260 -or $name -match '[\\:]|\.\.|^/|/$' -or
                -not $runtimeNames.Add($name) -or [int64]$entry.size -le 0 -or
                [string]$entry.sha256 -notmatch '^[0-9a-fA-F]{64}$') {
                throw "Некорректная запись listener-runtime: $name"
            }
            $asset = Get-Asset $release ($name.Split('/')[-1])
            if ([int64]$asset.size -ne [int64]$entry.size -or
                ($asset.PSObject.Properties['digest'] -and $asset.digest -and $asset.digest -ne "sha256:$(([string]$entry.sha256).ToLowerInvariant())")) {
                throw "Размер или SHA-256 опубликованного ассета listener-runtime не совпадает: $name"
            }
        }
        foreach ($entry in @($moduleManifest.files)) {
            if ($entry.role -notin @('whisper_dll','support_dll','onnxruntime_dll','silero_vad')) { throw 'Неизвестная роль файла listener-runtime.' }
        }
        foreach ($entry in @($moduleManifest.models)) {
            if ($entry.rung -notin @('small','base','tiny')) { throw 'Неизвестная ступень модели listener-runtime.' }
        }
        [ordered]@{
            id = $module
            version = [string]$moduleManifest.version
            release_tag = $release.tag_name
            manifest_asset = $manifestAssetName
            artifact = $null
            size = 0
            sha256 = ''
            dependencies = [string[]]@()
            restart = 'listener'
            protocol = 'listener-runtime-v1'
            summary = 'Библиотеки распознавания речи и модели для listener.'
            changes = [string[]]@('Обновлён проверенный комплект библиотек и моделей.')
        }
    } else {
        $dependencies = (Normalize-StringArray $moduleManifest.dependencies 'dependencies' $module).ToArray()
        $changes = (Normalize-StringArray $moduleManifest.changes 'changes' $module).ToArray()
        $artifactAsset = Get-Asset $release ([string]$moduleManifest.artifact)
        [ordered]@{
            id = $module
            version = [string]$moduleManifest.version
            release_tag = $release.tag_name
            manifest_asset = $manifestAssetName
            artifact = [string]$moduleManifest.artifact
            size = [int64]$moduleManifest.size
            sha256 = ([string]$moduleManifest.sha256).ToLowerInvariant()
            dependencies = $dependencies
            restart = [string]($moduleManifest.restart ?? 'module')
            protocol = 'desktop-ipc-v1'
            summary = [string]($moduleManifest.summary ?? "Модуль $module.")
            changes = $changes
        }
    }
}

$updaterVersion = (Get-Content -LiteralPath (Join-Path $PSScriptRoot '..\release-versions\updater.txt') -Raw).Trim()
if ($updaterVersion -notmatch '^\d+\.\d+\.\d+$') { throw "Некорректная минимальная версия updater: $updaterVersion" }
$updaterModules = @($components | Where-Object { $_.id -eq 'updater' })
$requiredUpdaterVersion = Parse-Version $updaterVersion
$publishedUpdaterVersion = if ($updaterModules.Count -eq 1) { Parse-Version ([string]$updaterModules[0].version) } else { $null }
if ($null -eq $publishedUpdaterVersion -or $publishedUpdaterVersion -lt $requiredUpdaterVersion) {
    $publishedVersion = if ($updaterModules.Count -eq 1) { [string]$updaterModules[0].version } else { 'отсутствует' }
    throw "Compatible manifest не опубликован: версия updater $publishedVersion ниже обязательной $updaterVersion."
}
$manifest = [ordered]@{
    schema = 'evohime.compatible-set.v1'
    product = 'EvoHime'
    os = 'windows'
    architecture = 'x64'
    generated_from = if ($env:GITHUB_SHA) { $env:GITHUB_SHA } else { 'manual' }
    updater = [ordered]@{ minimum_version = $updaterVersion; update_first = $true }
    components = @($components)
}
foreach ($component in @($manifest.components)) {
    foreach ($field in @('dependencies', 'changes')) {
        $value = $component[$field]
        if ($null -eq $value -or $value -isnot [array]) {
            throw "Сформированный compatible manifest содержит не-массив $field для модуля $($component.id)."
        }
        foreach ($item in @($value)) {
            if ($null -eq $item -or $item -isnot [string]) {
                throw "Сформированный compatible manifest содержит некорректный элемент $field для модуля $($component.id)."
            }
        }
    }
}
Assert-ExpectedCompatibleSet -Manifest $manifest -ExpectedVersions $expectedVersions -SourceSha $env:GITHUB_SHA
$manifest | ConvertTo-Json -Depth 10 | Set-Content -LiteralPath $output -Encoding utf8NoBOM
if ($env:GITHUB_OUTPUT) { 'ready=true' >> $env:GITHUB_OUTPUT }
Write-Host "Сформирован совместимый комплект: $output"
}

if (-not $GenerateOnly) {
if (-not (Test-Path -LiteralPath $output -PathType Leaf)) {
    throw "Не найден сформированный manifest для публикации: $output"
}

$fixedManifest = Get-Content -LiteralPath $output -Raw -Encoding utf8 | ConvertFrom-Json
Assert-ExpectedCompatibleSet -Manifest $fixedManifest -ExpectedVersions $expectedVersions -SourceSha $env:GITHUB_SHA

$tag = 'compatibility'
$notes = Join-Path $env:RUNNER_TEMP 'compatible-manifest-notes.md'
$releaseVersion = "0.0.$env:GITHUB_RUN_NUMBER"
@(
    '## Что нового'
    '- Обновлён комплект совместимых версий компонентов.'
    '- Проверены зависимости и контрольные суммы манифестов.'
    ''
    '## Назначение'
    'Служебный манифест для центра обновлений. Его не нужно скачивать или запускать вручную.'
    ''
    ('Версия комплекта: `{0}`' -f $releaseVersion)
) | Set-Content -LiteralPath $notes -Encoding utf8NoBOM
if ($releaseVersion -notmatch '^0\.0\.\d+$') { throw 'Workflow run number is required.' }
$versionedTag = "compatibility-v$releaseVersion"
# A delayed workflow must never replace a newer compatible set.
$previousDir = Join-Path ([System.IO.Path]::GetTempPath()) ([guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $previousDir | Out-Null
try {
    $lookup = @(gh api "repos/$env:GITHUB_REPOSITORY/releases/tags/$tag" 2>&1)
    if ($LASTEXITCODE -eq 0) {
        gh release download $tag --repo $env:GITHUB_REPOSITORY --pattern 'evohime.compatible.json' --dir $previousDir
        if ($LASTEXITCODE -ne 0) { throw 'Cannot read previous compatible manifest.' }
        $previous = Get-Content (Join-Path $previousDir 'evohime.compatible.json') -Raw | ConvertFrom-Json
        $next = Get-Content $output -Raw | ConvertFrom-Json
        foreach ($component in $previous.components) {
            $replacement = @($next.components | Where-Object id -eq $component.id)
            if ($replacement.Count -ne 1 -or [version]::Parse($replacement[0].version) -lt [version]::Parse($component.version)) {
                throw "Refusing compatible set rollback for $($component.id)."
            }
        }
    } elseif (($lookup -join "`n") -notmatch 'HTTP 404') { throw "Compatible release lookup failed: $lookup" }
} finally { Remove-Item -LiteralPath $previousDir -Recurse -Force }
$compatibilityTitle = Get-EvoHimeReleaseTitle -Module 'compatibility' -Version $releaseVersion
$aliasTitle = 'EvoHime · Совместимость компонентов · актуальный манифест'
& (Join-Path $PSScriptRoot 'assert-batch-source-sha.ps1') -ExpectedSha $env:GITHUB_SHA
& (Join-Path $PSScriptRoot 'publish-versioned-release.ps1') -Repository $env:GITHUB_REPOSITORY -Tag $versionedTag -TagPrefix 'compatibility-v' -Version ([version]::Parse($releaseVersion)) -Title $compatibilityTitle -NotesPath $notes -Assets @($output) -Commit $env:GITHUB_SHA
$releaseExists = $true
$null = Invoke-GhWithRetry -FailureMessage "Не удалось проверить release $tag." -AllowNotFound -Command {
    gh release view $tag --repo $env:GITHUB_REPOSITORY
}
if ($LASTEXITCODE -ne 0) {
    $releaseExists = $false
}
& (Join-Path $PSScriptRoot 'assert-batch-source-sha.ps1') -ExpectedSha $env:GITHUB_SHA
if (-not $releaseExists) {
    Invoke-GhWithRetry -FailureMessage 'Не удалось создать release совместимого комплекта.' -Command {
        gh release create $tag --repo $env:GITHUB_REPOSITORY --title $aliasTitle --notes-file $notes --latest=false
    } | Out-Null
} else {
    Invoke-GhWithRetry -FailureMessage 'Не удалось обновить release совместимого комплекта.' -Command {
        gh release edit $tag --repo $env:GITHUB_REPOSITORY --title $aliasTitle --notes-file $notes --latest=false
    } | Out-Null
}
& (Join-Path $PSScriptRoot 'assert-batch-source-sha.ps1') -ExpectedSha $env:GITHUB_SHA
Invoke-GhWithRetry -FailureMessage 'Не удалось опубликовать манифест совместимого комплекта.' -Command {
    gh release upload $tag --repo $env:GITHUB_REPOSITORY $output --clobber
} | Out-Null
$verifyDir = Join-Path ([System.IO.Path]::GetTempPath()) ([guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $verifyDir | Out-Null
try {
    gh release download $tag --repo $env:GITHUB_REPOSITORY --pattern 'evohime.compatible.json' --dir $verifyDir
    if ($LASTEXITCODE -ne 0 -or (Get-FileHash $output).Hash -ne (Get-FileHash (Join-Path $verifyDir 'evohime.compatible.json')).Hash) {
        throw 'Compatible alias verification failed.'
    }
} finally { Remove-Item -LiteralPath $verifyDir -Recurse -Force }
# Старый комплект больше не ссылается на удаляемые версии.
$published = Get-Content $output -Raw | ConvertFrom-Json
foreach ($component in $published.components) {
    & (Join-Path $PSScriptRoot 'retire-versioned-releases.ps1') -Repository $env:GITHUB_REPOSITORY -Prefix "module-$($component.id)-v" -KeepTag $component.release_tag
}
& (Join-Path $PSScriptRoot 'retire-versioned-releases.ps1') -Repository $env:GITHUB_REPOSITORY -Prefix 'compatibility-v' -KeepTag $versionedTag
Update-EvoHimeCompatibleReleasePresentation -Repository $env:GITHUB_REPOSITORY -Manifest $published
./scripts/mark-installer-release-latest.ps1 -Repository $env:GITHUB_REPOSITORY
Write-Host "Опубликован совместимый комплект: $tag"
}
$global:LASTEXITCODE = 0
