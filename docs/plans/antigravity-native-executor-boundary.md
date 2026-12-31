# Antigravity CLI: metadata first, native execution separately

This slice only discovers the installed CLI and reads its flat catalog. It never opens ACP, assumes base-model or effort mapping, sends a prompt, or changes the chat route. The Windows metadata owner creates a suspended process, assigns a private non-breakaway job with a single-process cap, verifies membership before resuming the exact primary thread, and bounds output, time and cleanup. It uses `CreateProcessW` with `STARTUPINFOEXW` and `PROC_THREAD_ATTRIBUTE_HANDLE_LIST` for exactly NUL stdin and two write-only output pipes. An explicit Unicode environment block supplies only required OS/profile paths and a neutral scratch directory; no parent environment is inherited. A sole reader polls available pipe bytes and never requests more than the observed bounded count. The owner checks child exit, pipe EOF and job accounting; unknown cleanup fences future launches. These bounds depend on OS API calls returning. The handle list prevents unrelated handles from being inherited by this CLI, not other legacy processes from inheriting temporarily inheritable pipe writers; retained writers prevent EOF and therefore success. Job ownership is not filesystem/network isolation. No external API key, project content, or task/queue mutation is sent. On unconfirmed cleanup the Core process refuses further launches. The owner is source-only until actual installed Windows verification.

The source executor uses a separate Core-owned native route for ordinary chats (not the model gateway, Hive, signed external API or scheduled runs). Its verified owner main window confirms the exact prompt, model and actual native OS-user authority, including account-quota risk. A one-use, short-lived, chat-revision-bound receipt is consumed atomically at dispatch. Project chats bind to the registered project identity; project-free chats bind to a stable private context derived from the durable chat UUID. Core reopens the exact context and rechecks binary and ACP configuration before prompt. Do not equate Eva permission modes with native CLI permissions, and do not claim containment from `agy acp --sandbox` or a Job Object: this source does not prove an independent OS policy. Use installed CLI authorization only; never extract or forward external keys.

One dedicated process/job must own the correlated session. Mark dispatch unknown durably before any prompt byte is sent; never blindly retry, resume unknown runs or fall back to another provider. Stream only bounded validated answer/status events, never internal reasoning or raw diagnostic text. On cancellation send the correlated ACP cancellation, drain within a bound, terminate the owned process tree, and retain unknown if delivery or quiescence is unconfirmed. Verify exact terminal stop reason and final durable result. Enable execution only after installed runtime tests prove the complete boundary. Do not offer persistent grants before a usable executor exists.

## Gated ordinary-chat source candidate

The source slice includes a dedicated ordinary-chat coordinator, a separate owner confirmation at the main window, one-use FIFO receipt and durable dispatch fences, an owned Windows process and bounded ACP transport, plus a gated renderer route. Source presence and CI do not establish installed Windows acceptance. Only the previously observed Carbon/Medium mapping is admitted in this pilot. It is not a general model catalog mapping and is not an unattended Hive executor. A cancellation or unknown cleanup outcome must not permit an automatic retry, fallback or another native launch. The next acceptance step covers both a disposable registered project chat and a newly created project-free ordinary chat, exact native owner confirmation, model/config verification, terminal event and clean process teardown, followed by negative tests for stale consent, cancellation, expired context and restart. Unattended Hive needs a separately verified OS isolation and authority boundary; the Job Object and ACP handshake are not that boundary.

