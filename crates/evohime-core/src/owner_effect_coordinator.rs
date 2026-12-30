//! Durable owner-attested reservations for exact existing-file effects.
//!
//! This module owns the durable half of the effect protocol. It does not
//! start file I/O: the tool-runtime worker must own the returned permit until
//! the native operation reaches a terminal result and calls `finish`.

use crate::{EventJournal, JournalWrite};
use evohime_local_storage::{LocalDatabase, StorageError};
use evohime_tool_runtime::owner_file_effect::{
    OwnerFileEffectBinding, OwnerFileEffectPermit, OwnerFileEffectTerminal,
};
use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior};
use serde::{Deserialize, Serialize};
use std::{path::PathBuf, sync::mpsc, time::Instant};
use tokio::sync::OwnedMutexGuard;

const MAX_EFFECTS: u32 = 4096;
const OWNER_LEASE_TTL_MS: i64 = 15_000;
const GATE_WAIT_MS: u64 = 2_000;
const MAX_SAFE_INTEGER: u64 = 9_007_199_254_740_991;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct DurableBinding {
    root: PathBuf,
    path: String,
    tool: String,
    input_digest: String,
    target_digest: String,
    expected_hash: String,
    result_hash: String,
}

impl From<&OwnerFileEffectBinding> for DurableBinding {
    fn from(binding: &OwnerFileEffectBinding) -> Self {
        Self {
            root: binding.root.clone(),
            path: binding.path.clone(),
            tool: binding.tool.clone(),
            input_digest: binding.input_digest.clone(),
            target_digest: binding.target_digest.clone(),
            expected_hash: binding.expected_hash.clone(),
            result_hash: binding.result_hash.clone(),
        }
    }
}

impl DurableBinding {
    fn matches(&self, binding: &OwnerFileEffectBinding) -> bool {
        self == &Self::from(binding)
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct EffectIntent {
    core_instance_id: String,
    effect_id: String,
    tool_call_id: String,
    action_id: String,
    attempt_id: String,
    workspace_path: String,
    receipt_task_id: String,
    receipt_scope: String,
    receipt_call_hash: String,
    task_id: String,
    chat_id: String,
    connection_id: String,
    parent_revision: u64,
    route: String,
    route_id: String,
    model: String,
    route_identity: String,
    settings_digest: String,
    selection_intent_digest: String,
    project_id: String,
    project_version: i64,
    identity_digest: String,
    policy_revision: u64,
    write_revision: u64,
    owner_policy_epoch: u64,
    owner_policy_lineage: String,
    owner_policy_digest: String,
    permission_mode: String,
    permission_policy_revision: u64,
    permission_subject: String,
    binding: DurableBinding,
    expires_at_ms: i64,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct OwnerEffectLease {
    pub effect_id: String,
    pub core_instance_id: String,
    pub tool_call_id: String,
    pub action_id: String,
    pub attempt_id: String,
    pub request_digest: String,
    pub lease: String,
    pub owner_generation: String,
    pub expires_at_ms: i64,
    pub connection_id: String,
    pub parent_revision: u64,
    pub route: String,
    pub route_id: String,
    pub model: String,
    pub route_identity: String,
    pub settings_digest: String,
    pub selection_intent_digest: String,
    pub receipt_scope: String,
    pub receipt_call_hash: String,
    pub workspace_path: String,
    pub workspace_root: String,
    pub permission_mode: String,
    pub permission_policy_revision: u64,
    pub permission_subject: String,
    pub task_id: String,
    pub chat_id: String,
    pub project_id: String,
    pub project_version: i64,
    pub identity_digest: String,
    pub tool: String,
    pub path: String,
    pub input_digest: String,
    pub target_digest: String,
    pub expected_hash: String,
    pub result_hash: String,
    pub policy_revision: u64,
    pub write_revision: u64,
    pub owner_policy_epoch: u64,
    pub owner_policy_lineage: String,
    pub owner_policy_digest: String,
}

#[derive(Debug)]
struct StoredEffect {
    intent: EffectIntent,
    request_digest: String,
    state: String,
    owner_generation: Option<String>,
    lease: Option<String>,
    lease_expires_at_ms: Option<i64>,
    terminal_json: Option<String>,
}

fn storage<T>(result: rusqlite::Result<T>) -> Result<T, &'static str> {
    result.map_err(|_| "storage_failed")
}

fn safe_revision(value: u64) -> bool {
    value > 0 && value <= MAX_SAFE_INTEGER
}

fn valid_digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn valid_effect_id(value: &str) -> bool {
    uuid::Uuid::parse_str(value).is_ok_and(|id| {
        id.get_version_num() == 4
            && id.get_variant() == uuid::Variant::RFC4122
            && id.to_string() == value
    })
}

fn valid_uuid(value: &str) -> bool {
    uuid::Uuid::parse_str(value)
        .is_ok_and(|id| id.get_variant() == uuid::Variant::RFC4122 && id.to_string() == value)
}

fn live_revision(expected: u64, current: u64, expires_at_ms: i64, now_ms: i64) -> bool {
    safe_revision(expected) && current == expected && now_ms >= 0 && expires_at_ms > now_ms
}

fn same_request(stored_digest: &str, request_digest: &str) -> bool {
    valid_digest(stored_digest) && stored_digest == request_digest && valid_digest(request_digest)
}

fn generation_matches(
    stored: Option<&str>,
    current: &str,
    lease: Option<&str>,
    offered: &str,
) -> bool {
    stored == Some(current) && lease == Some(offered) && !current.is_empty() && !offered.is_empty()
}

fn inspect_instance_allowed(stored_core: &str, current_core: &str, state: &str) -> bool {
    stored_core == current_core || matches!(state, "terminal" | "unknown" | "rejected")
}

fn intent_digest(intent: &EffectIntent) -> Result<String, &'static str> {
    // Expiry is lease metadata and may be shortened on retry. The operation
    // digest pins every authority and effect parameter, excluding only expiry.
    let mut request = intent.clone();
    request.expires_at_ms = 0;
    let encoded = serde_json::to_vec(&request).map_err(|_| "serialization_failed")?;
    Ok(crate::sha256_hex(&encoded))
}

fn schema(db: &Connection) -> Result<(), &'static str> {
    storage(db.execute_batch(
        "CREATE TABLE IF NOT EXISTS local_assistant_owner_effects (
            effect_id TEXT PRIMARY KEY,
            task_id TEXT NOT NULL,
            tool_call_id TEXT NOT NULL,
            action_id TEXT NOT NULL,
            attempt_id TEXT NOT NULL,
            request_digest TEXT NOT NULL CHECK(length(request_digest)=64),
            intent_json TEXT NOT NULL,
            connection_id TEXT NOT NULL,
            parent_revision INTEGER NOT NULL CHECK(parent_revision>0),
            project_id TEXT NOT NULL,
            grant_revision INTEGER NOT NULL CHECK(grant_revision>0),
            owner_generation TEXT,
            owner_lease TEXT,
            expires_at_ms INTEGER NOT NULL CHECK(expires_at_ms>0),
            lease_expires_at_ms INTEGER,
            state TEXT NOT NULL CHECK(state IN ('pending','leased','owner_attested','in_flight','terminal','unknown','rejected')),
            terminal_json TEXT,
            created_at_ms INTEGER NOT NULL,
            updated_at_ms INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS local_assistant_owner_effects_pending
          ON local_assistant_owner_effects(state,created_at_ms,effect_id);
        CREATE INDEX IF NOT EXISTS local_assistant_owner_effects_connection
          ON local_assistant_owner_effects(connection_id,effect_id);
        CREATE UNIQUE INDEX IF NOT EXISTS local_assistant_owner_effects_call
          ON local_assistant_owner_effects(task_id,tool_call_id);",
    ))
}

fn sweep_expired(db: &Connection, now_ms: i64) -> Result<(), &'static str> {
    storage(db.execute(
        "UPDATE local_assistant_owner_effects SET state='rejected',
           terminal_json='{\"state\":\"rejected\",\"code\":\"expired_before_effect\"}',updated_at_ms=?1
         WHERE state IN ('pending','leased','owner_attested')
           AND (expires_at_ms<=?1 OR (state IN ('leased','owner_attested') AND lease_expires_at_ms<=?1))",
        [now_ms],
    ))?;
    Ok(())
}

fn has_unresolved_effect(db: &Connection) -> Result<bool, &'static str> {
    let count: i64 = storage(db.query_row(
        "SELECT COUNT(*) FROM local_assistant_owner_effects WHERE state IN ('in_flight','unknown')",
        [],
        |row| row.get(0),
    ))?;
    Ok(count > 0)
}

fn ensure_effect_lane_clear(db: &Connection) -> Result<(), &'static str> {
    if has_unresolved_effect(db)? {
        Err("effect_reconciliation_required")
    } else {
        Ok(())
    }
}

// Exact order of the stored columns selected by load.
type StoredEffectRow = (
    String,
    String,
    String,
    Option<String>,
    Option<String>,
    Option<i64>,
    Option<String>,
    String,
    String,
    String,
    String,
    String,
    i64,
    String,
    i64,
    i64,
);

