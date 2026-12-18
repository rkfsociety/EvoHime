[CmdletBinding()]
param(
    [string]$Suite = (Join-Path $PSScriptRoot '..\tests\evals\benchmarks\core.json'),
    [int]$Attempts = 3
)
$ErrorActionPreference = 'Stop'
$repo = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
Push-Location $repo
try {
    $lines = & cargo run --locked --quiet -p evohime-eval -- benchmark --suite $Suite --attempts $Attempts --mode static 2>&1
    if ($LASTEXITCODE -ne 0) { throw "benchmark matrix failed with exit code $LASTEXITCODE" }
    $report = ($lines | Select-Object -Last 1) | ConvertFrom-Json
    if ($report.redaction_status -ne 'redacted') { throw 'benchmark report is not redacted' }
    if ($report.metrics.Count -eq 0) { throw 'benchmark report has no metrics' }
    if ($report.attempts.Count -ne $Attempts) { throw "Expected $Attempts per-attempt evidence records" }
    $attemptIds = @($report.attempts | ForEach-Object { $_.attempt_id } | Sort-Object -Unique)
    if ($attemptIds.Count -ne $Attempts) { throw 'Matrix attempt identities are not unique' }
    $sourceAttemptIds = @($report.attempts | ForEach-Object { $_.trace_source_attempt_id } | Sort-Object -Unique)
    if ($sourceAttemptIds.Count -ne $Attempts) { throw 'Source trace attempts are not partitioned' }
    foreach ($attempt in $report.attempts) {
        if ($attempt.trace_status -ne 'passed' -or $attempt.outcome -ne 'passed') {
            throw "Benchmark attempt $($attempt.attempt_id) did not pass trace evaluation"
        }
        if (-not $attempt.run_id -or -not $attempt.trace_source_run_id -or -not $attempt.trace_source_attempt_id) {
            throw "Benchmark attempt $($attempt.attempt_id) is missing source identity references"
        }
        if ($attempt.trace_hash -notmatch '^sha256:[0-9a-f]{64}$' -or
            $attempt.trace_contract_hash -notmatch '^sha256:[0-9a-f]{64}$' -or
            $attempt.trace_report_hash -notmatch '^sha256:[0-9a-f]{64}$') {
            throw "Benchmark attempt $($attempt.attempt_id) is missing trace hashes"
        }
    }
    $artifactDir = Join-Path $repo 'artifacts/eval-gate'
    New-Item -ItemType Directory -Force -Path $artifactDir | Out-Null
    $lines | Select-Object -Last 1 | Set-Content -LiteralPath (Join-Path $artifactDir 'benchmark-report.json') -Encoding utf8
    Write-Output "benchmark matrix: PASS ($($report.metrics.Count) combinations; $Attempts attempts)"
} finally { Pop-Location }
