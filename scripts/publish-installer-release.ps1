[CmdletBinding()]
param(
    [Parameter(Mandatory)] [string]$SetupPath,
    [Parameter(Mandatory)] [ValidatePattern('^\d+\.\d+\.\d+$')] [string]$Version,
    [Parameter(Mandatory)] [string]$Commit,
    [ValidateSet('installer')] [string]$Tag = 'installer'
)
$ErrorActionPreference = 'Stop'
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
Get-Content -LiteralPath (Join-Path $PSScriptRoot '../release-notes/installer.md') | Set-Content -LiteralPath $notes -Encoding utf8NoBOM
$date = [DateTime]::UtcNow.ToString('yyyy-MM-dd')
& (Join-Path $PSScriptRoot 'publish-versioned-release.ps1') -Repository $repo -Tag "installer-v$Version" -TagPrefix 'installer-v' -Version ([version]::Parse($Version)) -Title "EvoHime Installer $Version ($date)" -NotesPath $notes -Assets @($setup, $manifestPath) -Commit $Commit

# The versioned release is canonical. Verify its public metadata before exposing it.
$primaryTag = "installer-v$Version"
function Assert-InstallerRelease([string]$ReleaseTag, [bool]$Primary) {
    $metadata = @(gh api "repos/$repo/releases/tags/$ReleaseTag" 2>&1)
    if ($LASTEXITCODE -ne 0) { throw "Cannot fetch installer release $ReleaseTag" }
    $release = ($metadata -join "`n") | ConvertFrom-Json
    if ($release.tag_name -ne $ReleaseTag -or $release.draft -or $release.prerelease -or -not $release.published_at) {
        throw "Installer release metadata is not published: $ReleaseTag"
    }
    if ($Primary -and $release.name -notmatch ('^EvoHime Installer ' + [regex]::Escape($Version) + ' \(\d{4}-\d{2}-\d{2}\)$')) {
        throw "Installer release title/version/date mismatch: $ReleaseTag"
    }
    if (-not $Primary -and $release.name -ne 'Legacy installer compatibility alias') {
        throw 'Installer alias must be labeled as compatibility-only.'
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
Assert-InstallerRelease $primaryTag $true
& (Join-Path $PSScriptRoot 'mark-installer-release-latest.ps1') -Repository $repo -Tag $primaryTag

# Keep the old URL solely for existing direct links and older clients.
$aliasNotes = Join-Path (Split-Path -Parent $notes) 'evohime-installer-compatibility-notes.md'
@"
Legacy compatibility link only. Current installer: https://github.com/$repo/releases/latest
This release mirrors the verified installer $Version ($primaryTag).
Ссылка совместимости для старых клиентов. Актуальный установщик: https://github.com/$repo/releases/latest
"@ | Set-Content -LiteralPath $aliasNotes -Encoding utf8NoBOM
$lookup = @(gh api "repos/$repo/releases/tags/$Tag" 2>&1)
if ($LASTEXITCODE -ne 0) {
    if (($lookup -join [Environment]::NewLine) -notmatch 'HTTP 404') { throw "Installer alias lookup failed: $lookup" }
    gh release create $Tag --repo $repo --target $Commit --title "Legacy installer compatibility alias" --notes-file $aliasNotes --latest=false
    if ($LASTEXITCODE -ne 0) { throw 'Cannot create installer alias.' }
}
gh release edit $Tag --repo $repo --title "Legacy installer compatibility alias" --notes-file $aliasNotes --latest=false
if ($LASTEXITCODE -ne 0) { throw 'Cannot label installer alias.' }
gh release upload $Tag --repo $repo $setup $manifestPath --clobber
if ($LASTEXITCODE -ne 0) { throw 'Cannot update installer alias.' }
$verify = Join-Path ([System.IO.Path]::GetTempPath()) ([guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $verify | Out-Null
try {
    foreach ($asset in @($setup, $manifestPath)) {
        $name = Split-Path -Leaf $asset
        gh release download $Tag --repo $repo --pattern $name --dir $verify
        if ($LASTEXITCODE -ne 0 -or (Get-FileHash -LiteralPath $asset -Algorithm SHA256).Hash -ne (Get-FileHash -LiteralPath (Join-Path $verify $name) -Algorithm SHA256).Hash) {
            throw "Installer alias verification failed: $name"
        }
    }
} finally { Remove-Item -LiteralPath $verify -Recurse -Force }
Assert-InstallerRelease $Tag $false
# Do not retire anything unless the canonical URL resolves to the same new release.
& (Join-Path $PSScriptRoot 'mark-installer-release-latest.ps1') -Repository $repo -Tag $primaryTag
& (Join-Path $PSScriptRoot 'retire-versioned-releases.ps1') -Repository $repo -Prefix 'installer-v' -KeepTag $primaryTag
