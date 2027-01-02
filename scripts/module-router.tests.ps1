$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$router = Get-Content -LiteralPath (Join-Path $root '.github\workflows\module-router.yml') -Raw
if ($router -notmatch 'name: module router') { throw 'Central module router is missing.' }
if ($router -notmatch '(?m)^  workflow_dispatch:' -or $router -notmatch '(?m)^  push:' -or $router -notmatch '(?m)^    branches: \[main\]\r?$' -or -not $router.Contains("- 'release-versions/**'")) { throw 'Router must preserve manual dispatch and run on main only for canonical release-version pushes.' }
if ($router -match '(?m)^\s+uses:\s+\.\/\.github/workflows/') { throw 'Router still nests module workflows instead of dispatching separate runs.' }
if ($router -notmatch 'Invoke-ExactWorkflowDispatch') { throw 'Router does not dispatch independent module workflow runs by returned ID.' }
if ($router -match 'git diff|git log|MANUAL_BASE|base:') { throw 'Router still uses commit/path diff as the production release criterion.' }
if ($router -notmatch 'module-\$module-v|Latest-Version|release-versions/\$module\.txt') { throw 'Router does not compare module versions with module releases.' }
if ($router -notmatch 'release-versions/installer\.txt') { throw 'Router does not track installer version.' }
if ($router -notmatch 'installerNeedsUpdaterSync') { throw 'Router does not rebuild installer when updater changes.' }
if ($router -notmatch "'installer' = 'installer\.yml'") { throw 'Router does not dispatch the web installer workflow.' }
if (-not $router.Contains('$installerTag = "installer-v$installerText"') -or $router.Contains('$installerTag = ''installer''')) { throw 'Router does not probe the canonical versioned installer explicitly.' }
if ($router -notmatch 'probeOutput = @\(gh api') { throw 'Router does not probe the installer release explicitly.' }
if ($router -notmatch 'releaseAbsent.*HTTP.*404') { throw 'Router does not distinguish a missing installer release from other API failures.' }
if ($router -notmatch 'Не удалось проверить installer release') { throw 'Router does not fail closed on installer release network errors.' }
if ($router -notmatch '\$releaseAbsent\) \{ \$global:LASTEXITCODE = 0 \}') { throw 'Router does not clear the expected 404 exit code.' }
if ($router -match 'gh release download installer.*2>\$null') { throw 'Router hides installer release errors.' }
foreach ($workflow in @('core.yml','core-assets.yml','supervisor.yml','cli.yml','analysis-worker.yml','listener-module.yml','listener.yml','transaction.yml','verifier.yml','shell-host.yml','ui-bundle.yml','update-agent.yml','evals.yml','media-voice.yml','research.yml','remote-a2a.yml','ambient.yml','computer-use.yml','workflow-engine.yml','rag-memory.yml','tools-workspace.yml','tools-exec.yml','model-adapters.yml','model-router.yml')) {
    $text = Get-Content -LiteralPath (Join-Path $root ".github\workflows\$workflow") -Raw
    if ($text -match '(?m)^\s{2}push:') { throw "$workflow still has a direct push trigger." }
    if ($text -notmatch '(?m)^\s{2}workflow_call:') { throw "$workflow is not reusable." }
    if ($text -notmatch '(?m)^\s{2}workflow_dispatch:') { throw "$workflow cannot be dispatched separately." }
    if ($text -notmatch '(?m)^concurrency:\s*$') { throw "$workflow has no concurrency block." }
    if ($text -notmatch [regex]::Escape('group: evohime-module-${{ github.workflow }}')) { throw "$workflow does not isolate its own concurrency group." }
    if ($text -notmatch '(?m)^\s+cancel-in-progress:\s*false\s*$') { throw "$workflow must serialize module runs." }
}
$workflowRoot = Join-Path $root '.github\workflows'
foreach ($workflowFile in (Get-ChildItem -LiteralPath $workflowRoot -Filter '*.yml' -File)) {
    if ($workflowFile.Name -in @('module-router.yml', 'actions-history-cleanup.yml')) { continue }
    if ((Get-Content -LiteralPath $workflowFile.FullName -Raw) -match '(?m)^  push:') { throw "$($workflowFile.Name) must not have a push trigger; module-router owns release-batch pushes and hourly cleanup stays independent." }
}
if ($router -notmatch 'check-modules-manifest\.ps1' -or $router -notmatch 'check-release-version-bumps\.ps1') { throw 'Module registry and exact release-bump checks must run in module-router CI.' }
$cliWorkflow = Get-Content -LiteralPath (Join-Path $root '.github\workflows\cli.yml') -Raw
if ($cliWorkflow -notmatch '(?m)^\s+needs:\s+linux-contract\s*$') { throw 'CLI publication is not gated by the Linux contract job.' }
$shellWorkflow = Get-Content -LiteralPath (Join-Path $root '.github\workflows\shell-host.yml') -Raw
if ($shellWorkflow -notmatch 'shell-host\.zip') { throw 'Shell host workflow does not publish a complete archive.' }
if ($shellWorkflow -notmatch 'resources\\app\.asar') { throw 'Shell host workflow does not assert app.asar delivery.' }
$coreWorkflow = Get-Content -LiteralPath (Join-Path $root '.github\workflows\core.yml') -Raw
if ($coreWorkflow -notmatch "crates/model-gateway/\*\*") { throw 'Core workflow does not watch the model-gateway crate.' }
foreach ($dependent in @('model-router.yml','model-adapters.yml')) {
    $dependentWorkflow = Get-Content -LiteralPath (Join-Path $root ".github/workflows/$dependent") -Raw
    if ($dependentWorkflow -notmatch "crates/model-gateway/\*\*") { throw "$dependent does not watch its model-gateway dependency." }
}
if ($coreWorkflow -notmatch "crates/permissions/\*\*") { throw 'Core workflow does not watch the permissions crate.' }
if ($coreWorkflow -match 'crates/evohime-model-gateway|crates/evohime-permissions') { throw 'Core workflow contains stale crate paths.' }
function Get-WorkflowJob([string]$workflow, [string]$job) {
    $pattern = '(?ms)^  ' + [regex]::Escape($job) + ':\r?\n(?<body>.*?)(?=^  [a-z][a-z0-9-]*:|\z)'
    $match = [regex]::Match($workflow, $pattern)
    if (-not $match.Success) { throw "Workflow has no job '$job'." }
    return $match.Groups['body'].Value
}
function Get-PublishNeeds([string]$workflow) {
    $publish = Get-WorkflowJob $workflow 'publish'
    return [regex]::Match($publish, '(?m)^    needs: \[([^\]]+)\]').Groups[1].Value -split ',\s*'
}
$uiWorkflow = Get-Content -LiteralPath (Join-Path $root '.github\workflows\ui-bundle.yml') -Raw
$uiBuild = Get-WorkflowJob $uiWorkflow 'build'
if ($uiBuild -notmatch 'shard: \[1, 2\]' -or -not $uiBuild.Contains('npm test -- --shard=${{ matrix.shard }}/${{ strategy.job-total }}')) {
    throw 'UI bundle must run both Vitest shards.'
}
if ((Get-WorkflowJob $uiWorkflow 'publish') -notmatch '(?m)^    needs: build\s*$') {
    throw 'UI publication must wait for the complete build matrix.'
}
if ($uiWorkflow -notmatch '(?ms)workflow_dispatch:\s+inputs:\s+.*?\n      validation_only:.*?type: boolean\s+required: false\s+default: false' -or
    -not (Get-WorkflowJob $uiWorkflow 'publish').Contains("!(github.event_name == 'workflow_dispatch' && inputs.validation_only)")) {
    throw 'UI validation-only dispatch must preserve the default release path and explicitly skip publication.'
}
if ($uiBuild -notmatch 'uses: actions/upload-artifact@\S+\s+if: matrix\.shard == 2\s') {
    throw 'Only the second UI shard may upload the bundle.'
}
$moduleTemplate = Get-Content -LiteralPath (Join-Path $root '.github\workflows\module-native.yml') -Raw
$moduleNeeds = Get-PublishNeeds $moduleTemplate
$moduleJobs = @{ test = 'cargo test --locked'; build = 'cargo build --locked --release'; lint = 'cargo clippy --locked' }
foreach ($job in $moduleJobs.Keys) {
    $body = Get-WorkflowJob $moduleTemplate $job
    if ($body -match '(?m)^    needs:' -or -not $body.Contains($moduleJobs[$job])) {
        throw "Native module job '$job' must run independently."
    }
    if ($moduleNeeds -notcontains $job) { throw "Native module publication must require '$job'." }
}
$publishNeeds = Get-PublishNeeds $coreWorkflow
$testJobs = @{
    'core-integration' = 'Core integration tests'
    'core-support' = 'Support crate tests'
}
foreach ($job in $testJobs.Keys) {
    $body = Get-WorkflowJob $coreWorkflow $job
    if ($body -match '(?m)^    needs:' -or -not $body.Contains("- name: $($testJobs[$job])")) {
        throw "Core tests must run independently in '$job'."
    }
    if ($publishNeeds -notcontains $job) { throw "Core publication must require '$job'." }
}
# Сборка и запуск должны использовать одинаковые пакеты, чтобы Cargo не пересобирал их.
function Get-CoreStep([string]$name) {
    $pattern = '(?ms)^[ \t]+- name: ' + [regex]::Escape($name) + '[ \t]*\r?\n(?<body>.*?)(?=\r?\n[ \t]+- name:|\r?\n {2}[a-z][a-z0-9-]*:|\z)'
    $match = [regex]::Match($coreWorkflow, $pattern)
    if (-not $match.Success) { throw "core.yml has no step named '$name'." }
    return $match.Groups['body'].Value
}
function Assert-CoreTestPair([string]$buildStep, [string]$runStep, [string]$buildTargets, [string]$runTargets) {
    $build = Get-CoreStep $buildStep
    $run = Get-CoreStep $runStep
    if ($build -notmatch [regex]::Escape("cargo test --locked --no-run $buildTargets")) { throw "core.yml step '$buildStep' does not build test binaries for '$buildTargets'." }
    if ($run -notmatch [regex]::Escape("cargo test --locked $runTargets --no-fail-fast")) { throw "core.yml step '$runStep' does not run prebuilt '$runTargets' tests in a single bounded cargo invocation." }
    $buildPackages = @([regex]::Matches($build, '(?m)-p (\S+)') | ForEach-Object { $_.Groups[1].Value })
    $runPackages = @([regex]::Matches($run, '(?m)-p (\S+)') | ForEach-Object { $_.Groups[1].Value })
    if (-not $buildPackages.Count -or ($buildPackages -join ',') -ne ($runPackages -join ',')) { throw "core.yml step '$runStep' uses a different package set than '$buildStep' and would force a feature-unification rebuild." }
    if ($run -notmatch '(?m)^\s+timeout-minutes: \d+') { throw "core.yml step '$runStep' has no explicit step timeout." }
}
$unitBuild = Get-WorkflowJob $coreWorkflow 'core-unit-build'
$unitShards = Get-WorkflowJob $coreWorkflow 'core-unit'
if ($unitBuild -match '(?m)^    needs:' -or $unitBuild -notmatch 'python scripts/core_ci\.py build' -or
    $unitBuild -notmatch 'actions/upload-artifact@' -or $unitBuild -notmatch 'name: core-unit-harness') {
    throw 'Core library test harness must build once and publish its own checked artifact.'
}
if ($unitShards -notmatch '(?m)^    needs: core-unit-build\s*$' -or
    $unitShards -notmatch 'shard: \[heavy, rest\]' -or $unitShards -notmatch 'fail-fast: false' -or
    $unitShards -notmatch 'actions/download-artifact@' -or $unitShards -notmatch 'name: core-unit-harness' -or
    -not $unitShards.Contains('python scripts/core_ci.py run --shard ${{ matrix.shard }}') -or
    $unitShards -match 'cargo test|cargo build') {
    throw 'Core unit shards must run the same prebuilt harness in both exhaustive matrix jobs.'
}
if ($publishNeeds -notcontains 'core-unit-build' -or $publishNeeds -notcontains 'core-unit') {
    throw 'Core publication must wait for the test harness and every unit shard.'
}
if ((Get-CoreStep 'Core unit tests') -notmatch '(?m)^\s+timeout-minutes: \d+') {
    throw 'Core unit shards have no explicit test execution timeout.'
}
$coreCiHelper = Get-Content -LiteralPath (Join-Path $root 'scripts\core_ci.py') -Raw
foreach ($required in @('assert_partition', 'verify_result', 'GITHUB_SHA', 'GITHUB_RUN_ID', 'sha256', 'expected_shard')) {
    if (-not $coreCiHelper.Contains($required)) { throw "Core harness helper lacks $required." }
}
foreach ($job in @('core-unit-build', 'release')) {
    $body = Get-WorkflowJob $coreWorkflow $job
    $profile = if ($job -eq 'core-unit-build') { 'debug' } else { 'release' }
    if ($body -notmatch 'cache-workspace-crates: true' -or
        -not $body.Contains('EVOHIME_CORE_WORKSPACE_INPUT_HASH: workspace-v3-${{ steps.core-cache.outputs.key }}') -or
        -not $body.Contains('run: python scripts/core_ci.py cache-key --normalize-sources') -or
        $body -notmatch 'env-vars: EVOHIME_CORE_WORKSPACE_INPUT_HASH' -or
        -not $body.Contains("python scripts/core_ci.py clean --profile $profile --all-local") -or
        -not $body.Contains("python scripts/core_ci.py clean --profile $profile }") -or
        -not $body.Contains("run: python scripts/core_ci.py clean --profile $profile") -or
        $body -notmatch 'Keep only local dependency build artifacts') {
        throw "Core $job cache does not isolate source generations and rebuild stale workspace crates in the correct profile."
    }
    foreach ($stage in @('restored', 'cleaned', 'built')) {
        if (-not $body.Contains("python scripts/core_ci.py cache-probe --profile $profile --stage $stage")) {
            throw "Core $job lacks $stage dependency artifact diagnostics."
        }
    }
}
$validation = Get-Content -LiteralPath (Join-Path $root '.github\workflows\core-ci-validation.yml') -Raw
if ($validation -notmatch 'uses: \.\/\.github/workflows/core\.yml' -or $validation -notmatch 'validation_only: true' -or
    (Get-WorkflowJob $coreWorkflow 'publish') -notmatch 'inputs\.validation_only != true') {
    throw 'Core CI validation must reuse the module workflow and never publish a module.'
}
if ($coreWorkflow -notmatch '(?ms)workflow_call:\s+inputs:\s+source_sha:.*?type: string' -or $validation -notmatch 'source_sha: \$\{\{ inputs\.source_sha \|\| github\.sha \}\}') { throw 'Core reusable workflow must declare and receive source_sha.' }

