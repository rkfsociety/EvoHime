# Pure selection and expected-set checks shared by the existing publisher
# and fixture tests. No GitHub calls or release mutation occur here.
function Parse-Version([string]$value) {
    if ($value -notmatch '^\d+\.\d+\.\d+$') { return $null }
    return [Version]::Parse($value)
}

function Select-ExactModuleRelease {
    param(
        [Parameter(Mandatory)] [string]$Module,
        [Parameter(Mandatory)] [string]$ExpectedVersion,
        [object[]]$Releases = @()
    )
    $parsedExpected = Parse-Version $ExpectedVersion
    if ($null -eq $parsedExpected -or $Module -notmatch '^[a-z0-9-]+$') {
        throw "Некорректная ожидаемая версия модуля: $Module $ExpectedVersion"
    }
    $prefix = "module-$Module-v"
    $expectedTag = "$prefix$ExpectedVersion"
    $candidates = @($Releases | Where-Object {
        $_.tag_name -is [string] -and
        -not $_.draft -and -not $_.prerelease -and
        $_.tag_name.StartsWith($prefix, [StringComparison]::Ordinal) -and
        $null -ne (Parse-Version $_.tag_name.Substring($prefix.Length))
    })
    $newer = @($candidates | Where-Object {
        (Parse-Version $_.tag_name.Substring($prefix.Length)) -gt $parsedExpected
    })
    if ($newer.Count -gt 0) {
        throw "Refusing compatible set rollback: исходники ожидают $expectedTag, но опубликована более новая версия $($newer[0].tag_name)."
    }
    $exact = @($candidates | Where-Object { $_.tag_name -ceq $expectedTag })
    if ($exact.Count -gt 1) { throw "Несколько релизов имеют ожидаемый тег: $expectedTag" }
    if ($exact.Count -eq 1) { return $exact[0] }
    # Missing is a distinct state, never permission to pick an older tag.
    return $null
}

function Assert-ExpectedCompatibleSet {
    param(
        [Parameter(Mandatory)] $Manifest,
        [Parameter(Mandatory)] [hashtable]$ExpectedVersions,
        [Parameter(Mandatory)] [string]$SourceSha
    )
    if ($SourceSha -notmatch '^[0-9a-f]{40}$' -or [string]$Manifest.generated_from -cne $SourceSha) {
        throw 'Compatible manifest source commit does not match the checked-out release inputs.'
    }
    $components = @($Manifest.components)
    if ($components.Count -ne $ExpectedVersions.Count) {
        throw 'Compatible manifest component count does not match expected versions.'
    }
    $seen = [System.Collections.Generic.HashSet[string]]::new([StringComparer]::Ordinal)
    foreach ($component in $components) {
        $id = [string]$component.id
        if (-not $seen.Add($id) -or -not $ExpectedVersions.ContainsKey($id)) {
            throw "Unexpected or duplicate compatible component: $id"
        }
        $version = [string]$ExpectedVersions[$id]
        if ([string]$component.version -cne $version -or
            [string]$component.release_tag -cne "module-$id-v$version") {
            throw "Compatible component $id does not match required version $version."
        }
    }
}

# A receipt binds manifest publication to the exact router run and successful child jobs.
function Test-BatchRouterEvent {
    param([Parameter(Mandatory)] [string]$Event)
    return $Event -ceq 'workflow_dispatch' -or $Event -ceq 'push'
}

function Test-BatchReceiptShape {
    param([Parameter(Mandatory)] $Receipt, [string]$SourceSha, [string]$RouterRunId, [string]$RouterRunAttempt)
    if ($Receipt.schema -cne 'evohime.batch-receipt.v1' -or $Receipt.source_sha -cne $SourceSha -or
        [string]$Receipt.router_run_id -cne $RouterRunId -or [string]$Receipt.router_run_attempt -cne $RouterRunAttempt -or
        $Receipt.ref -cne 'main') { throw 'Batch receipt identity or exact source SHA mismatch.' }
    $requiredGateJobs = @{
        'native-acceptance' = @('Документация', 'Rust — тесты и security-гейты', 'Electron — E2E и пакет', 'Сборка — native package и smoke')
        'rustdoc' = @('Workspace rustdoc and doc-tests')
        'core-validation' = @('validate / Core — Linux headless CLI runtime', 'validate / Core — unit test build', 'validate / Core — unit tests (heavy)', 'validate / Core — unit tests (rest)', 'validate / Core — integration tests', 'validate / Core — support library tests', 'validate / Core — lint', 'validate / Core — release build')
        'appcontainer-boundary' = @('windows-appcontainer-boundary')
        'eval-gate' = @('Redacted trace and benchmark reports')
        'android-validation' = @('build', 'native-tests')
    }
    foreach ($gate in $requiredGateJobs.Keys) {
        $matches = @($Receipt.gate_runs | Where-Object { $_.module -ceq $gate })
        if ($matches.Count -ne 1 -or (@($matches[0].required_jobs | Sort-Object) -join '|') -cne (@($requiredGateJobs[$gate] | Sort-Object) -join '|')) {
            throw "Missing gate or successful required-job receipt: $gate"
        }
    }
    foreach ($child in (@($Receipt.gate_runs) + @($Receipt.module_runs))) {
        if ([string]$child.run_id -notmatch '^[1-9][0-9]*$' -or [string]$child.run_attempt -notmatch '^[1-9][0-9]*$' -or @($child.required_jobs).Count -lt 1) {
            throw "Batch child $($child.module) has no exact run/job proof."
        }
    }
    return $true
}