fn load(db: &Connection, effect_id: &str) -> Result<Option<StoredEffect>, &'static str> {
    let row: Option<StoredEffectRow> =
        storage(db.query_row(
            "SELECT request_digest,intent_json,state,owner_generation,owner_lease,lease_expires_at_ms,terminal_json,
                    task_id,tool_call_id,action_id,attempt_id,connection_id,parent_revision,project_id,grant_revision,expires_at_ms
             FROM local_assistant_owner_effects WHERE effect_id=?1",
            [effect_id],
            |row| Ok((
                row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?, row.get(5)?, row.get(6)?,
                row.get(7)?, row.get(8)?, row.get(9)?, row.get(10)?, row.get(11)?, row.get(12)?,
                row.get(13)?, row.get(14)?, row.get(15)?,
            )),
        ).optional())?;
    row.map(
        |(
            request_digest,
            raw,
            state,
            owner_generation,
            lease,
            lease_expires_at_ms,
            terminal_json,
            task_id,
            tool_call_id,
            action_id,
            attempt_id,
            connection_id,
            parent_revision,
            project_id,
            grant_revision,
            expires_at_ms,
        )| {
            let intent: EffectIntent = serde_json::from_str(&raw).map_err(|_| "storage_failed")?;
            if intent.effect_id != effect_id
                || intent.task_id != task_id
                || intent.tool_call_id != tool_call_id
                || intent.action_id != action_id
                || intent.attempt_id != attempt_id
                || intent.connection_id != connection_id
                || i64::try_from(intent.parent_revision).ok() != Some(parent_revision)
                || intent.project_id != project_id
                || i64::try_from(intent.parent_revision).ok() != Some(grant_revision)
                || intent.expires_at_ms != expires_at_ms
                || !same_request(&intent_digest(&intent)?, &request_digest)
            {
                return Err("request_digest_mismatch");
            }
            Ok(StoredEffect {
                intent,
                request_digest,
                state,
                owner_generation,
                lease,
                lease_expires_at_ms,
                terminal_json,
            })
        },
    )
    .transpose()
}

use serde_json::{json, Value};

fn view(effect: &StoredEffect) -> Value {
    let fields = [
        ("schema_version", json!(1)),
        ("effect_id", json!(effect.intent.effect_id)),
        ("core_instance_id", json!(effect.intent.core_instance_id)),
        ("tool_call_id", json!(effect.intent.tool_call_id)),
        ("action_id", json!(effect.intent.action_id)),
        ("attempt_id", json!(effect.intent.attempt_id)),
        ("route", json!(effect.intent.route)),
        ("route_id", json!(effect.intent.route_id)),
        ("model", json!(effect.intent.model)),
        ("route_identity", json!(effect.intent.route_identity)),
        ("settings_digest", json!(effect.intent.settings_digest)),
        (
            "selection_intent_digest",
            json!(effect.intent.selection_intent_digest),
        ),
        ("receipt_scope", json!(effect.intent.receipt_scope)),
        ("receipt_call_hash", json!(effect.intent.receipt_call_hash)),
        ("workspace_path", json!(effect.intent.workspace_path)),
        ("workspace_root", json!(effect.intent.binding.root)),
        ("permission_mode", json!(effect.intent.permission_mode)),
        (
            "permission_policy_revision",
            json!(effect.intent.permission_policy_revision),
        ),
        (
            "permission_subject",
            json!(effect.intent.permission_subject),
        ),
        ("request_digest", json!(effect.request_digest)),
        ("state", json!(effect.state)),
        ("connection_id", json!(effect.intent.connection_id)),
        ("parent_revision", json!(effect.intent.parent_revision)),
        ("task_id", json!(effect.intent.task_id)),
        ("chat_id", json!(effect.intent.chat_id)),
        ("project_id", json!(effect.intent.project_id)),
        ("project_version", json!(effect.intent.project_version)),
        ("identity_digest", json!(effect.intent.identity_digest)),
        ("tool", json!(effect.intent.binding.tool)),
        ("path", json!(effect.intent.binding.path)),
        ("input_digest", json!(effect.intent.binding.input_digest)),
        ("target_digest", json!(effect.intent.binding.target_digest)),
        ("expected_hash", json!(effect.intent.binding.expected_hash)),
        ("result_hash", json!(effect.intent.binding.result_hash)),
        ("policy_revision", json!(effect.intent.policy_revision)),
        ("write_revision", json!(effect.intent.write_revision)),
        (
            "owner_policy_epoch",
            json!(effect.intent.owner_policy_epoch),
        ),
        (
            "owner_policy_lineage",
            json!(effect.intent.owner_policy_lineage),
        ),
        (
            "owner_policy_digest",
            json!(effect.intent.owner_policy_digest),
        ),
        ("owner_generation", json!(effect.owner_generation)),
        ("lease", json!(effect.lease)),
        ("lease_expires_at_ms", json!(effect.lease_expires_at_ms)),
        ("expires_at_ms", json!(effect.intent.expires_at_ms)),
        (
            "terminal",
            json!(effect
                .terminal_json
                .as_deref()
                .and_then(|raw| serde_json::from_str::<Value>(raw).ok())),
        ),
    ];
    Value::Object(
        fields
            .into_iter()
            .map(|(key, value)| (key.to_owned(), value))
            .collect(),
    )
}

fn shell_owner(client: &crate::ipc_bridge::AuthenticatedIpcClient) -> Result<(), &'static str> {
    if client.client_role != "shell"
        || !client.owner_shell_verified
        || client.is_hive_daemon()
        || client.connection_generation.is_empty()
        || client.connection_generation.len() > 256
    {
        return Err("permission_denied");
    }
    Ok(())
}

fn root_for_task(
    db: &LocalDatabase,
    task_id: &str,
    chat_id: &str,
) -> Result<(evohime_local_storage::ProjectRecord, String), &'static str> {
    let project_id: String = storage(db.connection().query_row(
        "SELECT project_id FROM local_assistant_chat_requests WHERE task_id=?1 AND chat_id=?2 AND state='admitted'",
        params![task_id,chat_id], |row| row.get(0),
    ))?;
    let record = db
        .get_project(&project_id)
        .map_err(|_| "storage_failed")?
        .ok_or("project_not_available")?;
    let root =
        std::fs::canonicalize(&record.workspace_path).map_err(|_| "project_not_available")?;
    Ok((record, root.to_string_lossy().into_owned()))
}

fn same_path(left: &std::path::Path, right: &std::path::Path) -> bool {
    let (Some(left), Some(right)) = (normalized_path(left), normalized_path(right)) else {
        return false;
    };
    left == right
}

fn project_policy_allows(
    context: &evohime_tool_runtime::ToolContext,
    binding: &OwnerFileEffectBinding,
    input: &Value,
) -> bool {
    std::fs::canonicalize(&context.workspace_root)
        .ok()
        .is_some_and(|root| same_path(&root, &binding.root))
        && evohime_tool_runtime::local_assistant_scoped_write_project_policy_allows(
            context,
            &binding.tool,
            input,
        )
}

fn normalized_path(path: &std::path::Path) -> Option<String> {
    let value = path.to_str()?;
    #[cfg(windows)]
    {
        Some(
            value
                .strip_prefix(r"\\?\")
                .unwrap_or(value)
                .trim_end_matches(['\\', '/'])
                .to_ascii_lowercase(),
        )
    }
    #[cfg(not(windows))]
    {
        Some(value.trim_end_matches('/').to_owned())
    }
}

fn terminal_json(terminal: &OwnerFileEffectTerminal) -> (&'static str, Value) {
    match terminal {
        OwnerFileEffectTerminal::Rejected { code } => {
            ("terminal", json!({"state":"rejected","code":code}))
        }
        OwnerFileEffectTerminal::Committed { new_hash, bytes } => (
            "terminal",
            json!({"state":"committed","new_hash":new_hash,"bytes":bytes}),
        ),
        OwnerFileEffectTerminal::Unknown { code } => {
            ("unknown", json!({"state":"unknown","code":code}))
        }
    }
}

fn live_owner_authority(db: &LocalDatabase, intent: &EffectIntent, now_ms: i64) -> bool {
    let Ok((project, canonical_root)) = root_for_task(db, &intent.task_id, &intent.chat_id) else {
        return false;
    };
    if project.workspace_path != intent.workspace_path
        || !same_path(&intent.binding.root, std::path::Path::new(&canonical_root))
    {
        return false;
    }
    let Ok(identity) = crate::typed_agent_handoff_contract::resolve_project_identity(&project)
    else {
        return false;
    };
    if identity.project_id != intent.project_id
        || identity.project_version != intent.project_version
        || identity.identity_digest != intent.identity_digest
    {
        return false;
    }
    let receipt_live: bool = db
        .connection()
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM receipt_actions WHERE action_id=?1 AND task_id=?2
          AND tool_name=?3 AND normalized_scope=?4 AND tool_args_hash=?5
          AND state='prepared' AND dispatch_state IN ('not_started','started'))",
            params![
                intent.action_id,
                intent.receipt_task_id,
                intent.binding.tool,
                intent.receipt_scope,
                intent.receipt_call_hash
            ],
            |row| row.get(0),
        )
        .unwrap_or(false);
    if !receipt_live {
        return false;
    }
    let Some(authority) = crate::local_assistant_selected_seed::admitted_authority(
        db,
        &intent.task_id,
        &intent.chat_id,
        &intent.workspace_path,
    ) else {
        return false;
    };
    let Some(receipt) = authority.owner_write_policy.as_ref() else {
        return false;
    };
    authority.permission_mode == crate::local_assistant_selected_seed::PermissionSelection::Full
        && authority.route.connection_id == intent.connection_id
        && authority.route.grant_revision == intent.parent_revision
        && authority.route.origin_task_id == intent.task_id
        && authority.route.route == intent.route
        && authority.route_id == intent.route_id
        && authority.route.model == intent.model
        && authority.route.route_identity == intent.route_identity
        && authority.settings_digest == intent.settings_digest
        && authority.intent_digest == intent.selection_intent_digest
        && receipt.project_id == intent.project_id
        && receipt.project_version == intent.project_version
        && receipt.identity_digest == intent.identity_digest
        && receipt.policy_revision == intent.policy_revision
        && receipt.write_revision == intent.write_revision
        && receipt.owner_policy_epoch == intent.owner_policy_epoch
        && receipt.owner_policy_lineage == intent.owner_policy_lineage
        && receipt.owner_policy_digest == intent.owner_policy_digest
        && crate::local_assistant_selected_write_policy_receipt_matches(
            db,
            &intent.connection_id,
            intent.parent_revision,
            receipt,
            now_ms,
        )
}