Assert-CoreTestPair 'Core integration test build' 'Core integration tests' "--bins --test '*' --examples" "--bins --test '*'"
foreach ($step in @('Core integration test build', 'Core integration tests')) {
    if ((Get-CoreStep $step) -match '--(tests|lib|all-targets)\b') { throw "$step includes the Core library tests already owned by core-unit." }
}
if ((Get-CoreStep 'Core integration tests') -notmatch '-- --show-output' -or $coreWorkflow -match '--test\s+workspace_storage_measurement') {
    throw 'Core storage measurements must be reported in the integration run without a second invocation.'
}
Assert-CoreTestPair 'Support crate test build' 'Support crate tests' '--lib' '--lib'
# Windows-only cross-process admission tests are not covered by the Linux
# desktop-ipc job; keep the library in both Windows support invocations.
foreach ($step in @('Support crate test build', 'Support crate tests')) {
    if ((Get-CoreStep $step) -notmatch '(?m)^\s+-p evohime-desktop-ipc\s*$') {
        throw "Core Windows support step '$step' must include desktop-ipc."
    }
}
$windowsWorkflow = Get-Content -LiteralPath (Join-Path $root '.github\workflows\windows.yml') -Raw
if ($windowsWorkflow -notmatch 'function Invoke-BoundedCargoTest\(\[string\]\$package, \[int\]\$timeoutMinutes\)') { throw 'windows.yml hides the bounded test timeout behind an implicit default.' }
if ($windowsWorkflow -notmatch "Invoke-BoundedCargoTest 'evohime-core' 20") { throw 'windows.yml does not bound the core test run.' }
if ($windowsWorkflow -notmatch "Invoke-BoundedCargoTest 'evohime-model-gateway' 8") { throw 'windows.yml does not bound the model-gateway test run.' }
if ($windowsWorkflow -notmatch "Invoke-BoundedCargoTest 'evohime-permissions' 8") { throw 'windows.yml does not bound the permissions test run.' }
$moduleRelease = Get-Content -LiteralPath (Join-Path $root 'scripts\module-release.ps1') -Raw
if ($moduleRelease -notmatch "'crates/model-gateway'") { throw 'Core module release routing does not include model-gateway.' }
if ($moduleRelease -notmatch "'crates/permissions'") { throw 'Core module release routing does not include permissions.' }
if ($moduleRelease -notmatch "'crates/evohime-cli-protocol'") { throw 'CLI module release routing does not include evohime-cli-protocol.' }
if ($moduleRelease -match 'crates/evohime-model-gateway|crates/evohime-permissions') { throw 'Core module release routing contains stale crate paths.' }
$nativeWorkflow = Get-Content -LiteralPath (Join-Path $root '.github\workflows\windows.yml') -Raw
if ($nativeWorkflow -notmatch 'actions/download-artifact@v8' -or $nativeWorkflow -notmatch 'build-windows-native\.ps1 -SkipBuild') { throw 'Native workflow still rebuilds instead of consuming checked artifacts.' }
$nativeRust = [regex]::Match($nativeWorkflow, '(?ms)^  rust-heavy:\r?\n(.*?)(?=^  [a-z][a-z-]*:)').Groups[1].Value
if ($nativeRust -notmatch '(?m)^    timeout-minutes: 90\s*$') { throw 'Native Rust acceptance requires the bounded 90-minute budget for cold builds and release evidence.' }
$nativePackage = [regex]::Match($nativeWorkflow, '(?m)^  build-native:\r?\n    if: (.+)$').Groups[1].Value
foreach ($condition in @("needs.changes.result == 'success'", "needs.rust-heavy.result == 'success'", "needs.electron-heavy.result == 'success'")) {
    if (-not $nativePackage.Contains($condition)) { throw "Native package must require successful artifact producer: $condition" }
}
if ($nativePackage -match 'contains\(needs\.\*\.result') { throw 'Native packaging must not accept cancelled or skipped artifact producers.' }
$installer = Get-Content -LiteralPath (Join-Path $root '.github\workflows\installer.yml') -Raw
if ($installer -match '(?m)^\s{2}push:') { throw 'web installer workflow still has a direct push trigger.' }
foreach ($separate in @('android.yml','pages.yml')) {
    $separateWorkflow = Get-Content -LiteralPath (Join-Path $root ".github\workflows\$separate") -Raw
    if ($separateWorkflow -notmatch '(?m)^\s{2}workflow_dispatch:') { throw "$separate lost its deliberate manual publication path." }
}
if ($installer -notmatch '(?m)^\s{2}workflow_call:\s*$') { throw 'web installer workflow is not reusable.' }
if ($installer -notmatch "github\.event_name == 'workflow_dispatch'") { throw 'web installer publish job is not enabled for routed runs.' }
if ($installer -notmatch "github\.event_name == 'workflow_call'") { throw 'web installer publish job is not enabled for reusable runs.' }
if ($installer -notmatch 'github\.ref == .refs/heads/main') { throw 'web installer publish job is not restricted to main.' }
if ($installer -notmatch [regex]::Escape('group: evohime-web-installer')) { throw 'web installer workflow does not use a fixed concurrency group.' }
if ($installer -notmatch '(?m)^\s+cancel-in-progress:\s*false\s*$') { throw 'web installer workflow must serialize releases.' }
if ($installer -notmatch 'release-versions\\installer\.txt') { throw 'web installer workflow does not consume the canonical installer version.' }
if ($installer -notmatch 'build-installer-source\.ps1') { throw 'web installer workflow does not build the minimal source.' }
if ($installer -notmatch 'installer-content\.tests\.ps1') { throw 'web installer workflow misses the content gate.' }
$manifestModules = @((Get-Content -LiteralPath (Join-Path $root 'modules.manifest.json') -Raw | ConvertFrom-Json).modules | Where-Object { $_.id -ne 'installer' } | ForEach-Object { [string]$_.id })
foreach ($module in $manifestModules) {
    $expected = $module + ': ${{ steps.select.outputs.' + $module + ' }}'
    if ($router -notmatch [regex]::Escape($expected)) { throw "Router output is missing: $module" }
}
if ($router -notmatch 'MANUAL_MODULES') { throw 'Router does not expose an explicit manual module override.' }
$dispatchBlock = ($router -split '(?m)^  dispatch:', 2)[1]
if ($dispatchBlock -notmatch 'Resolve-DispatchedRun' -or $dispatchBlock -notmatch 'Get-ExactWorkflowDispatchRun' -or $dispatchBlock -notmatch 'Invoke-ExactWorkflowDispatch') { throw 'Router does not bind returned dispatch run IDs.' }
if ($dispatchBlock -match 'display_title|baselineRunId|Get-LatestWorkflowRunId') { throw 'Router still relies on UI titles or unrelated run registration.' }
if ($dispatchBlock -notmatch 'gh run view') { throw 'Router does not wait for dispatched module workflows.' }
if ($dispatchBlock -notmatch 'conclusion -ne .success') { throw 'Router does not fail when a dispatched module workflow fails.' }
$dispatchOnly = Get-WorkflowJob $router 'dispatch'
$finalizeBlock = (Get-WorkflowJob $router 'finalize')
if ($dispatchOnly -match "Invoke-ExactWorkflowDispatch .*compatible-manifest\.yml" -or $finalizeBlock -notmatch "Invoke-ExactWorkflowDispatch .*compatible-manifest\.yml") { throw 'Manifest must run only after router receipt upload.' }
if ($dispatchOnly -notmatch 'evohime\.batch-receipt\.v1' -or $dispatchBlock -notmatch 'gate_runs' -or $dispatchBlock -notmatch 'required_jobs') { throw 'Router does not create a receipt with exact gate and successful job evidence.' }
if ($dispatchOnly -notmatch 'successfulJobs\.Count -lt 1' -or $dispatchBlock -notmatch 'jobs\.total_count -lt 1') { throw 'Router can accept a skipped or all-skipped child run.' }
if ($finalizeBlock -notmatch "Invoke-ExactWorkflowDispatch .*installer\.yml" -or $finalizeBlock -notmatch 'Get-ExactWorkflowDispatchRun') { throw 'Finalizer does not bind exact manifest and installer IDs.' }
. (Join-Path $PSScriptRoot 'module-router-dispatch.ps1')
if ((ConvertTo-ExactWorkflowRunId ([PSCustomObject]@{ workflow_run_id = 123 })) -ne 123) { throw 'Dispatch response ID not retained.' }
$missingIdRejected = $false
try { ConvertTo-ExactWorkflowRunId ([PSCustomObject]@{}) | Out-Null } catch { $missingIdRejected = $true }
if (-not $missingIdRejected) { throw 'An ambiguous dispatch was accepted.' }
$testSha = 'a' * 40
$testRun = [PSCustomObject]@{ id = 123; event = 'workflow_dispatch'; head_branch = 'main'; head_sha = $testSha; path = '.github/workflows/core.yml'; run_attempt = 1; display_title = 'Readable workflow name' }
Assert-ExactWorkflowDispatchRun $testRun 'core.yml' 'main' $testSha 123
$testRun.id = 124
$wrongIdRejected = $false
try { Assert-ExactWorkflowDispatchRun $testRun 'core.yml' 'main' $testSha 123 } catch { $wrongIdRejected = $true }
if (-not $wrongIdRejected) { throw 'A different run was accepted.' }
$workflowMap = ($dispatchOnly -split '\$workflowFiles = @\{', 2)[1].Split('}')[0]
$entries = [regex]::Matches($workflowMap, "'([a-z0-9-]+)' = '([a-z0-9-]+\.yml)'")
if ($entries.Count -lt 32) { throw 'Incomplete batch workflow map.' }
foreach ($entry in $entries) {
    $childFile = Join-Path $workflowRoot $entry.Groups[2].Value
    $title = 'run-name: ${{ github.workflow }}'
    if ((Get-Content -LiteralPath $childFile) -cnotcontains $title) { throw "Incorrect readable title in $childFile" }
}
if ($dispatchOnly -notmatch 'batch_run_id = \[string\]\$env:GITHUB_RUN_ID' -or $dispatchBlock -notmatch 'batch_run_attempt = \[string\]\$env:GITHUB_RUN_ATTEMPT') { throw 'Router does not pass its exact run identity to child workflows.' }
if ($router -notmatch 'actions/upload-artifact@v7' -or $router -notmatch 'evohime-batch-receipt-\$\{\{ github\.run_attempt \}\}') { throw 'Router does not persist the receipt artifact before finalization.' }
if ($finalizeBlock -notmatch 'needs: \[changes, dispatch\]' -or $finalizeBlock -notmatch 'state\.conclusion -ne .success') { throw 'Manifest finalization is not downstream of successful dispatch and manifest completion.' }
if ($dispatchOnly -notmatch 'Ошибки дочерних workflow до публикации совместимого комплекта') { throw 'Router does not preserve the previous compatible set on failed children.' }
foreach ($module in $manifestModules) {
    if ($dispatchBlock -notmatch [regex]::Escape("'$module'")) { throw "Dispatch map is missing: $module" }
}
$coreCargoToml = Get-Content -LiteralPath (Join-Path $root 'crates\evohime-core\Cargo.toml') -Raw
if ($coreCargoToml -match '(?m)^\s*evohime-hive\s*=') { throw 'evohime-core must not depend directly on evohime-hive; use evohime-hive-contract.' }

