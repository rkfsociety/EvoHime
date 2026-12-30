//! Core-owned typed ownership transfer. A handoff carries references and
//! bounded context metadata, never capabilities, credentials or raw transcript.
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

/// Current wire-contract version for agent handoffs.
pub const CONTRACT_VERSION: u32 = 1;
/// Maximum byte length for handoff identifiers and text fields.
pub const MAX_TEXT: usize = 512;
/// Maximum number of references, questions, or blockers in a packet.
pub const MAX_REFS: usize = 32;
/// Maximum context volume requested by one handoff, in bytes.
pub const MAX_CONTEXT_BYTES: u32 = 256 * 1024;
/// Reserved standalone personal conversation, mirrored by the Shell's
/// personal-chat.ts. It is an identity check, never an access grant.
pub(crate) const PERSONAL_CONVERSATION_ID: &str = "a7740a0c-5810-4b13-8050-6f63726d17ec";

/// Only the reserved standalone personal chat, at root depth, receives the
/// local handoff guidance. It offers no tools, workspace identity or grant.
pub(crate) fn personal_delegation_instruction(
    conversation_id: Option<&str>,
    standalone: bool,
    hive_world: bool,
    read_only_subagent: bool,
    agent_depth: u32,
) -> Option<&'static str> {
    (conversation_id == Some(PERSONAL_CONVERSATION_ID)
        && standalone
        && !hive_world
        && !read_only_subagent
        && agent_depth == 0)
        .then_some("В личной беседе, если отдельная задача по проекту полезна и соответствует запросу пользователя, сформулируй её как короткую проверяемую цель (одна строка, не более 512 байт UTF-8). Пользователь может передать ответ в проект через действие рядом с сообщением и выбрать цель и проект. Не утверждай, что новый чат создан или работа запущена, пока это не подтверждено. Не выдумывай путь, права или результат. Не навязывай делегирование, если вопрос решается обычным ответом.")
}

/// Bounded selection of context categories to include in a handoff.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ContextTransferSpec {
    /// Maximum context size in bytes.
    pub max_bytes: u32,
    /// Whether to include a checkpoint reference.
    pub include_checkpoint: bool,
    /// Whether to include artifact references.
    pub include_artifacts: bool,
    /// Whether to include evidence references.
    pub include_evidence: bool,
    /// Whether to include bounded message context.
    pub include_messages: bool,
}

/// Typed request to transfer task ownership and bounded context to another agent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HandoffPacket {
    /// Wire-contract version.
    pub version: u32,
    /// Stable handoff identifier.
    pub handoff_id: String,
    /// Agent or role relinquishing ownership.
    pub from: String,
    /// Intended receiving agent or role.
    pub target: String,
    /// Objective the receiving agent is expected to continue.
    pub objective: String,
    /// Stable reason code explaining the transfer.
    pub reason_code: String,
    /// Bounded summary of current progress and state.
    pub summary: String,
    /// Optional reference to the latest checkpoint.
    pub checkpoint_ref: Option<String>,
    /// Artifact references relevant to the handoff.
    pub artifact_refs: Vec<String>,
    /// Verification or other evidence references.
    pub evidence_refs: Vec<String>,
    /// Questions the receiving agent should resolve.
    pub open_questions: Vec<String>,
    /// Known blockers the receiving agent should consider.
    pub blockers: Vec<String>,
    /// Optional parent goal identifier.
    pub goal_id: Option<String>,
    /// Workflow run created or continued by the handoff.
    pub workflow_run_id: String,
    /// Optional parent workflow run identifier.
    pub parent_run_id: Option<String>,
    /// Categories and size bound for transferred context.
    pub requested_context: ContextTransferSpec,
    /// Unix timestamp in milliseconds when the packet was created.
    pub created_at_ms: i64,
    /// Optional deadline after which the handoff cannot be accepted.
    pub expires_at_ms: Option<i64>,
}

/// Lifecycle state of an ownership transfer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HandoffState {
    /// Proposed but not yet acknowledged by the receiver.
    Proposed,
    /// Receiver accepted the handoff.
    Accepted,
    /// Receiver began active work.
    Active,
    /// Work was completed by the receiver.
    Completed,
    /// Receiver declined the handoff.
    Rejected,
    /// Handoff deadline elapsed before completion.
    Expired,
    /// Transfer failed after acceptance.
    Failed,
    /// Receiver returned ownership to the sender.
    Returned,
    /// The authenticated local controller revoked this metadata handoff.
    /// This does not cancel a separately launched task.
    Revoked,
}

/// One versioned actor action in the handoff lifecycle history.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HandoffTransition {
    /// State reached by this transition.
    pub state: HandoffState,
    /// Actor responsible for the transition.
    pub actor: String,
    /// Bounded reason for the state change.
    pub reason: String,
    /// Record version produced by this transition.
    pub version: u64,
    /// Unix timestamp in milliseconds for the transition.
    pub at_ms: i64,
}

/// Handoff packet, current state, transition history, and provenance references.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HandoffRecord {
    /// Immutable ownership-transfer request.
    pub packet: HandoffPacket,
    /// Current lifecycle state.
    pub state: HandoffState,
    /// Current optimistic-concurrency revision.
    pub version: u64,
    /// Ordered lifecycle history.
    pub transitions: Vec<HandoffTransition>,
    /// Stable provenance keys and source references.
    pub provenance: BTreeMap<String, String>,
    /// Durable receipts keyed within this handoff. Old records have none and
    /// cannot be used as authenticated ownership or execution grants.
    #[serde(default)]
    pub operation_receipts: BTreeMap<String, HandoffOperationReceipt>,
    /// Prepared registered project identity. No model-supplied path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_target: Option<ProjectHandoffTarget>,
    /// Explicit local metadata consent for this exact target and revision.
    /// This is not an executable permission token or a dispatched child.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_consent: Option<ProjectHandoffConsent>,
    /// A separately authorized read-only dispatch, fenced durably before any model call.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_launch: Option<ProjectHandoffLaunch>,
}

/// A local controller may only propose a registered project ID and a task
/// already bound to the reserved personal conversation in the Core journal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PrepareProjectHandoff {
    pub project_id: String,
    pub source_task_id: String,
    /// Exact native workspace receipt; required for reserved Shell projects.
    #[serde(default)]
    pub expected_identity_digest: Option<String>,
}

/// Core-resolved registered identity, stored only in authenticated metadata
/// responses. The canonical workspace is never a model input or shared event.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectHandoffIdentity {
    /// ID проекта, разрешённый Core из реестра.
    pub project_id: String,
    /// Название зарегистрированного проекта.
    pub project_title: String,
    /// Ревизия записи проекта.
    pub project_version: i64,
    /// Канонический рабочий каталог зарегистрированной цели.
    pub canonical_workspace: String,
    /// Хеш точной идентичности проекта для повторной сверки.
    pub identity_digest: String,
}

/// Source task provenance resolved from the durable conversation binding.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersonalTaskSource {
    /// ID постоянной личной беседы.
    pub conversation_id: String,
    /// ID исходной задачи, подтверждённый журналом Core.
    pub task_id: String,
    /// ID принятого исходного сообщения.
    pub client_message_id: String,
    /// Область исходной беседы; проектная область недопустима.
    pub workspace_id: String,
}

/// An immutable prepare result, bound to the selected registered project,
/// source task, handoff packet and the fixed read-only scope.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectHandoffTarget {
    /// Проверенная идентичность зарегистрированного проекта.
    pub project: ProjectHandoffIdentity,
    /// Подтверждённое происхождение задачи из личной беседы.
    pub source: PersonalTaskSource,
    /// Фиксированная область предлагаемого чтения.
    pub permission_mode: String,
    /// Задача, привязанная к точному предложению.
    pub objective: String,
    /// Хеш предложения, который требуется явно подтвердить.
    pub proposal_digest: String,
}