fn validate_binding(binding: &OwnerFileEffectBinding) -> Result<(), &'static str> {
    if !matches!(binding.tool.as_str(), "write" | "edit")
        || binding.path.is_empty()
        || binding.path.len() > 1024
        || binding.path.starts_with('/')
        || binding.path.contains(['\\', ':', '\0'])
        || binding.path.split('/').any(|part| {
            part.is_empty()
                || matches!(part, "." | "..")
                || matches!(
                    part.to_ascii_lowercase().as_str(),
                    "workspace" | "uploads" | "outputs" | "scratch"
                )
                || part
                    .trim_end_matches([' ', '.'])
                    .eq_ignore_ascii_case(".git")
                || part
                    .trim_end_matches([' ', '.'])
                    .eq_ignore_ascii_case(".evohime")
        })
        || !valid_digest(&binding.input_digest)
        || !valid_digest(&binding.target_digest)
        || !valid_digest(&binding.expected_hash)
        || !valid_digest(&binding.result_hash)
    {
        return Err("invalid_request");
    }
    Ok(())
}

/// Bind the permission engine's canonical subject to the actual worker target,
/// not just to an earlier path resolution. Both the relative receipt scope and
/// the exact normalized drive path are fixed by the native binding.
fn permission_subject_matches(
    binding: &OwnerFileEffectBinding,
    receipt_scope: &str,
    canonical_subject: &str,
) -> bool {
    if receipt_scope != binding.path {
        return false;
    }
    let target = binding.root.join(&binding.path);
    let Some(target) = target.to_str() else {
        return false;
    };
    let target = target.replace('\\', "/");
    let target = target.strip_prefix("//?/").unwrap_or(&target);
    // Exact spelling is intentional: case-sensitive NTFS directories must not
    // collapse distinct files into one policy grant. Ambiguity fails closed.
    target == canonical_subject
}

/// Both hard-policy subjects must be allowed by the same owned read lease.
pub(crate) fn permission_pin_matches(
    pin: &evohime_permissions::PinnedPermissionPolicy,
    binding: &OwnerFileEffectBinding,
    receipt_scope: &str,
) -> bool {
    pin.valid()
        && !pin.hard_denied()
        && !pin.hard_denied_for_subject(receipt_scope)
        && !pin.hard_denied_for_subject(&binding.path)
        && permission_subject_matches(binding, receipt_scope, pin.subject())
}

/// Persists one immutable pending effect. Repeating an effect UUID with the
/// same digest returns its existing state; a different digest is a conflict.
// The independent receipt, route, policy and effect identities are explicit at this boundary.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn prepare(
    journal: &EventJournal,
    effect_id: &str,
    task_id: &str,
    chat_id: &str,
    tool_call_id: &str,
    action_id: &str,
    attempt_id: &str,
    receipt_task_id: &str,
    receipt_scope: &str,
    permission_policy_revision: u64,
    permission_subject: &str,
    input: &Value,
    binding: &OwnerFileEffectBinding,
) -> Result<Value, &'static str> {
    let core_instance_id = journal.owner_effect_core_instance_id.as_str();
    if !valid_effect_id(effect_id)
        || !valid_uuid(action_id)
        || !valid_effect_id(attempt_id)
        || tool_call_id.is_empty()
        || tool_call_id.len() > 128
        || receipt_task_id.is_empty()
        || receipt_task_id.len() > 128
    {
        return Err("invalid_request");
    }
    validate_binding(binding)?;
    if !safe_revision(permission_policy_revision)
        || permission_subject.is_empty()
        || permission_subject.len() > 4096
        || permission_subject.chars().any(char::is_control)
        || !permission_subject_matches(binding, receipt_scope, permission_subject)
    {
        return Err("permission_policy_stale");
    }
    let db = tokio::time::timeout(
        std::time::Duration::from_millis(GATE_WAIT_MS),
        journal.database().lock(),
    )
    .await
    .map_err(|_| "effect_busy")?;
    schema(db.connection())?;
    if has_unresolved_effect(db.connection())? {
        return Err("effect_reconciliation_required");
    }
    let now_ms = crate::task_memory::now_millis() as i64;
    sweep_expired(db.connection(), now_ms)?;
    let (record, canonical_root) = root_for_task(&db, task_id, chat_id)?;
    if !same_path(&binding.root, std::path::Path::new(&canonical_root)) {
        return Err("project_or_grant_changed");
    }
    let identity = crate::typed_agent_handoff_contract::resolve_project_identity(&record)
        .map_err(|_| "project_not_available")?;
    let receipt_call_hash =
        evohime_receipts::runtime::canonical_call_hash(&binding.tool, receipt_scope, input)
            .map_err(|_| "invalid_request")?;
    let receipt: Option<(String,String,String,String,String)> = storage(db.connection().query_row(
        "SELECT task_id,tool_name,state,dispatch_state,tool_args_hash FROM receipt_actions WHERE action_id=?1",
        [action_id], |row| Ok((row.get(0)?,row.get(1)?,row.get(2)?,row.get(3)?,row.get(4)?)),
    ).optional())?;
    let Some((stored_task, stored_tool, state, dispatch_state, stored_call_hash)) = receipt else {
        return Err("owner_effect_receipt_missing");
    };
    if stored_task != receipt_task_id
        || stored_tool != binding.tool
        || state != "prepared"
        || dispatch_state == "returned"
        || stored_call_hash != receipt_call_hash
    {
        return Err("owner_effect_receipt_mismatch");
    }
    let authority = crate::local_assistant_selected_seed::admitted_authority(
        &db,
        task_id,
        chat_id,
        &record.workspace_path,
    )
    .ok_or("task_request_not_available")?;
    let receipt = authority
        .owner_write_policy
        .as_ref()
        .ok_or("source_write_policy_stale")?;
    if authority.permission_mode != crate::local_assistant_selected_seed::PermissionSelection::Full
        || authority.route.model.is_empty()
        || identity.project_id != receipt.project_id
        || identity.project_version != receipt.project_version
        || identity.identity_digest != receipt.identity_digest
        || !live_owner_authority(
            &db,
            &EffectIntent {
                core_instance_id: core_instance_id.to_owned(),
                effect_id: effect_id.to_owned(),
                tool_call_id: tool_call_id.to_owned(),
                action_id: action_id.to_owned(),
                attempt_id: attempt_id.to_owned(),
                workspace_path: record.workspace_path.clone(),
                receipt_task_id: receipt_task_id.to_owned(),
                receipt_scope: receipt_scope.to_owned(),
                receipt_call_hash: receipt_call_hash.clone(),
                task_id: task_id.to_owned(),
                chat_id: chat_id.to_owned(),
                connection_id: authority.route.connection_id.clone(),
                parent_revision: authority.route.grant_revision,
                route: authority.route.route.clone(),
                route_id: authority.route_id.clone(),
                model: authority.route.model.clone(),
                route_identity: authority.route.route_identity.clone(),
                settings_digest: authority.settings_digest.clone(),
                selection_intent_digest: authority.intent_digest.clone(),
                project_id: receipt.project_id.clone(),
                project_version: receipt.project_version,
                identity_digest: receipt.identity_digest.clone(),
                policy_revision: receipt.policy_revision,
                write_revision: receipt.write_revision,
                owner_policy_epoch: receipt.owner_policy_epoch,
                owner_policy_lineage: receipt.owner_policy_lineage.clone(),
                owner_policy_digest: receipt.owner_policy_digest.clone(),
                permission_mode: "full".into(),
                binding: DurableBinding::from(binding),
                expires_at_ms: now_ms.saturating_add(OWNER_LEASE_TTL_MS),
                permission_policy_revision,
                permission_subject: permission_subject.to_owned(),
            },
            now_ms,
        )
    {
        return Err("source_write_policy_stale");
    }
    let grant_expiry: i64 = db
        .connection()
        .query_row(
            "SELECT expires_at_ms FROM local_assistant_project_write_grants
         WHERE connection_id=?1 AND project_id=?2 AND enabled=1 AND revision=?3",
            params![
                authority.route.connection_id,
                receipt.project_id,
                receipt.write_revision
            ],
            |row| row.get(0),
        )
        .optional()
        .map_err(|_| "storage_failed")?
        .ok_or("source_write_policy_stale")?;
    let expires_at_ms = now_ms.saturating_add(OWNER_LEASE_TTL_MS).min(grant_expiry);
    if expires_at_ms <= now_ms {
        return Err("source_write_policy_stale");
    }
    let intent = EffectIntent {
        core_instance_id: core_instance_id.to_owned(),
        effect_id: effect_id.to_owned(),
        tool_call_id: tool_call_id.to_owned(),
        action_id: action_id.to_owned(),
        attempt_id: attempt_id.to_owned(),
        workspace_path: record.workspace_path,
        receipt_task_id: receipt_task_id.to_owned(),
        receipt_scope: receipt_scope.to_owned(),
        receipt_call_hash,
        task_id: task_id.to_owned(),
        chat_id: chat_id.to_owned(),
        connection_id: authority.route.connection_id,
        parent_revision: authority.route.grant_revision,
        route: authority.route.route,
        route_id: authority.route_id,
        model: authority.route.model,
        route_identity: authority.route.route_identity,
        settings_digest: authority.settings_digest,
        selection_intent_digest: authority.intent_digest,
        project_id: receipt.project_id.clone(),
        project_version: receipt.project_version,
        identity_digest: receipt.identity_digest.clone(),
        policy_revision: receipt.policy_revision,
        write_revision: receipt.write_revision,
        owner_policy_epoch: receipt.owner_policy_epoch,
        owner_policy_lineage: receipt.owner_policy_lineage.clone(),
        owner_policy_digest: receipt.owner_policy_digest.clone(),
        permission_mode: "full".into(),
        permission_policy_revision,
        permission_subject: permission_subject.to_owned(),
        binding: DurableBinding::from(binding),
        expires_at_ms,
    };
    let digest = intent_digest(&intent)?;
    if let Some(existing) = load(db.connection(), effect_id)? {
        if !same_request(&existing.request_digest, &digest) {
            return Err("operation_conflict");
        }
        return Ok(view(&existing));
    }
    let count: u32 = storage(db.connection().query_row(
        "SELECT COUNT(*) FROM local_assistant_owner_effects WHERE state IN ('pending','leased','owner_attested','in_flight')",
        [], |row| row.get(0),
    ))?;
    if count >= MAX_EFFECTS {
        return Err("capacity_exceeded");
    }
    let raw = serde_json::to_string(&intent).map_err(|_| "serialization_failed")?;
    let tx = Transaction::new_unchecked(db.connection(), TransactionBehavior::Immediate)
        .map_err(|_| "storage_failed")?;
    storage(tx.execute(
        "INSERT INTO local_assistant_owner_effects(
            effect_id,task_id,tool_call_id,action_id,attempt_id,request_digest,intent_json,connection_id,parent_revision,project_id,grant_revision,
            expires_at_ms,state,created_at_ms,updated_at_ms)
         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?9,?11,'pending',?12,?12)",
        params![effect_id,task_id,tool_call_id,action_id,attempt_id,digest,raw,intent.connection_id,intent.parent_revision,intent.project_id,expires_at_ms,now_ms],
    ))?;
    storage(tx.commit())?;
    Ok(view(
        &load(db.connection(), effect_id)?.ok_or("storage_failed")?,
    ))
}

