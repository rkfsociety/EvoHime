# Shared CI-only helper: Cargo's success exit status alone is not evidence that
# a filter selected any tests. Verify the discovered inventory and each result.
function Get-VerifiedCargoLibTestInventory {
    param([object[]]$Output, [string]$Package, [string]$Filter, [string[]]$Expected, [switch]$Exact)
    $listed = @([regex]::Matches(($Output -join "`n"), '(?m)^([^\r\n]+): test\r?$') | ForEach-Object { $_.Groups[1].Value })
    if ($listed.Count -eq 0) { throw "Cargo test filter selected zero tests: ${Package}/${Filter}" }
    foreach ($name in $Expected) {
        if ($listed -cnotcontains $name) { throw "Required test missing: ${Package}/$name" }
    }
    if ($Exact -and $listed.Count -ne 1) { throw "Exact test filter selected $($listed.Count) tests: ${Package}/${Filter}" }
    return $listed
}

function Assert-VerifiedCargoLibTestResults {
    param([object[]]$Output, [string]$Package, [string[]]$Listed)
    $report = $Output -join "`n"
    foreach ($name in $Listed) {
        if ($report -cnotmatch ('(?m)^test ' + [regex]::Escape($name) + ' \.\.\. ok\r?$')) {
            throw "Discovered test did not pass: ${Package}/$name"
        }
    }
}

function Invoke-VerifiedCargoLibTests {
    [CmdletBinding()]
    param(
        [Parameter(Mandatory)][string]$Package,
        [Parameter(Mandatory)][string]$Filter,
        [Parameter(Mandatory)][string[]]$Expected,
        [switch]$Exact
    )

    $cargoArgs = @('test', '--locked', '--color', 'never', '-p', $Package, '--lib', $Filter, '--')
    if ($Exact) { $cargoArgs += '--exact' }

    $listing = @(& cargo @cargoArgs --list --color never 2>&1)
    $exitCode = $LASTEXITCODE
    $listing | Write-Host
    if ($exitCode -ne 0) { throw "Cargo test inventory failed: ${Package}/${Filter} ($exitCode)" }
    $listed = @(Get-VerifiedCargoLibTestInventory -Output $listing -Package $Package -Filter $Filter -Expected $Expected -Exact:$Exact)

    $results = @(& cargo @cargoArgs --color never 2>&1)
    $exitCode = $LASTEXITCODE
    $results | Write-Host
    if ($exitCode -ne 0) { throw "Cargo tests failed: ${Package}/${Filter} ($exitCode)" }
    Assert-VerifiedCargoLibTestResults -Output $results -Package $Package -Listed $listed
    Write-Host "Verified $($listed.Count) tests passed: ${Package}/${Filter}"
}

function Invoke-AutomationAcceptanceTests {
    Invoke-VerifiedCargoLibTests -Package 'evohime-workflow' -Filter 'automation_acceptance::tests::' -Expected @(
        'automation_acceptance::tests::a01_fixture_is_bounded_and_repeatable',
        'automation_acceptance::tests::a02_overlap_and_duplicate_are_blocked',
        'automation_acceptance::tests::a03_stale_lease_cannot_publish',
        'automation_acceptance::tests::a04_cancel_and_provider_failure_are_typed',
        'automation_acceptance::tests::a07_history_limits_are_explicit',
        'automation_acceptance::tests::a08_effect_boundary_revalidates_snapshots'
    )
}
