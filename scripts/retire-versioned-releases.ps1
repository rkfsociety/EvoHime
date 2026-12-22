[CmdletBinding()]
param(
    [Parameter(Mandatory)] [string]$Repository,
    [Parameter(Mandatory)] [string]$Prefix,
    [Parameter(Mandatory)] [string]$KeepTag
)
$ErrorActionPreference = 'Stop'
if (-not $env:GH_TOKEN) { throw 'GH_TOKEN is required.' }
if (-not $KeepTag.StartsWith($Prefix, [StringComparison]::Ordinal)) { throw 'Invalid retained tag.' }
$keepVersion = [version]::Parse($KeepTag.Substring($Prefix.Length))
$keep = gh api "repos/$Repository/releases/tags/$KeepTag" | ConvertFrom-Json
if ($LASTEXITCODE -ne 0 -or $keep.draft -or $keep.prerelease -or @($keep.assets).Count -eq 0) {
    throw "Cannot establish published release $KeepTag."
}
$rows = @(gh api --paginate "repos/$Repository/releases?per_page=100" --jq '.[] | select(.draft == false and .prerelease == false) | .tag_name')
if ($LASTEXITCODE -ne 0) { throw 'Cannot list releases.' }
foreach ($oldTag in $rows) {
    if (-not $oldTag.StartsWith($Prefix, [StringComparison]::Ordinal) -or $oldTag -eq $KeepTag) { continue }
    $suffix = $oldTag.Substring($Prefix.Length)
    if ($suffix -notmatch '^\d+\.\d+\.\d+$') { continue }
    if ([version]::Parse($suffix) -ge $keepVersion) { continue }
    gh release delete $oldTag --repo $Repository --cleanup-tag --yes
    if ($LASTEXITCODE -ne 0) { throw "Cannot delete $oldTag." }
}
