[CmdletBinding()]
param(
    [Parameter(Mandatory)] [string]$SetupPath,
    [Parameter(Mandatory)] [ValidatePattern('^\d+\.\d+\.\d+$')] [string]$Version,
    [Parameter(Mandatory)] [string]$Commit
)
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'release-presentation.ps1')
. (Join-Path $PSScriptRoot 'module-release-notes.ps1')
if (-not $env:GH_TOKEN) { throw 'GH_TOKEN is required.' }
$setup = (Resolve-Path -LiteralPath $SetupPath).Path
$manifestPath = Join-Path (Split-Path -Parent $setup) 'EvoHime-Setup.json'
$updaterVersion = (Get-Content -LiteralPath (Join-Path $PSScriptRoot '../release-versions/updater.txt') -Raw).Trim()
if ($updaterVersion -notmatch '^\d+\.\d+\.\d+$') { throw 'Invalid updater version.' }
$manifest = [ordered]@{
    version = 2; product = 'EvoHime'; kind = 'web-installer'
    installerVersion = $Version; updaterVersion = $updaterVersion
    asset = 'EvoHime-Setup.exe'; commit = $Commit; branch = 'main'
    size = (Get-Item -LiteralPath $setup).Length
    sha256 = (Get-FileHash -LiteralPath $setup -Algorithm SHA256).Hash.ToLowerInvariant()
    nextStep = 'download-compatible-modules'
}
$manifest | ConvertTo-Json | Set-Content -LiteralPath $manifestPath -Encoding utf8NoBOM
if ((Split-Path -Leaf $setup) -ne $manifest.asset -or $manifest.size -le 0) { throw 'Unexpected installer asset.' }
$repo = if ($env:GITHUB_REPOSITORY) { $env:GITHUB_REPOSITORY } else { (gh repo view --json nameWithOwner --jq .nameWithOwner) }
$notes = Join-Path $env:RUNNER_TEMP 'evohime-installer-release-notes.md'
$changes = Resolve-ModuleReleaseChanges -Module 'installer' -Version $Version
$description = @(
    '## Что нового'
    $changes
    ''
    '## Установка Windows'
    'Скачайте **EvoHime-Setup.exe** и запустите его. Установщик загрузит проверенные совместимые компоненты приложения.'
    'Если EvoHime уже установлен, обычно достаточно обновиться через приложение.'
    ''
    '## Файл и проверка'
    ('- Версия установщика: `{0}`' -f $Version)
    ('- Встроенный центр обновлений: `{0}`' -f $updaterVersion)
    ('- SHA-256: `{0}`' -f $manifest.sha256)
    ('- Размер: {0} байт' -f $manifest.size)
)
$description | Set-Content -LiteralPath $notes -Encoding utf8NoBOM
$title = Get-EvoHimeReleaseTitle -Module 'installer' -Version $Version
& (Join-Path $PSScriptRoot 'assert-batch-source-sha.ps1') -ExpectedSha $Commit
& (Join-Path $PSScriptRoot 'publish-versioned-release.ps1') -Repository $repo -Tag "installer-v$Version" -TagPrefix 'installer-v' -Version ([version]::Parse($Version)) -Title $title -NotesPath $notes -Assets @($setup, $manifestPath) -Commit $Commit

# The versioned release is canonical. Verify its public metadata before exposing it.
$primaryTag = "installer-v$Version"
function Assert-InstallerRelease([string]$ReleaseTag) {
    $metadata = @(gh api "repos/$repo/releases/tags/$ReleaseTag" 2>&1)
    if ($LASTEXITCODE -ne 0) { throw "Cannot fetch installer release $ReleaseTag" }
    $release = ($metadata -join "`n") | ConvertFrom-Json
    if ($release.tag_name -ne $ReleaseTag -or $release.draft -or $release.prerelease -or -not $release.published_at) {
        throw "Installer release metadata is not published: $ReleaseTag"
    }
    if ($release.name -cne $title) {
        throw "Installer release title/version mismatch: $ReleaseTag"
    }
    foreach ($asset in @($setup, $manifestPath)) {
        $name = Split-Path -Leaf $asset
        $matches = @($release.assets | Where-Object { $_.name -eq $name })
        $expectedHash = (Get-FileHash -LiteralPath $asset -Algorithm SHA256).Hash.ToLowerInvariant()
        if ($matches.Count -ne 1 -or $matches[0].state -ne 'uploaded' -or
            $matches[0].size -ne (Get-Item -LiteralPath $asset).Length -or
            $matches[0].browser_download_url -ne "https://github.com/$repo/releases/download/$ReleaseTag/$name" -or
            ($matches[0].digest -and $matches[0].digest -ne "sha256:$expectedHash")) {
            throw "Installer release asset metadata mismatch: $ReleaseTag / $name"
        }
    }
}
Assert-InstallerRelease $primaryTag
& (Join-Path $PSScriptRoot 'mark-installer-release-latest.ps1') -Repository $repo -Tag $primaryTag

# The owner retired old direct installer links. Never recreate the fixed alias.
# Only remove it after the verified canonical publication has become Latest.
$legacyTag = 'installer'
$lookup = @(gh api "repos/$repo/releases/tags/$legacyTag" 2>&1)
if ($LASTEXITCODE -eq 0) {
    $legacy = ($lookup -join "`n") | ConvertFrom-Json
    if ($legacy.tag_name -ne $legacyTag) { throw 'Unexpected installer alias metadata.' }
    gh release delete $legacyTag --repo $repo --cleanup-tag --yes
    if ($LASTEXITCODE -ne 0) { throw 'Cannot retire installer alias.' }
} elseif (($lookup -join "`n") -notmatch 'HTTP 404') {
    throw "Installer alias lookup failed: $lookup"
}
$global:LASTEXITCODE = 0
& (Join-Path $PSScriptRoot 'retire-versioned-releases.ps1') -Repository $repo -Prefix 'installer-v' -KeepTag $primaryTag
& (Join-Path $PSScriptRoot 'mark-installer-release-latest.ps1') -Repository $repo -Tag $primaryTag
$publishedTags = @(gh api --paginate "repos/$repo/releases?per_page=100" --jq '.[] | select(.draft == false and .prerelease == false) | .tag_name')
if ($LASTEXITCODE -ne 0) { throw 'Cannot verify installer release retention.' }
$installers = @($publishedTags | Where-Object { $_ -eq $legacyTag -or $_ -match '^installer-v\d+\.\d+\.\d+$' })
if ($installers.Count -ne 1 -or $installers[0] -ne $primaryTag) {
    throw 'Exactly one current public installer release is required.'
}