/// Exact already-admitted owner authority; connection/revision alone can identify
/// multiple active chats. Never lease another task's effect to this poll.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct OwnerEffectPollTarget {
    parent_revision: u64,
    task_id: String,
    chat_id: String,
    project_id: String,
    project_version: i64,
    identity_digest: String,
    settings_digest: String,
}

impl OwnerEffectPollTarget {
    fn valid(&self) -> bool {
        safe_revision(self.parent_revision)
            && crate::local_assistant_selected_seed::matches_chat(&self.task_id, &self.chat_id)
            && self
                .project_id
                .strip_prefix("shell-project-")
                .is_some_and(valid_digest)
            && self.project_version > 0
            && self.project_version as u64 <= MAX_SAFE_INTEGER
            && valid_digest(&self.identity_digest)
            && valid_digest(&self.settings_digest)
    }

    fn matches(&self, intent: &EffectIntent) -> bool {
        self.parent_revision == intent.parent_revision
            && self.task_id == intent.task_id
            && self.chat_id == intent.chat_id
            && self.project_id == intent.project_id
            && self.project_version == intent.project_version
            && self.identity_digest == intent.identity_digest
            && self.settings_digest == intent.settings_digest
    }
}

fn pending_effect_for(
    db: &Connection,
    connection_id: &str,
    target: &OwnerEffectPollTarget,
    core_instance_id: &str,
    now_ms: i64,
) -> Result<Option<String>, &'static str> {
    storage(
        db.query_row(
            "SELECT effect_id FROM local_assistant_owner_effects
         WHERE connection_id=?1 AND parent_revision=?2 AND state='pending' AND expires_at_ms>?3
           AND json_extract(intent_json,'$.core_instance_id')=?4
           AND task_id=?5 AND json_extract(intent_json,'$.chat_id')=?6
           AND project_id=?7 AND json_extract(intent_json,'$.project_version')=?8
           AND json_extract(intent_json,'$.identity_digest')=?9
           AND json_extract(intent_json,'$.settings_digest')=?10
         ORDER BY created_at_ms,effect_id LIMIT 1",
            params![
                connection_id,
                target.parent_revision,
                now_ms,
                core_instance_id,
                target.task_id,
                target.chat_id,
                target.project_id,
                target.project_version,
                target.identity_digest,
                target.settings_digest
            ],
            |row| row.get(0),
        )
        .optional(),
    )
}

/// Owner-only poll leases the exact pending intent to this authenticated socket.
pub(crate) fn poll(
    journal: &EventJournal,
    db: &LocalDatabase,
    client: &crate::ipc_bridge::AuthenticatedIpcClient,
    connection_id: &str,
    target: &OwnerEffectPollTarget,
    now_ms: i64,
) -> Result<Value, &'static str> {
    shell_owner(client)?;
    let parent_revision = target.parent_revision;
    if now_ms < 0 || !target.valid() || !journal.owner_shell_is_live(&client.connection_generation)
    {
        return Err("invalid_request");
    }
    schema(db.connection())?;
    ensure_effect_lane_clear(db.connection())?;
    let grant =
        crate::ipc_bridge::ipc_bridge_ambient_workflow::local_assistant_effect_active_connection(
            db.connection(),
            connection_id,
            now_ms,
        )?;
    if grant.revision != parent_revision {
        return Err("grant_not_active");
    }
    crate::ipc_bridge::ipc_bridge_ambient_workflow::local_assistant_effect_require_full_mode(
        db.connection(),
        &grant,
    )?;
    let tx = Transaction::new_unchecked(db.connection(), TransactionBehavior::Immediate)
        .map_err(|_| "storage_failed")?;
    sweep_expired(&tx, now_ms)?;
    storage(tx.execute(
        "UPDATE local_assistant_owner_effects SET state='rejected',terminal_json='{\"state\":\"rejected\",\"code\":\"expired_before_owner_lease\"}',updated_at_ms=?1
         WHERE connection_id=?2 AND state='pending' AND expires_at_ms<=?1",
        params![now_ms,connection_id],
    ))?;
    let effect_id = pending_effect_for(
        &tx,
        connection_id,
        target,
        &journal.owner_effect_core_instance_id,
        now_ms,
    )?;
    let Some(effect_id) = effect_id else {
        storage(tx.commit())?;
        return Ok(json!({"schema_version":1,"request":null}));
    };
    let effect = load(&tx, &effect_id)?.ok_or("storage_failed")?;
    if effect.intent.connection_id != connection_id || !target.matches(&effect.intent) {
        return Err("reservation_stale");
    }
    if !live_revision(parent_revision, grant.revision, grant.expires_at_ms, now_ms) {
        return Err("grant_not_active");
    }
    let lease = uuid::Uuid::new_v4().to_string();
    let lease_expires = effect
        .intent
        .expires_at_ms
        .min(now_ms.saturating_add(OWNER_LEASE_TTL_MS));
    if lease_expires <= now_ms {
        return Err("reservation_stale");
    }
    if storage(tx.execute(
        "UPDATE local_assistant_owner_effects SET state='leased',owner_generation=?2,owner_lease=?3,
             lease_expires_at_ms=?4,updated_at_ms=?5 WHERE effect_id=?1 AND state='pending'",
        params![effect_id,client.connection_generation,lease,lease_expires,now_ms],
    ))? != 1 {
        return Err("reservation_stale");
    }
    storage(tx.commit())?;
    let effect = load(db.connection(), &effect_id)?.ok_or("storage_failed")?;
    let lease = lease_from(
        &effect,
        &lease,
        &client.connection_generation,
        lease_expires,
    )?;
    Ok(json!({"schema_version":1,"request":lease}))
}

