[CmdletBinding()]
param(
    [Parameter(Mandatory)] [string]$Repository,
    [Parameter(Mandatory)] [string]$Tag,
    [Parameter(Mandatory)] [version]$Version,
    [Parameter(Mandatory)] [string]$TagPrefix,
    [Parameter(Mandatory)] [string]$Title,
    [Parameter(Mandatory)] [string]$NotesPath,
    [Parameter(Mandatory)] [string[]]$Assets,
    [Parameter(Mandatory)] [string]$Commit
)
$ErrorActionPreference = 'Stop'
if (-not $env:GH_TOKEN) { throw 'GH_TOKEN is required.' }
if (-not $Tag.StartsWith($TagPrefix, [StringComparison]::Ordinal) -or
    $Tag.Substring($TagPrefix.Length) -notmatch '^\d+\.\d+\.\d+$' -or
    [version]::Parse($Tag.Substring($TagPrefix.Length)) -ne $Version) { throw 'Invalid release tag.' }
if ($Commit -notmatch '^[0-9a-f]{40}$') { throw 'Invalid commit.' }
foreach ($asset in $Assets) {
    if (-not (Test-Path -LiteralPath $asset -PathType Leaf) -or (Get-Item -LiteralPath $asset).Length -le 0) { throw "Missing asset $asset" }
}
$rows = @(gh api --paginate "repos/$Repository/releases?per_page=100" --jq '.[] | [.tag_name, .draft, .prerelease] | @tsv')
if ($LASTEXITCODE -ne 0) { throw 'Cannot list releases.' }
foreach ($row in $rows) {
    $parts = $row -split "`t"
    if (-not $parts[0].StartsWith($TagPrefix, [StringComparison]::Ordinal) -or $parts[1] -ne 'false' -or $parts[2] -ne 'false') { continue }
    $suffix = $parts[0].Substring($TagPrefix.Length)
    if ($suffix -match '^\d+\.\d+\.\d+$' -and [version]::Parse($suffix) -gt $Version) {
        throw "Refusing version rollback: $Tag is older than $($parts[0])."
    }
}
$lookup = @(gh api "repos/$Repository/releases/tags/$Tag" 2>&1)
$exists = $LASTEXITCODE -eq 0
if (-not $exists -and ($lookup -join "`n") -notmatch 'HTTP 404') { throw "Release lookup failed: $lookup" }
if ($exists) {
    $release = ($lookup -join "`n") | ConvertFrom-Json
    $tagCommit = gh api "repos/$Repository/commits/$Tag" --jq '.sha'
    if ($LASTEXITCODE -ne 0 -or $tagCommit -ne $Commit) { throw "Tag $Tag already belongs to another commit." }
} else {
    gh release create $Tag --repo $Repository --target $Commit --draft --title $Title --notes-file $NotesPath --latest=false
    if ($LASTEXITCODE -ne 0) { throw "Cannot create $Tag." }
    $release = $null
}
if ($null -eq $release -or $release.draft) {
    foreach ($asset in $Assets) {
        gh release upload $Tag --repo $Repository $asset --clobber
        if ($LASTEXITCODE -ne 0) { throw "Cannot upload $asset." }
    }
}
$verifyDir = Join-Path ([System.IO.Path]::GetTempPath()) ("evohime-release-" + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $verifyDir | Out-Null
try {
    foreach ($asset in $Assets) {
        $name = Split-Path -Leaf $asset
        gh release download $Tag --repo $Repository --pattern $name --dir $verifyDir
        if ($LASTEXITCODE -ne 0) { throw "Cannot verify $name." }
        if ((Get-FileHash -LiteralPath $asset -Algorithm SHA256).Hash -ne (Get-FileHash -LiteralPath (Join-Path $verifyDir $name) -Algorithm SHA256).Hash) {
            throw "Published asset differs: $name"
        }
    }
} finally {
    Remove-Item -LiteralPath $verifyDir -Recurse -Force
}
if ($null -eq $release -or $release.draft) {
    gh release edit $Tag --repo $Repository --draft=false --title $Title --notes-file $NotesPath --latest=false
    if ($LASTEXITCODE -ne 0) { throw "Cannot publish $Tag." }
}
$publishedCommit = gh api "repos/$Repository/commits/$Tag" --jq '.sha'
if ($LASTEXITCODE -ne 0 -or $publishedCommit -ne $Commit) { throw "Published tag $Tag does not match $Commit." }
Write-Host "Verified release $Tag"
