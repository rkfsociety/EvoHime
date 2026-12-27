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

# UI validation-only runs are successful too. Only an independently confirmed
# successful release job in the exact triggering attempt authorizes regeneration.
function Test-UiBundleReleaseEvidence {
    param(
        [Parameter(Mandatory)] $Event,
        [Parameter(Mandatory)] $Workflow,
        [Parameter(Mandatory)] $Attempt,
        [Parameter(Mandatory)] $Jobs
    )
    $name = 'ui-bundle module'
    $path = '.github/workflows/ui-bundle.yml'
    if ([string]$Event.id -notmatch '^[1-9][0-9]*$' -or [string]$Event.run_attempt -notmatch '^[1-9][0-9]*$' -or
        [string]$Event.head_sha -cnotmatch '^[0-9a-f]{40}$' -or [string]$Event.workflow_id -notmatch '^[1-9][0-9]*$' -or
        $Event.name -cne $name -or $Event.status -cne 'completed' -or $Event.conclusion -cne 'success' -or
        $Workflow.name -cne $name -or $Workflow.path -cne $path -or [string]$Workflow.id -cne [string]$Event.workflow_id -or
        [string]$Attempt.id -cne [string]$Event.id -or [string]$Attempt.run_attempt -cne [string]$Event.run_attempt -or
        [string]$Attempt.workflow_id -cne [string]$Event.workflow_id -or $Attempt.name -cne $name -or $Attempt.path -cne $path -or
        $Attempt.head_sha -cne $Event.head_sha -or $Attempt.status -cne 'completed' -or $Attempt.conclusion -cne 'success') {
        throw 'UI release workflow or triggering attempt identity mismatch.'
    }
    $allJobs = @($Jobs.jobs)
    if ([string]$Jobs.total_count -notmatch '^[1-9][0-9]*$' -or $Jobs.total_count -gt 100 -or
        $allJobs.Count -ne $Jobs.total_count) {
        throw 'Incomplete UI release attempt job evidence.'
    }
    $releases = @($allJobs | Where-Object { $_.name -ceq 'UI bundle — release' })
    if ($releases.Count -ne 1) { throw 'Expected exactly one UI release job in the triggering attempt.' }
    $release = $releases[0]
    if ([string]$release.run_id -cne [string]$Event.id -or [string]$release.run_attempt -cne [string]$Event.run_attempt -or
        $release.head_sha -cne $Event.head_sha -or $release.status -cne 'completed') {
        throw 'UI release job belongs to another attempt or commit.'
    }
    if ($release.conclusion -ceq 'success') { return $true }
    if ($release.conclusion -ceq 'skipped') { return $false }
    throw 'UI release job has an unexpected terminal result.'
}
