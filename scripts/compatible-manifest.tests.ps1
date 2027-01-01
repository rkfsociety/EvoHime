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
if ($workflow -match '(?m)^\s{2}workflow_run:' -or $workflow -notmatch 'workflow_dispatch:' -or $workflow -notmatch 'router_run_id:' -or $workflow -notmatch 'router_run_attempt:') {
    throw 'Compatible manifest must be manually dispatched with exact router receipt identity.'
}
foreach ($event in @('workflow_dispatch', 'push')) { if (-not (Test-BatchRouterEvent $event)) { throw "Exact $event router identity must remain eligible." } }
foreach ($event in @('pull_request', 'schedule', 'workflow_run')) { if (Test-BatchRouterEvent $event) { throw "Unrelated $event router identity must be rejected." } }
if ($workflow -notmatch 'Test-BatchRouterEvent \$router\.event' -or $workflow -notmatch "head_branch -cne 'main'" -or $workflow -notmatch 'head_sha -cne \$env:SOURCE_SHA' -or $workflow -notmatch 'run_attempt -cne \$env:ROUTER_RUN_ATTEMPT' -or -not $workflow.Contains("router.path -notmatch '^\.github/workflows/module-router\.yml(?:@.*)?$'")) {
    throw 'Push router acceptance must preserve exact workflow, ref, SHA and attempt identity gates.'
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
if ([regex]::Matches($workflow, "if: steps.generate.outputs.ready == 'true'").Count -ne 4) {
    throw 'Deferred generation must skip all four validation/publication steps.'
}

# A direct same-SHA dispatch is insufficient: the exact router attempt and all mandatory gate receipts are required.
$requiredByGate = @{
    'native-acceptance' = @('Документация', 'Rust — тесты и security-гейты', 'Electron — E2E и пакет', 'Сборка — native package и smoke')
    'rustdoc' = @('Workspace rustdoc and doc-tests')
    'core-validation' = @('validate / Core — Linux headless CLI runtime', 'validate / Core — unit test build', 'validate / Core — unit tests (heavy)', 'validate / Core — unit tests (rest)', 'validate / Core — integration tests', 'validate / Core — support library tests', 'validate / Core — lint', 'validate / Core — release build')
    'appcontainer-boundary' = @('windows-appcontainer-boundary')
    'eval-gate' = @('Redacted trace and benchmark reports')
    'android-validation' = @('build', 'native-tests')
}
$receipt = [PSCustomObject]@{
    schema = 'evohime.batch-receipt.v1'; router_run_id = '123'; router_run_attempt = '2'; source_sha = $sha; ref = 'main'
    gate_runs = @('native-acceptance','rustdoc','core-validation','appcontainer-boundary','eval-gate','android-validation' | ForEach-Object {
        [PSCustomObject]@{ module = $_; run_id = '200'; run_attempt = '1'; required_jobs = @($requiredByGate[$_]) }
    })
    module_runs = @([PSCustomObject]@{ module = 'ui-bundle'; run_id = '201'; run_attempt = '1'; required_jobs = @('UI bundle — release') })
}
if (-not (Test-BatchReceiptShape $receipt $sha '123' '2')) { throw 'Valid exact router receipt was rejected.' }
Assert-Throws { Test-BatchReceiptShape $receipt ('b' * 40) '123' '2' } 'wrong source SHA'
Assert-Throws { Test-BatchReceiptShape $receipt $sha '124' '2' } 'wrong router run ID'
Assert-Throws { Test-BatchReceiptShape $receipt $sha '123' '1' } 'wrong router attempt'
$receipt.gate_runs = @($receipt.gate_runs | Where-Object { $_.module -ne 'rustdoc' })
Assert-Throws { Test-BatchReceiptShape $receipt $sha '123' '2' } 'missing required gate'
$receipt.gate_runs += [PSCustomObject]@{ module = 'rustdoc'; run_id = '202'; run_attempt = '1'; required_jobs = @() }
Assert-Throws { Test-BatchReceiptShape $receipt $sha '123' '2' } 'all-skipped or no successful required job'
if ($workflow -notmatch 'evohime-batch-receipt-\$env:ROUTER_RUN_ATTEMPT' -or
    -not $workflow.Contains('run-name: compatible-manifest — compatible-router-${{ inputs.router_run_id || ''manual'' }}-${{ inputs.router_run_attempt || ''0'' }}') -or
    -not $workflow.Contains('$expectedTitle = "$($child.module) — batch-router-$env:ROUTER_RUN_ID-$env:ROUTER_RUN_ATTEMPT"') -or
    $workflow -notmatch 'display_title -cne \$expectedTitle' -or
    $workflow -notmatch 'conclusion -cne' -or
    $workflow -notmatch 'status -ceq ''completed''' -or
    $workflow -notmatch 'required_jobs' -or
    $workflow -notmatch 'runs/\$\(\$child.run_id\)/attempts/\$\(\$child.run_attempt\)/jobs') {
    throw 'Manifest publication does not verify exact receipt artifact, batch child identity and successful attempt jobs.'
}
Write-Output 'compatible manifest smoke: PASS'
