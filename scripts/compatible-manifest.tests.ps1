$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$script = Get-Content -LiteralPath (Join-Path $root 'scripts\publish-compatible-manifest.ps1') -Raw
$contractPath = Join-Path $root 'scripts\compatible-manifest-contract.ps1'
$script += Get-Content -LiteralPath $contractPath -Raw
. $contractPath
$workflow = Get-Content -LiteralPath (Join-Path $root '.github\workflows\compatible-manifest.yml') -Raw
foreach ($marker in @(
    "schema = 'evohime.compatible-set.v1'",
    'gh api --paginate --slurp',
    '-not $_.draft',
    '-not $_.prerelease',
    'release_tag = $release.tag_name',
    'minimum_version = $updaterVersion',
    'sha256 = ([string]$moduleManifest.sha256).ToLowerInvariant()',
    'Normalize-StringArray',
    'if ($null -eq $value) { return ,$result }',
    'null-элемент недопустим',
    '$dependencies = (Normalize-StringArray $moduleManifest.dependencies ''dependencies'' $module).ToArray()',
    '$changes = (Normalize-StringArray $moduleManifest.changes ''changes'' $module).ToArray()',
    "Сформированный compatible manifest содержит не-массив",
    'gh release upload $tag'
)) {
    if ($script -notmatch [regex]::Escape($marker)) { throw "Compatible manifest contract is missing: $marker" }
}
if ($workflow -notmatch 'workflow_run:' -or $workflow -notmatch 'workflow_dispatch:') {
    throw 'Compatible manifest workflow must support automatic and manual publication.'
}
if ($workflow -notmatch 'cancel-in-progress: false') { throw 'Compatible manifest publication must be serialized.' }
$bootstrap = Get-Content -LiteralPath (Join-Path $root 'scripts\validate-manifest-bootstrap.ps1') -Raw
foreach ($marker in @('releases/latest', 'gh release download $installerTag', '$setupMeta.installerVersion -ne $installerTag.Substring')) {
    if (-not $bootstrap.Contains($marker)) { throw "Bootstrap must use the verified canonical installer release: $marker" }
}
if ($bootstrap -match 'gh release download installer\s') { throw 'Bootstrap depends on retired installer alias.' }
function Assert-Throws([scriptblock]$Action, [string]$Label) {
    $caught = $false
    try { & $Action | Out-Null } catch { $caught = $true }
    if (-not $caught) { throw "Expected rejection: $Label" }
}
function New-TestRelease([string]$Tag, [bool]$Draft = $false, [bool]$Prerelease = $false) {
    [PSCustomObject]@{ tag_name = $Tag; draft = $Draft; prerelease = $Prerelease }
}
$old = New-TestRelease 'module-core-v0.0.000915'
$exact = New-TestRelease 'module-core-v0.0.000917'
$newer = New-TestRelease 'module-core-v0.0.000918'
$draft = New-TestRelease 'module-core-v0.0.000917' $true
$preview = New-TestRelease 'module-core-v0.0.000917' $false $true
if ($null -ne (Select-ExactModuleRelease -Module core -ExpectedVersion '0.0.000917' -Releases @($old, $draft, $preview))) {
    throw 'Old, draft or prerelease candidates must not satisfy the exact version.'
}
if ($null -ne (Select-ExactModuleRelease -Module core -ExpectedVersion '0.0.000917' -Releases @())) {
    throw 'Missing release must defer, never fall back.'
}
$chosen = Select-ExactModuleRelease -Module core -ExpectedVersion '0.0.000917' -Releases @($old, $exact)
if ($chosen.tag_name -cne $exact.tag_name) { throw 'Exact public release not selected.' }
Assert-Throws { Select-ExactModuleRelease -Module core -ExpectedVersion '0.0.000917' -Releases @($exact, $newer) } 'stale checkout'
Assert-Throws { Select-ExactModuleRelease -Module core -ExpectedVersion '0.0.000917' -Releases @($exact, $exact) } 'duplicate exact release'
$sha = 'a' * 40
$expected = @{ core = '0.0.000917'; 'shell-host' = '0.0.000231' }
$fixture = [PSCustomObject]@{
    generated_from = $sha
    components = @(
        [PSCustomObject]@{ id = 'core'; version = '0.0.000917'; release_tag = 'module-core-v0.0.000917' }
        [PSCustomObject]@{ id = 'shell-host'; version = '0.0.000231'; release_tag = 'module-shell-host-v0.0.000231' }
    )
}
Assert-ExpectedCompatibleSet -Manifest $fixture -ExpectedVersions $expected -SourceSha $sha
Assert-Throws { Assert-ExpectedCompatibleSet -Manifest $fixture -ExpectedVersions $expected -SourceSha ('b' * 40) } 'wrong source SHA'
$fixture.components[0].version = '0.0.000915'
$fixture.components[0].release_tag = 'module-core-v0.0.000915'
Assert-Throws { Assert-ExpectedCompatibleSet -Manifest $fixture -ExpectedVersions $expected -SourceSha $sha } 'mixed older core and newer shell'
$fixture.components[0] = $fixture.components[1]
Assert-Throws { Assert-ExpectedCompatibleSet -Manifest $fixture -ExpectedVersions $expected -SourceSha $sha } 'duplicate component'
if ([regex]::Matches($workflow, "if: steps.generate.outputs.ready == 'true'").Count -ne 3) {
    throw 'Deferred generation must skip all three validation/publication steps.'
}

