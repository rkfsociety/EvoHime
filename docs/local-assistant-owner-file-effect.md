# Owner file effect v1

This contract is private to the authenticated Shell/Core bridge. It is not a
capability advertisement. Core keeps `ordinary_chat_permission_modes_v1`
unavailable until the lock-held membership path below is verified in Windows
CI and the actual owner-scoped admission and permission modes are enabled.

## Core execution boundary

For an admitted selected ordinary chat, only the Core receipt dispatcher may
invoke the owner file worker, and only for `write` or `edit` on an existing
file under the exact registered primary workspace root. The normal ToolRegistry
execution and post-approval entry points reject those operations whenever a
local-assistant scoped write session is installed. The worker rejects create,
delete, shell, alternate roots, ambiguous namespaces, and unsupported paths.

Core first computes an immutable worker binding, then durably reserves it. The
reservation includes Core instance, task/chat, tool-call ID, receipt action ID,
attempt ID, connection/grant revision, registered project identity/version,
selected route/model/route identity and settings/intent digests, owner write
policy revision/epoch/lineage/digest, canonical workspace and relative target,
input digest, target identity digest, expected bytes hash, result hash, and
expiry. The input body is not copied into the owner lease.

The owner lease is one-shot and bound to the verified Shell socket generation.
Core consumes it under the shared effect gate only after fresh grant, receipt,
workspace identity, policy, expiry, and socket-generation checks. A tracked
blocking worker owns the permit until actual I/O reaches a terminal state and
the terminal CAS is persisted. Core rereads that durable terminal before
returning a committed result. Timeout, disconnect after start, worker panic, or
terminal persistence failure never makes the operation retryable. Startup
turns `in_flight` into `unknown`; `unknown` blocks subsequent effects until an
explicit reconciliation path exists.

Core also pins the permission engine's exact canonical write subject and hard
policy revision before reservation. The read lease remains held through the
native effect, so a policy replacement cannot race the final `may_start`
check. The effect intent carries that revision and subject. The permit checks
cancellation and a monotonic deadline derived from the earliest grant, owner
lease, and effect expiry again at the final native-write boundary. Database
and shared-gate acquisition waits are bounded and fail closed as `effect_busy`.
An uncertain effect marks the exact receipt action `pending_recovery` with the
supported `unknown` recovery code; the model task stops and the structured
result forbids both identical and fresh-call retries until exact reconciliation.

## IPC operations

Every operation uses the existing authenticated local bridge command envelope,
schema version 1, a fresh request UUID, and the ordinary owner connection ID.
The capability string required on the verified Shell socket is exactly
`ordinary_chat_owner_effect_v1`; no client currently advertises it.
Bridge replies for every `owner_write_*` and `owner_effect_*` operation use
`local_assistant_owner_effect.result`. The Electron main-process pipe adapter
accepts that event only for the current connected Core instance/session and
sequence zero, emitting it on the private `owner-effect-result` main-process
channel. It does not forward the payload to general `core-event` listeners,
replay, diagnostics, or renderer broadcasts. The Shell owner-effect handler is included but inactive; its membership and
policy locking path must be verified before capability advertisement.

| Operation | `expected_version` | Payload | Result |
| --- | ---: | --- | --- |
| `local_bridge.owner_effect_poll` | `0` | `{ "parent_revision": <positive integer>, "task_id": <selected task>, "chat_id": <matching chat>, "project_id": <registered project>, "project_version": <positive integer>, "identity_digest": <sha256>, "settings_digest": <sha256> }` | `{ "schema_version": 1, "request": null }` or one exact owner lease |
| `local_bridge.owner_effect_ack` | parent grant revision | `{ "effect_id": <UUID>, "request_digest": <sha256>, "lease": <opaque lease>, "receipt": <OwnerWritePolicyReceipt> }` | durable state `owner_attested` |
| `local_bridge.owner_effect_inspect` | `0` | `{ "effect_id": <UUID>, "request_digest": <sha256> }` | durable reservation and terminal state |

The serialized owner lease carries `effect_id`, `core_instance_id`,
`tool_call_id`, `action_id`, `attempt_id`, `request_digest`, `lease`,
`owner_generation`, `expires_at_ms`, `connection_id`, `parent_revision`,
`task_id`, `chat_id`, project ID/version
and identity digest, `workspace_path`, canonical `workspace_root`, exact
relative `path`, tool and input/target/expected/result digests, parent and
write grant revisions, owner-policy epoch/lineage/digest, permission mode,
opaque selected catalog `route_id` plus actual internal `route`/model/route identity,
selected-settings and intent digests, and receipt
scope/call hash. Poll binds all seven fields before leasing; an earlier pending
effect belonging to another chat or task under the same grant cannot be leased
by this poll.

Owner-only `owner_write_inspect` exposes the recorded exact project version,
identity digest, policy epoch/lineage/digest, permission mode, policy and write
revisions only for a currently matching recorded receipt. The mode-aware
`owner_task_ack` response includes project version and identity; admitted
non-read-only ACKs additionally pin `owner_route` (actual internal route)
and `owner_route_identity`. An admitted Full ACK also includes the nested
`owner_write_policy` durable receipt. The signed CLI/public task projection
does not include these private fields. Uncertain ACKs cannot authorize effects.

## Required Shell membership guard

An ACK by itself is not proof that membership stays valid through the effect.
Shell must implement one operation handler that:

1. resolves the registered project by the lease's stable ID and pins its
   current canonical root, version, identity digest, membership and policy
   revisions;
2. acquires the same owner membership/source-write policy lock used by project
   registration, permission-mode changes, forget, grant revoke, and write
   policy mutation;
3. while holding that lock, verifies the exact parent grant revision, Full
   owner write receipt, selected route/model/settings digests, task/chat/tool
   call/receipt action/attempt, path and all effect hashes against the lease;
4. sends the ACK, then retains the lock while polling `owner_effect_inspect`
   until the matching operation is `terminal` or `unknown`; and
5. releases the lock only after that durable terminal observation. Any mismatch,
   revocation, expiry, disconnect, or timeout before start rejects the exact
   reservation. Once started, an unknown result is never retried.

Shell must not synthesize a receipt from the request. It must derive the live
receipt from the lock-held canonical membership and owner policy state. Core
checks the same durable owner policy before consuming the lease and immediately
before the worker's first native write. It also re-evaluates current project
validation rules, including root and nested `AGENTS.md` hard denials, at
admission, consume under the effect gate, and the worker's final `may_start`
boundary. An unknown or in-flight row blocks new polls, acknowledgements, and
consumes under that same gate; only inspect remains available for reconciliation.
Task cancellation is checked at consume and immediately before the first native
write. Once native writing begins, cancellation cannot detach or abort the worker.
An uncertain worker result leaves the normal tool receipt pending recovery rather
than completing it as an ordinary retryable failure.

## Current limits

Only the exact selected-chat Core dispatch is wired. Selected-origin follow-up
effects remain unsupported until a separate mode-pinned follow-up contract
preserves its route, model, effort, chat, and owner receipt. Ask mode is also
unavailable; the current owner write receipt authorizes Full only. The worker's
existing-file and link-count checks do not prove containment against every
hostile local hard-link race. Do not advertise or claim production readiness
without the Shell guard and Windows race/terminal CI evidence.
