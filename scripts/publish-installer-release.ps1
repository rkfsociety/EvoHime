[CmdletBinding()]
param(
    [Parameter(Mandatory)] [string]$SetupPath,
    [Parameter(Mandatory)] [ValidatePattern('^\d+\.\d+\.\d+$')] [string]$Version,
    [Parameter(Mandatory)] [string]$Commit,
    [string]$Tag = 'installer'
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
$repo = if ($env:GITHUB_REPOSITORY) { $env:GITHUB_REPOSITORY } else { (gh repo view --json nameWithOwner --jq .nameWithOwner) }
$notes = Join-Path $env:RUNNER_TEMP 'evohime-installer-release-notes.md'
Get-Content -LiteralPath (Join-Path $PSScriptRoot '../release-notes/installer.md') | Set-Content -LiteralPath $notes -Encoding utf8NoBOM
$date = [DateTime]::UtcNow.ToString('yyyy-MM-dd')
& (Join-Path $PSScriptRoot 'publish-versioned-release.ps1') -Repository $repo -Tag "installer-v$Version" -TagPrefix 'installer-v' -Version ([version]::Parse($Version)) -Title "EvoHime Installer $Version ($date)" -NotesPath $notes -Assets @($setup, $manifestPath) -Commit $Commit

# Постоянный адрес сохраняется для ранее установленных клиентов.
$lookup = @(gh api "repos/$repo/releases/tags/$Tag" 2>&1)
if ($LASTEXITCODE -ne 0) {
    if (($lookup -join "`n") -notmatch 'HTTP 404') { throw "Installer alias lookup failed: $lookup" }
    gh release create $Tag --repo $repo --target $Commit --title $Tag --notes-file $notes --latest=false
    if ($LASTEXITCODE -ne 0) { throw 'Cannot create installer alias.' }
}
gh release upload $Tag --repo $repo $setup $manifestPath --clobber
if ($LASTEXITCODE -ne 0) { throw 'Cannot update installer alias.' }
$verify = Join-Path ([System.IO.Path]::GetTempPath()) ([guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $verify | Out-Null
try {
    foreach ($asset in @($setup, $manifestPath)) {
        $name = Split-Path -Leaf $asset
        gh release download $Tag --repo $repo --pattern $name --dir $verify
        if ($LASTEXITCODE -ne 0 -or (Get-FileHash -LiteralPath $asset).Hash -ne (Get-FileHash -LiteralPath (Join-Path $verify $name)).Hash) { throw "Installer alias verification failed: $name" }
    }
} finally { Remove-Item -LiteralPath $verify -Recurse -Force }
& (Join-Path $PSScriptRoot 'retire-versioned-releases.ps1') -Repository $repo -Prefix 'installer-v' -KeepTag "installer-v$Version"
./scripts/mark-installer-release-latest.ps1 -Repository $repo -Tag "installer-v$Version"
