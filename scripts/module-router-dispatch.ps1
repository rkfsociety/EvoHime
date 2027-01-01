# Dispatches exactly once and binds the returned run ID, never a UI title or a
# time-window search. REST API version 2026-03-10 returns the new run ID.
function ConvertTo-ExactWorkflowRunId($response) {
    $id = [string]$response.workflow_run_id
    if ($id -cnotmatch '^[1-9][0-9]*$') { throw 'Workflow dispatch did not return an exact run ID; do not retry an uncertain dispatch.' }
    return [int64]$id
}

function Assert-ExactWorkflowDispatchRun($run, [string]$workflow, [string]$ref, [string]$sha, [int64]$runId) {
    if ([int64]$run.id -ne $runId -or
        $run.event -cne 'workflow_dispatch' -or
        $run.head_branch -cne $ref -or
        $run.head_sha -cne $sha -or
        $run.path -notmatch ('^\.github/workflows/' + [regex]::Escape($workflow) + '(?:@.*)?$') -or
        [int]$run.run_attempt -ne 1) {
        throw "Workflow run $runId does not match the exact dispatched workflow, ref, SHA and initial attempt."
    }
}

function Invoke-ExactWorkflowDispatch([string]$repository, [string]$workflow, [string]$ref, [hashtable]$inputs) {
    $body = @{ ref = $ref; inputs = $inputs } | ConvertTo-Json -Depth 6 -Compress
    # Never retry this POST automatically: a transport failure could follow an
    # accepted dispatch. Fail closed instead of selecting another run.
    $response = $body | gh api --method POST -H 'X-GitHub-Api-Version: 2026-03-10' "repos/$repository/actions/workflows/$workflow/dispatches" --input -
    if ($LASTEXITCODE -ne 0) { throw "Cannot confirm dispatch of $workflow; no automatic retry." }
    return ConvertTo-ExactWorkflowRunId ($response | ConvertFrom-Json)
}

function Get-ExactWorkflowDispatchRun([string]$repository, [string]$workflow, [string]$ref, [string]$sha, [int64]$runId) {
    for ($attempt = 1; $attempt -le 30; $attempt++) {
        $raw = gh api "repos/$repository/actions/runs/$runId"
        if ($LASTEXITCODE -eq 0) {
            $run = $raw | ConvertFrom-Json
            Assert-ExactWorkflowDispatchRun $run $workflow $ref $sha $runId
            return $run
        }
        Start-Sleep -Seconds 5
    }
    throw "Cannot read exact dispatched workflow run $runId."
}