fn lease_from(
    effect: &StoredEffect,
    lease: &str,
    generation: &str,
    expires: i64,
) -> Result<OwnerEffectLease, &'static str> {
    Ok(OwnerEffectLease {
        effect_id: effect.intent.effect_id.clone(),
        request_digest: effect.request_digest.clone(),
        core_instance_id: effect.intent.core_instance_id.clone(),
        tool_call_id: effect.intent.tool_call_id.clone(),
        action_id: effect.intent.action_id.clone(),
        attempt_id: effect.intent.attempt_id.clone(),
        route: effect.intent.route.clone(),
        route_id: effect.intent.route_id.clone(),
        model: effect.intent.model.clone(),
        route_identity: effect.intent.route_identity.clone(),
        settings_digest: effect.intent.settings_digest.clone(),
        selection_intent_digest: effect.intent.selection_intent_digest.clone(),
        receipt_scope: effect.intent.receipt_scope.clone(),
        receipt_call_hash: effect.intent.receipt_call_hash.clone(),
        workspace_path: effect.intent.workspace_path.clone(),
        workspace_root: effect.intent.binding.root.to_string_lossy().into_owned(),
        permission_mode: effect.intent.permission_mode.clone(),
        permission_policy_revision: effect.intent.permission_policy_revision,
        permission_subject: effect.intent.permission_subject.clone(),
        connection_id: effect.intent.connection_id.clone(),
        parent_revision: effect.intent.parent_revision,
        lease: lease.to_owned(),
        owner_generation: generation.to_owned(),
        expires_at_ms: expires,
        task_id: effect.intent.task_id.clone(),
        chat_id: effect.intent.chat_id.clone(),
        project_id: effect.intent.project_id.clone(),
        project_version: effect.intent.project_version,
        identity_digest: effect.intent.identity_digest.clone(),
        tool: effect.intent.binding.tool.clone(),
        path: effect.intent.binding.path.clone(),
        input_digest: effect.intent.binding.input_digest.clone(),
        target_digest: effect.intent.binding.target_digest.clone(),
        expected_hash: effect.intent.binding.expected_hash.clone(),
        result_hash: effect.intent.binding.result_hash.clone(),
        policy_revision: effect.intent.policy_revision,
        write_revision: effect.intent.write_revision,
        owner_policy_epoch: effect.intent.owner_policy_epoch,
        owner_policy_lineage: effect.intent.owner_policy_lineage.clone(),
        owner_policy_digest: effect.intent.owner_policy_digest.clone(),
    })
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct OwnerEffectAck {
    pub effect_id: String,
    pub request_digest: String,
    pub lease: String,
    pub receipt: crate::local_assistant_selected_seed::OwnerWritePolicyReceipt,
}

/// Binds a live owner receipt to one exact leased operation and socket generation.
pub(crate) fn acknowledge(
    journal: &EventJournal,
    db: &LocalDatabase,
    client: &crate::ipc_bridge::AuthenticatedIpcClient,
    connection_id: &str,
    parent_revision: u64,
    input: OwnerEffectAck,
    now_ms: i64,
) -> Result<Value, &'static str> {
    shell_owner(client)?;
    if now_ms < 0
        || !valid_effect_id(&input.effect_id)
        || !valid_digest(&input.request_digest)
        || input.lease.is_empty()
        || input.lease.len() > 128
        || !journal.owner_shell_is_live(&client.connection_generation)
    {
        return Err("invalid_request");
    }
    schema(db.connection())?;
    ensure_effect_lane_clear(db.connection())?;
    let effect = load(db.connection(), &input.effect_id)?.ok_or("task_request_not_available")?;
    if effect.intent.connection_id != connection_id
        || effect.intent.parent_revision != parent_revision
        || !same_request(&effect.request_digest, &input.request_digest)
        || effect.state != "leased"
        || !generation_matches(
            effect.owner_generation.as_deref(),
            &client.connection_generation,
            effect.lease.as_deref(),
            &input.lease,
        )
        || effect
            .lease_expires_at_ms
            .is_none_or(|expiry| expiry <= now_ms)
        || effect.intent.expires_at_ms <= now_ms
    {
        return Err("reservation_stale");
    }
    if input.receipt.project_id != effect.intent.project_id
        || input.receipt.project_version != effect.intent.project_version
        || input.receipt.identity_digest != effect.intent.identity_digest
        || input.receipt.owner_policy_epoch != effect.intent.owner_policy_epoch
        || input.receipt.owner_policy_lineage != effect.intent.owner_policy_lineage
        || input.receipt.owner_policy_digest != effect.intent.owner_policy_digest
        || input.receipt.policy_revision != effect.intent.policy_revision
        || input.receipt.write_revision != effect.intent.write_revision
        || input.receipt.permission_mode
            != crate::local_assistant_selected_seed::PermissionSelection::Full
        || !crate::local_assistant_selected_write_policy_receipt_matches(
            db,
            connection_id,
            parent_revision,
            &input.receipt,
            now_ms,
        )
    {
        return Err("source_write_policy_stale");
    }
    let tx = Transaction::new_unchecked(db.connection(), TransactionBehavior::Immediate)
        .map_err(|_| "storage_failed")?;
    if effect.intent.core_instance_id != journal.owner_effect_core_instance_id {
        return Err("reservation_stale");
    }
    if storage(tx.execute(
        "UPDATE local_assistant_owner_effects SET state='owner_attested',updated_at_ms=?5
         WHERE effect_id=?1 AND request_digest=?2 AND state='leased' AND owner_generation=?3 AND owner_lease=?4 AND lease_expires_at_ms>?5",
        params![input.effect_id,input.request_digest,client.connection_generation,input.lease,now_ms],
    ))? != 1 {
        return Err("reservation_stale");
    }
    storage(tx.commit())?;
    Ok(view(
        &load(db.connection(), &input.effect_id)?.ok_or("storage_failed")?,
    ))
}

