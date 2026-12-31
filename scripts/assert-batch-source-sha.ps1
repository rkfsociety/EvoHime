[CmdletBinding()]
param(
    [Parameter(Mandatory)]
    [ValidatePattern('^[0-9a-f]{40}$')]
    [string]$ExpectedSha
)

$ErrorActionPreference = 'Stop'
if ($env:GITHUB_SHA -ne $ExpectedSha) {
    throw "Workflow source SHA does not match the pinned batch SHA ($ExpectedSha)."
}
if (-not $env:GITHUB_REPOSITORY -or -not $env:GH_TOKEN) {
    throw 'GitHub repository/token context is unavailable for the batch SHA check.'
}
$refJson = gh api "repos/$env:GITHUB_REPOSITORY/git/ref/heads/main"
if ($LASTEXITCODE -ne 0) { throw 'Unable to verify the current main SHA before publication.' }
$ref = $refJson | ConvertFrom-Json
if ($ref.object.sha -ne $ExpectedSha) {
    throw "main advanced during batch validation ($($ref.object.sha)); publication is blocked."
}
Write-Host "Verified publication source SHA $ExpectedSha is still main."
