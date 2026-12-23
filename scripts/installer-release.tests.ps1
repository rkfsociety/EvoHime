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
foreach ($marker in @('installer-v$Version', 'publish-versioned-release.ps1', 'retire-versioned-releases.ps1', 'gh release delete $legacyTag')) {
    if (-not $publisher.Contains($marker)) { throw "Installer publisher misses $marker" }
}
foreach ($marker in @('--draft', '--draft=false', 'Get-FileHash', 'Refusing version rollback')) {
    if (-not $shared.Contains($marker)) { throw "Shared publisher misses $marker" }
}
if (-not $retire.Contains('--cleanup-tag') -or -not $retire.Contains('$keepVersion')) { throw 'Version retention missing.' }
if (-not $compatible.Contains('Refusing compatible set rollback')) { throw 'Compatible set rollback guard missing.' }
$iss = Get-Content -LiteralPath (Join-Path $root 'installer/EvoHime.iss') -Raw
if ($iss -notmatch 'updater\\EvoHimeUpdater\.exe') { throw 'Installer updater missing.' }

$latestScript = Join-Path $root 'scripts/mark-installer-release-latest.ps1'
$latestSource = Get-Content -LiteralPath $latestScript -Raw
$site = Get-Content -LiteralPath (Join-Path $root 'site/index.html') -Raw
$homeScript = Get-Content -LiteralPath (Join-Path $root 'site/home.js') -Raw
foreach ($marker in @('Assert-InstallerRelease $primaryTag', 'gh release delete $legacyTag', '--cleanup-tag', 'browser_download_url', 'sha256:$expectedHash', '$installers.Count -ne 1')) {
    if (-not $publisher.Contains($marker)) { throw "Installer metadata gate missing: $marker" }
}
if ($publisher -match 'gh release (create|upload|edit) \$legacyTag|gh release (create|upload|edit) \$Tag') {
    throw 'The retired fixed installer alias must not be recreated.'
}
$verifyPrimary = $publisher.LastIndexOf('Assert-InstallerRelease $primaryTag')
$verifyLatest = $publisher.IndexOf('mark-installer-release-latest.ps1', $verifyPrimary)
$retireAlias = $publisher.IndexOf('gh release delete $legacyTag')
$retireAt = $publisher.LastIndexOf('retire-versioned-releases.ps1')
if ($verifyPrimary -lt 0 -or $verifyLatest -le $verifyPrimary -or $retireAlias -le $verifyLatest -or $retireAt -le $retireAlias) {
    throw 'Installer releases must survive until the canonical asset and Latest are verified.'
}
if (-not $latestSource.Contains('releases/latest') -or -not $site.Contains('/releases/latest/download/EvoHime-Setup.exe') -or
    $site.Contains('/releases/download/installer/') -or -not $homeScript.Contains('release.published_at')) {
    throw 'Public installer links/date must use the current versioned publication.'
}
# Exercise the Latest selector with a fake gh function; never contact GitHub.
$previousToken = $env:GH_TOKEN
$env:GH_TOKEN = 'fixture'
$global:evohimeInstallerLatestFixture = @{ Latest = 'installer'; MarkCalls = 0; KeepStaleLatest = $false }
function Start-Sleep { param([int]$Seconds) }
function gh {
    $global:LASTEXITCODE = 0
    $joined = $args -join ' '
    switch -Wildcard ($joined) {
        'api --paginate *' { 'installer'; 'installer-v0.0.73'; 'installer-v0.0.74'; break }
        'api *releases/tags/installer-v0.0.74' {
            @{
                tag_name = 'installer-v0.0.74'; draft = $false; prerelease = $false; published_at = '2026-12-22T00:00:00Z'
                assets = @(
                    @{ name = 'EvoHime-Setup.exe'; state = 'uploaded'; size = 10 },
                    @{ name = 'EvoHime-Setup.json'; state = 'uploaded'; size = 10 }
                )
            } | ConvertTo-Json -Depth 4 -Compress
            break
        }
        'api *releases/latest*' { $global:evohimeInstallerLatestFixture.Latest; break }
        'release edit installer-v0.0.74*' { $global:evohimeInstallerLatestFixture.MarkCalls++; if (-not $global:evohimeInstallerLatestFixture.KeepStaleLatest) { $global:evohimeInstallerLatestFixture.Latest = 'installer-v0.0.74' }; break }
        default { throw "Unexpected gh fixture invocation: $joined" }
    }
}
try {
    & $latestScript -Repository 'fixture/repo'
    if ($global:evohimeInstallerLatestFixture.Latest -ne 'installer-v0.0.74' -or $global:evohimeInstallerLatestFixture.MarkCalls -ne 1) { throw 'Newest installer was not promoted.' }
    & $latestScript -Repository 'fixture/repo'
    if ($global:evohimeInstallerLatestFixture.MarkCalls -ne 1) { throw 'Already-correct Latest was edited again.' }
    foreach ($badTag in @('installer', 'installer-v0.0.73')) {
        $rejected = $false
        try { & $latestScript -Repository 'fixture/repo' -Tag $badTag } catch { $rejected = $true }
        if (-not $rejected -or $global:evohimeInstallerLatestFixture.MarkCalls -ne 1) { throw "Unsafe Latest promotion: $badTag" }
    }
    $global:evohimeInstallerLatestFixture.KeepStaleLatest = $true
    $global:evohimeInstallerLatestFixture.Latest = 'installer'
    $rejected = $false
    try { & $latestScript -Repository 'fixture/repo' } catch { $rejected = $true }
    if (-not $rejected -or $global:evohimeInstallerLatestFixture.MarkCalls -ne 6) { throw 'Stale Latest verification did not block publication cleanup.' }
} finally {
    Remove-Variable -Name evohimeInstallerLatestFixture -Scope Global
    Remove-Item function:gh
    Remove-Item function:Start-Sleep
    $env:GH_TOKEN = $previousToken
}