# The observed failure: the paginated list omitted model-router 0.0.22.
# An automatic candidate must consult the exact release and must not publish
# over an existing tag. The injected readers avoid any live network calls.
. (Join-Path $PSScriptRoot 'module-router-release-probe.ps1')
if ($router -notmatch 'if \(\$selected -and \$manual\.Count -eq 0\)' -or
    $router -notmatch 'Test-ModuleRouterReleaseAbsent -Module \$module -Version \$currentText' -or
    -not $router.Contains('"releases/tags/$tag"') -or -not $router.Contains('"git/ref/tags/$tag"')) {
    throw 'Automatic module routing must explicitly probe the exact release and tag, not alter manual selection.'
}
$hash = 'a' * 64
$tag = 'module-model-router-v0.0.22'
$fixtureRelease = [PSCustomObject]@{
    tag_name = $tag; draft = $false; prerelease = $false; published_at = '2026-12-29T12:00:00Z'
    assets = @(
        [PSCustomObject]@{ id = 1; name = 'model-router.manifest.json'; size = 100; state = 'uploaded' }
        [PSCustomObject]@{ id = 2; name = 'evohime-model-router.exe'; size = 123; state = 'uploaded'; digest = "sha256:$hash" }
    )
}
$fixtureManifest = [PSCustomObject]@{
    schema = 'evohime.module-release.v1'; module = 'model-router'; version = '0.0.22'
    release_tag = $tag; artifact = 'evohime-model-router.exe'; size = 123; sha256 = $hash
}
function Test-AutoRouterCandidate([scriptblock]$ReadRelease, [scriptblock]$ReadTag, [scriptblock]$ReadManifest) {
    return Test-ModuleRouterReleaseAbsent -Module 'model-router' -Version '0.0.22' -ExpectedArtifact 'evohime-model-router.exe' -ReadRelease $ReadRelease -ReadTag $ReadTag -ReadManifest $ReadManifest
}
function Assert-AutoRouterRejects([scriptblock]$Command, [string]$Failure) {
    $rejected = $false
    try { & $Command | Out-Null } catch { $rejected = $true }
    if (-not $rejected) { throw $Failure }
}
if (Test-AutoRouterCandidate { param($requested) if ($requested -cne 'module-model-router-v0.0.22') { throw 'Wrong exact release tag.' }; $fixtureRelease } { throw 'Tag lookup must not be needed when release exists.' } { param($id) if ($id -ne 1) { throw 'Wrong manifest ID.' }; $fixtureManifest }) {
    throw 'Published exact version omitted from list was selected again.'
}
if (-not (Test-AutoRouterCandidate { $null } { param($requested) if ($requested -cne 'module-model-router-v0.0.22') { throw 'Wrong exact Git tag.' }; $null } { throw 'Missing release has no manifest.' })) {
    throw 'Confirmed absence of both release and tag must permit publication.'
}
Assert-AutoRouterRejects { Test-AutoRouterCandidate { $null } { [PSCustomObject]@{ ref = "refs/tags/$tag" } } { throw 'Unexpected manifest read.' } } 'Existing Git tag without release was treated as unpublished.'
Assert-AutoRouterRejects { Test-AutoRouterCandidate { throw 'HTTP 503' } { $null } { $null } } 'Release API error was treated as absence.'
Assert-AutoRouterRejects { Test-AutoRouterCandidate { $null } { throw 'HTTP 403' } { $null } } 'Tag API error was treated as absence.'
$fixtureManifest.version = '0.0.21'
Assert-AutoRouterRejects { Test-AutoRouterCandidate { $fixtureRelease } { $null } { $fixtureManifest } } 'Manifest for another version was accepted.'
$fixtureManifest.version = '0.0.22'
$fixtureRelease.assets[1].size = 456
Assert-AutoRouterRejects { Test-AutoRouterCandidate { $fixtureRelease } { $null } { $fixtureManifest } } 'Mismatched artifact size was accepted.'
$fixtureRelease.assets[1].size = 123
$fixtureRelease.assets[1].digest = 'sha256:' + ('b' * 64)
Assert-AutoRouterRejects { Test-AutoRouterCandidate { $fixtureRelease } { $null } { $fixtureManifest } } 'Mismatched artifact digest was accepted.'
$fixtureRelease.assets[1].digest = "sha256:$hash"
$fixtureRelease.draft = $true
Assert-AutoRouterRejects { Test-AutoRouterCandidate { $fixtureRelease } { $null } { $fixtureManifest } } 'Draft release was treated as published.'


