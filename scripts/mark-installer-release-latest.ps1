[CmdletBinding()]
param(
    [Parameter(Mandatory)] [string]$Repository,
    [string]$Tag
)
$ErrorActionPreference = 'Stop'
if (-not $env:GH_TOKEN) { throw 'GH_TOKEN is required.' }

# Never promote the compatibility alias (even when no versioned release exists).
$rows = @(gh api --paginate "repos/$Repository/releases?per_page=100" --jq '.[] | select(.draft == false and .prerelease == false) | .tag_name')
if ($LASTEXITCODE -ne 0) { throw 'Cannot list installer releases.' }
$versions = @($rows | Where-Object { $_ -match '^installer-v\d+\.\d+\.\d+$' } | Sort-Object { [version]::Parse($_.Substring(11)) } -Descending)
if (-not $Tag -and -not $versions.Count) {
    Write-Host 'No versioned installer is published yet; leaving Latest unchanged.'
    return
}
if (-not $Tag) { $Tag = $versions[0] }
if ($Tag -notmatch '^installer-v\d+\.\d+\.\d+$' -or -not $versions.Count -or $Tag -ne $versions[0]) {
    throw "Refusing to promote an old or compatibility installer tag: $Tag"
}
$maxAttempts = 5
for ($attempt = 1; $attempt -le $maxAttempts; $attempt++) {
    $metadata = @(gh api "repos/$Repository/releases/tags/$Tag" 2>&1)
    if ($LASTEXITCODE -eq 0) {
        $release = ($metadata -join [Environment]::NewLine) | ConvertFrom-Json
        if ($release.tag_name -ne $Tag -or $release.draft -or $release.prerelease -or -not $release.published_at) {
            throw "Installer release is not published: $Tag"
        }
        foreach ($name in @('EvoHime-Setup.exe', 'EvoHime-Setup.json')) {
            $matchingAssets = @($release.assets | Where-Object { $_.name -eq $name -and $_.state -eq 'uploaded' -and $_.size -gt 0 })
            if ($matchingAssets.Count -ne 1) { throw "Installer release asset missing: $Tag / $name" }
        }
        break
    }
    if ($attempt -eq $maxAttempts) { throw "Cannot fetch installer release $Tag" }
    Start-Sleep -Seconds (5 * $attempt)
}

for ($attempt = 1; $attempt -le $maxAttempts; $attempt++) {
    $latest = @(gh api "repos/$Repository/releases/latest" --jq '.tag_name' 2>&1)
    if ($LASTEXITCODE -eq 0 -and ($latest -join '') -eq $Tag) {
        Write-Host "Verified $Tag as the repository Latest release."
        return
    }
    $editOut = @(gh release edit $Tag --repo $Repository --latest 2>&1)
    if ($LASTEXITCODE -eq 0) {
        $latest = @(gh api "repos/$Repository/releases/latest" --jq '.tag_name' 2>&1)
        if ($LASTEXITCODE -eq 0 -and ($latest -join '') -eq $Tag) {
            Write-Host "Verified $Tag as the repository Latest release."
            return
        }
        $editOut = $latest
    }
    if ($attempt -eq $maxAttempts) { throw "Cannot verify installer Latest $Tag - $editOut" }
    Start-Sleep -Seconds (5 * $attempt)
}