/// One-shot Core consume. The gate is acquired only after owner attestation,
/// and no SQLite guard is retained while the worker runs.
// The one-shot lease, runtime input, task cancellation and owned policy pin stay explicit.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn consume(
    journal: &EventJournal,
    effect_id: &str,
    request_digest: &str,
    lease: &str,
    owner_generation: &str,
    worker_binding: &OwnerFileEffectBinding,
    task_cancellation: tokio_util::sync::CancellationToken,
    tool_context: evohime_tool_runtime::ToolContext,
    tool_input: Value,
    permission_policy: evohime_permissions::PinnedPermissionPolicy,
) -> Result<Box<dyn OwnerFileEffectPermit>, &'static str> {
    if !valid_effect_id(effect_id) || !valid_digest(request_digest) {
        return Err("invalid_request");
    }
    let gate = journal.owner_effect_gate();
    let permit_guard = tokio::time::timeout(
        std::time::Duration::from_millis(GATE_WAIT_MS),
        gate.lock_owned(),
    )
    .await
    .map_err(|_| "effect_busy")?;
    let db = tokio::time::timeout(
        std::time::Duration::from_millis(GATE_WAIT_MS),
        journal.database().lock(),
    )
    .await
    .map_err(|_| "effect_busy")?;
    schema(db.connection())?;
    ensure_effect_lane_clear(db.connection())?;
    if task_cancellation.is_cancelled() {
        return Err("cancelled_before_effect");
    }
    let observed_at = tokio::time::Instant::now();
    let now_ms = crate::task_memory::now_millis() as i64;
    let effect = load(db.connection(), effect_id)?.ok_or("task_request_not_available")?;
    if !same_request(&effect.request_digest, request_digest)
        || effect.state != "owner_attested"
        || !generation_matches(
            effect.owner_generation.as_deref(),
            owner_generation,
            effect.lease.as_deref(),
            lease,
        )
        || effect
            .lease_expires_at_ms
            .is_none_or(|expiry| expiry <= now_ms)
        || effect.intent.expires_at_ms <= now_ms
        || !effect.intent.binding.matches(worker_binding)
    {
        return Err("reservation_stale");
    }
    if !permission_pin_matches(
        &permission_policy,
        worker_binding,
        &effect.intent.receipt_scope,
    ) || permission_policy.revision() != effect.intent.permission_policy_revision
        || permission_policy.subject() != effect.intent.permission_subject
    {
        return Err("permission_policy_stale");
    }
    let live_grant =
        crate::ipc_bridge::ipc_bridge_ambient_workflow::local_assistant_effect_active_connection(
            db.connection(),
            &effect.intent.connection_id,
            now_ms,
        )
        .ok();
    let live = live_grant.as_ref().is_some_and(|grant| {
        live_revision(
            effect.intent.parent_revision,
            grant.revision,
            grant.expires_at_ms,
            now_ms,
        )
    });
    if !journal.owner_shell_is_live(owner_generation)
        || effect.intent.core_instance_id != journal.owner_effect_core_instance_id
        || !live
        || !live_owner_authority(&db, &effect.intent, now_ms)
    {
        invalidate_pending_for_project(
            db.connection(),
            &effect.intent.project_id,
            "authority_stale",
            now_ms,
        )?;
        return Err("source_write_policy_stale");
    }
    if !project_policy_allows(&tool_context, worker_binding, &tool_input) {
        return Err("project_policy_denied");
    }
    let deadline_wall_ms = effect
        .intent
        .expires_at_ms
        .min(effect.lease_expires_at_ms.unwrap_or_default())
        .min(
            live_grant
                .as_ref()
                .map(|grant| grant.expires_at_ms)
                .unwrap_or_default(),
        );
    let remaining_ms = deadline_wall_ms.saturating_sub(now_ms);
    if remaining_ms <= 0 {
        return Err("reservation_stale");
    }
    let monotonic_deadline = observed_at
        .checked_add(std::time::Duration::from_millis(remaining_ms as u64))
        .ok_or("reservation_stale")?;
    if task_cancellation.is_cancelled()
        || tokio::time::Instant::now() >= monotonic_deadline
        || (crate::task_memory::now_millis() as i64) >= deadline_wall_ms
    {
        return Err("reservation_stale");
    }
    let tx = Transaction::new_unchecked(db.connection(), TransactionBehavior::Immediate)
        .map_err(|_| "storage_failed")?;
    if storage(tx.execute(
        "UPDATE local_assistant_owner_effects SET state='in_flight',updated_at_ms=?3
         WHERE effect_id=?1 AND request_digest=?2 AND state='owner_attested' AND expires_at_ms>?3 AND lease_expires_at_ms>?3",
        params![effect_id,request_digest,now_ms],
    ))? != 1 {
        return Err("reservation_stale");
    }
    if journal
        .owner_effect_active
        .lock()
        .map_err(|_| "storage_failed")?
        .is_some()
    {
        return Err("effect_busy");
    }
    storage(tx.commit())?;
    *journal
        .owner_effect_active
        .lock()
        .map_err(|_| "storage_failed")? = Some(effect_id.to_owned());
    let binding = worker_binding.clone();
    Ok(Box::new(CoreOwnerEffectPermit {
        journal: journal.clone(),
        effect_id: effect_id.to_owned(),
        request_digest: request_digest.to_owned(),
        owner_generation: owner_generation.to_owned(),
        lease: lease.to_owned(),
        binding,
        task_cancellation,
        tool_context,
        tool_input,
        permission_policy,
        monotonic_deadline,
        deadline_wall_ms,
        guard: Some(permit_guard),
    }))
}

/// Waits for the exact current Shell socket to attest the pending operation.
/// The SQLite mutex is released between polls; no provider or owner IPC wait
/// holds a database lock. The reservation is never recreated on timeout.
pub(crate) async fn wait_for_owner_attestation(
    journal: &EventJournal,
    effect_id: &str,
    request_digest: &str,
    cancellation: &tokio_util::sync::CancellationToken,
) -> Result<(String, String), &'static str> {
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(12);
    loop {
        if cancellation.is_cancelled() {
            return Err("cancelled_before_effect");
        }
        {
            let db = tokio::time::timeout(
                std::time::Duration::from_millis(GATE_WAIT_MS),
                journal.database().lock(),
            )
            .await
            .map_err(|_| "effect_busy")?;
            let effect = load(db.connection(), effect_id)?.ok_or("task_request_not_available")?;
            if !same_request(&effect.request_digest, request_digest)
                || effect.intent.core_instance_id != journal.owner_effect_core_instance_id
            {
                return Err("reservation_stale");
            }
            match effect.state.as_str() {
                "owner_attested" => {
                    let generation = effect.owner_generation.ok_or("reservation_stale")?;
                    let lease = effect.lease.ok_or("reservation_stale")?;
                    if !journal.owner_shell_is_live(&generation) {
                        return Err("owner_socket_disconnected");
                    }
                    return Ok((generation, lease));
                }
                "pending" | "leased" => {
                    if effect.intent.expires_at_ms <= crate::task_memory::now_millis() as i64
                        || effect
                            .lease_expires_at_ms
                            .is_some_and(|expiry| expiry <= crate::task_memory::now_millis() as i64)
                    {
                        return Err("reservation_stale");
                    }
                }
                "rejected" => return Err("owner_effect_rejected"),
                "unknown" | "in_flight" => return Err("effect_reconciliation_required"),
                _ => return Err("reservation_stale"),
            }
        }
        if tokio::time::timeout_at(
            deadline,
            tokio::time::sleep(std::time::Duration::from_millis(50)),
        )
        .await
        .is_err()
        {
            return Err("owner_attestation_timeout");
        }
    }
}

pub(crate) async fn reject_before_effect(
    journal: &EventJournal,
    effect_id: &str,
    request_digest: &str,
    reason: &'static str,
) -> Result<(), &'static str> {
    let _gate = tokio::time::timeout(
        std::time::Duration::from_millis(GATE_WAIT_MS),
        journal.owner_effect_gate().lock_owned(),
    )
    .await
    .map_err(|_| "effect_busy")?;
    let db = tokio::time::timeout(
        std::time::Duration::from_millis(GATE_WAIT_MS),
        journal.database().lock(),
    )
    .await
    .map_err(|_| "effect_busy")?;
    let now_ms = crate::task_memory::now_millis() as i64;
    let terminal = serde_json::to_string(&json!({"state":"rejected","code":reason}))
        .map_err(|_| "serialization_failed")?;
    storage(db.connection().execute(
        "UPDATE local_assistant_owner_effects SET state='rejected',terminal_json=?3,updated_at_ms=?4
         WHERE effect_id=?1 AND request_digest=?2 AND state IN ('pending','leased','owner_attested')",
        params![effect_id,request_digest,terminal,now_ms],
    ))?;
    Ok(())
}

/// Re-reads durable state after the blocking worker exits. A worker's in-memory
/// `Committed` value is never returned to the model unless the same terminal
/// result was compare-and-swap persisted by its permit.
pub(crate) async fn terminal_matches(
    journal: &EventJournal,
    effect_id: &str,
    request_digest: &str,
    terminal: &OwnerFileEffectTerminal,
) -> bool {
    let Ok(db) =
        tokio::time::timeout(std::time::Duration::from_secs(2), journal.database().lock()).await
    else {
        return false;
    };
    let Ok(Some(effect)) = load(db.connection(), effect_id) else {
        return false;
    };
    let (expected_state, expected_value) = terminal_json(terminal);
    same_request(&effect.request_digest, request_digest)
        && effect.state == expected_state
        && effect.terminal_json.as_deref() == serde_json::to_string(&expected_value).ok().as_deref()
}

struct CoreOwnerEffectPermit {
    journal: EventJournal,
    effect_id: String,
    request_digest: String,
    owner_generation: String,
    lease: String,
    binding: OwnerFileEffectBinding,
    task_cancellation: tokio_util::sync::CancellationToken,
    tool_context: evohime_tool_runtime::ToolContext,
    tool_input: Value,
    permission_policy: evohime_permissions::PinnedPermissionPolicy,
    monotonic_deadline: tokio::time::Instant,
    deadline_wall_ms: i64,
    guard: Option<OwnedMutexGuard<()>>,
}

impl OwnerFileEffectPermit for CoreOwnerEffectPermit {
    fn binding(&self) -> &OwnerFileEffectBinding {
        &self.binding
    }