/// Local confirmation of a proposal only. The future dispatcher must verify
/// a real permission grant, current identity and durable child dispatch claim.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectHandoffConsent {
    /// Хеш точного подтверждённого предложения.
    pub proposal_digest: String,
    /// Ревизия записи на момент подтверждения.
    pub confirmed_revision: u64,
    /// Время подтверждения в миллисекундах Unix.
    pub confirmed_at_ms: i64,
    /// Проверенная локальная область управляющей оболочки.
    pub controller_scope: String,
    /// Проверенный идентификатор экземпляра оболочки.
    pub verified_actor: String,
    /// Идентификатор запроса для корреляции подтверждения.
    pub request_id: String,
}

/// The UI must explicitly confirm the exact digest and current revision.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ConfirmProjectHandoff {
    pub proposal_digest: String,
}

/// The local controller must separately authorize actual read-only execution.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct LaunchProjectHandoff {
    pub proposal_digest: String,
    pub confirm_read_only_execution: bool,
}

/// Reserved IDs cannot be started through the ordinary IPC StartTask path.
pub(crate) fn reserved_delegated_seed(task_id: &str, client_message_id: &str) -> bool {
    task_id.starts_with("delegated-task-") || client_message_id.starts_with("delegated-message-")
}

/// Recover the only seed IDs that may authorize a follow-up in a delegated chat.
pub(crate) fn delegated_seed_ids(conversation_id: &str) -> Option<(String, String)> {
    let suffix = conversation_id.strip_prefix("delegated-chat-")?;
    let id = uuid::Uuid::parse_str(suffix).ok()?;
    if id.to_string() != suffix {
        return None;
    }
    Some((
        format!("delegated-task-{suffix}"),
        format!("delegated-message-{suffix}"),
    ))
}

/// Stable child identity and exact approved objective for an accepted conversation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DelegatedProjectChatSeed {
    /// New independent conversation, never the source personal chat.
    pub chat_id: String,
    /// Registered path for conversation binding and Shell grouping.
    pub workspace_path: String,
    /// Stable task ID minted once for the one dispatch.
    pub task_id: String,
    /// Stable initial user message ID minted once.
    pub client_message_id: String,
    /// Exact approved objective, without unapproved parent context.
    pub prompt: String,
}

/// Durable dispatch state. Claimed is deliberately not replayable after a crash.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProjectLaunchState {
    /// Execution authorized and fenced, final outcome may still be unknown.
    Claimed,
    /// Conversation claim was dispatched into the existing Core task runtime.
    Dispatched,
    /// Dispatch preparation failed before execution began.
    Failed,
}

/// One project launch for one confirmed handoff, never a reusable grant.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectHandoffLaunch {
    /// Exact confirmed proposal digest.
    pub proposal_digest: String,
    /// Revision at which the explicit launch was requested.
    pub launch_revision: u64,
    /// Stable source/target-linked child identity.
    pub seed: DelegatedProjectChatSeed,
    /// Last durable dispatch state, not task completion.
    pub dispatch_state: ProjectLaunchState,
}

/// A successful metadata operation, bound to its exact digest and revision.
/// The finite lifecycle bounds the total number of entries.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HandoffOperationReceipt {
    /// Digest of the canonical typed operation, including expected revision.
    pub digest: String,
    /// Revision at which it was accepted.
    pub result_version: u64,
}

/// Invalid handoff, stale revision, expiry, or target conflict.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HandoffError {
    /// A packet or provenance field violates the contract.
    Invalid(&'static str),
    /// Packet uses an unsupported wire version.
    UnsupportedVersion(u32),
    /// Requested lifecycle transition is not permitted.
    InvalidTransition,
    /// Handoff expired before the requested transition.
    Expired,
    /// Expected record version does not match.
    Stale,
    /// Another handoff already uses this identifier.
    Duplicate,
    /// Receiving target does not exist.
    UnknownTarget,
    /// The authenticated controller does not own this record.
    Unauthorized,
}
impl std::fmt::Display for HandoffError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Invalid(v) => f.write_str(v),
            Self::UnsupportedVersion(_) => f.write_str("unsupported_version"),
            Self::InvalidTransition => f.write_str("invalid_transition"),
            Self::Expired => f.write_str("expired"),
            Self::Stale => f.write_str("stale"),
            Self::Duplicate => f.write_str("duplicate"),
            Self::UnknownTarget => f.write_str("unknown_target"),
            Self::Unauthorized => f.write_str("unauthorized"),
        }
    }
}
impl std::error::Error for HandoffError {}

fn bounded(v: &str) -> bool {
    !v.is_empty() && v.len() <= MAX_TEXT && !v.chars().any(char::is_control)
}
fn refs(values: &[String]) -> bool {
    values.len() <= MAX_REFS && values.iter().all(|v| bounded(v))
}
/// Validates packet identity, bounded references, and context limits.
pub fn validate_packet(packet: &HandoffPacket) -> Result<(), HandoffError> {
    if packet.version != CONTRACT_VERSION {
        return Err(HandoffError::UnsupportedVersion(packet.version));
    }
    if !bounded(&packet.handoff_id)
        || !bounded(&packet.from)
        || !bounded(&packet.target)
        || packet.from == packet.target
        || !bounded(&packet.objective)
        || !bounded(&packet.reason_code)
        || !bounded(&packet.summary)
        || !bounded(&packet.workflow_run_id)
        || packet.created_at_ms < 0
        || packet
            .expires_at_ms
            .is_some_and(|v| v < packet.created_at_ms)
        || packet.requested_context.max_bytes == 0
        || packet.requested_context.max_bytes > MAX_CONTEXT_BYTES
        || !refs(&packet.artifact_refs)
        || !refs(&packet.evidence_refs)
        || !refs(&packet.open_questions)
        || !refs(&packet.blockers)
        || packet
            .checkpoint_ref
            .as_deref()
            .is_some_and(|v| !bounded(v))
        || packet.goal_id.as_deref().is_some_and(|v| !bounded(v))
        || packet.parent_run_id.as_deref().is_some_and(|v| !bounded(v))
    {
        return Err(HandoffError::Invalid("packet"));
    }
    Ok(())
}

/// Creates a proposed handoff record and binds its initial provenance event.
pub fn propose(
    packet: HandoffPacket,
    source_event_id: &str,
) -> Result<HandoffRecord, HandoffError> {
    validate_packet(&packet)?;
    if !bounded(source_event_id) {
        return Err(HandoffError::Invalid("provenance"));
    }
    Ok(HandoffRecord {
        packet: packet.clone(),
        state: HandoffState::Proposed,
        version: 1,
        transitions: vec![HandoffTransition {
            state: HandoffState::Proposed,
            actor: packet.from.clone(),
            reason: packet.reason_code.clone(),
            version: 1,
            at_ms: packet.created_at_ms,
        }],
        provenance: BTreeMap::from([
            (String::from("source_event"), source_event_id.to_owned()),
            (String::from("target_run"), packet.workflow_run_id),
        ]),
        operation_receipts: BTreeMap::new(),
        project_target: None,
        project_consent: None,
        project_launch: None,
    })
}

/// Applies an optimistic-concurrency-checked handoff lifecycle transition.
pub fn transition(
    record: &mut HandoffRecord,
    next: HandoffState,
    actor: &str,
    reason: &str,
    expected_version: u64,
    now_ms: i64,
) -> Result<(), HandoffError> {
    if record.version != expected_version {
        return Err(HandoffError::Stale);
    }
    if expire_if_due(record, now_ms) || record.state == HandoffState::Expired {
        return Err(HandoffError::Expired);
    }
    // A personal project proposal is not an ordinary role-to-role ACK.
    // Only the explicit consent operation may accept it, and Active must
    // remain unavailable until the real child dispatcher owns that transition.
    if record.project_target.is_some()
        && matches!(next, HandoffState::Accepted | HandoffState::Active)
    {
        return Err(HandoffError::InvalidTransition);
    }
    if record.project_launch.is_some() && next != HandoffState::Revoked {
        return Err(HandoffError::InvalidTransition);
    }
    let allowed = matches!(
        (record.state, next),
        (
            HandoffState::Proposed,
            HandoffState::Accepted
                | HandoffState::Rejected
                | HandoffState::Expired
                | HandoffState::Revoked
        ) | (
            HandoffState::Accepted,
            HandoffState::Active | HandoffState::Failed | HandoffState::Revoked
        ) | (
            HandoffState::Active,
            HandoffState::Completed
                | HandoffState::Returned
                | HandoffState::Failed
                | HandoffState::Revoked
        )
    );
    if !allowed || !bounded(actor) || !bounded(reason) {
        return Err(HandoffError::InvalidTransition);
    }
    record.version += 1;
    record.state = next;
    record.transitions.push(HandoffTransition {
        state: next,
        actor: actor.to_owned(),
        reason: reason.to_owned(),
        version: record.version,
        at_ms: now_ms,
    });
    Ok(())
}