# Exercise the real transport adapter and shared retry function with HTTP
# response envelopes. The previous regression's injected ReadRelease=$null
# bypassed the dynamic-scoping collision with Invoke-WithRetry.AllowNotFound.
. (Join-Path $PSScriptRoot 'gh-retry.ps1')
$script:routerHttpFixtures = [System.Collections.Generic.Queue[object]]::new()
$script:routerHttpPaths = [System.Collections.Generic.List[string]]::new()
function Invoke-WebRequest {
    [CmdletBinding()]
    param([string]$Uri, [hashtable]$Headers, [switch]$SkipHttpErrorCheck, [int]$TimeoutSec)
    if (-not $SkipHttpErrorCheck -or $TimeoutSec -ne 30 -or $script:routerHttpFixtures.Count -eq 0) { throw 'Unexpected mocked HTTP request.' }
    $fixture = $script:routerHttpFixtures.Dequeue()
    [void]$script:routerHttpPaths.Add($Uri)
    return $fixture
}
# The real retry loop still executes five attempts; only avoid real sleeps.
function Start-Sleep { param([int]$Seconds) }
function Add-RouterHttpFixture([int]$Status, [string]$Content = '{}') {
    $script:routerHttpFixtures.Enqueue([PSCustomObject]@{ StatusCode = $Status; Content = $Content })
}
function Assert-RouterHttpPaths([string[]]$Expected) {
    if ($script:routerHttpFixtures.Count -ne 0 -or ($script:routerHttpPaths -join '|') -cne ($Expected -join '|')) {
        throw 'Exact module release HTTP requests did not match the fixture.'
    }
    $script:routerHttpPaths.Clear()
}
$fixtureRepository = 'example/EvoHime'
$fixtureTag = 'module-ui-bundle-v0.0.0576'
$fixtureApiRoot = "https://api.github.com/repos/$fixtureRepository"
function Test-NewModuleRouterVersion {
    Test-ModuleRouterReleaseAbsent -Module 'ui-bundle' -Version '0.0.0576' -ExpectedArtifact 'ui-bundle.zip' -ReadRelease {
        param($tag)
        Get-ModuleRouterApiObject -Repository $fixtureRepository -Path "releases/tags/$tag" -AllowNotFound
    } -ReadTag {
        param($tag)
        Get-ModuleRouterApiObject -Repository $fixtureRepository -Path "git/ref/tags/$tag" -AllowNotFound
    } -ReadManifest {
        throw 'Missing release must never request manifest.'
    }
}
Add-RouterHttpFixture 404
Add-RouterHttpFixture 404
if (-not (Test-NewModuleRouterVersion)) { throw 'Actual dual HTTP 404 responses must permit a new version.' }
Assert-RouterHttpPaths @("$fixtureApiRoot/releases/tags/$fixtureTag", "$fixtureApiRoot/git/ref/tags/$fixtureTag")

