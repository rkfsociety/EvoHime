$ErrorActionPreference = 'Stop'
$root = Join-Path $env:TEMP 'evohime-module-release-smoke'
Remove-Item -LiteralPath $root -Recurse -Force -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force -Path $root | Out-Null
$artifact = Join-Path $root 'core.exe'
Set-Content -LiteralPath $artifact -Value 'core fixture' -Encoding utf8NoBOM
$text = Get-Content -LiteralPath 'scripts/module-release.ps1' -Raw
if ($text -notmatch "schema = 'evohime\.module-release\.v1'") { throw 'Module manifest schema missing.' }
$publisher = Get-Content -LiteralPath 'scripts/publish-versioned-release.ps1' -Raw
if ($text -notmatch 'publish-versioned-release\.ps1') { throw 'Versioned publisher missing.' }
if ($text -notmatch 'sha256') { throw 'Module hash missing.' }
if ($text -notmatch 'module-\$Module-v\$Version') { throw 'Versioned module tag missing.' }
foreach ($marker in @('--draft', 'Get-FileHash', '--draft=false', 'Refusing version rollback')) {
    if (-not $publisher.Contains($marker)) { throw "Publisher misses $marker" }
}
if ($text -notmatch 'module-release-notes\.ps1' -or $text -notmatch 'Resolve-ModuleReleaseChanges') { throw 'Module release notes missing.' }

. (Join-Path $PSScriptRoot 'module-release-notes.ps1')
. (Join-Path $PSScriptRoot 'release-presentation.ps1')
$modules = (Get-Content -LiteralPath 'modules.manifest.json' -Raw | ConvertFrom-Json).modules
foreach ($item in $modules) {
    if ((Get-EvoHimeModuleLabel $item.id) -ceq $item.id) { throw "Missing user-facing label: $($item.id)" }
}
if ((Get-EvoHimeReleaseTitle -Module 'ui-bundle' -Version '0.0.0509') -cne 'EvoHime · Интерфейс приложения · v0.0.0509') {
    throw 'UI release title mismatch.'
}
$hash = 'a' * 64
$description = New-EvoHimeModuleReleaseNotes -Module 'core' -Version '0.0.154' -Summary 'Ядро агента' `
    -Changes @('- Первый фикс', 'Второй фикс') -Artifact 'core.exe' -Size 12 -Sha256 $hash `
    -RunUrl 'https://github.com/owner/repo/actions/runs/123'
if (-not $description.StartsWith("## Что нового`n- Первый фикс`n- Второй фикс") -or
    -not $description.Contains($hash) -or -not $description.Contains('actions/runs/123')) {
    throw 'The release must lead with its changes and keep verified details.'
}
$previousTemp = $env:RUNNER_TEMP
$env:RUNNER_TEMP = $root
$global:evohimePresentationPatchCount = 0
$global:evohimePresentationRelease = @{
    id = 4; tag_name = 'module-core-v0.0.154'; target_commitish = 'main'
    draft = $false; prerelease = $false; name = 'core'; body = 'Old heading'
    assets = @(
        @{ id = 1; name = 'core.exe'; size = 12; digest = "sha256:$hash" },
        @{ id = 2; name = 'core.manifest.json'; size = 3; digest = '' }
    )
}
function Invoke-GhWithRetry { param([string]$FailureMessage,[scriptblock]$Command) & $Command }
function gh {
    $query = $args -join ' '
    switch -Wildcard ($query) {
        'api --paginate repos/owner/repo/releases?per_page=100 --jq *' {
            $global:evohimePresentationRelease | ConvertTo-Json -Depth 6 -Compress
            break
        }
        'api --method PATCH repos/owner/repo/releases/4 --input *' {
            $update = Get-Content -LiteralPath $args[-1] -Raw | ConvertFrom-Json -AsHashtable
            if ($update.Count -ne 2 -or -not $update.Contains('name') -or -not $update.Contains('body')) {
                throw 'Presentation update must not modify technical metadata.'
            }
            $global:evohimePresentationPatchCount++
            $global:evohimePresentationRelease.name = $update.name
            $global:evohimePresentationRelease.body = $update.body
            $global:evohimePresentationRelease | ConvertTo-Json -Depth 6 -Compress
            break
        }
        default { throw "Unexpected gh fixture invocation: $query" }
    }
}
try {
    $fixture = @{ components = @(@{
        id = 'core'; version = '0.0.154'; release_tag = 'module-core-v0.0.154'
        artifact = 'core.exe'; manifest_asset = 'core.manifest.json'; size = 12; sha256 = $hash
        summary = 'Ядро'; changes = @('Первый фикс')
    }) }
    Update-EvoHimeCompatibleReleasePresentation -Repository 'owner/repo' -Manifest $fixture
    Update-EvoHimeCompatibleReleasePresentation -Repository 'owner/repo' -Manifest $fixture
    if ($global:evohimePresentationPatchCount -ne 1 -or $global:evohimePresentationRelease.tag_name -cne 'module-core-v0.0.154') {
        throw 'Presentation edits must be idempotent and preserve tags.'
    }
} finally {
    Remove-Item function:gh
    Remove-Item function:Invoke-GhWithRetry
    Remove-Variable evohimePresentationPatchCount -Scope Global
    Remove-Variable evohimePresentationRelease -Scope Global
    $env:RUNNER_TEMP = $previousTemp
}