    fn may_start(&self) -> bool {
        if self.guard.is_none()
            || self.task_cancellation.is_cancelled()
            || tokio::time::Instant::now() >= self.monotonic_deadline
            || !project_policy_allows(&self.tool_context, &self.binding, &self.tool_input)
            || !self.permission_policy.valid()
            || self.permission_policy.hard_denied()
        {
            return false;
        }
        let Ok(db) = self.journal.database().try_lock() else {
            return false;
        };
        let now_ms = crate::task_memory::now_millis() as i64;
        let Some(effect) = load(db.connection(), &self.effect_id).ok().flatten() else {
            return false;
        };
        let live_parent = crate::ipc_bridge::ipc_bridge_ambient_workflow::local_assistant_effect_active_connection(
            db.connection(), &effect.intent.connection_id, now_ms,
        ).is_ok_and(|grant| live_revision(effect.intent.parent_revision, grant.revision, grant.expires_at_ms, now_ms));
        let allowed = self.journal.owner_shell_is_live(&self.owner_generation)
            && effect.intent.core_instance_id == self.journal.owner_effect_core_instance_id
            && live_parent
            && same_request(&effect.request_digest, &self.request_digest)
            && effect.state == "in_flight"
            && generation_matches(
                effect.owner_generation.as_deref(),
                &self.owner_generation,
                effect.lease.as_deref(),
                &self.lease,
            )
            && effect
                .lease_expires_at_ms
                .is_some_and(|expiry| expiry > now_ms)
            && effect.intent.expires_at_ms > now_ms
            && effect.intent.binding.matches(&self.binding)
            && live_owner_authority(&db, &effect.intent, now_ms)
            && self.permission_policy.revision() == effect.intent.permission_policy_revision
            && self.permission_policy.subject() == effect.intent.permission_subject
            && permission_pin_matches(
                &self.permission_policy,
                &self.binding,
                &effect.intent.receipt_scope,
            );
        allowed
            && !self.task_cancellation.is_cancelled()
            && tokio::time::Instant::now() < self.monotonic_deadline
            && self.journal.owner_shell_is_live(&self.owner_generation)
            && (crate::task_memory::now_millis() as i64) < self.deadline_wall_ms
    }

    fn finish(mut self: Box<Self>, terminal: &OwnerFileEffectTerminal) {
        let effect_id = self.effect_id.clone();
        let digest = self.request_digest.clone();
        let generation = self.owner_generation.clone();
        let lease = self.lease.clone();
        let terminal = terminal.clone();
        let (reply_tx, reply_rx) = mpsc::channel();
        let write = JournalWrite(
            Box::new(move |db| {
                let (state, terminal_value) = terminal_json(&terminal);
                let encoded = serde_json::to_string(&terminal_value).map_err(|_| {
                    StorageError::InvalidInput("invalid owner effect terminal".into())
                })?;
                let changed = db.connection().execute(
                    "UPDATE local_assistant_owner_effects SET state=?5,terminal_json=?6,updated_at_ms=?7
                     WHERE effect_id=?1 AND request_digest=?2 AND state='in_flight' AND owner_generation=?3 AND owner_lease=?4",
                    params![effect_id,digest,generation,lease,state,encoded,crate::task_memory::now_millis() as i64],
                )?;
                if changed != 1 {
                    return Err(StorageError::InvalidInput(
                        "owner effect terminal compare-and-swap failed".into(),
                    ));
                }
                Ok(0)
            }),
            reply_tx,
            Instant::now(),
        );
        let persisted = self.journal.writer.send(write).is_ok()
            && reply_rx.recv().is_ok_and(|result| result.is_ok());
        if !persisted {
            tracing::error!(effect_id = %self.effect_id, "owner effect terminal persistence failed; row remains in-flight and cannot replay");
        }
        if let Ok(mut active) = self.journal.owner_effect_active.lock() {
            if active.as_deref() == Some(self.effect_id.as_str()) {
                *active = None;
            }
        }
        // The worker calls finish only after its native I/O reaches terminal.
        // The permit keeps the shared gate until the journal confirms terminal
        // (or leaves the durable row in-flight for startup unknown recovery).
        self.guard.take();
    }
}

impl Drop for CoreOwnerEffectPermit {
    fn drop(&mut self) {
        if let Ok(mut active) = self.journal.owner_effect_active.lock() {
            if active.as_deref() == Some(self.effect_id.as_str()) {
                *active = None;
            }
        }
    }
}

/// Marks unstarted intents stale without disturbing a live worker. The caller
/// must already own EventJournal's owner effect gate and journal lock.
pub(crate) fn invalidate_connection(
    db: &Connection,
    connection_id: &str,
    reason: &'static str,
    now_ms: i64,
) -> Result<(), &'static str> {
    schema(db)?;
    let terminal = serde_json::to_string(&json!({"state":"rejected","code":reason}))
        .map_err(|_| "serialization_failed")?;
    storage(db.execute(
        "UPDATE local_assistant_owner_effects SET state='rejected',terminal_json=?2,updated_at_ms=?3
         WHERE connection_id=?1 AND state IN ('pending','leased','owner_attested')",
        params![connection_id,terminal,now_ms],
    ))?;
    Ok(())
}

pub(crate) fn invalidate_project(
    db: &Connection,
    project_id: &str,
    reason: &'static str,
    now_ms: i64,
) -> Result<(), &'static str> {
    schema(db)?;
    invalidate_pending_for_project(db, project_id, reason, now_ms)
}

fn invalidate_pending_for_project(
    db: &Connection,
    project_id: &str,
    reason: &'static str,
    now_ms: i64,
) -> Result<(), &'static str> {
    let terminal = serde_json::to_string(&json!({"state":"rejected","code":reason}))
        .map_err(|_| "serialization_failed")?;
    storage(db.execute(
        "UPDATE local_assistant_owner_effects SET state='rejected',terminal_json=?2,updated_at_ms=?3
         WHERE project_id=?1 AND state IN ('pending','leased','owner_attested')",
        params![project_id,terminal,now_ms],
    ))?;
    Ok(())
}

/// Private owner inspection. Terminal/unknown receipts remain inspectable by a
/// reconnected verified Shell; a new socket cannot ack or consume an old lease.
pub(crate) fn inspect(
    journal: &EventJournal,
    db: &LocalDatabase,
    client: &crate::ipc_bridge::AuthenticatedIpcClient,
    connection_id: &str,
    effect_id: &str,
    request_digest: &str,
) -> Result<Value, &'static str> {
    shell_owner(client)?;
    if !journal.owner_shell_is_live(&client.connection_generation) {
        return Err("permission_denied");
    }
    if !valid_effect_id(effect_id) || !valid_digest(request_digest) {
        return Err("invalid_request");
    }
    schema(db.connection())?;
    let effect = load(db.connection(), effect_id)?.ok_or("task_request_not_available")?;
    if effect.intent.connection_id != connection_id
        || !same_request(&effect.request_digest, request_digest)
    {
        return Err("operation_conflict");
    }
    // A stopped Shell may only inspect rather than poll again. Expire only
    // pre-effect reservations under the same database lock; never alter an
    // in-flight worker or an unknown/terminal receipt.
    sweep_expired(db.connection(), crate::task_memory::now_millis() as i64)?;
    let effect = load(db.connection(), effect_id)?.ok_or("task_request_not_available")?;
    if !inspect_instance_allowed(
        &effect.intent.core_instance_id,
        &journal.owner_effect_core_instance_id,
        &effect.state,
    ) || matches!(
        effect.state.as_str(),
        "leased" | "owner_attested" | "in_flight"
    ) && effect.owner_generation.as_deref() != Some(client.connection_generation.as_str())
    {
        return Err("reservation_stale");
    }
    Ok(view(&effect))
}

/// Startup recovery: an in-flight worker has no surviving live permit, so it
/// becomes unknown and is never replayed. Pre-effect leases are rejected.
pub(crate) fn recover_startup(
    db: &Connection,
    now_ms: i64,
    core_instance_id: &str,
) -> Result<(), &'static str> {
    schema(db)?;
    let tx = Transaction::new_unchecked(db, TransactionBehavior::Immediate)
        .map_err(|_| "storage_failed")?;
    storage(tx.execute(
        "UPDATE local_assistant_owner_effects SET state='unknown',terminal_json='{\"state\":\"unknown\",\"code\":\"core_restarted_during_effect\"}',updated_at_ms=?1
         WHERE state='in_flight'",
        [now_ms],
    ))?;
    storage(tx.execute(
        "UPDATE local_assistant_owner_effects SET state='rejected',terminal_json='{\"state\":\"rejected\",\"code\":\"owner_lease_lost_on_restart\"}',updated_at_ms=?1
         WHERE state IN ('leased','owner_attested')",
        [now_ms],
    ))?;
    storage(tx.execute(
        "UPDATE local_assistant_owner_effects SET state='rejected',terminal_json='{\"state\":\"rejected\",\"code\":\"core_instance_changed_before_effect\"}',updated_at_ms=?1
         WHERE state='pending' AND json_extract(intent_json,'$.core_instance_id')<>?2",
        params![now_ms,core_instance_id],
    ))?;
    storage(tx.commit())?;
    Ok(())
}

