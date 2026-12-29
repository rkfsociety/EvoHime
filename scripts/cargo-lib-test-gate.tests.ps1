$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'cargo-lib-test-gate.ps1')

function Assert-Rejected([scriptblock]$Action, [string]$ExpectedMessage) {
    $caught = $null
    try { & $Action | Out-Null } catch { $caught = $_ }
    if ($null -eq $caught -or $caught.Exception.Message -notlike "*$ExpectedMessage*") {
        throw "Expected rejection: $ExpectedMessage"
    }
}

$expected = @('automation::tests::first')
$listed = @(Get-VerifiedCargoLibTestInventory -Output @('automation::tests::first: test', 'automation::tests::second: test', '2 tests, 0 benchmarks') -Package fixture -Filter automation -Expected $expected)
if ($listed.Count -ne 2) { throw 'Fixture inventory count mismatch' }
Assert-VerifiedCargoLibTestResults -Output @('test automation::tests::second ... ok', 'test automation::tests::first ... ok', 'test result: ok. 2 passed; 0 failed; 0 ignored') -Package fixture -Listed $listed

Assert-Rejected { Get-VerifiedCargoLibTestInventory -Output @('0 tests, 0 benchmarks') -Package fixture -Filter automation -Expected $expected } 'selected zero tests'
Assert-Rejected { Get-VerifiedCargoLibTestInventory -Output @('unrelated::test: test') -Package fixture -Filter automation -Expected $expected } 'Required test missing'
Assert-Rejected { Get-VerifiedCargoLibTestInventory -Output @('automation::tests::first: test', 'automation::tests::second: test') -Package fixture -Filter automation -Expected $expected -Exact } 'Exact test filter selected 2'
Assert-Rejected { Assert-VerifiedCargoLibTestResults -Output @('test automation::tests::first ... ok', 'test automation::tests::second ... ignored') -Package fixture -Listed $listed } 'Discovered test did not pass'
Write-Host 'Cargo library test inventory gate: PASS'