Add-RouterHttpFixture 404
Add-RouterHttpFixture 200 '{"ref":"refs/tags/module-ui-bundle-v0.0.0576"}'
Assert-AutoRouterRejects { Test-NewModuleRouterVersion } 'Existing Git tag after exact release HTTP 404 must fail closed.'
Assert-RouterHttpPaths @("$fixtureApiRoot/releases/tags/$fixtureTag", "$fixtureApiRoot/git/ref/tags/$fixtureTag")

for ($i = 0; $i -lt 5; $i++) { Add-RouterHttpFixture 404 }
Assert-AutoRouterRejects { Get-ModuleRouterApiObject -Repository $fixtureRepository -Path 'releases/assets/1' -Accept 'application/octet-stream' } 'Manifest HTTP 404 must not be interpreted as permitted absence.'
Assert-RouterHttpPaths (@("$fixtureApiRoot/releases/assets/1") * 5)

for ($i = 0; $i -lt 5; $i++) { Add-RouterHttpFixture 403 }
Assert-AutoRouterRejects { Get-ModuleRouterApiObject -Repository $fixtureRepository -Path "releases/tags/$fixtureTag" -AllowNotFound } 'HTTP 403 must never be treated as absence.'
Assert-RouterHttpPaths (@("$fixtureApiRoot/releases/tags/$fixtureTag") * 5)

Write-Host 'module-router smoke tests passed.'
