$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$workflow = Get-Content (Join-Path $root '.github/workflows/windows.yml') -Raw
$block = [regex]::Match($workflow, '(?ms)        id: filter\r?\n        shell: pwsh\r?\n        run: \|\r?\n(.*?)(?=\r?\n  documentation:)').Groups[1].Value
if (-not $block) { throw 'Selection block missing' }
$block = [regex]::Replace($block, '(?m)^          ', '')
$originalWorkspace = $env:GITHUB_WORKSPACE
$originalOutput = $env:GITHUB_OUTPUT
$output = [IO.Path]::GetTempFileName()
Push-Location $root
try {
    $env:GITHUB_WORKSPACE = $root
    $env:GITHUB_OUTPUT = $output
    $head = git rev-parse HEAD
    $cases = @(
        @{ Event='push'; Base='3f1799696e536c58085c3c63280903217d6abef2'; Target='d6b7ba648059d22117db28e7bdfd3eb28381e00f'; Electron='true'; Rust='false'; SourceValidation='true' },
        @{ Event='push'; Base=$head; Electron='false'; Rust='false'; SourceValidation='true' },
        @{ Event='push'; Base=('0' * 40); Electron='true'; Rust='true'; SourceValidation='true' },
        @{ Event='workflow_dispatch'; Base=$head; Electron='true'; Rust='true'; SourceValidation='false' },
        @{ Event='push'; Base=$head; Files=@('release-versions/core.txt', 'desktop/evohime-electron/tests/hive-pulse-scene.test.tsx'); Electron='true'; Rust='false'; SourceValidation='true' },
        @{ Event='push'; Base='0a70879cdcedb336dc15d11264262e96b35171ba'; Target='4d7fc53fe8db4ef90980a3216913e3ad8cae8d9f'; Electron='true'; Rust='true'; SourceValidation='false' }
    )
    foreach ($case in $cases) {
        Clear-Content -LiteralPath $output
        $target = if ($case.Target) { $case.Target } else { $head }
        $script = $block.Replace('${{ github.event_name }}', $case.Event).Replace('${{ github.event_name == ''pull_request'' && github.event.pull_request.base.sha || github.event.before }}', $case.Base).Replace('${{ github.sha }}', $target)
        if ($case.Files) {
            $syntheticFiles = '@(' + (($case.Files | ForEach-Object { "'" + $_ + "'" }) -join ',') + ')'
            $script = $script.Replace('$all = $files -contains ''ALL''', ('$files = ' + $syntheticFiles + "`n" + '$all = $files -contains ''ALL'''))
        }
        & ([scriptblock]::Create($script))
        $values = @{}
        Get-Content $output | ForEach-Object { $key, $value = $_ -split '=', 2; $values[$key] = $value }
        if ($values.electron -ne $case.Electron -or $values.rust -ne $case.Rust -or $values.source_validation -ne $case.SourceValidation) { throw "Incorrect selection: $($case.Event) / $($case.Base)" }
        $manifests = @($values.rust_manifests | ConvertFrom-Json)
        foreach ($manifest in $manifests) {
            if ([IO.Path]::IsPathRooted($manifest) -or -not (Test-Path $manifest)) { throw "Nonportable manifest: $manifest" }
        }
    }
    Write-Host 'CI selection: PASS (push, release push, mixed unreleased UI tests, empty diff, missing base, manual release)'
} finally {
    Pop-Location
    $env:GITHUB_WORKSPACE = $originalWorkspace
    $env:GITHUB_OUTPUT = $originalOutput
    Remove-Item -LiteralPath $output
}
