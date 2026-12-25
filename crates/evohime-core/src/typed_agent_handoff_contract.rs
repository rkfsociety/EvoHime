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

/// Creates an authenticated proposal without launching work. The request ID
/// is correlation metadata; the principal comes from the connection handshake.
pub(crate) fn propose_authenticated(
    packet: HandoffPacket,
    request_id: &str,
    principal: &str,
    verified_actor: &str,
    key: &str,
    expected_version: u64,
    now_ms: i64,
) -> Result<HandoffRecord, HandoffError> {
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
    principal: &str,
    key: &str,
    expected_version: u64,
) -> Result<(), HandoffError> {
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
    principal: &str,
    verified_actor: &str,
    reason: &str,
    expected_version: u64,
    key: &str,
    now_ms: i64,
) -> Result<bool, HandoffError> {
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

#[cfg(test)]
mod tests {
    use super::*;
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
            "request",
            "local-shell-controller",
            "ipc-shell:desktop",
            "create",
            0,
            1,
        )
        .unwrap();
        assert_eq!(value.transitions[0].actor, "ipc-shell:desktop");
        assert_eq!(value.provenance["source_kind"], "authenticated_local_ipc");
        assert!(check_proposal_replay(&value, &p, "local-shell-controller", "create", 0).is_ok());
        let mut changed = p.clone();
        changed.objective = "different".into();
        assert_eq!(
            check_proposal_replay(&value, &changed, "local-shell-controller", "create", 0),
            Err(HandoffError::Duplicate)
        );
        assert_eq!(
            check_proposal_replay(&value, &p, "other-controller", "create", 0),
            Err(HandoffError::Unauthorized)
        );
        assert!(transition_authenticated(
            &mut value,
            HandoffState::Accepted,
            "local-shell-controller",
            "ipc-shell:desktop",
            "ack",
            1,
            "accept",
            2
        )
        .unwrap());
        assert!(!transition_authenticated(
            &mut value,
            HandoffState::Accepted,
            "local-shell-controller",
            "ipc-shell:desktop",
            "ack",
            1,
            "accept",
            3
        )
        .unwrap());
        assert_eq!(
            transition_authenticated(
                &mut value,
                HandoffState::Active,
                "local-shell-controller",
                "ipc-shell:desktop",
                "start",
                2,
                "accept",
                3
            ),
            Err(HandoffError::Duplicate)
        );
        assert!(transition_authenticated(
            &mut value,
            HandoffState::Revoked,
            "local-shell-controller",
            "ipc-shell:restarted",
            "revoke",
            2,
            "revoke",
            4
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
            "local-shell-controller",
            "ipc-shell:restarted",
            "ack",
            1,
            "accept",
            5
        )
        .unwrap());
        assert_eq!(
            transition_authenticated(
                &mut restored,
                HandoffState::Active,
                "local-shell-controller",
                "ipc-shell:desktop",
                "start",
                3,
                "new",
                5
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
            "request",
            "local-shell-controller",
            "ipc-shell:desktop",
            "create",
            0,
            1,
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
                "local-shell-controller",
                "ipc-shell:desktop",
                "ack",
                1,
                "accept",
                2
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
                "local-shell-controller",
                "ipc-shell:restarted",
                "ack",
                1,
                "accept",
                3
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
        assert!(
            check_proposal_replay(&restored, &p, "local-shell-controller", "create", 0).is_ok()
        );
        assert_eq!(
            transition_authenticated(
                &mut restored,
                HandoffState::Active,
                "local-shell-controller",
                "ipc-shell:desktop",
                "start",
                revision,
                "start",
                102
            ),
            Err(HandoffError::Expired)
        );
        assert_eq!(restored.version, revision);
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
