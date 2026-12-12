[CmdletBinding()]
param(
    [string]$FixturePath = (Join-Path $PSScriptRoot '..\tests\evals\fixtures'),
    [string]$ArtifactPath = (Join-Path $PSScriptRoot '..\artifacts\eval-gate\summary.jsonl')
)
$ErrorActionPreference = 'Stop'
$repo = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
$schemaPath = Join-Path $repo 'tests\evals\schema\case.schema.json'
$thresholdsPath = Join-Path $repo 'tests\evals\thresholds.toml'
foreach ($required in @($schemaPath, $thresholdsPath)) {
    if (-not (Test-Path -LiteralPath $required)) { throw "Evaluation gate input missing: $required" }
}
$forbidden = @('password=', 'api_key', 'bearer ', 'private_key', '@gmail.com')
$cases = @(Get-ChildItem -LiteralPath $FixturePath -Recurse -Filter '*.json' -File)
if ($cases.Count -eq 0) { throw "No evaluation fixtures found in $FixturePath" }
foreach ($case in $cases) {
    if ($case.Length -gt 256KB) { throw "Fixture exceeds 256 KiB: $($case.FullName)" }
    $raw = Get-Content -LiteralPath $case.FullName -Raw
    $lower = $raw.ToLowerInvariant()
    foreach ($marker in $forbidden) { if ($lower.Contains($marker)) { throw "Forbidden secret/PII marker $marker in $($case.FullName)" } }
    $value = $raw | ConvertFrom-Json
    foreach ($field in @('id','schema_version','fixture_version','prompt','limits','observed_trace','trace_contract')) {
        if ($null -eq $value.$field) { throw "Fixture $($case.FullName) misses $field" }
    }
    if ($value.schema_version -ne '2.0') { throw "Unsupported schema in $($case.FullName)" }
}
$artifactDir = Split-Path -Parent $ArtifactPath
New-Item -ItemType Directory -Force -Path $artifactDir | Out-Null
Remove-Item -LiteralPath $ArtifactPath -Force -ErrorAction SilentlyContinue
Push-Location $repo
try {
    $output = & cargo run --locked --quiet -p evohime-eval -- --fixture $FixturePath --mode deterministic 2>&1
    $exitCode = $LASTEXITCODE
    $verdictLines = @($output | Where-Object { $_ -match '^\s*\{' })
    $verdictLines | Set-Content -LiteralPath $ArtifactPath -Encoding utf8
    if ($exitCode -ne 0) { throw "Deterministic evaluation failed with exit code $exitCode" }
    $verdicts = @($verdictLines | ForEach-Object { $_ | ConvertFrom-Json })
    if ($verdicts.Count -ne $cases.Count) { throw "Expected $($cases.Count) fixture verdicts, received $($verdicts.Count)" }
    foreach ($verdict in $verdicts) {
        if ($verdict.verdict -ne 'pass' -or $null -eq $verdict.trace_evaluation) {
            throw "Fixture $($verdict.fixture_id) did not pass observed-trace evaluation"
        }
        if ($verdict.trace_evaluation.outcome -ne 'passed' -or
            $verdict.trace_evaluation.trace_hash -notmatch '^sha256:[0-9a-f]{64}$' -or
            $verdict.trace_evaluation.contract_hash -notmatch '^sha256:[0-9a-f]{64}$') {
            throw "Fixture $($verdict.fixture_id) has incomplete trace evidence"
        }
    }
} finally { Pop-Location }
Write-Output "evaluation gate: PASS ($($cases.Count) fixtures; artifact: $ArtifactPath)"