fn recovery_state(state: &str) -> Option<&'static str> {
    match state {
        "in_flight" => Some("unknown"),
        "leased" | "owner_attested" => Some("rejected"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changed_digest_and_socket_generation_never_reuse_a_lease() {
        assert!(same_request(&"a".repeat(64), &"a".repeat(64)));
        assert!(!same_request(&"a".repeat(64), &"b".repeat(64)));
        assert!(generation_matches(
            Some("socket-a"),
            "socket-a",
            Some("lease-a"),
            "lease-a"
        ));
        assert!(!generation_matches(
            Some("socket-a"),
            "socket-b",
            Some("lease-a"),
            "lease-a"
        ));
        assert!(!generation_matches(
            Some("socket-a"),
            "socket-a",
            Some("lease-a"),
            "lease-b"
        ));
    }

    #[test]
    fn owner_poll_selects_only_the_exact_task_chat_and_project_authority() {
        let db = Connection::open_in_memory().unwrap();
        schema(&db).unwrap();
        let project_id = format!("shell-project-{}", "a".repeat(64));
        let target = OwnerEffectPollTarget {
            parent_revision: 3,
            task_id: "local-assistant-task-selected-aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa".into(),
            chat_id: "local-assistant-chat-aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa".into(),
            project_id,
            project_version: 4,
            identity_digest: "b".repeat(64),
            settings_digest: "c".repeat(64),
        };
        assert!(target.valid());
        assert!(serde_json::from_value::<OwnerEffectPollTarget>(
            serde_json::json!({"parent_revision":3})
        )
        .is_err());
        let insert = |effect_id: &str,
                      task_id: &str,
                      chat_id: &str,
                      settings: &str,
                      created: i64| {
            let intent = serde_json::json!({"core_instance_id":"core","chat_id":chat_id,
                "project_version":target.project_version,"identity_digest":target.identity_digest,
                "settings_digest":settings})
            .to_string();
            db.execute("INSERT INTO local_assistant_owner_effects
                (effect_id,task_id,tool_call_id,action_id,attempt_id,request_digest,intent_json,connection_id,
                 parent_revision,project_id,grant_revision,expires_at_ms,state,created_at_ms,updated_at_ms)
                VALUES(?1,?2,?1,'action','attempt',?3,?4,'connection',3,?5,3,100,'pending',?6,?6)",
                params![effect_id,task_id,"d".repeat(64),intent,target.project_id,created],
            ).unwrap();
        };
        insert(
            "foreign-task",
            "local-assistant-task-selected-bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb",
            "local-assistant-chat-bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb",
            &target.settings_digest,
            1,
        );
        insert(
            "foreign-settings",
            &target.task_id,
            &target.chat_id,
            &"e".repeat(64),
            2,
        );
        insert(
            "exact",
            &target.task_id,
            &target.chat_id,
            &target.settings_digest,
            3,
        );
        assert_eq!(
            pending_effect_for(&db, "connection", &target, "core", 5)
                .unwrap()
                .as_deref(),
            Some("exact")
        );
        assert_eq!(
            pending_effect_for(&db, "other", &target, "core", 5).unwrap(),
            None
        );
        assert_eq!(
            pending_effect_for(&db, "connection", &target, "other-core", 5).unwrap(),
            None
        );
        db.execute(
            "UPDATE local_assistant_owner_effects SET state='leased' WHERE effect_id='exact'",
            [],
        )
        .unwrap();
        assert_eq!(
            pending_effect_for(&db, "connection", &target, "core", 5).unwrap(),
            None
        );
    }

    #[test]
    fn restart_allows_only_exact_terminal_receipts_to_be_inspected() {
        assert!(inspect_instance_allowed("old-core", "new-core", "unknown"));
        assert!(inspect_instance_allowed("old-core", "new-core", "rejected"));
        assert!(inspect_instance_allowed("old-core", "new-core", "terminal"));
        assert!(!inspect_instance_allowed("old-core", "new-core", "pending"));
        assert!(!inspect_instance_allowed("old-core", "new-core", "leased"));
        assert!(!inspect_instance_allowed(
            "old-core",
            "new-core",
            "in_flight"
        ));
    }

    #[test]
    fn exact_grant_revision_and_expiry_are_required_to_consume() {
        assert!(live_revision(4, 4, 100, 99));
        assert!(!live_revision(4, 4, 100, 100));
        assert!(!live_revision(4, 5, 100, 99)); // revoke/update advanced the grant
        assert!(!live_revision(4, 0, 100, 99)); // no live grant
    }

    #[test]
    fn boot_recovery_never_replays_in_flight_effects() {
        assert_eq!(recovery_state("in_flight"), Some("unknown"));
        assert_eq!(recovery_state("owner_attested"), Some("rejected"));
        assert_eq!(recovery_state("terminal"), None);
        assert_eq!(recovery_state("unknown"), None);
    }

    fn insert_state(
        db: &Connection,
        id: &str,
        state: &str,
        expiry: i64,
        lease_expiry: Option<i64>,
        core: &str,
    ) {
        db.execute(
            "INSERT INTO local_assistant_owner_effects(
                effect_id,task_id,tool_call_id,action_id,attempt_id,request_digest,intent_json,
                connection_id,parent_revision,project_id,grant_revision,expires_at_ms,lease_expires_at_ms,
                state,created_at_ms,updated_at_ms)
             VALUES(?1,'task',?2,?3,?4,?5,?6,'connection',1,'project',1,?7,?8,?9,1,1)",
            params![id,id,uuid::Uuid::new_v4().to_string(),uuid::Uuid::new_v4().to_string(),"a".repeat(64),
                json!({"core_instance_id":core}).to_string(),expiry,lease_expiry,state],
        ).expect("fixture state inserted");
    }

    #[test]
    fn durable_sweep_expires_pre_effect_states_and_keeps_unknown_quarantined() {
        let db = Connection::open_in_memory().expect("memory db");
        schema(&db).expect("schema");
        insert_state(
            &db,
            &uuid::Uuid::new_v4().to_string(),
            "pending",
            10,
            None,
            "core",
        );
        insert_state(
            &db,
            &uuid::Uuid::new_v4().to_string(),
            "leased",
            100,
            Some(10),
            "core",
        );
        insert_state(
            &db,
            &uuid::Uuid::new_v4().to_string(),
            "owner_attested",
            100,
            Some(10),
            "core",
        );
        insert_state(
            &db,
            &uuid::Uuid::new_v4().to_string(),
            "in_flight",
            100,
            Some(100),
            "core",
        );
        insert_state(
            &db,
            &uuid::Uuid::new_v4().to_string(),
            "unknown",
            100,
            Some(100),
            "core",
        );
        sweep_expired(&db, 10).expect("sweep");
        assert!(has_unresolved_effect(&db).expect("unresolved query"));
        let states: Vec<String> = {
            let mut stmt = db
                .prepare("SELECT state FROM local_assistant_owner_effects ORDER BY state")
                .expect("statement");
            stmt.query_map([], |row| row.get(0))
                .expect("query")
                .collect::<Result<_, _>>()
                .expect("states")
        };
        assert_eq!(
            states
                .iter()
                .filter(|state| state.as_str() == "rejected")
                .count(),
            3
        );
        assert_eq!(
            states
                .iter()
                .filter(|state| state.as_str() == "in_flight")
                .count(),
            1
        );
        assert_eq!(
            states
                .iter()
                .filter(|state| state.as_str() == "unknown")
                .count(),
            1
        );
    }

    #[test]
    fn unknown_effect_a_blocks_prepared_effect_b_at_consume_gate() {
        let db = Connection::open_in_memory().expect("memory db");
        schema(&db).expect("schema");
        let effect_a = uuid::Uuid::new_v4().to_string();
        let effect_b = uuid::Uuid::new_v4().to_string();
        insert_state(&db, &effect_a, "unknown", 100, Some(100), "core");
        insert_state(&db, &effect_b, "owner_attested", 100, Some(100), "core");

        assert_eq!(
            ensure_effect_lane_clear(&db),
            Err("effect_reconciliation_required")
        );
        let state_b: String = db
            .query_row(
                "SELECT state FROM local_assistant_owner_effects WHERE effect_id=?1",
                [&effect_b],
                |row| row.get(0),
            )
            .expect("effect B state");
        assert_eq!(state_b, "owner_attested");
    }

    #[test]
    fn startup_quarantines_in_flight_and_rejects_old_core_reservations() {
        let db = Connection::open_in_memory().expect("memory db");
        schema(&db).expect("schema");
        insert_state(
            &db,
            &uuid::Uuid::new_v4().to_string(),
            "pending",
            100,
            None,
            "old-core",
        );
        insert_state(
            &db,
            &uuid::Uuid::new_v4().to_string(),
            "in_flight",
            100,
            None,
            "old-core",
        );
        recover_startup(&db, 10, "new-core").expect("recovery");
        assert!(has_unresolved_effect(&db).expect("unknown blocks new operations"));
        let old_pending: String = db
            .query_row(
                "SELECT state FROM local_assistant_owner_effects WHERE state='rejected'",
                [],
                |row| row.get(0),
            )
            .expect("pending was rejected");
        assert_eq!(old_pending, "rejected");
    }

    #[test]
    fn one_model_call_cannot_be_reserved_under_a_second_operation_uuid() {
        let db = Connection::open_in_memory().expect("memory db");
        schema(&db).expect("schema");
        let first = uuid::Uuid::new_v4().to_string();
        let second = uuid::Uuid::new_v4().to_string();
        insert_state(&db, &first, "pending", 100, None, "core");
        insert_state(&db, &second, "pending", 100, None, "core");
        let conflict = db.execute(
            "UPDATE local_assistant_owner_effects SET tool_call_id=?2 WHERE effect_id=?1",
            params![second, first],
        );
        assert!(conflict.is_err());
    }
}