$notesFile = Join-Path $root 'core.md'
@'
## 0.0.1540

- Лишняя секция с похожим префиксом версии.

## 0.0.154

<!-- комментарий -->
- Улучшена скорость запуска фоновых задач.
* Исправлено сохранение настроек провайдера.
Уточнено сообщение об ошибке подключения.

## 0.0.153

- Старая версия, не должна попасть в 0.0.154.
'@ | Set-Content -LiteralPath $notesFile -Encoding utf8NoBOM

$resolved = Resolve-ModuleReleaseChanges -Module 'core' -Version '0.0.154' -NotesPath $notesFile
$expected = @(
    '- Улучшена скорость запуска фоновых задач.',
    '- Исправлено сохранение настроек провайдера.',
    '- Уточнено сообщение об ошибке подключения.'
)
if (($resolved -join "`n") -ne ($expected -join "`n")) {
    throw "Unexpected release notes parsed: $($resolved -join ' | ')"
}

$gitRepo = Join-Path $root 'repo'
New-Item -ItemType Directory -Force -Path $gitRepo | Out-Null
Push-Location $gitRepo
try {
    git init -q
    git config user.email 'test@example.com'
    git config user.name 'Test'
    New-Item -ItemType Directory -Force -Path 'crates/evohime-core' | Out-Null
    Set-Content -LiteralPath 'crates/evohime-core/lib.rs' -Value 'v1' -Encoding utf8NoBOM
    git add .
    git commit -q -m 'feat(core): старый коммит до тега'
    git tag 'module-core-v0.0.153'

    Set-Content -LiteralPath 'crates/evohime-core/lib.rs' -Value 'v2' -Encoding utf8NoBOM
    git add .
    git commit -q -m 'chore(release): поднять версию core'

    Set-Content -LiteralPath 'crates/evohime-core/lib.rs' -Value 'v3' -Encoding utf8NoBOM
    git add .
    git commit -q -m 'fix(core): исправлена обработка таймаута'

    $fallbackChanges = Resolve-ModuleReleaseChanges -Module 'core' -Version '0.0.154' -NotesPath (Join-Path $root 'missing.md') -ModulePaths @('crates/evohime-core') -RepoRoot $gitRepo
    if ($fallbackChanges.Count -ne 1 -or $fallbackChanges[0] -ne '- fix(core): исправлена обработка таймаута') {
        throw "Unexpected git fallback changes: $($fallbackChanges -join ' | ')"
    }

    git tag 'module-core-v0.0.154'
    Set-Content -LiteralPath 'crates/evohime-core/lib.rs' -Value 'v4' -Encoding utf8NoBOM
    git add .
    git commit -q -m 'chore(release): только служебный коммит'

    $emptyFallback = Resolve-ModuleReleaseChanges -Module 'core' -Version '0.0.155' -NotesPath (Join-Path $root 'missing.md') -ModulePaths @('crates/evohime-core') -RepoRoot $gitRepo
    if ($emptyFallback.Count -ne 1 -or $emptyFallback[0] -ne '- Обновлён состав поставки модуля и его проверенный бинарный артефакт.') {
        throw "Unexpected default fallback change: $($emptyFallback -join ' | ')"
    }
} finally {
    Pop-Location
}

Remove-Item -LiteralPath $root -Recurse -Force
Write-Output 'module release smoke: PASS'
