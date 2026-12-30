# Signed ordinary project creation transport contract

Status: project-only source candidate against main c9c6075f8b7f1a0879a1e6c5938ea5b65a03a4f7. The paired Core/Shell project candidate is a prerequisite. Existing selected chat settings and permission transport are unchanged.

## Existing signed boundary

The adapter keeps the private key only in stdin to the installed `eva` process. Keys never appear in argv, MCP output, logs, or diagnostics. Each mutation obtains a fresh Core nonce and signs the current grant revision, client/request IDs, operation, operation UUID, and digest of all typed payload parameters. Reusing an operation UUID with changed parameters is an idempotency conflict. Uncertain creates are checked with the same UUID; the adapter never retries a create automatically.

For project creation, there is no existing project target. Bind `operation_id` and `SHA256(serde_json::to_vec(OrdinaryProjectCreateRequest))` through `local_assistant_proposal_challenge_message`; the typed field order is `schema_version, operation_id, project_path_intent, project_name`. Core also binds grant revision, client ID, nonce, request ID, operation name and owner scope.

## CLI surface

All payloads are version 1, deny unknown fields and put secrets only in stdin JSON. CLI command arguments contain public IDs only.

- `bridge ordinary-project-create <connection_id> <operation_id>` accepts stdin `{schema_version, private_key_pkcs8_hex, project_path_intent, project_name}`. It signs operation `local_bridge.ordinary_project_create`.
- `bridge ordinary-create-status <connection_id> <operation_id>` accepts only the private key on stdin. It signs typed operation `local_bridge.ordinary_project_create_status`; the signed proposal digest field is the empty string, matching the Core handler. No `project_id` or extra arguments are accepted.

The parser rejects extra arguments, malformed IDs, bad UUIDs, unknown fields and over-bound text. Project path and name are payload only. The CLI clears stdin and owned secret/payload strings after parsing.

## Project creation payload and receipt

The path is untrusted intent. Shell must resolve it with `WorkspaceService` canonical realpath and apply the existing authorized-root/owner policy before registration. The caller cannot mint `project_id`. Existing explicitly granted scope can authorize an exact create/path without an extra per-call prompt; otherwise Shell requires owner confirmation.

The Core projection contains schema version, exact operation UUID, state (`pending`, `leased`, `completed`, `rejected`, `expired`, `unknown`), error code, and ordered creation/update timestamps. Only `completed` includes all of opaque `project_id`, `identity_digest`, and positive `project_version`; other states include none. `completed`, `pending`, and `leased` require a null error, while `rejected`, `expired`, and `unknown` require a documented error code, including `owner_cancelled`. The safe projection never returns path intent, key, prompt, transcript, provider credentials, or raw error text. Project create idempotency binds every field in the typed request at the signed Core boundary; the projection deliberately does not expose the internal request digest. The internal Core `core_registered` phase is projected as `pending` without project identity until the owner Shell binding is durably acknowledged; internal unknown-outcome reasons are normalized to `owner_outcome_unknown`.

## Scope and availability

Create and status are independently advertised from signed inventory: `ordinary_project_create_scope_allowed` includes owner readiness, while `ordinary_project_create_status_scope_allowed` reflects the still-active grant scope and permits receipt recovery while the owner Shell is offline. Create is only exposed when both flags are true so every mutation has a receipt recovery route. Revoked or out-of-scope grants cannot read receipts. Old Core/grants that omit either signal expose neither operation dependent on it. This transport adds no project-specific CLI capability handshake or unimplemented Shell heartbeat capability; the real owner handler remains an integration prerequisite.

After a create request has been dispatched, transport loss or an unclassified CLI failure returns `outcome: unconfirmed`, the exact `operation_id`, and `next: ordinary_create_status`. The caller must query that receipt before considering another create. An exact request-id-matched Core rejection with `idempotency_conflict` is terminal and returns `outcome: request_rejected`, the safe error code, and the operation UUID without a status link; the prior UUID's receipt cannot prove the changed intent. A status request accepts only `operation_id`.

## Source test coverage

Source tests cover exact CLI command arities, MCP fail-closed create/status discovery, owner-offline receipt recovery, revoked-scope denial, same-UUID changed-intent terminal rejection without treating the old receipt as proof, unknown-after-durable-write recovery, `owner_cancelled`, state-specific identity/error/timestamp receipt checks, extra status argument rejection, and path redaction. Full project backend idempotency and owner-consent behavior remain Core/Shell integration tests owned by their workers.

## Integration names

Project handler names are `local_bridge.ordinary_project_create` and `local_bridge.ordinary_project_create_status`. No new chat endpoint or chat permission mode is introduced.