31 December 2026: the source candidate passed the [Core CI](https://github.com/rkfsociety/EvoHime/actions/runs/52877032358) and all nine related workflows for `776d54908fb810faf82ba603b8cf05f7375a898b`; the [compatible release 1400](https://github.com/rkfsociety/EvoHime/releases/tag/compatibility-v0.0.1400) is published. Core 1045, Shell 277 and UI 606 include the gated source. This does not establish installed acceptance: downloaded binaries and a live native prompt have not been verified. The capability remains disabled; no unattended Hive execution or general model mapping is asserted.

## Owner admission V2 source candidate

The ordinary-chat selector is off by default. Core and Shell negotiate
`ordinary_chat_native_owner_v2` and a separate version-2 owner handshake.
Legacy peers and metadata-only capabilities cannot authorize native execution.
Generic StartTask rejects all native requests. Only the verified owner Shell
may prepare an exact registered project identity or a v3 private ordinary-chat
context, together with the chat, task, message and prompt.
Core records a short-lived preflight snapshot. Main displays the executable
hash, native authority and prompt in a Windows-owned confirmation. The commit
uses an immediate SQLite transaction to consume that preparation and insert
the exact FIFO turn and scope together. Session and Core generation, expiry,
scope digest and confirmation are checked again before dispatch. The existing
native worker retains its executable hash check, ACP readback, durable unknown
fence and cancellation handling. An expired or ambiguous operation is never
automatically retried or routed elsewhere.

This is a source candidate. No installed CLI version, executable hash, native
dialog or terminal result has been verified for this revision. The preflight accepts the exact Carbon/Medium catalog ID on CLI 1.6.5 or
1.6.7. The latter is a catalog-qualified candidate, with no live ACP claim.
After owner consent, initialize must return the exact pinned CLI version and
session/new plus config readback must match Carbon, Medium and default mode.
Any mismatch rejects before prompt; binary identity and hash are pinned per request.
Installed Windows acceptance remains required before release claims.

The owner Main fingerprints the complete persisted chat under the chat mutation
lock and rechecks it before commit. Core binds each durable conversation ID to
its registered project identity or private context path and event sequence, then
checks those values in the same transaction as the one-use CAS and FIFO insert.
The queued event is the only permitted sequence change before dispatch.
Cancellation invalidates the preparation; expiry, owner changes, replay,
new chat events and unknown outcomes cannot authorize a retry.

The 1.6.7 catalog does not establish ACP compatibility. The required installed
acceptance is an owner-approved disposable chat with initialize version 1.6.7,
session/new, exact model/thought/mode readback, one correlated prompt and terminal
result, followed by clean process teardown. Reject mismatched readback before
sending prompt bytes. Synthetic regression tests do not establish this result.

## Composer and settings surface

The provider settings page separates API providers, Codex CLI and Antigravity
CLI. Antigravity uses the existing bounded metadata probe; selecting it in the
composer changes only the next-turn route and sends no prompt or provider
settings update. The native route is offered only with both ordinary queue and
native owner v2 capabilities, an eligible registered project chat or an ordinary project-free chat with a Core-owned private context, shared
workspace isolation and an idle queue. Carbon / Medium is the only runnable
profile. Other catalog IDs remain metadata because no exact native mapping is
verified. Every actual turn still uses the existing one-shot Windows owner
confirmation and per-turn native checks. No Hive route is offered.

In a project-free ordinary chat, Main and Core derive a stable private context
under the application data directory from the durable chat UUID. It is not
registered as a project, does not enter recent workspace selection, and binds
the queue lease, chat revision, canonical context path, context digest, model
mapping, and one-shot owner receipt. Core tracks the context with a 180-day
expiry; expired rows cannot be revived. Shell and Core reject symlink roots,
legacy peers without the additive private-context capability, and any context
whose chat identity or path changes. The existing visible owner dialog still
confirms the exact prompt and ambient Windows-user authority for every native
turn. The route is only selectable for ordinary non-automation chats in shared
workspace mode with standalone access set to Full. Full remains required because
the current transport has only an ambient Windows-user authority boundary; no
independent OS sandbox is verified for the CLI `--sandbox` flag. The native transport uses an ambient Windows-user authority receipt; the CLI `--sandbox` flag is not treated as proof of a separate OS sandbox. Project chats continue to
use the registered-project identity path. No authority is inherited from a
project or another chat. The only selectable Antigravity mapping remains the
verified Carbon/Medium mapping; flat catalog metadata is not presented as
support for other models.

## ACP model catalog boundary (not implemented)

The flat `agy models` inventory is not a selectable model list. Supporting
user-selected ACP models needs a separate additive capability,
`antigravity_acp_model_catalog_v1`, and an owner-only Main request scoped to the
currently selected registered project ID/version/identity digest and ordinary
UUID chat revision. It must not reuse or weaken the prompt dispatch receipt.
The Main owner must explain that ACP `session/new` may contact the installed
Antigravity service and require an explicit foreground confirmation before the
read-only catalog operation.

That operation may create one short-lived ACP session in a private neutral
scratch directory, with the exact pinned `agy.exe`, isolated environment,
bounded stdio and owned process cleanup. It may call only `initialize`,
`session/new`, and bounded `session/set_config_option` requests needed to
retrieve dependent thought-level choices for each ACP model option. It must never
call `session/prompt`, grant filesystem/terminal callbacks, access project
content, start unattended work or treat the Job Object as filesystem/network
isolation. Any callback, malformed or missing option, timeout, version drift or
unconfirmed cleanup denies the whole catalog and fences another process launch
as the owner policy requires.

The sanitized catalog must bind protocol/CLI version, executable digest, exact
ACP model IDs, per-model thought-level IDs, mode and an expiry-bound digest.
The renderer may offer only those returned model/effort pairs and must retain
the catalog digest with the selection. Main and Core must recheck the exact
registered project and chat revision before opening owner consent. Native
dispatch must bind the chosen ACP model ID and thought level into its durable
one-use scope, reopen a fresh session, apply those exact values, and verify
all returned config options before any prompt byte. A mismatch, stale catalog,
unsupported model or effort, authorization failure, or lost receipt denies the
request without fallback. Flat CLI model IDs must not be heuristically mapped
to ACP IDs.

The existing `ordinary_chat_native_owner_v2` permit has no no-prompt catalog
entry point: its sealed permit is minted from an accepted queued turn and its
transport proceeds to prompt dispatch. The metadata probe is deliberately
limited to `--version`, `models`, and read-only `login --status` for supported versions. A separate catalog process owner and
capability therefore remain required; invoking ACP from either current path
would cross an existing authority boundary. The installed ACP version's
session creation, model-option semantics and cleanup still require Windows
acceptance before this design can become runnable.
