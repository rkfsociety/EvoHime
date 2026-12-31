Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$baseSha = [string]$env:BASE_SHA
$headSha = [string]$env:HEAD_SHA
if ($baseSha -notmatch '^[0-9a-f]{40}$' -or $baseSha -eq ('0' * 40) -or $headSha -notmatch '^[0-9a-f]{40}$') {
    throw 'A main push must provide exact base and head commit SHAs.'
}

$repoRoot = Split-Path -Parent $PSScriptRoot
Push-Location $repoRoot
try {
    # A release push may contain multiple accumulated source commits. The checkout
    # is intentionally shallow, so fetch the exact event.before commit if required.
    git fetch --no-tags --depth=1 origin $baseSha
    if ($LASTEXITCODE -ne 0) { throw 'Could not fetch the exact prior main commit.' }

    $actualHead = (git rev-parse HEAD).Trim()
    if ($LASTEXITCODE -ne 0 -or $actualHead -cne $headSha) { throw 'Checked out source does not match the pinned push SHA.' }

    git diff --check $baseSha $headSha
    if ($LASTEXITCODE -ne 0) { throw 'git diff --check failed for the release commit.' }

    $changed = @(git diff --name-only --diff-filter=ACDMRT $baseSha $headSha)
    if ($LASTEXITCODE -ne 0) { throw 'Could not read the exact release commit file list.' }
    $manifest = Get-Content -LiteralPath (Join-Path $repoRoot 'modules.manifest.json') -Raw | ConvertFrom-Json
    $versionOwners = @{}
    foreach ($module in $manifest.modules) { $versionOwners[[string]$module.version_file] = [string]$module.id }
    $versionOwners['release-versions/installer.txt'] = 'installer'
    $changedVersions = @($changed | Where-Object { $_ -match '^release-versions/[^/]+\.txt$' })
    if ($changedVersions.Count -eq 0) { throw 'Release-version push did not change a canonical module or installer version.' }

    foreach ($path in $changedVersions) {
        if (-not $versionOwners.ContainsKey($path)) { throw "Unknown canonical release version file: $path" }
        $id = $versionOwners[$path]
        $before = @(git show "${baseSha}:$path") -join ''
        if ($LASTEXITCODE -ne 0) { throw "Could not read the prior version for $id." }
        $after = (Get-Content -LiteralPath (Join-Path $repoRoot $path) -Raw).Trim()
        if ($before.Trim() -notmatch '^(\d+)\.(\d+)\.(\d+)$') { throw "Invalid prior version for ${id}: $before" }
        $beforeMajor = [int]$Matches[1]; $beforeMinor = [int]$Matches[2]; $beforePatch = [int]$Matches[3]
        if ($after -notmatch '^(\d+)\.(\d+)\.(\d+)$') { throw "Invalid current version for ${id}: $after" }
        if ([int]$Matches[1] -ne $beforeMajor -or [int]$Matches[2] -ne $beforeMinor -or [int]$Matches[3] -ne ($beforePatch + 1)) {
            throw "$id must advance exactly one patch version from the immediately preceding main commit."
        }

        $notesPath = Join-Path $repoRoot "release-notes/$id.md"
        $notesRelative = "release-notes/$id.md"
        if (-not (Test-Path -LiteralPath $notesPath -PathType Leaf) -or $changed -cnotcontains $notesRelative) {
            throw "The version bump for $id must update $notesRelative in the same commit."
        }
        $headers = @([regex]::Matches((Get-Content -LiteralPath $notesPath -Raw), '(?m)^##\s+(\d+\.\d+\.\d+)\s*$') | ForEach-Object { $_.Groups[1].Value })
        if ($headers.Count -ne 1 -or $headers[0] -cne $after) {
            throw "$notesRelative must contain exactly one section for version $after."
        }
    }

    if ($changedVersions -ccontains 'release-versions/updater.txt' -and $changedVersions -cnotcontains 'release-versions/installer.txt') {
        throw 'An updater version bump must also advance installer in the same release commit.'
    }
    Write-Host "Exact release version bumps and notes validated for $($changedVersions.Count) release marker(s)."
} finally {
    Pop-Location
}
