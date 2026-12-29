[CmdletBinding()]
param()

$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'cargo-lib-test-gate.ps1')
$repo = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
$automationFiles = @(
    (Join-Path $repo 'crates\evohime-workflow\src\automation.rs'),
    (Join-Path $repo 'crates\evohime-workflow\src\automation_runtime.rs'),
    (Join-Path $repo 'crates\evohime-workflow\src\automation_scheduler.rs'),
    (Join-Path $repo 'crates\evohime-workflow\src\automation_simulation.rs'),
    (Join-Path $repo 'crates\evohime-workflow\src\automation_acceptance.rs'),
    (Join-Path $repo 'crates\evohime-local-storage\src\automation_store.rs')
)
foreach ($path in $automationFiles) {
    if (-not (Test-Path -LiteralPath $path)) { throw "Automation gate input missing: $path" }
}

$wiringChecks = @{
    'crates\evohime-core\src\main.rs' = 'poll_automation_schedules'
    'crates\evohime-core\src\ipc_bridge_ambient_automation_collaboration.rs' = 'dispatch_trigger_automation'
    'crates\desktop-ipc\proto\evohime.desktop.proto' = 'trigger_automation = 131'
    'desktop\evohime-electron\src\main\shell-bridge.ts' = 'automation.trigger'
}
foreach ($entry in $wiringChecks.GetEnumerator()) {
    $path = Join-Path $repo $entry.Key
    $raw = Get-Content -LiteralPath $path -Raw
    if (-not $raw.Contains($entry.Value)) { throw "Automation wiring missing: $($entry.Value) in $path" }
}

# Automation contracts must stay filesystem/network/process free. Provider
# calls are represented by the bounded operation contract and are dispatched
# by the existing Core gateway, not by this module.
foreach ($path in $automationFiles) {
    $raw = Get-Content -LiteralPath $path -Raw
    foreach ($forbidden in @('std::fs', 'reqwest::', 'std::process::Command', 'create_dir_all')) {
        if ($raw.Contains($forbidden)) { throw "Forbidden host capability $forbidden in $path" }
    }
}

Push-Location $repo
try {
    Invoke-AutomationAcceptanceTests
    Invoke-VerifiedCargoLibTests -Package 'evohime-local-storage' -Filter 'automation_store::tests::' -Expected @(
        'automation_store::tests::idempotency_is_durable_and_scoped',
        'automation_store::tests::schedule_cursor_is_durable_and_compare_and_swap_fenced',
        'automation_store::tests::schedule_keeps_immutable_preset_snapshot_reference',
        'automation_store::tests::archive_restore_is_atomic_checksum_verified_and_retention_bounded'
    )
    & cargo check --locked -p evohime-core -p evohime-local-storage
    if ($LASTEXITCODE -ne 0) { throw "Automation locked check failed with exit code $LASTEXITCODE" }
} finally { Pop-Location }
Write-Output 'automation runtime boundary gate: PASS'