/// Applies deadline expiry as a real terminal revision, even if it is first
/// observed after a restart. The caller must persist the resulting record with
/// the existing optimistic CAS before returning it.
pub fn expire_if_due(record: &mut HandoffRecord, now_ms: i64) -> bool {
    if !matches!(
        record.state,
        HandoffState::Proposed | HandoffState::Accepted | HandoffState::Active
    ) || !record
        .packet
        .expires_at_ms
        .is_some_and(|expires| now_ms > expires)
    {
        return false;
    }
    record.version += 1;
    record.state = HandoffState::Expired;
    record.transitions.push(HandoffTransition {
        state: HandoffState::Expired,
        actor: "core/deadline".into(),
        reason: "deadline_elapsed".into(),
        version: record.version,
        at_ms: now_ms,
    });
    true
}

fn operation_digest(value: &impl Serialize) -> Result<String, HandoffError> {
    let bytes = serde_json::to_vec(value).map_err(|_| HandoffError::Invalid("operation"))?;
    Ok(hex::encode(Sha256::digest(bytes)))
}

/// The local IPC principal is a controller of the metadata record, not a
/// user grant or an authenticated identity for either declared agent role.
pub(crate) fn require_principal(
    record: &HandoffRecord,
    principal: &str,
) -> Result<(), HandoffError> {
    if bounded(principal)
        && record
            .provenance
            .get("source_principal")
            .is_some_and(|owner| owner == principal)
    {
        Ok(())
    } else {
        Err(HandoffError::Unauthorized)
    }
}

fn operation_replayed(
    record: &HandoffRecord,
    key: &str,
    digest: &str,
) -> Result<bool, HandoffError> {
    if !bounded(key) {
        return Err(HandoffError::Invalid("idempotency_key"));
    }
    match record.operation_receipts.get(key) {
        Some(receipt) if receipt.digest == digest => Ok(true),
        Some(_) => Err(HandoffError::Duplicate),
        None => Ok(false),
    }
}

/// The authenticated local controller and exact metadata operation parameters.
/// The stable principal is separate from the transient verified actor; request
/// ID is provenance only and the idempotency digest remains stable on restart.
#[derive(Debug, Clone, Copy)]
pub(crate) struct HandoffOperationContext<'a> {
    pub principal: &'a str,
    pub verified_actor: &'a str,
    pub request_id: &'a str,
    pub expected_version: u64,
    pub key: &'a str,
    pub now_ms: i64,
}

/// Creates an authenticated proposal without launching work. The request ID
/// is correlation metadata; the principal comes from the connection handshake.
pub(crate) fn propose_authenticated(
    packet: HandoffPacket,
    context: &HandoffOperationContext<'_>,
) -> Result<HandoffRecord, HandoffError> {
    let HandoffOperationContext {
        principal,
        verified_actor,
        request_id,
        expected_version,
        key,
        now_ms,
    } = *context;
    if !bounded(principal)
        || !bounded(verified_actor)
        || !bounded(key)
        || !matches!(expected_version, 0 | 1)
    {
        return Err(HandoffError::Invalid("proposal_request"));
    }
    if packet.created_at_ms > now_ms || packet.expires_at_ms.is_some_and(|expires| expires < now_ms)
    {
        return Err(HandoffError::Expired);
    }
    let digest = operation_digest(&("propose", &packet, principal, expected_version))?;
    let mut record = propose(packet, request_id)?;
    record.transitions[0].actor = verified_actor.to_owned();
    record
        .provenance
        .insert("source_principal".into(), principal.to_owned());
    record
        .provenance
        .insert("source_actor".into(), verified_actor.to_owned());
    record
        .provenance
        .insert("source_kind".into(), "authenticated_local_ipc".into());
    record.operation_receipts.insert(
        key.into(),
        HandoffOperationReceipt {
            digest,
            result_version: record.version,
        },
    );
    Ok(record)
}

/// Same handoff ID + same principal + exact packet/key/revision is the only
/// proposal replay. A different payload cannot reuse an existing handoff.
pub(crate) fn check_proposal_replay(
    record: &HandoffRecord,
    packet: &HandoffPacket,
    context: &HandoffOperationContext<'_>,
) -> Result<(), HandoffError> {
    let HandoffOperationContext {
        principal,
        key,
        expected_version,
        ..
    } = *context;
    require_principal(record, principal)?;
    let digest = operation_digest(&("propose", packet, principal, expected_version))?;
    if &record.packet == packet && operation_replayed(record, key, &digest)? {
        Ok(())
    } else {
        Err(HandoffError::Duplicate)
    }
}

/// Accepts a revision-checked, idempotent metadata transition. Replays return
/// false, including when a later operation already revoked or completed it.
pub(crate) fn transition_authenticated(
    record: &mut HandoffRecord,
    next: HandoffState,
    reason: &str,
    context: &HandoffOperationContext<'_>,
) -> Result<bool, HandoffError> {
    let HandoffOperationContext {
        principal,
        verified_actor,
        expected_version,
        key,
        now_ms,
        ..
    } = *context;
    require_principal(record, principal)?;
    if !bounded(verified_actor) {
        return Err(HandoffError::Unauthorized);
    }
    // A restarted local Shell may have a different verified instance ID.
    // The operation digest binds its durable controller scope, not the
    // transient connection actor, so legitimate retries survive restart.
    let digest = operation_digest(&("transition", next, principal, reason, expected_version))?;
    if operation_replayed(record, key, &digest)? {
        return Ok(false);
    }
    transition(
        record,
        next,
        verified_actor,
        reason,
        expected_version,
        now_ms,
    )?;
    record.operation_receipts.insert(
        key.into(),
        HandoffOperationReceipt {
            digest,
            result_version: record.version,
        },
    );
    Ok(true)
}

/// Local metadata registration from the authenticated native project picker.
/// This neither grants filesystem access nor launches a task.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RegisterShellProject {
    title: String,
    workspace_path: String,
}

fn shell_directory_fingerprint(canonical: &str) -> String {
    format!(
        "shell-native-directory:v1:{}",
        crate::sha256_hex(canonical.as_bytes())
    )
}