# Validation-only UI success is not a publication receipt.
$uiEvent = [PSCustomObject]@{ id = 42; run_attempt = 2; workflow_id = 71; name = 'ui-bundle module'; head_sha = $sha; status = 'completed'; conclusion = 'success' }
$uiWorkflow = [PSCustomObject]@{ id = 71; name = 'ui-bundle module'; path = '.github/workflows/ui-bundle.yml' }
$uiAttempt = [PSCustomObject]@{ id = 42; run_attempt = 2; workflow_id = 71; name = 'ui-bundle module'; path = '.github/workflows/ui-bundle.yml'; head_sha = $sha; status = 'completed'; conclusion = 'success' }
$uiReleaseJob = [PSCustomObject]@{ name = 'UI bundle — release'; run_id = 42; run_attempt = 2; head_sha = $sha; status = 'completed'; conclusion = 'success' }
$uiJobs = [PSCustomObject]@{ total_count = 1; jobs = @($uiReleaseJob) }
if (-not (Test-UiBundleReleaseEvidence $uiEvent $uiWorkflow $uiAttempt $uiJobs)) { throw 'Confirmed UI release must allow manifest publication.' }
$uiReleaseJob.conclusion = 'skipped'
if (Test-UiBundleReleaseEvidence $uiEvent $uiWorkflow $uiAttempt $uiJobs) { throw 'Validation-only UI must not publish the compatibility manifest.' }
$uiReleaseJob.conclusion = 'success'
$uiReleaseJob.run_attempt = 1
Assert-Throws { Test-UiBundleReleaseEvidence $uiEvent $uiWorkflow $uiAttempt $uiJobs } 'wrong release job attempt'
$uiReleaseJob.run_attempt = 2
$uiAttempt.head_sha = 'b' * 40
Assert-Throws { Test-UiBundleReleaseEvidence $uiEvent $uiWorkflow $uiAttempt $uiJobs } 'wrong triggering SHA'
$uiAttempt.head_sha = $sha
$uiWorkflow.id = 72
Assert-Throws { Test-UiBundleReleaseEvidence $uiEvent $uiWorkflow $uiAttempt $uiJobs } 'wrong workflow ID'
$uiWorkflow.id = 71
$uiJobs.total_count = 2
Assert-Throws { Test-UiBundleReleaseEvidence $uiEvent $uiWorkflow $uiAttempt $uiJobs } 'incomplete attempt jobs'
$uiJobs.jobs = @($uiReleaseJob, $uiReleaseJob)
Assert-Throws { Test-UiBundleReleaseEvidence $uiEvent $uiWorkflow $uiAttempt $uiJobs } 'duplicate UI release job'
$uiJobs.total_count = 1
$uiJobs.jobs = @($uiReleaseJob)
$uiReleaseJob.conclusion = 'failure'
Assert-Throws { Test-UiBundleReleaseEvidence $uiEvent $uiWorkflow $uiAttempt $uiJobs } 'unexpected terminal failure'
if (-not $workflow.Contains('steps.ui_release.outputs.allowed == ''true''') -or -not $workflow.Contains('Test-UiBundleReleaseEvidence') -or
    -not $workflow.Contains('/attempts/$($event.run_attempt)') -or -not $workflow.Contains('$attemptPath/jobs?per_page=100')) {
    throw 'Automatic UI manifest generation must require exact release-job evidence.'
}
Write-Output 'compatible manifest smoke: PASS'