/// Register or deliberately rename the same native-selected directory.
/// A moved/repointed directory cannot silently reuse the remembered project.
pub(crate) fn register_shell_project(
    database: &evohime_local_storage::LocalDatabase,
    project_id: &str,
    expected_version: u64,
    request: RegisterShellProject,
) -> Result<ProjectHandoffIdentity, HandoffError> {
    let path = std::path::Path::new(&request.workspace_path);
    if request.title.is_empty()
        || request.title.chars().count() > 120
        || request.title.trim() != request.title
        || request.title.chars().any(char::is_control)
        || request.workspace_path.len() > 1024
        || request.workspace_path.chars().any(char::is_control)
        || !path.is_absolute()
        || path.components().any(|component| {
            matches!(
                component,
                std::path::Component::CurDir | std::path::Component::ParentDir
            )
        })
        || project_id
            != format!(
                "shell-project-{}",
                crate::task_memory::project_scope_id(&request.workspace_path)
            )
    {
        return Err(HandoffError::Invalid("shell_project_identity"));
    }
    let canonical = std::fs::canonicalize(path)
        .map_err(|_| HandoffError::Invalid("project_workspace_unavailable"))?;
    if !canonical.is_dir() {
        return Err(HandoffError::Invalid("project_workspace_not_directory"));
    }
    let canonical = canonical
        .to_str()
        .ok_or(HandoffError::Invalid("project_workspace_encoding"))?;
    if canonical.len() > 4096 || canonical.chars().any(char::is_control) {
        return Err(HandoffError::Invalid("project_workspace"));
    }
    let native_identity =
        crate::hive_project_specialists::native_directory_identity(std::path::Path::new(canonical))
            .ok();
    let mut statement = database
        .connection()
        .prepare("SELECT id, workspace_path FROM projects WHERE id <> ?1")
        .map_err(|_| HandoffError::Invalid("shell_project_conflict"))?;
    let existing = statement
        .query_map([project_id], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(|_| HandoffError::Invalid("shell_project_conflict"))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| HandoffError::Invalid("shell_project_conflict"))?;
    drop(statement);
    for (_, registered_path) in existing {
        let registered_canonical = std::fs::canonicalize(&registered_path).ok();
        let same_canonical_path =
            registered_canonical.as_ref().and_then(|path| path.to_str()) == Some(canonical);
        let same_native_identity = native_identity.as_ref().is_some_and(|expected| {
            registered_canonical.as_ref().is_some_and(|path| {
                crate::hive_project_specialists::native_directory_identity(path)
                    .is_ok_and(|actual| &actual == expected)
            })
        });
        if same_canonical_path || same_native_identity {
            return Err(HandoffError::Invalid("shell_project_conflict"));
        }
    }
    let version = i64::try_from(expected_version)
        .map_err(|_| HandoffError::Invalid("shell_project_version"))?;
    let record = database
        .register_shell_project(
            project_id,
            &request.title,
            &request.workspace_path,
            &shell_directory_fingerprint(canonical),
            version,
        )
        .map_err(|_| HandoffError::Invalid("shell_project_conflict"))?;
    project_identity_from_canonical(&record, canonical)
}

/// Resolves a registered project record to a canonical local directory. Its
/// digest includes the stored path and all identity fields because legacy
/// project upsert may change the path without incrementing its version.
pub(crate) fn resolve_project_identity(
    project: &evohime_local_storage::ProjectRecord,
) -> Result<ProjectHandoffIdentity, HandoffError> {
    let path = std::path::Path::new(&project.workspace_path);
    if !bounded(&project.id)
        || !bounded(&project.title)
        || !path.is_absolute()
        || project.version < 0
    {
        return Err(HandoffError::Invalid("project_identity"));
    }
    let canonical = std::fs::canonicalize(path)
        .map_err(|_| HandoffError::Invalid("project_workspace_unavailable"))?;
    if !canonical.is_dir() {
        return Err(HandoffError::Invalid("project_workspace_not_directory"));
    }
    let canonical_workspace = canonical
        .to_str()
        .ok_or(HandoffError::Invalid("project_workspace_encoding"))?
        .to_owned();
    if canonical_workspace.len() > 4096 || canonical_workspace.chars().any(char::is_control) {
        return Err(HandoffError::Invalid("project_workspace"));
    }
    if project.id.starts_with("shell-project-")
        && (project.id
            != format!(
                "shell-project-{}",
                crate::task_memory::project_scope_id(&project.workspace_path)
            )
            || project.source_ref.as_deref()
                != Some(shell_directory_fingerprint(&canonical_workspace).as_str()))
    {
        return Err(HandoffError::Invalid("project_target_changed"));
    }
    project_identity_from_canonical(project, &canonical_workspace)
}

fn project_identity_from_canonical(
    project: &evohime_local_storage::ProjectRecord,
    canonical_workspace: &str,
) -> Result<ProjectHandoffIdentity, HandoffError> {
    if project.id.starts_with("shell-project-")
        && (project.id
            != format!(
                "shell-project-{}",
                crate::task_memory::project_scope_id(&project.workspace_path)
            )
            || project.source_ref.as_deref()
                != Some(shell_directory_fingerprint(canonical_workspace).as_str()))
    {
        return Err(HandoffError::Invalid("project_target_changed"));
    }
    let identity_digest = operation_digest(&(
        &project.id,
        &project.title,
        project.version,
        &project.workspace_path,
        &project.source_ref,
        canonical_workspace,
    ))?;
    Ok(ProjectHandoffIdentity {
        project_id: project.id.clone(),
        project_title: project.title.clone(),
        project_version: project.version,
        canonical_workspace: canonical_workspace.to_owned(),
        identity_digest,
    })
}

pub(crate) fn verify_personal_source(
    task_id: &str,
    binding: (String, String, String),
) -> Result<PersonalTaskSource, HandoffError> {
    let (conversation_id, client_message_id, workspace_id) = binding;
    if conversation_id != PERSONAL_CONVERSATION_ID
        || workspace_id != crate::task_memory::project_scope_id("")
        || !bounded(task_id)
        || !bounded(&client_message_id)
    {
        return Err(HandoffError::Invalid("personal_source_mismatch"));
    }
    Ok(PersonalTaskSource {
        conversation_id,
        task_id: task_id.to_owned(),
        client_message_id,
        workspace_id,
    })
}

fn append_metadata_revision(
    record: &mut HandoffRecord,
    state: HandoffState,
    actor: &str,
    reason: &str,
    now_ms: i64,
) {
    record.version += 1;
    record.state = state;
    record.transitions.push(HandoffTransition {
        state,
        actor: actor.to_owned(),
        reason: reason.to_owned(),
        version: record.version,
        at_ms: now_ms,
    });
}

pub(crate) fn prepare_project_handoff(
    record: &mut HandoffRecord,
    project: ProjectHandoffIdentity,
    source: PersonalTaskSource,
    context: &HandoffOperationContext<'_>,
) -> Result<bool, HandoffError> {
    let HandoffOperationContext {
        principal,
        verified_actor,
        expected_version,
        key,
        now_ms,
        ..
    } = *context;
    require_principal(record, principal)?;
    if !bounded(verified_actor) {
        return Err(HandoffError::Unauthorized);
    }
    if source.conversation_id != PERSONAL_CONVERSATION_ID
        || source.workspace_id != crate::task_memory::project_scope_id("")
    {
        return Err(HandoffError::Invalid("personal_source_mismatch"));
    }
    let permission_mode = "read_only";
    let proposal_digest = operation_digest(&(&record.packet, &project, &source, permission_mode))?;
    let digest = operation_digest(&(
        "prepare_project",
        &proposal_digest,
        principal,
        expected_version,
    ))?;
    if operation_replayed(record, key, &digest)? {
        return Ok(false);
    }
    if record.version != expected_version {
        return Err(HandoffError::Stale);
    }
    if record.state != HandoffState::Proposed || record.project_target.is_some() {
        return Err(HandoffError::InvalidTransition);
    }
    if expire_if_due(record, now_ms) {
        return Err(HandoffError::Expired);
    }
    record.project_target = Some(ProjectHandoffTarget {
        project,
        source,
        permission_mode: permission_mode.into(),
        objective: record.packet.objective.clone(),
        proposal_digest,
    });
    append_metadata_revision(
        record,
        HandoffState::Proposed,
        verified_actor,
        "project_target_prepared",
        now_ms,
    );
    record.operation_receipts.insert(
        key.into(),
        HandoffOperationReceipt {
            digest,
            result_version: record.version,
        },
    );
    Ok(true)
}

pub(crate) fn confirm_project_handoff(
    record: &mut HandoffRecord,
    request: &ConfirmProjectHandoff,
    project: &ProjectHandoffIdentity,
    source: &PersonalTaskSource,
    context: &HandoffOperationContext<'_>,
) -> Result<bool, HandoffError> {
    let HandoffOperationContext {
        principal,
        verified_actor,
        request_id,
        expected_version,
        key,
        now_ms,
    } = *context;
    require_principal(record, principal)?;
    if !bounded(verified_actor) || !bounded(request_id) {
        return Err(HandoffError::Unauthorized);
    }
    let target = record
        .project_target
        .as_ref()
        .ok_or(HandoffError::Invalid("project_not_prepared"))?;
    let expected_digest = operation_digest(&(&record.packet, project, source, "read_only"))?;
    if &target.project != project
        || &target.source != source
        || target.proposal_digest != request.proposal_digest
        || target.proposal_digest != expected_digest
        || target.permission_mode != "read_only"
        || target.objective != record.packet.objective
    {
        return Err(HandoffError::Invalid("project_target_changed"));
    }
    let digest = operation_digest(&(
        "confirm_project",
        &request.proposal_digest,
        principal,
        expected_version,
    ))?;
    if operation_replayed(record, key, &digest)? {
        return Ok(false);
    }
    if record.version != expected_version {
        return Err(HandoffError::Stale);
    }
    if record.state != HandoffState::Proposed || record.project_consent.is_some() {
        return Err(HandoffError::InvalidTransition);
    }
    if expire_if_due(record, now_ms) {
        return Err(HandoffError::Expired);
    }
    record.project_consent = Some(ProjectHandoffConsent {
        proposal_digest: request.proposal_digest.clone(),
        confirmed_revision: expected_version,
        confirmed_at_ms: now_ms,
        controller_scope: principal.to_owned(),
        verified_actor: verified_actor.to_owned(),
        request_id: request_id.to_owned(),
    });
    append_metadata_revision(
        record,
        HandoffState::Accepted,
        verified_actor,
        "project_metadata_consent",
        now_ms,
    );
    record.operation_receipts.insert(
        key.into(),
        HandoffOperationReceipt {
            digest,
            result_version: record.version,
        },
    );
    Ok(true)
}

/// Claim exactly one explicitly requested launch. No runtime permission is
/// inherited from the personal conversation or the declared receiving role.
/// The caller must persist the resulting revision before accepting the child
/// message and must never retry execution from a pre-existing claim.
pub(crate) fn claim_project_launch(
    record: &mut HandoffRecord,
    request: &LaunchProjectHandoff,
    project: &ProjectHandoffIdentity,
    source: &PersonalTaskSource,
    registered_path: &str,
    context: &HandoffOperationContext<'_>,
) -> Result<bool, HandoffError> {
    let HandoffOperationContext {
        principal,
        verified_actor,
        request_id,
        expected_version,
        key,
        now_ms,
    } = *context;
    require_principal(record, principal)?;
    if !bounded(verified_actor) || !bounded(request_id) || !request.confirm_read_only_execution {
        return Err(HandoffError::Unauthorized);
    }
    let target = record
        .project_target
        .as_ref()
        .ok_or(HandoffError::Invalid("project_not_prepared"))?;
    let consent = record
        .project_consent
        .as_ref()
        .ok_or(HandoffError::Invalid("project_consent_required"))?;
    let digest = operation_digest(&("launch_project", request, principal, expected_version))?;
    if operation_replayed(record, key, &digest)? {
        return Ok(false);
    }
    if record.version != expected_version {
        return Err(HandoffError::Stale);
    }
    if record.state != HandoffState::Accepted || record.project_launch.is_some() {
        return Err(HandoffError::InvalidTransition);
    }
    if target.project != *project
        || target.source != *source
        || target.permission_mode != "read_only"
        || target.objective != record.packet.objective
        || target.proposal_digest != request.proposal_digest
        || consent.proposal_digest != request.proposal_digest
        || consent.controller_scope != principal
        || consent.confirmed_revision.checked_add(1) != Some(record.version)
        || target.proposal_digest
            != operation_digest(&(&record.packet, project, source, "read_only"))?
        || !std::path::Path::new(registered_path).is_absolute()
        || registered_path.len() > 1024
        || registered_path.chars().any(char::is_control)
        || std::path::Path::new(registered_path)
            .components()
            .any(|component| {
                matches!(
                    component,
                    std::path::Component::CurDir | std::path::Component::ParentDir
                )
            })
        || crate::task_memory::project_scope_id(registered_path)
            != crate::task_memory::project_scope_id(
                &std::path::Path::new(registered_path)
                    .components()
                    .collect::<std::path::PathBuf>()
                    .to_string_lossy(),
            )
    {
        return Err(HandoffError::Invalid("project_target_changed"));
    }
    if expire_if_due(record, now_ms) {
        return Err(HandoffError::Expired);
    }
    // Mint once within the durable claim; an untrusted caller cannot predict a seed.
    let id = uuid::Uuid::new_v4().to_string();
    let launch = ProjectHandoffLaunch {
        proposal_digest: request.proposal_digest.clone(),
        launch_revision: expected_version,
        seed: DelegatedProjectChatSeed {
            chat_id: format!("delegated-chat-{id}"),
            task_id: format!("delegated-task-{id}"),
            client_message_id: format!("delegated-message-{id}"),
            workspace_path: registered_path.to_owned(),
            prompt: record.packet.objective.clone(),
        },
        dispatch_state: ProjectLaunchState::Claimed,
    };
    record.project_launch = Some(launch);
    append_metadata_revision(
        record,
        HandoffState::Accepted,
        verified_actor,
        "project_launch_claimed",
        now_ms,
    );
    record.operation_receipts.insert(
        key.into(),
        HandoffOperationReceipt {
            digest,
            result_version: record.version,
        },
    );
    Ok(true)
}

/// Record only a dispatch outcome proven by the existing conversation dispatch
/// claim. Task completion is deliberately independent of metadata consent.
pub(crate) fn finish_project_launch(
    record: &mut HandoffRecord,
    seed: &DelegatedProjectChatSeed,
    dispatched: bool,
    now_ms: i64,
) -> Result<(), HandoffError> {
    let launch = record
        .project_launch
        .as_mut()
        .ok_or(HandoffError::Invalid("project_launch_missing"))?;
    if launch.seed != *seed
        || launch.dispatch_state != ProjectLaunchState::Claimed
        || record.state != HandoffState::Accepted
    {
        return Err(HandoffError::InvalidTransition);
    }
    launch.dispatch_state = if dispatched {
        ProjectLaunchState::Dispatched
    } else {
        ProjectLaunchState::Failed
    };
    append_metadata_revision(
        record,
        if dispatched {
            HandoffState::Active
        } else {
            HandoffState::Failed
        },
        "core/dispatch",
        if dispatched {
            "project_chat_dispatched"
        } else {
            "project_chat_dispatch_failed"
        },
        now_ms,
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn personal_delegation_guidance_is_exact_root_standalone_only() {
        assert!(super::personal_delegation_instruction(
            Some(super::PERSONAL_CONVERSATION_ID),
            true,
            false,
            false,
            0
        )
        .is_some());
        assert!(
            super::personal_delegation_instruction(Some("ordinary"), true, false, false, 0)
                .is_none()
        );
        assert!(super::personal_delegation_instruction(
            Some(super::PERSONAL_CONVERSATION_ID),
            false,
            false,
            false,
            0
        )
        .is_none());
        assert!(super::personal_delegation_instruction(
            Some(super::PERSONAL_CONVERSATION_ID),
            true,
            true,
            false,
            0
        )
        .is_none());
        assert!(super::personal_delegation_instruction(
            Some(super::PERSONAL_CONVERSATION_ID),
            true,
            false,
            true,
            0
        )
        .is_none());
        assert!(super::personal_delegation_instruction(
            Some(super::PERSONAL_CONVERSATION_ID),
            true,
            false,
            false,
            1
        )
        .is_none());
    }

    use super::*;

    #[test]
    fn native_shell_registration_is_idempotent_and_cannot_repoint_project() {
        let directory = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let db_path = directory.path().join("registration.sqlite");
        let db = evohime_local_storage::LocalDatabase::open(&db_path).unwrap();
        let workspace_path = other.path().to_str().unwrap().to_owned();
        let project_id = format!(
            "shell-project-{}",
            crate::task_memory::project_scope_id(&workspace_path)
        );
        let request = |title: &str| RegisterShellProject {
            title: title.into(),
            workspace_path: workspace_path.clone(),
        };
        let first = register_shell_project(&db, &project_id, 0, request("Original")).unwrap();
        assert_eq!(first.project_version, 1);
        assert_eq!(
            register_shell_project(&db, &project_id, 0, request("Original")).unwrap(),
            first
        );
        assert!(register_shell_project(&db, &project_id, 0, request("Stale rename")).is_err());
        let renamed = register_shell_project(&db, &project_id, 1, request("Renamed")).unwrap();
        assert_eq!(renamed.project_version, 2);
        assert_ne!(renamed.identity_digest, first.identity_digest);
        assert_eq!(
            register_shell_project(&db, &project_id, 1, request("Renamed")).unwrap(),
            renamed
        );
        assert!(register_shell_project(&db, &project_id, 1, request("Old title")).is_err());
        assert!(db
            .create_project(
                &project_id,
                "Override",
                directory.path().to_str().unwrap(),
                None
            )
            .is_err());
        assert!(register_shell_project(
            &db,
            &project_id,
            2,
            RegisterShellProject {
                title: "Renamed".into(),
                workspace_path: directory.path().to_str().unwrap().into()
            }
        )
        .is_err());

        let mut stored = db.get_project(&project_id).unwrap().unwrap();
        stored.source_ref = Some("shell-native-directory:v1:wrong".into());
        assert!(resolve_project_identity(&stored).is_err());
        assert_eq!(
            resolve_project_identity(&db.get_project(&project_id).unwrap().unwrap()).unwrap(),
            renamed
        );
    }

    #[test]
    fn native_shell_registration_does_not_duplicate_a_legacy_project() {
        let directory = tempfile::tempdir().unwrap();
        let db = evohime_local_storage::LocalDatabase::open(
            directory.path().join("registration.sqlite"),
        )
        .unwrap();
        let workspace_path = directory.path().to_str().unwrap().to_owned();
        let legacy = db
            .create_project("existing-project", "Existing", &workspace_path, None)
            .unwrap();
        let project_id = format!(
            "shell-project-{}",
            crate::task_memory::project_scope_id(&workspace_path)
        );
        assert!(register_shell_project(
            &db,
            &project_id,
            0,
            RegisterShellProject {
                title: "New title".into(),
                workspace_path
            }
        )
        .is_err());
        assert!(db.get_project(&project_id).unwrap().is_none());
        assert_eq!(db.get_project("existing-project").unwrap(), Some(legacy));
    }

    #[cfg(windows)]
    #[test]
    fn native_shell_registration_rejects_case_alias_of_legacy_workspace() {
        let directory = tempfile::tempdir().unwrap();
        let db = evohime_local_storage::LocalDatabase::open(
            directory.path().join("registration-case-alias.sqlite"),
        )
        .unwrap();
        let workspace_path = std::fs::canonicalize(directory.path())
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let alias_path = workspace_path.to_lowercase();
        let legacy = db
            .create_project("legacy-case-project", "Legacy", &workspace_path, None)
            .unwrap();
        let project_id = format!(
            "shell-project-{}",
            crate::task_memory::project_scope_id(&alias_path)
        );
        assert!(register_shell_project(
            &db,
            &project_id,
            0,
            RegisterShellProject {
                title: "Would duplicate".into(),
                workspace_path: alias_path,
            }
        )
        .is_err());
        assert!(db.get_project(&project_id).unwrap().is_none());
        assert_eq!(db.get_project("legacy-case-project").unwrap(), Some(legacy));
    }

    #[cfg(windows)]
    #[test]
    fn native_shell_registration_rejects_legacy_verbatim_drive_alias() {
        let directory = tempfile::tempdir().unwrap();
        let db = evohime_local_storage::LocalDatabase::open(
            directory.path().join("registration-verbatim-alias.sqlite"),
        )
        .unwrap();
        let canonical = std::fs::canonicalize(directory.path()).unwrap();
        let verbatim = canonical.to_string_lossy().into_owned();
        let plain = verbatim
            .strip_prefix(r"\\?\")
            .unwrap_or(&verbatim)
            .to_owned();
        let legacy = db
            .create_project("legacy-verbatim-project", "Legacy", &verbatim, None)
            .unwrap();
        let project_id = format!(
            "shell-project-{}",
            crate::task_memory::project_scope_id(&plain)
        );
        assert!(register_shell_project(
            &db,
            &project_id,
            0,
            RegisterShellProject {
                title: "Would duplicate".into(),
                workspace_path: plain,
            }
        )
        .is_err());
        assert!(db.get_project(&project_id).unwrap().is_none());
        assert_eq!(
            db.get_project("legacy-verbatim-project").unwrap(),
            Some(legacy)
        );
    }

    fn context<'a>(
        principal: &'a str,
        verified_actor: &'a str,
        request_id: &'a str,
        expected_version: u64,
        key: &'a str,
        now_ms: i64,
    ) -> HandoffOperationContext<'a> {
        HandoffOperationContext {
            principal,
            verified_actor,
            request_id,
            expected_version,
            key,
            now_ms,
        }
    }

    fn packet() -> HandoffPacket {
        HandoffPacket {
            version: 1,
            handoff_id: "h".into(),
            from: "coder".into(),
            target: "reviewer".into(),
            objective: "review".into(),
            reason_code: "security".into(),
            summary: "bounded".into(),
            checkpoint_ref: None,
            artifact_refs: vec![],
            evidence_refs: vec![],
            open_questions: vec![],
            blockers: vec![],
            goal_id: None,
            workflow_run_id: "run".into(),
            parent_run_id: None,
            requested_context: ContextTransferSpec {
                max_bytes: 1024,
                include_checkpoint: true,
                include_artifacts: true,
                include_evidence: true,
                include_messages: false,
            },
            created_at_ms: 1,
            expires_at_ms: Some(100),
        }
    }
    #[test]
    fn lifecycle_has_ack_and_active() {
        let mut value = propose(packet(), "event").unwrap();
        transition(&mut value, HandoffState::Accepted, "reviewer", "ack", 1, 2).unwrap();
        transition(&mut value, HandoffState::Active, "reviewer", "start", 2, 3).unwrap();
        assert_eq!(value.version, 3);
    }
    #[test]
    fn authenticated_replay_binds_identity_packet_and_revision() {
        let p = packet();
        let mut value = propose_authenticated(
            p.clone(),
            &context(
                "local-shell-controller",
                "ipc-shell:desktop",
                "request",
                0,
                "create",
                1,
            ),
        )
        .unwrap();
        assert_eq!(value.transitions[0].actor, "ipc-shell:desktop");
        assert_eq!(value.provenance["source_kind"], "authenticated_local_ipc");
        assert!(check_proposal_replay(
            &value,
            &p,
            &context(
                "local-shell-controller",
                "ipc-shell:test",
                "replay",
                0,
                "create",
                0
            )
        )
        .is_ok());
        let mut changed = p.clone();
        changed.objective = "different".into();
        assert_eq!(
            check_proposal_replay(
                &value,
                &changed,
                &context(
                    "local-shell-controller",
                    "ipc-shell:test",
                    "replay",
                    0,
                    "create",
                    0
                )
            ),
            Err(HandoffError::Duplicate)
        );
        assert_eq!(
            check_proposal_replay(
                &value,
                &p,
                &context(
                    "other-controller",
                    "ipc-shell:test",
                    "replay",
                    0,
                    "create",
                    0
                )
            ),
            Err(HandoffError::Unauthorized)
        );
        assert!(transition_authenticated(
            &mut value,
            HandoffState::Accepted,
            "ack",
            &context(
                "local-shell-controller",
                "ipc-shell:desktop",
                "transition-request",
                1,
                "accept",
                2
            )
        )
        .unwrap());
        assert!(!transition_authenticated(
            &mut value,
            HandoffState::Accepted,
            "ack",
            &context(
                "local-shell-controller",
                "ipc-shell:desktop",
                "transition-request",
                1,
                "accept",
                3
            )
        )
        .unwrap());
        assert_eq!(
            transition_authenticated(
                &mut value,
                HandoffState::Active,
                "start",
                &context(
                    "local-shell-controller",
                    "ipc-shell:desktop",
                    "transition-request",
                    2,
                    "accept",
                    3
                )
            ),
            Err(HandoffError::Duplicate)
        );
        assert!(transition_authenticated(
            &mut value,
            HandoffState::Revoked,
            "revoke",
            &context(
                "local-shell-controller",
                "ipc-shell:restarted",
                "transition-request",
                2,
                "revoke",
                4
            )
        )
        .unwrap());
        assert_eq!(value.version, 3);
        assert_eq!(value.state, HandoffState::Revoked);
        assert_eq!(
            value.transitions.last().unwrap().actor,
            "ipc-shell:restarted"
        );
        // Durable serialization round-trip cannot reactivate a revoked record.
        let mut restored: HandoffRecord =
            serde_json::from_slice(&serde_json::to_vec(&value).unwrap()).unwrap();
        assert!(!transition_authenticated(
            &mut restored,
            HandoffState::Accepted,
            "ack",
            &context(
                "local-shell-controller",
                "ipc-shell:restarted",
                "transition-request",
                1,
                "accept",
                5
            )
        )
        .unwrap());
        assert_eq!(
            transition_authenticated(
                &mut restored,
                HandoffState::Active,
                "start",
                &context(
                    "local-shell-controller",
                    "ipc-shell:desktop",
                    "transition-request",
                    3,
                    "new",
                    5
                )
            ),
            Err(HandoffError::InvalidTransition)
        );
        assert!(!expire_if_due(&mut restored, 101));
    }

    #[test]
    fn persisted_deadline_and_receipts_survive_database_restart() {
        use evohime_local_storage::typed_agent_handoff_contract_store as store;
        let directory = tempfile::tempdir().unwrap();
        let db_path = directory.path().join("handoff.sqlite");
        let p = packet();
        let mut value = propose_authenticated(
            p.clone(),
            &context(
                "local-shell-controller",
                "ipc-shell:desktop",
                "request",
                0,
                "create",
                1,
            ),
        )
        .unwrap();
        {
            let db = rusqlite::Connection::open(&db_path).unwrap();
            store::install_schema(&db).unwrap();
            assert!(store::put(
                &db,
                "h",
                &serde_json::to_vec(&p).unwrap(),
                &serde_json::to_vec(&value).unwrap(),
                "proposed",
                1
            )
            .unwrap());
            assert!(transition_authenticated(
                &mut value,
                HandoffState::Accepted,
                "ack",
                &context(
                    "local-shell-controller",
                    "ipc-shell:desktop",
                    "transition-request",
                    1,
                    "accept",
                    2
                )
            )
            .unwrap());
            assert!(store::transition(
                &db,
                "h",
                &serde_json::to_vec(&value).unwrap(),
                "accepted",
                1,
                2
            )
            .unwrap());
        }
        {
            let db = rusqlite::Connection::open(&db_path).unwrap();
            let (_, state, _, revision) = store::load(&db, "h").unwrap().unwrap();
            let mut restored: HandoffRecord = serde_json::from_slice(&state).unwrap();
            assert_eq!(revision, 2);
            assert!(!transition_authenticated(
                &mut restored,
                HandoffState::Accepted,
                "ack",
                &context(
                    "local-shell-controller",
                    "ipc-shell:restarted",
                    "transition-request",
                    1,
                    "accept",
                    3
                )
            )
            .unwrap());
            assert!(expire_if_due(&mut restored, 101));
            assert!(store::transition(
                &db,
                "h",
                &serde_json::to_vec(&restored).unwrap(),
                "expired",
                revision,
                101
            )
            .unwrap());
        }
        let db = rusqlite::Connection::open(&db_path).unwrap();
        let (_, state, status, revision) = store::load(&db, "h").unwrap().unwrap();
        let mut restored: HandoffRecord = serde_json::from_slice(&state).unwrap();
        assert_eq!(status, "expired");
        assert_eq!(revision, 3);
        assert_eq!(restored.version, revision);
        assert!(check_proposal_replay(
            &restored,
            &p,
            &context(
                "local-shell-controller",
                "ipc-shell:test",
                "replay",
                0,
                "create",
                0
            )
        )
        .is_ok());
        assert_eq!(
            transition_authenticated(
                &mut restored,
                HandoffState::Active,
                "start",
                &context(
                    "local-shell-controller",
                    "ipc-shell:desktop",
                    "transition-request",
                    revision,
                    "start",
                    102
                )
            ),
            Err(HandoffError::Expired)
        );
        assert_eq!(restored.version, revision);
    }

    #[test]
    fn personal_project_target_requires_exact_identity_and_confirmation_without_launch() {
        let directory = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let registered = evohime_local_storage::ProjectRecord {
            id: "project-a".into(),
            title: "Project A".into(),
            workspace_path: directory.path().to_str().unwrap().into(),
            source_ref: None,
            version: 1,
        };
        let project = resolve_project_identity(&registered).unwrap();
        let remapped = evohime_local_storage::ProjectRecord {
            workspace_path: other.path().to_str().unwrap().into(),
            ..registered
        };
        let changed = resolve_project_identity(&remapped).unwrap();
        assert_eq!(project.project_version, changed.project_version);
        assert_ne!(project.identity_digest, changed.identity_digest);
        let workspace_id = crate::task_memory::project_scope_id("");
        assert!(verify_personal_source(
            "task-1",
            ("ordinary-chat".into(), "msg".into(), workspace_id.clone())
        )
        .is_err());
        assert!(verify_personal_source(
            "task-1",
            (
                PERSONAL_CONVERSATION_ID.into(),
                "msg".into(),
                "work-project".into()
            )
        )
        .is_err());
        let db_path = directory.path().join("source.sqlite");
        {
            let db = evohime_local_storage::LocalDatabase::open(&db_path).unwrap();
            let payload = br#"{"content":"review a project"}"#;
            let content_hash = "1".repeat(64);
            let draft = evohime_local_storage::domains::audit::AcceptMessageInput {
                conversation_id: PERSONAL_CONVERSATION_ID,
                workspace_id: &workspace_id,
                task_id: "task-1",
                client_message_id: "msg",
                authoritative_payload: payload,
                renderer_payload: payload,
                content_hash: &content_hash,
                timestamp_ms: 1,
            };
            evohime_local_storage::domains::audit::accept_message(db.connection(), draft).unwrap();
        }
        let db = evohime_local_storage::LocalDatabase::open(&db_path).unwrap();
        let binding =
            evohime_local_storage::domains::audit::task_binding(db.connection(), "task-1")
                .unwrap()
                .unwrap();
        let source = verify_personal_source("task-1", binding).unwrap();
        let mut record = propose_authenticated(
            packet(),
            &context(
                "local-shell-controller",
                "ipc-shell:first",
                "request",
                0,
                "create",
                1,
            ),
        )
        .unwrap();
        assert!(prepare_project_handoff(
            &mut record,
            project.clone(),
            source.clone(),
            &context(
                "local-shell-controller",
                "ipc-shell:first",
                "prepare-request",
                1,
                "prepare",
                2
            )
        )
        .unwrap());
        assert_eq!(record.version, 2);
        let target = record.project_target.as_ref().unwrap();
        assert_eq!(target.permission_mode, "read_only");
        assert_eq!(record.state, HandoffState::Proposed);
        assert!(record.project_consent.is_none());
        let consent = ConfirmProjectHandoff {
            proposal_digest: target.proposal_digest.clone(),
        };
        assert!(!prepare_project_handoff(
            &mut record,
            project.clone(),
            source.clone(),
            &context(
                "local-shell-controller",
                "ipc-shell:restart",
                "prepare-request",
                1,
                "prepare",
                3
            )
        )
        .unwrap());
        assert_eq!(
            transition_authenticated(
                &mut record,
                HandoffState::Accepted,
                "bypass",
                &context(
                    "local-shell-controller",
                    "ipc-shell:first",
                    "transition-request",
                    2,
                    "bypass",
                    3
                )
            ),
            Err(HandoffError::InvalidTransition)
        );
        assert_eq!(
            confirm_project_handoff(
                &mut record,
                &consent,
                &changed,
                &source,
                &context(
                    "local-shell-controller",
                    "ipc-shell:first",
                    "request",
                    2,
                    "confirm",
                    3
                )
            ),
            Err(HandoffError::Invalid("project_target_changed"))
        );
        assert!(confirm_project_handoff(
            &mut record,
            &consent,
            &project,
            &source,
            &context(
                "local-shell-controller",
                "ipc-shell:first",
                "request",
                2,
                "confirm",
                3
            )
        )
        .unwrap());
        assert_eq!(record.state, HandoffState::Accepted);
        assert_eq!(
            record.project_consent.as_ref().unwrap().confirmed_revision,
            2
        );
        // Consent is metadata, not execution. A fresh explicit launch must
        // bind the same project/source/digest/revision a second time.
        assert!(record.project_launch.is_none());
        let mut launched = record.clone();
        let launch = LaunchProjectHandoff {
            proposal_digest: consent.proposal_digest.clone(),
            confirm_read_only_execution: true,
        };
        let launch_context = context(
            "local-shell-controller",
            "ipc-shell:first",
            "launch-request",
            3,
            "launch-project",
            4,
        );
        let path = directory.path().to_str().unwrap();
        assert_eq!(
            claim_project_launch(
                &mut launched,
                &LaunchProjectHandoff {
                    confirm_read_only_execution: false,
                    ..launch.clone()
                },
                &project,
                &source,
                path,
                &launch_context
            ),
            Err(HandoffError::Unauthorized)
        );
        assert_eq!(
            claim_project_launch(
                &mut launched,
                &launch,
                &changed,
                &source,
                path,
                &launch_context
            ),
            Err(HandoffError::Invalid("project_target_changed"))
        );
        assert!(claim_project_launch(
            &mut launched,
            &launch,
            &project,
            &source,
            path,
            &launch_context
        )
        .unwrap());
        let seed = launched.project_launch.as_ref().unwrap().seed.clone();
        assert_ne!(seed.chat_id, PERSONAL_CONVERSATION_ID);
        assert!(reserved_delegated_seed(
            &seed.task_id,
            &seed.client_message_id
        ));
        assert_eq!(
            delegated_seed_ids(&seed.chat_id),
            Some((seed.task_id.clone(), seed.client_message_id.clone()))
        );
        assert_eq!(seed.workspace_path, path);
        assert_eq!(seed.prompt, record.packet.objective);
        assert_eq!(
            launched.project_launch.as_ref().unwrap().dispatch_state,
            ProjectLaunchState::Claimed
        );
        assert_eq!(launched.state, HandoffState::Accepted);
        let mut replayed: HandoffRecord =
            serde_json::from_slice(&serde_json::to_vec(&launched).unwrap()).unwrap();
        assert!(!claim_project_launch(
            &mut replayed,
            &launch,
            &project,
            &source,
            path,
            &launch_context
        )
        .unwrap());
        assert_eq!(replayed.project_launch.as_ref().unwrap().seed, seed);
        finish_project_launch(&mut replayed, &seed, true, 5).unwrap();
        assert_eq!(replayed.state, HandoffState::Active);
        assert_eq!(
            replayed.project_launch.as_ref().unwrap().dispatch_state,
            ProjectLaunchState::Dispatched
        );
        assert!(!claim_project_launch(
            &mut replayed,
            &launch,
            &project,
            &source,
            path,
            &launch_context
        )
        .unwrap());
        let new_key = context(
            "local-shell-controller",
            "ipc-shell:first",
            "other-request",
            replayed.version,
            "new-launch",
            6,
        );
        assert_eq!(
            claim_project_launch(&mut replayed, &launch, &project, &source, path, &new_key),
            Err(HandoffError::InvalidTransition)
        );
        assert_eq!(
            transition_authenticated(
                &mut replayed,
                HandoffState::Completed,
                "unverified",
                &new_key
            ),
            Err(HandoffError::InvalidTransition)
        );

        // The general chat path can only follow up after the exact seed
        // message was durably dispatched, never just after acceptance.
        use evohime_local_storage::domains::audit;
        let workspace = crate::task_memory::project_scope_id(path);
        assert!(!audit::is_bound_message_dispatched(
            db.connection(),
            &seed.task_id,
            &seed.chat_id,
            &seed.client_message_id,
            &workspace
        )
        .unwrap());
        let payload = br#"{"content":"review"}"#;
        audit::accept_message(
            db.connection(),
            audit::AcceptMessageInput {
                conversation_id: &seed.chat_id,
                workspace_id: &workspace,
                task_id: &seed.task_id,
                client_message_id: &seed.client_message_id,
                authoritative_payload: payload,
                renderer_payload: payload,
                content_hash: &"2".repeat(64),
                timestamp_ms: 5,
            },
        )
        .unwrap();
        assert!(!audit::is_bound_message_dispatched(
            db.connection(),
            &seed.task_id,
            &seed.chat_id,
            &seed.client_message_id,
            &workspace
        )
        .unwrap());
        assert!(audit::claim_message_dispatch(
            db.connection(),
            &seed.chat_id,
            &seed.client_message_id
        )
        .unwrap());
        assert!(!audit::claim_message_dispatch(
            db.connection(),
            &seed.chat_id,
            &seed.client_message_id
        )
        .unwrap());
        assert!(!audit::is_bound_message_dispatched(
            db.connection(),
            &seed.task_id,
            &seed.chat_id,
            &seed.client_message_id,
            &workspace
        )
        .unwrap());
        audit::finish_message_dispatch(
            db.connection(),
            &seed.chat_id,
            &seed.client_message_id,
            true,
        )
        .unwrap();
        assert!(audit::is_bound_message_dispatched(
            db.connection(),
            &seed.task_id,
            &seed.chat_id,
            &seed.client_message_id,
            &workspace
        )
        .unwrap());
        assert!(!audit::is_bound_message_dispatched(
            db.connection(),
            &seed.task_id,
            &seed.chat_id,
            &seed.client_message_id,
            &workspace_id
        )
        .unwrap());

        let mut restarted: HandoffRecord =
            serde_json::from_slice(&serde_json::to_vec(&record).unwrap()).unwrap();
        assert!(!confirm_project_handoff(
            &mut restarted,
            &consent,
            &project,
            &source,
            &context(
                "local-shell-controller",
                "ipc-shell:restart",
                "request-2",
                2,
                "confirm",
                4
            )
        )
        .unwrap());
        assert_eq!(
            transition_authenticated(
                &mut restarted,
                HandoffState::Active,
                "launch",
                &context(
                    "local-shell-controller",
                    "ipc-shell:restart",
                    "transition-request",
                    3,
                    "launch",
                    4
                )
            ),
            Err(HandoffError::InvalidTransition)
        );
        assert!(transition_authenticated(
            &mut restarted,
            HandoffState::Revoked,
            "revoke",
            &context(
                "local-shell-controller",
                "ipc-shell:restart",
                "transition-request",
                3,
                "revoke",
                5
            )
        )
        .unwrap());
        assert_eq!(restarted.state, HandoffState::Revoked);
    }

    #[test]
    fn project_prepare_and_confirmation_reject_untrusted_extra_fields() {
        let invalid = serde_json::json!({"project_id":"project-a","source_task_id":"task-1","workspace_path":"/arbitrary"});
        assert!(serde_json::from_value::<PrepareProjectHandoff>(invalid).is_err());
        let invalid = serde_json::json!({"proposal_digest":"expected","permission_mode":"full"});
        assert!(serde_json::from_value::<ConfirmProjectHandoff>(invalid).is_err());
    }

    #[test]
    fn legacy_record_has_no_authenticated_controller() {
        let value = propose(packet(), "old-ipc-request").unwrap();
        assert_eq!(
            require_principal(&value, "local-shell-controller"),
            Err(HandoffError::Unauthorized)
        );
    }

    #[test]
    fn stale_and_expired_are_safe() {
        let mut value = propose(packet(), "event").unwrap();
        assert_eq!(
            transition(&mut value, HandoffState::Accepted, "reviewer", "ack", 0, 2),
            Err(HandoffError::Stale)
        );
        assert_eq!(
            transition(
                &mut value,
                HandoffState::Accepted,
                "reviewer",
                "ack",
                1,
                101
            ),
            Err(HandoffError::Expired)
        );
        assert_eq!(value.state, HandoffState::Expired);
        assert_eq!(value.version, 2);
        assert_eq!(value.transitions.last().unwrap().actor, "core/deadline");
        assert!(!expire_if_due(&mut value, 102));
    }
}
