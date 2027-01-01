//! Owner-approved local assistant transport with optional proposal inbox.
//! Only typed owner-authorized operations; no generic command, approval or raw Hive projection.

use super::*;
use evohime_local_storage::remote_conversation_channels_store as store;
use evohime_service_contract::remote_conversation_channels as channel;
use serde::{Deserialize, Serialize};

use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

#[path = "ipc_bridge_local_assistant_autonomy.rs"]
mod autonomy_control;
#[path = "ipc_bridge_local_assistant_chat.rs"]
mod chat_control;
#[path = "ipc_bridge_local_assistant_chat_lifecycle.rs"]
mod chat_lifecycle;
#[path = "ipc_bridge_local_assistant_readback.rs"]
mod chat_readback;
#[path = "ipc_bridge_local_assistant_followup.rs"]
mod followup_control;
#[path = "ipc_bridge_local_assistant_lifecycle.rs"]
mod lifecycle;
#[path = "ipc_bridge_local_assistant_project_create.rs"]
pub(super) mod project_create_control;
#[path = "ipc_bridge_local_assistant_tasks.rs"]
mod schedule_control;
#[path = "ipc_bridge_local_assistant_snapshot.rs"]
mod snapshot_control;
#[path = "ipc_bridge_local_assistant_snapshot_transfer.rs"]
mod snapshot_transfer;
#[path = "ipc_bridge_local_assistant_ui_view.rs"]
mod ui_view_control;
#[path = "ipc_bridge_local_assistant_update.rs"]
mod update_control;
#[path = "ipc_bridge_local_assistant_write_grant.rs"]
mod write_grant;

const PENDING_SCOPE: &str = "local-assistant-pending";
const MAX_NONCES: usize = 128;
const NONCE_TTL_MS: i64 = 30_000;
const MAX_INVENTORY_PROJECTS: usize = 64;
const SIGNED_FOLLOWUP_CAPABILITY: &str = "ordinary_chat_signed_followup";
const SELECTED_FOLLOWUP_CAPABILITY: &str = "ordinary_chat_signed_selected_followup_v1";
const SELECTED_SEED_CAPABILITY: &str = "ordinary_chat_selected_seed";
const OWNER_WRITE_POLICY_CAPABILITY: &str = "ordinary_chat_owner_write_policy_v1";
const OWNER_EFFECT_CAPABILITY: &str = "ordinary_chat_owner_effect_v1";
const CHAT_READBACK_CAPABILITY: &str = "ordinary_chat_readback_v1";

pub(crate) fn local_assistant_effect_active_connection(
    db: &rusqlite::Connection,
    connection: &str,
    now: i64,
) -> Result<channel::ChannelConnection, &'static str> {
    load_active_connection(db, connection, now)
}

pub(crate) fn local_assistant_effect_require_full_mode(
    db: &rusqlite::Connection,
    record: &channel::ChannelConnection,
) -> Result<(), &'static str> {
    selected_task_mode_grant_allows(
        db,
        record,
        crate::local_assistant_selected_seed::PermissionSelection::Full,
    )
}
fn valid_owner_policy_revision(value: u64) -> bool {
    value > 0 && value <= 9_007_199_254_740_991
}

fn owner_write_challenges() -> &'static Mutex<write_grant::OwnerWriteChallenges> {
    static CHALLENGES: OnceLock<Mutex<write_grant::OwnerWriteChallenges>> = OnceLock::new();
    CHALLENGES.get_or_init(|| Mutex::new(write_grant::OwnerWriteChallenges::default()))
}

fn selected_seed_negotiated(client: &AuthenticatedIpcClient) -> bool {
    client
        .client_capabilities
        .iter()
        .any(|cap| cap == SELECTED_SEED_CAPABILITY)
}

fn selected_permission_modes_negotiated(_client: &AuthenticatedIpcClient) -> bool {
    // Ask/Full remain unavailable until Main supplies the live, lock-held
    // owner policy gate that can serialize each effect with revoke/mode change.
    false
}

pub(super) fn selected_write_policy_receipt_matches(
    db: &LocalDatabase,
    connection: &str,
    parent_revision: u64,
    receipt: &crate::local_assistant_selected_seed::OwnerWritePolicyReceipt,
    now: i64,
) -> bool {
    if !receipt.valid() {
        return false;
    }
    let snapshot = write_grant::PolicySnapshot {
        project_id: receipt.project_id.clone(),
        project_version: receipt.project_version,
        identity_digest: receipt.identity_digest.clone(),
        owner_policy_epoch: receipt.owner_policy_epoch,
        owner_policy_lineage: receipt.owner_policy_lineage.clone(),
        owner_policy_digest: receipt.owner_policy_digest.clone(),
        permission_mode: "full".into(),
    };
    write_grant::receipt_matches(
        db,
        connection,
        parent_revision,
        &snapshot,
        receipt.policy_revision,
        receipt.write_revision,
        now,
    )
    .unwrap_or(false)
}

fn signed_followup_negotiated(client: &AuthenticatedIpcClient) -> bool {
    client
        .client_capabilities
        .iter()
        .any(|cap| cap == SIGNED_FOLLOWUP_CAPABILITY)
}
/// Receipt visibility is independent of route/model/owner-worker readiness.
/// Legacy clients receive no new fields; neither status nor enqueue is available.
fn project_signed_followup_scope(
    result: &mut Value,
    ordinary: bool,
    negotiated: bool,
    enqueue_ready: bool,
) {
    if negotiated {
        result["ordinary_followup_status_scope_allowed"] = json!(ordinary);
        result["ordinary_followup_scope_allowed"] = json!(ordinary && enqueue_ready);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum GrantScopeKind {
    #[default]
    Project,
    HiveInventory,
    ProjectAndHiveInventory,
    FullControl,
}

impl GrantScopeKind {
    fn is_project(&self) -> bool {
        *self == Self::Project
    }

    fn has_project(self) -> bool {
        matches!(self, Self::Project | Self::ProjectAndHiveInventory)
    }

    fn has_inventory(self) -> bool {
        matches!(
            self,
            Self::HiveInventory | Self::ProjectAndHiveInventory | Self::FullControl
        )
    }

    fn has_all_projects(self) -> bool {
        self == Self::FullControl
    }

    fn can_target_project(self) -> bool {
        self.has_project() || self.has_all_projects()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct GrantScope {
    // Keep the legacy serialized scope compact and byte-compatible.
    // Older grants without a discriminator stay project scoped.
    #[serde(
        default,
        skip_serializing_if = "GrantScopeKind::is_project",
        alias = "k"
    )]
    scope_kind: GrantScopeKind,
    #[serde(alias = "p")]
    project_id: String,
    #[serde(alias = "b")]
    binding_digest: String,
    #[serde(default, alias = "a")]
    allow_proposals: bool,
    #[serde(default, alias = "u", skip_serializing_if = "app_updates_disabled")]
    allow_app_updates: bool,
    #[serde(default, alias = "g", skip_serializing_if = "app_updates_disabled")]
    allow_global_autonomy: bool,
    #[serde(default, alias = "o", skip_serializing_if = "app_updates_disabled")]
    allow_ordinary_tasks: bool,
    #[serde(
        default,
        rename = "s",
        alias = "allow_ordinary_task_selected",
        skip_serializing_if = "app_updates_disabled"
    )]
    allow_ordinary_task_selected: bool,
    #[serde(
        default,
        rename = "q",
        alias = "allow_ordinary_task_ask",
        skip_serializing_if = "app_updates_disabled"
    )]
    pub(crate) allow_ordinary_task_ask: bool,
    #[serde(
        default,
        rename = "f",
        alias = "allow_ordinary_task_full",
        skip_serializing_if = "app_updates_disabled"
    )]
    pub(crate) allow_ordinary_task_full: bool,
    #[serde(default, alias = "i", skip_serializing_if = "app_updates_disabled")]
    allow_ui_snapshot: bool,
    #[serde(
        default,
        rename = "w",
        alias = "allow_ui_window_snapshot",
        skip_serializing_if = "app_updates_disabled"
    )]
    allow_ui_window_snapshot: bool,
    #[serde(default, alias = "m", skip_serializing_if = "app_updates_disabled")]
    allow_chat_management: bool,
    /// Explicit read-only access to ordinary chat metadata and Goal state.
    #[serde(
        default,
        rename = "r",
        alias = "allow_ordinary_chat_readback",
        skip_serializing_if = "app_updates_disabled"
    )]
    allow_ordinary_chat_readback: bool,
    #[serde(default, alias = "d", skip_serializing_if = "app_updates_disabled")]
    allow_chat_deletion: bool,
    #[serde(
        default,
        rename = "c",
        alias = "allow_project_create",
        skip_serializing_if = "app_updates_disabled"
    )]
    allow_project_create: bool,
    #[serde(
        default,
        rename = "y",
        alias = "allow_project_specialists",
        skip_serializing_if = "app_updates_disabled"
    )]
    allow_project_specialists: bool,
}
fn signed_specialist_request_hash(
    grant_id: &str,
    grant_revision: u64,
    project_id: &str,
    operation_id: &str,
    action: &str,
    signed_digest: &str,
) -> Result<String, &'static str> {
    let identity = serde_json::to_vec(&(
        "evohime.signed-specialist.v1",
        grant_id,
        grant_revision,
        project_id,
        operation_id,
        action,
        signed_digest,
    ))
    .map_err(|_| "invalid_request")?;
    Ok(crate::sha256_hex(&identity))
}

fn app_updates_disabled(value: &bool) -> bool {
    !*value
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PairRequest {
    public_key: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ApproveRequest {
    fingerprint: String,
    #[serde(default)]
    scope_kind: GrantScopeKind,
    #[serde(default)]
    project_id: String,
    #[serde(default)]
    allow_proposals: bool,
    #[serde(default)]
    allow_app_updates: bool,
    #[serde(default)]
    allow_global_autonomy: bool,
    #[serde(default)]
    allow_ordinary_tasks: bool,
    #[serde(default)]
    allow_ordinary_task_selected: bool,
    #[serde(default)]
    allow_ordinary_task_ask: bool,
    #[serde(default)]
    allow_ordinary_task_full: bool,
    #[serde(default)]
    allow_ui_snapshot: bool,
    #[serde(default)]
    allow_ui_window_snapshot: bool,
    #[serde(default)]
    allow_chat_management: bool,
    #[serde(default)]
    allow_ordinary_chat_readback: bool,
    #[serde(default)]
    allow_chat_deletion: bool,
    #[serde(default)]
    allow_project_create: bool,
    #[serde(default)]
    allow_project_specialists: bool,
}

// Scope updates must explicitly select the new category combination. The
// initial pairing request keeps its legacy default for old owner clients.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UpdateScopeRequest {
    fingerprint: String,
    scope_kind: GrantScopeKind,
    #[serde(default)]
    project_id: String,
    #[serde(default)]
    allow_proposals: bool,
    #[serde(default)]
    allow_app_updates: bool,
    #[serde(default)]
    allow_global_autonomy: bool,
    #[serde(default)]
    allow_ordinary_tasks: bool,
    #[serde(default)]
    allow_ordinary_task_selected: bool,
    #[serde(default)]
    allow_ordinary_task_ask: bool,
    #[serde(default)]
    allow_ordinary_task_full: bool,
    #[serde(default)]
    allow_ui_snapshot: bool,
    #[serde(default)]
    allow_ui_window_snapshot: bool,
    #[serde(default)]
    allow_chat_management: bool,
    #[serde(default)]
    allow_ordinary_chat_readback: bool,
    #[serde(default)]
    allow_chat_deletion: bool,
    #[serde(default)]
    allow_project_create: bool,
    #[serde(default)]
    allow_project_specialists: bool,
}

impl From<UpdateScopeRequest> for ApproveRequest {
    fn from(value: UpdateScopeRequest) -> Self {
        Self {
            fingerprint: value.fingerprint,
            scope_kind: value.scope_kind,
            project_id: value.project_id,
            allow_proposals: value.allow_proposals,
            allow_app_updates: value.allow_app_updates,
            allow_global_autonomy: value.allow_global_autonomy,
            allow_ordinary_tasks: value.allow_ordinary_tasks,
            allow_ordinary_task_selected: value.allow_ordinary_task_selected,
            allow_ordinary_task_ask: value.allow_ordinary_task_ask,
            allow_ordinary_task_full: value.allow_ordinary_task_full,
            allow_ui_snapshot: value.allow_ui_snapshot,
            allow_ui_window_snapshot: value.allow_ui_window_snapshot,
            allow_chat_management: value.allow_chat_management,
            allow_ordinary_chat_readback: value.allow_ordinary_chat_readback,
            allow_chat_deletion: value.allow_chat_deletion,
            allow_project_create: value.allow_project_create,
            allow_project_specialists: value.allow_project_specialists,
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OrdinaryTaskRequest {
    project_id: String,
    operation_id: String,
    goal: String,
    signature: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SelectedOrdinaryTaskRequest {
    project_id: String,
    operation_id: String,
    goal: String,
    settings: crate::local_assistant_selected_seed::Settings,
    signature: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OrdinaryTaskStatusRequest {
    project_id: String,
    operation_id: String,
    signature: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FollowupRequest {
    project_id: String,
    chat_id: String,
    operation_id: String,
    goal: String,
    #[serde(default)]
    expected_model: Option<String>,
    signature: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FollowupStatusRequest {
    project_id: String,
    chat_id: String,
    operation_id: String,
    #[serde(default)]
    expected_model: Option<String>,
    signature: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AppUpdateRequest {
    operation_id: String,
    action: String,
    signature: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AppUpdateReceiptRequest {
    operation_id: String,
    signature: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StatusRequest {
    signature: String,
    #[serde(default)]
    project_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SubmitProposalRequest {
    proposal_id: String,
    goal: String,
    signature: String,
    #[serde(default)]
    project_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SignedProposalRequest {
    proposal_id: String,
    signature: String,
    #[serde(default)]
    project_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OwnerProposalRequest {
    proposal_id: String,
    #[serde(default)]
    project_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HiveLifecycleRequest {
    project_id: String,
    operation_id: String,
    action: String,
    signature: String,
}

// The specialist command carries a bounded JSON string inside the outer JSON.
// Escaping quotes, backslashes and JSON whitespace can nearly double the
// inner bytes. Keep every other operation at the original 8 KiB ceiling.
fn local_assistant_payload_limit(operation: &str, client: &AuthenticatedIpcClient) -> usize {
    if matches!(
        operation,
        "local_bridge.owner_native_hello_v2"
            | "local_bridge.owner_native_prepare_v2"
            | "local_bridge.owner_native_commit_v2"
            | "local_bridge.owner_native_cancel_v2"
    ) && client.client_role == "shell"
        && client.owner_shell_verified
    {
        return 16 * 1024;
    }
    if operation == "local_bridge.hive_project_specialists"
        && client.client_role == "cli"
        && client
            .client_capabilities
            .iter()
            .any(|value| value == "local-assistant-bridge-v1")
    {
        72 * 1024
    } else {
        8192
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HiveSpecialistsRequest {
    project_id: String,
    operation_id: String,
    action: String,
    payload: String,
    signature: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HiveAutonomyRequest {
    operation_id: String,
    action: String,
    expected_settings_revision: u64,
    signature: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProjectReadRequest {
    project_id: String,
    signature: String,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct ScheduleSetBody {
    schedule_id: String,
    expected_revision: String,
    enabled: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ScheduleSetRequest {
    project_id: String,
    operation_id: String,
    request: ScheduleSetBody,
    signature: String,
}

struct Nonce {
    value: String,
    grant_version: u64,
    expires_at_ms: i64,
}

static NONCES: OnceLock<Mutex<HashMap<(String, String), Nonce>>> = OnceLock::new();
static LAST_STATUS: OnceLock<Mutex<HashMap<String, std::time::Instant>>> = OnceLock::new();

fn nonces() -> &'static Mutex<HashMap<(String, String), Nonce>> {
    NONCES.get_or_init(|| Mutex::new(HashMap::new()))
}

fn valid_id(id: &str) -> bool {
    id.strip_prefix(channel::LOCAL_ASSISTANT_PREFIX)
        .and_then(|value| uuid::Uuid::parse_str(value).ok())
        .is_some_and(|uuid| {
            uuid.get_version_num() == 4
                && format!("{}{uuid}", channel::LOCAL_ASSISTANT_PREFIX) == id
        })
}

fn valid_hex(value: &str, bytes: usize) -> bool {
    value.len() == bytes * 2
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
}

fn public_fingerprint(public_key: &str) -> Result<String, &'static str> {
    if !valid_hex(public_key, 32) {
        return Err("invalid_public_key");
    }
    let bytes = hex::decode(public_key).map_err(|_| "invalid_public_key")?;
    Ok(crate::sha256_hex(&bytes))
}

fn valid_project_id(project_id: &str) -> bool {
    !project_id.is_empty() && project_id.len() <= 128 && !project_id.chars().any(char::is_control)
}

fn project_scope(
    settings: &crate::hive_settings::HiveSettings,
    project_id: &str,
    allow_proposals: bool,
) -> Result<GrantScope, &'static str> {
    if !valid_project_id(project_id) {
        return Err("project_not_available");
    }
    let mut projects = settings
        .projects()
        .iter()
        .filter(|project| project.project_id == project_id);
    let project = projects.next().ok_or("project_not_available")?;
    if projects.next().is_some() {
        return Err("project_not_available");
    }
    Ok(GrantScope {
        scope_kind: GrantScopeKind::Project,
        project_id: project_id.to_owned(),
        binding_digest: project_binding_digest(project_id, &project.path)?,
        allow_proposals,
        allow_app_updates: false,
        allow_global_autonomy: false,
        allow_ordinary_tasks: false,
        allow_ordinary_task_selected: false,
        allow_ordinary_task_ask: false,
        allow_ordinary_task_full: false,
        allow_ui_snapshot: false,
        allow_ui_window_snapshot: false,
        allow_chat_management: false,
        allow_ordinary_chat_readback: false,
        allow_chat_deletion: false,
        allow_project_create: false,
        allow_project_specialists: false,
    })
}

fn inventory_scope() -> GrantScope {
    GrantScope {
        scope_kind: GrantScopeKind::HiveInventory,
        project_id: String::new(),
        binding_digest: String::new(),
        allow_proposals: false,
        allow_app_updates: false,
        allow_global_autonomy: false,
        allow_ordinary_tasks: false,
        allow_ordinary_task_selected: false,
        allow_ordinary_task_ask: false,
        allow_ordinary_task_full: false,
        allow_ui_snapshot: false,
        allow_ui_window_snapshot: false,
        allow_chat_management: false,
        allow_ordinary_chat_readback: false,
        allow_chat_deletion: false,
        allow_project_create: false,
        allow_project_specialists: false,
    }
}

// All current and future registered Hive projects, explicitly enabled by
// the verified owner. This is not permission to read paths/files or approve
// arbitrary tools, and it has no implicit selected project.
fn all_projects_scope() -> GrantScope {
    GrantScope {
        scope_kind: GrantScopeKind::FullControl,
        project_id: String::new(),
        binding_digest: String::new(),
        allow_proposals: true,
        allow_app_updates: false,
        allow_global_autonomy: false,
        allow_ordinary_tasks: false,
        allow_ordinary_task_selected: false,
        allow_ordinary_task_ask: false,
        allow_ordinary_task_full: false,
        allow_ui_snapshot: false,
        allow_ui_window_snapshot: false,
        allow_chat_management: false,
        allow_ordinary_chat_readback: false,
        allow_chat_deletion: false,
        allow_project_create: false,
        allow_project_specialists: false,
    }
}

// The existing channel contract bounds owner_scope to 256 bytes. Only the
// new combined representation uses compact keys; old bytes are unchanged.
fn encode_scope(scope: &GrantScope) -> Result<String, &'static str> {
    if scope.allow_ordinary_chat_readback && scope.scope_kind != GrantScopeKind::FullControl {
        return Err("invalid_request");
    }
    let encoded = if scope.scope_kind == GrantScopeKind::ProjectAndHiveInventory {
        serde_json::to_string(&json!({
            "k": scope.scope_kind, "p": scope.project_id,
            "b": scope.binding_digest, "a": scope.allow_proposals,
        }))
    } else {
        serde_json::to_string(scope)
    }
    .map_err(|_| "storage_failed")?;
    let encoded = if encoded.len() > 256 && scope.scope_kind == GrantScopeKind::FullControl {
        serde_json::to_string(&json!({
            "k": scope.scope_kind, "p": scope.project_id, "b": scope.binding_digest,
            "a": scope.allow_proposals, "u": scope.allow_app_updates,
            "g": scope.allow_global_autonomy, "o": scope.allow_ordinary_tasks,
            "s": scope.allow_ordinary_task_selected, "i": scope.allow_ui_snapshot,
            "q": scope.allow_ordinary_task_ask, "f": scope.allow_ordinary_task_full,
            "w": scope.allow_ui_window_snapshot,
            "m": scope.allow_chat_management, "r": scope.allow_ordinary_chat_readback,
            "d": scope.allow_chat_deletion,
            "c": scope.allow_project_create,
            "y": scope.allow_project_specialists,
        }))
        .map_err(|_| "storage_failed")?
    } else {
        encoded
    };
    if encoded.len() > 256 {
        return Err("scope_too_large");
    }
    Ok(encoded)
}

fn approved_scope(
    settings: &crate::hive_settings::HiveSettings,
    input: &ApproveRequest,
) -> Result<GrantScope, &'static str> {
    if ((input.allow_app_updates
        || input.allow_global_autonomy
        || input.allow_ordinary_tasks
        || input.allow_ordinary_task_selected
        || input.allow_ui_snapshot
        || input.allow_ui_window_snapshot
        || input.allow_chat_management
        || input.allow_chat_deletion
        || input.allow_project_create)
        && !input.scope_kind.has_all_projects())
        || (input.allow_chat_management && !input.allow_ordinary_tasks)
        || (input.allow_ordinary_task_selected && !input.allow_ordinary_tasks)
        || ((input.allow_ordinary_task_ask || input.allow_ordinary_task_full)
            && (!input.scope_kind.has_all_projects()
                || !input.allow_ordinary_tasks
                || !input.allow_ordinary_task_selected))
        || (input.allow_ordinary_chat_readback && input.scope_kind != GrantScopeKind::FullControl)
        || (input.allow_chat_deletion && !input.allow_chat_management)
        || (input.allow_project_specialists && !input.scope_kind.has_all_projects())
    {
        return Err("invalid_request");
    }
    match input.scope_kind {
        GrantScopeKind::Project | GrantScopeKind::ProjectAndHiveInventory => {
            let mut scope = project_scope(settings, &input.project_id, input.allow_proposals)?;
            scope.scope_kind = input.scope_kind;
            scope.allow_ordinary_chat_readback = input.allow_ordinary_chat_readback;
            Ok(scope)
        }
        GrantScopeKind::HiveInventory if input.project_id.is_empty() && !input.allow_proposals => {
            Ok(inventory_scope())
        }
        GrantScopeKind::HiveInventory => Err("invalid_request"),
        GrantScopeKind::FullControl if input.project_id.is_empty() && input.allow_proposals => {
            let mut scope = all_projects_scope();
            scope.allow_app_updates = input.allow_app_updates;
            scope.allow_global_autonomy = input.allow_global_autonomy;
            scope.allow_ordinary_tasks = input.allow_ordinary_tasks;
            scope.allow_ordinary_task_selected = input.allow_ordinary_task_selected;
            scope.allow_ordinary_task_ask = input.allow_ordinary_task_ask;
            scope.allow_ordinary_task_full = input.allow_ordinary_task_full;
            scope.allow_ui_snapshot = input.allow_ui_snapshot;
            scope.allow_ui_window_snapshot = input.allow_ui_window_snapshot;
            scope.allow_chat_management = input.allow_chat_management;
            scope.allow_ordinary_chat_readback = input.allow_ordinary_chat_readback;
            scope.allow_chat_deletion = input.allow_chat_deletion;
            scope.allow_project_create = input.allow_project_create;
            scope.allow_project_specialists = input.allow_project_specialists;
            Ok(scope)
        }
        GrantScopeKind::FullControl => Err("invalid_request"),
    }
}

// Inventory permission does not change the selected project's identity.
// Every project operation still validates the canonical project and digest.
fn project_binding_matches(
    settings: &crate::hive_settings::HiveSettings,
    scope: &GrantScope,
) -> Result<bool, &'static str> {
    if !scope.scope_kind.has_project() {
        return Ok(false);
    }
    let current = project_scope(settings, &scope.project_id, scope.allow_proposals)?;
    Ok(current.project_id == scope.project_id && current.binding_digest == scope.binding_digest)
}

// Legacy project grants keep an implicit fixed target and reject target
// overrides. A full grant must authenticate an explicit registered target.
fn target_project_scope(
    settings: &crate::hive_settings::HiveSettings,
    scope: &GrantScope,
    requested_project: Option<&str>,
) -> Result<GrantScope, &'static str> {
    if scope.scope_kind.has_all_projects() {
        let project_id = requested_project.ok_or("project_id_required")?;
        return project_scope(settings, project_id, scope.allow_proposals);
    }
    if requested_project.is_some() {
        return Err("unexpected_project_id");
    }
    if !scope.scope_kind.has_project() {
        return Err("permission_denied");
    }
    if !project_binding_matches(settings, scope)? {
        return Err("project_binding_changed");
    }
    Ok(scope.clone())
}

fn project_binding_digest(project_id: &str, raw_path: &str) -> Result<String, &'static str> {
    let path = std::fs::canonicalize(raw_path).map_err(|_| "project_not_available")?;
    if !path.is_dir() {
        return Err("project_not_available");
    }
    let path = path.to_str().ok_or("project_not_available")?;
    Ok(canonical_binding_digest(project_id, path))
}

fn canonical_binding_digest(project_id: &str, path: &str) -> String {
    crate::sha256_hex(format!("local-assistant-project-v1\0{project_id}\0{path}").as_bytes())
}

fn load_connection(
    db: &rusqlite::Connection,
    id: &str,
) -> Result<(store::ConnectionRecord, channel::ChannelConnection), &'static str> {
    if !valid_id(id) {
        return Err("connection_not_available");
    }
    let row = store::load(db, id)
        .map_err(|_| "storage_failed")?
        .ok_or("connection_not_available")?;
    let record: channel::ChannelConnection =
        serde_json::from_slice(&row.connection_json).map_err(|_| "invalid_grant_record")?;
    if record.connection_id != id
        || record.provider != channel::Provider::Generic
        || record.owner_scope != row.owner_scope
        || record.revision != row.version
        || channel::canonical_hash(&record).ok().as_deref() != Some(row.content_hash.as_str())
        || public_fingerprint(&record.external_identity).is_err()
        || record.queue_limit != 1
        || record.attachment_limit_bytes != 0
    {
        return Err("invalid_grant_record");
    }
    Ok((row, record))
}

fn load_active_connection(
    db: &rusqlite::Connection,
    id: &str,
    now: i64,
) -> Result<channel::ChannelConnection, &'static str> {
    let (_, record) = load_connection(db, id)?;
    active_scope(&record, now)?;
    let claim = store::local_assistant_claim(db, id)
        .map_err(|_| "storage_failed")?
        .ok_or("grant_not_active")?;
    if !claim.consumed
        || claim.external_identity != record.external_identity
        || claim.fingerprint != public_fingerprint(&record.external_identity)?
    {
        return Err("grant_not_active");
    }
    Ok(record)
}

// Recheck the active full grant while projecting the ordinary Core registry.
// The outer database lock must not be retained across await.
fn authorize_full_grant(
    db: &rusqlite::Connection,
    record: &channel::ChannelConnection,
) -> Result<(), &'static str> {
    let now = crate::task_memory::now_millis() as i64;
    let current = load_active_connection(db, &record.connection_id, now)?;
    if current != *record || !active_scope(&current, now)?.scope_kind.has_all_projects() {
        return Err("grant_not_active");
    }
    Ok(())
}

fn authorize_ordinary_task_grant(
    db: &rusqlite::Connection,
    record: &channel::ChannelConnection,
) -> Result<(), &'static str> {
    authorize_full_grant(db, record)?;
    if !active_scope(record, crate::task_memory::now_millis() as i64)?.allow_ordinary_tasks {
        return Err("permission_denied");
    }
    Ok(())
}

fn authorize_selected_task_grant(
    db: &rusqlite::Connection,
    record: &channel::ChannelConnection,
) -> Result<(), &'static str> {
    authorize_ordinary_task_grant(db, record)?;
    if !active_scope(record, crate::task_memory::now_millis() as i64)?.allow_ordinary_task_selected
    {
        return Err("permission_denied");
    }
    Ok(())
}

pub(crate) fn selected_task_mode_grant_allows(
    db: &rusqlite::Connection,
    record: &channel::ChannelConnection,
    mode: crate::local_assistant_selected_seed::PermissionSelection,
) -> Result<(), &'static str> {
    authorize_selected_task_grant(db, record)?;
    let scope = active_scope(record, crate::task_memory::now_millis() as i64)?;
    if mode.grant_allows(
        scope.allow_ordinary_task_selected,
        scope.allow_ordinary_task_ask,
        scope.allow_ordinary_task_full,
    ) {
        Ok(())
    } else {
        Err("permission_denied")
    }
}

fn save_connection(
    db: &rusqlite::Connection,
    record: &channel::ChannelConnection,
    expected: u64,
    key: &str,
    now: i64,
) -> Result<(), &'static str> {
    let encoded = serde_json::to_vec(record).map_err(|_| "storage_failed")?;
    let digest = channel::canonical_hash(record).map_err(|_| "invalid_grant_record")?;
    if !store::save(
        db,
        store::ConnectionInput {
            id: &record.connection_id,
            owner_scope: &record.owner_scope,
            connection_json: &encoded,
            content_hash: &digest,
            expected_version: expected,
            idempotency_key: key,
            now_ms: now,
        },
    )
    .map_err(|_| "storage_failed")?
    {
        return Err("revision_conflict");
    }
    Ok(())
}

fn active_scope(record: &channel::ChannelConnection, now: i64) -> Result<GrantScope, &'static str> {
    if record.state != channel::ConnectionState::Active || record.expires_at_ms <= now {
        return Err("grant_not_active");
    }
    let scope: GrantScope =
        serde_json::from_str(&record.owner_scope).map_err(|_| "invalid_grant_record")?;
    match scope.scope_kind {
        GrantScopeKind::Project | GrantScopeKind::ProjectAndHiveInventory
            if !scope.allow_app_updates
                && !scope.allow_global_autonomy
                && !scope.allow_ordinary_tasks
                && !scope.allow_ordinary_task_selected
                && !scope.allow_ordinary_task_ask
                && !scope.allow_ordinary_task_full
                && !scope.allow_ui_snapshot
                && !scope.allow_ui_window_snapshot
                && !scope.allow_chat_management
                && !scope.allow_chat_deletion
                && !scope.allow_project_create
                && !scope.allow_project_specialists
                && valid_hex(&scope.binding_digest, 32)
                && !scope.project_id.is_empty()
                && scope.project_id.len() <= 128
                && !scope.project_id.chars().any(char::is_control) => {}
        GrantScopeKind::HiveInventory if scope == inventory_scope() => {}
        GrantScopeKind::FullControl
            if scope.project_id.is_empty()
                && scope.binding_digest.is_empty()
                && scope.allow_proposals
                && (!scope.allow_ordinary_task_selected || scope.allow_ordinary_tasks)
                && (!(scope.allow_ordinary_task_ask || scope.allow_ordinary_task_full)
                    || (scope.allow_ordinary_tasks && scope.allow_ordinary_task_selected))
                && (!scope.allow_chat_management || scope.allow_ordinary_tasks)
                && (!scope.allow_chat_deletion || scope.allow_chat_management) => {}
        _ => return Err("invalid_grant_record"),
    }
    Ok(scope)
}

fn projection(record: &channel::ChannelConnection, now: i64) -> Result<Value, &'static str> {
    let state = if record.expires_at_ms <= now && record.state != channel::ConnectionState::Revoked
    {
        channel::ConnectionState::Expired
    } else {
        record.state.clone()
    };
    let scope = if record.state == channel::ConnectionState::Active
        || record.state == channel::ConnectionState::Revoked
    {
        serde_json::from_str::<GrantScope>(&record.owner_scope).ok()
    } else {
        None
    };
    let project_id = scope
        .as_ref()
        .filter(|value| value.scope_kind.has_project())
        .map(|value| &value.project_id);
    let scope_kind = scope.as_ref().map(|value| value.scope_kind);
    let allow_proposals = scope.as_ref().is_some_and(|value| value.allow_proposals);
    Ok(json!({
        "connection_id":record.connection_id, "fingerprint":public_fingerprint(&record.external_identity)?,
        "state":state, "version":record.revision, "expires_at_ms":record.expires_at_ms,
        "scope_kind":scope_kind,"project_id":project_id,"allow_proposals":allow_proposals,
        "allow_app_updates":scope.as_ref().is_some_and(|value|value.allow_app_updates),
        "allow_global_autonomy":scope.as_ref().is_some_and(|value|value.allow_global_autonomy),
        "allow_ordinary_tasks":scope.as_ref().is_some_and(|value|value.allow_ordinary_tasks),
        "allow_ordinary_task_selected":scope.as_ref().is_some_and(|value|value.allow_ordinary_task_selected),
        "allow_ui_snapshot":scope.as_ref().is_some_and(|value|value.allow_ui_snapshot),
        "allow_ui_window_snapshot":scope.as_ref().is_some_and(|value|value.allow_ui_window_snapshot),
        "allow_chat_management":scope.as_ref().is_some_and(|value|value.allow_chat_management),
        "allow_ordinary_chat_readback":scope.as_ref().is_some_and(|value|value.allow_ordinary_chat_readback),
        "allow_chat_deletion":scope.as_ref().is_some_and(|value|value.allow_chat_deletion),
        "allow_project_create":scope.as_ref().is_some_and(|value|value.allow_project_create),
        "allow_project_specialists":scope.as_ref().is_some_and(|value|value.allow_project_specialists),
    }))
}

fn public_pairing_projection(
    record: &channel::ChannelConnection,
    now: i64,
) -> Result<Value, &'static str> {
    let mut value = projection(record, now)?;
    if let Some(fields) = value.as_object_mut() {
        fields.remove("scope_kind");
        fields.remove("project_id");
        fields.remove("allow_proposals");
        fields.remove("allow_app_updates");
        fields.remove("allow_global_autonomy");
        fields.remove("allow_ordinary_tasks");
        fields.remove("allow_ordinary_task_selected");
        fields.remove("allow_ordinary_task_ask");
        fields.remove("allow_ordinary_task_full");
        fields.remove("allow_ui_snapshot");
        fields.remove("allow_ui_window_snapshot");
        fields.remove("allow_chat_management");
        fields.remove("allow_ordinary_chat_readback");
        // Capability discovery is not consent; the owner must still opt in.
        fields.insert("ordinary_chat_readback_supported".to_owned(), json!(true));
        fields.remove("allow_chat_deletion");
        fields.remove("allow_project_create");
        fields.remove("allow_project_specialists");
    }
    Ok(value)
}

fn request_pairing(
    db: &rusqlite::Connection,
    public_key: &str,
    key: &str,
    now: i64,
) -> Result<Value, &'static str> {
    let fingerprint = public_fingerprint(public_key)?;
    let tx = db.unchecked_transaction().map_err(|_| "storage_failed")?;
    let ids = store::local_assistant_ids(&tx, channel::MAX_LOCAL_ASSISTANT_GRANTS + 1)
        .map_err(|_| "storage_failed")?;
    let mut retained = 0;
    for id in &ids {
        let (_, record) = load_connection(&tx, id)?;
        if record.expires_at_ms <= now {
            let claim = store::local_assistant_claim(&tx, id)
                .map_err(|_| "storage_failed")?
                .ok_or("invalid_grant_record")?;
            if claim.external_identity != record.external_identity
                || claim.fingerprint != public_fingerprint(&record.external_identity)?
            {
                return Err("invalid_grant_record");
            }
            if !store::remove_expired_local_assistant(&tx, id, record.revision)
                .map_err(|_| "storage_failed")?
            {
                return Err("invalid_grant_record");
            }
            continue;
        }
        retained += 1;
        if record.external_identity == public_key {
            if record.state == channel::ConnectionState::Revoked {
                return Err("fresh_key_required");
            }
            let value = public_pairing_projection(&record, now)?;
            tx.commit().map_err(|_| "storage_failed")?;
            return Ok(value);
        }
    }
    if retained >= channel::MAX_LOCAL_ASSISTANT_GRANTS {
        return Err("local_grant_capacity");
    }
    let record = channel::ChannelConnection {
        schema_version: channel::SCHEMA_VERSION,
        connection_id: format!(
            "{}{}",
            channel::LOCAL_ASSISTANT_PREFIX,
            uuid::Uuid::new_v4()
        ),
        owner_scope: PENDING_SCOPE.into(),
        provider: channel::Provider::Generic,
        external_identity: public_key.to_owned(),
        state: channel::ConnectionState::Pairing,
        revision: 1,
        queue_limit: 1,
        attachment_limit_bytes: 0,
        expires_at_ms: now.saturating_add(channel::PAIRING_TTL_MS),
    };
    save_connection(&tx, &record, 0, key, now)?;
    if !store::save_pairing(
        &tx,
        &record.connection_id,
        &fingerprint,
        record.expires_at_ms,
        &record.external_identity,
    )
    .map_err(|_| "storage_failed")?
    {
        return Err("storage_failed");
    }
    tx.commit().map_err(|_| "storage_failed")?;
    public_pairing_projection(&record, now)
}

fn approve_pairing(
    db: &rusqlite::Connection,
    id: &str,
    expected: u64,
    key: &str,
    fingerprint: &str,
    scope: &GrantScope,
    now: i64,
) -> Result<Value, &'static str> {
    let tx = db.unchecked_transaction().map_err(|_| "storage_failed")?;
    let (row, mut record) = load_connection(&tx, id)?;
    if public_fingerprint(&record.external_identity)? != fingerprint {
        return Err("fingerprint_mismatch");
    }
    if row.idempotency_key == key
        && expected.checked_add(1) == Some(row.version)
        && active_scope(&record, now).as_ref() == Ok(scope)
    {
        return projection(&record, now);
    }
    if row.version != expected
        || record.state != channel::ConnectionState::Pairing
        || record.owner_scope != PENDING_SCOPE
        || record.expires_at_ms <= now
    {
        return Err("grant_not_pending");
    }
    let mut active = 0;
    for other in store::local_assistant_ids(&tx, channel::MAX_LOCAL_ASSISTANT_GRANTS)
        .map_err(|_| "storage_failed")?
    {
        let (_, candidate) = load_connection(&tx, &other)?;
        if candidate.state == channel::ConnectionState::Active && candidate.expires_at_ms > now {
            active += 1;
        }
    }
    if active >= channel::MAX_CHANNELS {
        return Err("active_grant_capacity");
    }
    let claim = store::local_assistant_claim(&tx, id)
        .map_err(|_| "storage_failed")?
        .ok_or("grant_not_pending")?;
    if claim.consumed
        || claim.fingerprint != fingerprint
        || claim.external_identity != record.external_identity
        || claim.expires_at_ms != record.expires_at_ms
        || claim.expires_at_ms <= now
    {
        return Err("grant_not_pending");
    }
    if !store::consume_pairing(&tx, id, fingerprint, &record.external_identity, now)
        .map_err(|_| "storage_failed")?
    {
        return Err("grant_not_pending");
    }
    record.owner_scope = encode_scope(scope)?;
    record.state = channel::ConnectionState::Active;
    record.revision = record.revision.checked_add(1).ok_or("revision_conflict")?;
    record.expires_at_ms = now.saturating_add(channel::LOCAL_ASSISTANT_GRANT_TTL_MS);
    save_connection(&tx, &record, expected, key, now)?;
    tx.commit().map_err(|_| "storage_failed")?;
    projection(&record, now)
}

// The verified local owner changes only the category scope. A revision fence
// invalidates all earlier signed requests; the key, identity and expiry stay
// pinned. Never rebind durable proposals to a different project.
fn update_grant_scope(
    db: &rusqlite::Connection,
    id: &str,
    expected: u64,
    key: &str,
    fingerprint: &str,
    scope: &GrantScope,
    now: i64,
) -> Result<Value, &'static str> {
    let tx = db.unchecked_transaction().map_err(|_| "storage_failed")?;
    let (row, _) = load_connection(&tx, id)?;
    let mut record = load_active_connection(&tx, id, now)?;
    let current = active_scope(&record, now)?;
    if public_fingerprint(&record.external_identity)? != fingerprint {
        return Err("fingerprint_mismatch");
    }
    if row.idempotency_key == key
        && expected.checked_add(1) == Some(row.version)
        && current == *scope
    {
        return projection(&record, now);
    }
    if row.version != expected {
        return Err("revision_conflict");
    }
    let proposals = store::local_assistant_proposals(&tx, id).map_err(|_| "storage_failed")?;
    if proposals.len() > store::MAX_LOCAL_PROPOSALS_PER_GRANT
        || proposals
            .iter()
            .any(|proposal| !proposal_owned_by_scope(proposal, &record, &current))
    {
        return Err("invalid_proposal_record");
    }
    // Broadening a fixed project to all registered projects preserves the
    // old rows. Narrowing is possible only if every historical binding fits
    // the new grant; never silently repurpose or discard proposal identities.
    if proposals
        .iter()
        .any(|proposal| !proposal_owned_by_scope(proposal, &record, scope))
    {
        return Err("proposal_binding_locked");
    }
    record.owner_scope = encode_scope(scope)?;
    record.revision = record.revision.checked_add(1).ok_or("revision_conflict")?;
    save_connection(&tx, &record, expected, key, now)?;
    tx.commit().map_err(|_| "storage_failed")?;
    projection(&record, now)
}

fn revoke_grant(
    db: &rusqlite::Connection,
    id: &str,
    expected: u64,
    key: &str,
    now: i64,
) -> Result<Value, &'static str> {
    let tx = db.unchecked_transaction().map_err(|_| "storage_failed")?;
    let (row, mut record) = load_connection(&tx, id)?;
    if row.idempotency_key == key
        && expected.checked_add(1) == Some(row.version)
        && record.state == channel::ConnectionState::Revoked
    {
        return projection(&record, now);
    }
    if row.version != expected || record.state == channel::ConnectionState::Revoked {
        return Err("revision_conflict");
    }
    record.state = channel::ConnectionState::Revoked;
    record.revision = record.revision.checked_add(1).ok_or("revision_conflict")?;
    save_connection(&tx, &record, expected, key, now)?;
    tx.commit().map_err(|_| "storage_failed")?;
    projection(&record, now)
}

fn take_nonce(client_id: &str, id: &str) -> Result<Nonce, &'static str> {
    nonces()
        .lock()
        .map_err(|_| "nonce_unavailable")?
        .remove(&(client_id.to_owned(), id.to_owned()))
        .ok_or("proof_rejected")
}

fn verify_signature(
    record: &channel::ChannelConnection,
    client_id: &str,
    request_id: &str,
    nonce: &Nonce,
    signature: &str,
    now: i64,
) -> Result<(), &'static str> {
    if nonce.expires_at_ms <= now
        || nonce.grant_version != record.revision
        || !valid_hex(signature, 64)
    {
        return Err("proof_rejected");
    }
    let public_key = hex::decode(&record.external_identity).map_err(|_| "proof_rejected")?;
    let signature = hex::decode(signature).map_err(|_| "proof_rejected")?;
    let message = evohime_desktop_ipc::session::local_assistant_status_challenge_message(
        &record.connection_id,
        client_id,
        record.revision,
        request_id,
        &nonce.value,
    );
    ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, public_key)
        .verify(&message, &signature)
        .map_err(|_| "proof_rejected")
}

fn status_admitted(id: &str) -> Result<(), &'static str> {
    let mut last = LAST_STATUS
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .map_err(|_| "status_unavailable")?;
    last.retain(|_, at| at.elapsed() < std::time::Duration::from_secs(1));
    if last
        .get(id)
        .is_some_and(|at| at.elapsed() < std::time::Duration::from_secs(1))
    {
        return Err("status_rate_limited");
    }
    if !last.contains_key(id) && last.len() >= channel::MAX_LOCAL_ASSISTANT_GRANTS {
        return Err("status_capacity");
    }
    last.insert(id.to_owned(), std::time::Instant::now());
    Ok(())
}

fn safe_reason(value: &str) -> Option<&str> {
    (!value.is_empty()
        && value.len() <= 80
        && value
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_'))
    .then_some(value)
}

// Do not serialize the Hive snapshot: it also contains paths, agents, task
// details and user settings. List only currently registered projects. A stale,
// duplicate or missing runtime row never becomes a confirmed status.
fn inventory_projection(
    settings: &crate::hive_settings::HiveSettings,
    snapshot: &crate::hive_state::HiveStateSnapshot,
    observed_at_ms: i64,
) -> Result<Value, &'static str> {
    let total_projects = settings.projects().len();
    let mut ids = std::collections::HashSet::new();
    let mut projects = Vec::new();
    for registered in settings.projects() {
        let id = &registered.project_id;
        if id.is_empty() || id.len() > 128 || id.chars().any(char::is_control) || !ids.insert(id) {
            return Err("status_unavailable");
        }
        if projects.len() >= MAX_INVENTORY_PROJECTS {
            continue;
        }
        let mut matches = snapshot
            .projects
            .iter()
            .filter(|project| project.project_id == *id);
        let status = matches
            .next()
            .filter(|project| matches.next().is_none() && project.path == registered.path);
        // Use the display label, never the canonical directory or provider.
        let label: String = registered
            .name
            .chars()
            .filter(|c| !c.is_control())
            .take(80)
            .collect();
        projects.push(json!({
            "project_id":id, "label":label,
            "paused":settings.is_project_paused(id), "status_available":status.is_some(),
            "queen_status":status.and_then(|project| safe_reason(&project.queen.status)),
            "reason_code":status.and_then(|project| safe_reason(&project.queen.reason)),
            "active_agents":status.map(|project| project.active_agents_count),
            "attention_count":status.map(|project| project.attention_count),
            "survey_stale":status.map(|project| project.survey_stale),
            "last_scan_ms":status.and_then(|project| project.last_scanned_at_ms).filter(|ms| *ms >= 0),
        }));
    }
    Ok(json!({
        "schema_version":1, "observed_at_ms":observed_at_ms,
        "projects":projects, "total_projects":total_projects,
        "truncated":total_projects > MAX_INVENTORY_PROJECTS,
        "capabilities":["hive_inventory"]
    }))
}

fn valid_proposal_id(value: &str) -> bool {
    uuid::Uuid::parse_str(value).ok().is_some_and(|id| {
        id.get_version_num() == 4
            && id.get_variant() == uuid::Variant::RFC4122
            && id.to_string() == value
    })
}

fn valid_chat_lifecycle_id(value: &str) -> bool {
    value
        .strip_prefix("local-assistant-chat-")
        .is_some_and(valid_proposal_id)
        || crate::ordinary_chat_turn_queue::ordinary_chat_id(value)
}

fn valid_goal(value: &str) -> bool {
    !value.trim().is_empty()
        && value.len() <= store::MAX_LOCAL_PROPOSAL_GOAL_BYTES
        && !value
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
}

enum ProposalIntent<'a> {
    Submit(&'a str),
    Inspect,
    Resolve(&'static str),
}

struct SignedProposal<'a> {
    operation: &'a str,
    proposal_id: &'a str,
    goal_sha256: &'a str,
    signature: &'a str,
}

fn verify_proposal_signature(
    record: &channel::ChannelConnection,
    client_id: &str,
    request_id: &str,
    nonce: &Nonce,
    proof: &SignedProposal<'_>,
    now: i64,
) -> Result<(), &'static str> {
    if nonce.expires_at_ms <= now
        || nonce.grant_version != record.revision
        || !valid_hex(proof.signature, 64)
    {
        return Err("proof_rejected");
    }
    let public_key = hex::decode(&record.external_identity).map_err(|_| "proof_rejected")?;
    let signature = hex::decode(proof.signature).map_err(|_| "proof_rejected")?;
    let message = evohime_desktop_ipc::session::local_assistant_proposal_challenge_message(
        &record.connection_id,
        client_id,
        record.revision,
        request_id,
        &nonce.value,
        proof.operation,
        proof.proposal_id,
        proof.goal_sha256,
    );
    ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, public_key)
        .verify(&message, &signature)
        .map_err(|_| "proof_rejected")
}

fn verify_project_signature(
    record: &channel::ChannelConnection,
    client_id: &str,
    request_id: &str,
    nonce: &Nonce,
    project_id: &str,
    proof: &SignedProposal<'_>,
    now: i64,
) -> Result<(), &'static str> {
    if !valid_project_id(project_id)
        || nonce.expires_at_ms <= now
        || nonce.grant_version != record.revision
        || !valid_hex(proof.signature, 64)
    {
        return Err("proof_rejected");
    }
    let public_key = hex::decode(&record.external_identity).map_err(|_| "proof_rejected")?;
    let signature = hex::decode(proof.signature).map_err(|_| "proof_rejected")?;
    let message = evohime_desktop_ipc::session::local_assistant_project_challenge_message(
        &record.connection_id,
        client_id,
        record.revision,
        request_id,
        &nonce.value,
        proof.operation,
        project_id,
        proof.proposal_id,
        proof.goal_sha256,
    );
    ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, public_key)
        .verify(&message, &signature)
        .map_err(|_| "proof_rejected")
}

fn proposal_identity_matches(
    p: &store::LocalAssistantProposal,
    record: &channel::ChannelConnection,
) -> bool {
    p.connection_id == record.connection_id
        && valid_project_id(&p.project_id)
        && valid_hex(&p.binding_digest, 32)
        && public_fingerprint(&record.external_identity).as_deref() == Ok(p.fingerprint.as_str())
        && valid_proposal_id(&p.proposal_id)
        && valid_goal(&p.goal)
        && crate::sha256_hex(p.goal.as_bytes()) == p.goal_digest
        && matches!(
            p.state.as_str(),
            "pending" | "reviewed" | "dismissed" | "cancelled"
        )
}

fn proposal_scope_matches(
    p: &store::LocalAssistantProposal,
    record: &channel::ChannelConnection,
    target: &GrantScope,
) -> bool {
    target.scope_kind.has_project()
        && p.project_id == target.project_id
        && p.binding_digest == target.binding_digest
        && proposal_identity_matches(p, record)
}

fn proposal_owned_by_scope(
    p: &store::LocalAssistantProposal,
    record: &channel::ChannelConnection,
    scope: &GrantScope,
) -> bool {
    if scope.scope_kind.has_all_projects() {
        proposal_identity_matches(p, record)
    } else {
        proposal_scope_matches(p, record, scope)
    }
}

// The owner can close an old reviewed-data proposal even after a project
// disappeared. Its immutable stored identity is used, never a new path.
fn owner_proposal_target(
    db: &rusqlite::Connection,
    record: &channel::ChannelConnection,
    settings: &crate::hive_settings::HiveSettings,
    scope: &GrantScope,
    proposal_id: &str,
    requested_project: Option<&str>,
) -> Result<GrantScope, &'static str> {
    if !scope.scope_kind.has_all_projects() {
        return target_project_scope(settings, scope, requested_project);
    }
    let project_id = requested_project.ok_or("project_id_required")?;
    if !valid_project_id(project_id) || !valid_proposal_id(proposal_id) {
        return Err("invalid_request");
    }
    let proposal = store::local_assistant_proposal(db, &record.connection_id, proposal_id)
        .map_err(|_| "storage_failed")?
        .ok_or("proposal_not_available")?;
    if proposal.project_id != project_id || !proposal_identity_matches(&proposal, record) {
        return Err("proposal_id_conflict");
    }
    Ok(GrantScope {
        scope_kind: GrantScopeKind::Project,
        project_id: proposal.project_id,
        binding_digest: proposal.binding_digest,
        allow_proposals: true,
        allow_app_updates: false,
        allow_global_autonomy: false,
        allow_ordinary_tasks: false,
        allow_ordinary_task_selected: false,
        allow_ordinary_task_ask: false,
        allow_ordinary_task_full: false,
        allow_ui_snapshot: false,
        allow_ui_window_snapshot: false,
        allow_chat_management: false,
        allow_ordinary_chat_readback: false,
        allow_chat_deletion: false,
        allow_project_create: false,
        allow_project_specialists: false,
    })
}

fn proposal_projection(p: &store::LocalAssistantProposal) -> Value {
    json!({"proposal_id":p.proposal_id,"project_id":p.project_id,"state":p.state,
        "created_at_ms":p.created_at_ms,"updated_at_ms":p.updated_at_ms})
}

fn owner_proposal_projection(p: &store::LocalAssistantProposal, grant_version: u64) -> Value {
    json!({"connection_id":p.connection_id,"grant_version":grant_version,"proposal_id":p.proposal_id,
        "project_id":p.project_id,"state":p.state,"goal":p.goal,"created_at_ms":p.created_at_ms,"updated_at_ms":p.updated_at_ms})
}

#[cfg(test)]
fn apply_proposal_intent(
    db: &rusqlite::Connection,
    record: &channel::ChannelConnection,
    scope: &GrantScope,
    proposal_id: &str,
    intent: ProposalIntent<'_>,
    now: i64,
) -> Result<Value, &'static str> {
    apply_targeted_proposal_intent(db, record, scope, scope, proposal_id, intent, now)
}

#[allow(clippy::too_many_arguments)]
fn apply_targeted_proposal_intent(
    db: &rusqlite::Connection,
    record: &channel::ChannelConnection,
    scope: &GrantScope,
    target: &GrantScope,
    proposal_id: &str,
    intent: ProposalIntent<'_>,
    now: i64,
) -> Result<Value, &'static str> {
    // Disabling external proposals must not strand the local owner's inbox.
    // These two fixed terminal states are reachable only in the verified
    // shell branch; an external client can resolve only as "cancelled".
    let owner_resolution = match &intent {
        ProposalIntent::Resolve(state) => matches!(*state, "reviewed" | "dismissed"),
        _ => false,
    };
    if !scope.scope_kind.can_target_project()
        || !target.scope_kind.has_project()
        || (!scope.allow_proposals && !owner_resolution)
        || (!scope.scope_kind.has_all_projects()
            && (target.project_id != scope.project_id
                || target.binding_digest != scope.binding_digest))
    {
        return Err("permission_denied");
    }
    if !valid_proposal_id(proposal_id) {
        return Err("invalid_request");
    }
    let tx = db.unchecked_transaction().map_err(|_| "storage_failed")?;
    let current = load_active_connection(&tx, &record.connection_id, now)?;
    if current != *record || active_scope(&current, now)? != *scope {
        return Err("grant_not_active");
    }
    let existing = store::local_assistant_proposal(&tx, &record.connection_id, proposal_id)
        .map_err(|_| "storage_failed")?;
    if existing
        .as_ref()
        .is_some_and(|p| !proposal_scope_matches(p, record, target))
    {
        return Err("proposal_id_conflict");
    }
    let result = match intent {
        ProposalIntent::Submit(goal) => {
            if !valid_goal(goal) {
                return Err("invalid_request");
            }
            let digest = crate::sha256_hex(goal.as_bytes());
            if let Some(p) = existing {
                if p.goal_digest != digest || p.goal != goal {
                    return Err("proposal_id_conflict");
                }
                proposal_projection(&p)
            } else {
                let p = store::LocalAssistantProposal {
                    connection_id: record.connection_id.clone(),
                    proposal_id: proposal_id.to_owned(),
                    project_id: target.project_id.clone(),
                    binding_digest: target.binding_digest.clone(),
                    fingerprint: public_fingerprint(&record.external_identity)?,
                    goal_digest: digest,
                    goal: goal.to_owned(),
                    state: "pending".to_owned(),
                    created_at_ms: now,
                    updated_at_ms: now,
                };
                if !store::insert_local_assistant_proposal(&tx, &p).map_err(|_| "storage_failed")? {
                    return Err("proposal_capacity");
                }
                proposal_projection(&p)
            }
        }
        ProposalIntent::Inspect => proposal_projection(&existing.ok_or("proposal_not_available")?),
        ProposalIntent::Resolve(state) => {
            let mut p = existing.ok_or("proposal_not_available")?;
            if p.state != state {
                if p.state != "pending" {
                    return Err("proposal_already_resolved");
                }
                if !store::resolve_local_assistant_proposal(
                    &tx,
                    &record.connection_id,
                    proposal_id,
                    state,
                    now,
                )
                .map_err(|_| "storage_failed")?
                {
                    return Err("proposal_already_resolved");
                }
                p.state = state.to_owned();
                p.updated_at_ms = now;
            }
            proposal_projection(&p)
        }
    };
    tx.commit().map_err(|_| "storage_failed")?;
    Ok(result)
}

// Read the authoritative settings DB while its mutex is held. Unlike the
// general journal getter, this is strictly read-only (no migration write).
fn read_settings_locked(
    db: &rusqlite::Connection,
) -> Result<crate::hive_settings::HiveSettings, &'static str> {
    match evohime_local_storage::schema_driven_agent_configuration_store::load(
        db,
        crate::hive_settings::HIVE_SETTINGS_SCOPE,
    )
    .map_err(|_| "storage_failed")?
    {
        Some((_schema, snapshot, _revision)) => {
            crate::hive_settings::HiveSettings::from_json(&snapshot).map_err(|_| "storage_failed")
        }
        None => Ok(crate::hive_settings::HiveSettings::default()),
    }
}

type SignedOrdinaryRoute = (
    std::sync::Arc<evohime_model_gateway::ModelGateway>,
    String,
    String,
    String,
);

impl IpcBridge {
    pub(crate) fn signed_followup_active_grant(
        db: &rusqlite::Connection,
        connection: &str,
        revision: u64,
    ) -> bool {
        let now = crate::task_memory::now_millis() as i64;
        load_active_connection(db, connection, now).is_ok_and(|record| {
            record.revision == revision && authorize_ordinary_task_grant(db, &record).is_ok()
        })
    }
    pub(crate) fn selected_seed_active_grant(
        db: &rusqlite::Connection,
        connection: &str,
        revision: u64,
        mode: crate::local_assistant_selected_seed::PermissionSelection,
    ) -> bool {
        let now = crate::task_memory::now_millis() as i64;
        load_active_connection(db, connection, now).is_ok_and(|record| {
            record.revision == revision
                && authorize_selected_task_grant(db, &record).is_ok()
                && selected_task_mode_grant_allows(db, &record, mode).is_ok()
        })
    }

    fn selected_seed_gate(
        &self,
        grant: &channel::ChannelConnection,
        project: &crate::typed_agent_handoff_contract::ProjectHandoffIdentity,
        pin: &crate::local_assistant_selected_seed::Pin,
        source: std::sync::Arc<evohime_model_gateway::ModelGateway>,
    ) -> Result<crate::local_assistant_followup::Liveness, &'static str> {
        let shared = self
            .shared_gateway
            .clone()
            .ok_or("verified_free_route_unavailable")?;
        let config = self.gateway_config.clone();
        let journal = self.journal.clone();
        let grant = grant.clone();
        let project = project.clone();
        let pin = pin.clone();
        let guard: crate::local_assistant_followup::Liveness = std::sync::Arc::new(move || {
            let (shared, config, journal, grant, project, pin, source) = (
                shared.clone(),
                config.clone(),
                journal.clone(),
                grant.clone(),
                project.clone(),
                pin.clone(),
                source.clone(),
            );
            Box::pin(async move {
                let current = || {
                    if !shared
                        .read()
                        .ok()
                        .is_some_and(|g| std::sync::Arc::ptr_eq(&g, &source))
                    {
                        return false;
                    }
                    let Ok(config) = config.read() else {
                        return false;
                    };
                    let Some(config) = config.as_ref() else {
                        return false;
                    };
                    config.routes.get(&pin.route).is_some_and(|route| {
                            route.configured()
                                && route.literouter.model == pin.settings.model
                                && evohime_model_gateway::ModelGateway::verified_free_route_identity_for_config(&pin.route, route)
                                    .ok().as_deref() == Some(pin.route_identity.as_str())
                        })
                };
                if !current() {
                    return false;
                }
                let db = journal.database().lock().await;
                let valid = selected_task_mode_grant_allows(
                    db.connection(),
                    &grant,
                    pin.settings.permission_mode,
                )
                .is_ok()
                    && project_create_control::project_admitted(
                        db.connection(),
                        &project.project_id,
                    )
                    .unwrap_or(false)
                    && db
                        .get_project(&project.project_id)
                        .ok()
                        .flatten()
                        .is_some_and(|record| {
                            crate::typed_agent_handoff_contract::resolve_project_identity(&record)
                                .is_ok_and(|identity| identity == project)
                        });
                drop(db);
                valid && current()
            })
        });
        Ok(guard)
    }

    pub(crate) fn configured_signed_followup_gateway(
        &self,
    ) -> Result<
        (
            std::sync::Arc<evohime_model_gateway::ModelGateway>,
            String,
            String,
            String,
        ),
        &'static str,
    > {
        self.configured_signed_rout_gateway(true)
    }

    /// Resolves one exact configured route without depending on global selection.
    /// A matching gateway generation and active-use zero-price proof remain required.
    pub(crate) fn configured_signed_ordinary_gateway(
        &self,
        route: &str,
    ) -> Result<SignedOrdinaryRoute, &'static str> {
        self.configured_signed_ordinary_gateways()?
            .into_iter()
            .find(|(_, candidate, _, _)| candidate == route)
            .ok_or("verified_free_route_unavailable")
    }

    /// Observes configured Rout candidates, never a pricing or inference probe.
    /// The gateway identity excludes internal Hive routes and binds the exact
    /// configured provider, credential binding, endpoint and model.
    pub(crate) fn configured_signed_ordinary_gateways(
        &self,
    ) -> Result<Vec<SignedOrdinaryRoute>, &'static str> {
        use evohime_model_gateway::ModelGateway;
        let config = self
            .gateway_config
            .read()
            .map_err(|_| "verified_free_route_unavailable")?;
        let config = config.as_ref().ok_or("verified_free_route_unavailable")?;
        let gateway = self
            .shared_gateway
            .as_ref()
            .ok_or("verified_free_route_unavailable")?
            .read()
            .map_err(|_| "verified_free_route_unavailable")?
            .clone();
        let mut routes = Vec::new();
        for (route, candidate) in &config.routes {
            let model = &candidate.literouter.model;
            if route.is_empty()
                || route.len() > 128
                || !candidate.configured()
                || !crate::local_assistant_selected_seed::valid_selected_model(model)
            {
                continue;
            }
            let Ok(identity) =
                ModelGateway::verified_free_route_identity_for_config(route, candidate)
            else {
                continue;
            };
            if gateway
                .verified_free_route_identity(route, model)
                .ok()
                .as_deref()
                != Some(identity.as_str())
            {
                continue;
            }
            routes.push((gateway.clone(), route.clone(), model.clone(), identity));
            if routes.len() > 32 {
                return Err("verified_free_route_unavailable");
            }
        }
        routes.sort_by(|left, right| left.1.cmp(&right.1));
        Ok(routes)
    }

    fn configured_signed_rout_gateway(
        &self,
        require_global_selection: bool,
    ) -> Result<
        (
            std::sync::Arc<evohime_model_gateway::ModelGateway>,
            String,
            String,
            String,
        ),
        &'static str,
    > {
        use evohime_model_gateway::{providers::ProviderKind, ModelGateway};
        let config = self
            .gateway_config
            .read()
            .map_err(|_| "verified_free_route_unavailable")?;
        let config = config.as_ref().ok_or("verified_free_route_unavailable")?;
        if config.default_route.is_empty() || config.default_route.len() > 128 {
            return Err("verified_free_route_unavailable");
        }
        let route = config.default_route.clone();
        let candidate = config
            .routes
            .get(&route)
            .ok_or("verified_free_route_unavailable")?;
        if !candidate.configured()
            || candidate.provider != ProviderKind::OpenAICompatible
            || candidate.provider_profile_id.map(|p| p.as_str()) != Some("rout")
        {
            return Err("verified_free_route_unavailable");
        }
        if candidate.literouter.model != "qwen/qwen4-35b" {
            return Err("verified_free_route_unavailable");
        }
        let model = candidate.literouter.model.clone();
        if require_global_selection
            && self
                .selected_model
                .get()
                .is_some_and(|selected| selected.as_ref() != model.as_str())
        {
            return Err("verified_free_route_unavailable");
        }
        let identity = ModelGateway::verified_free_route_identity_for_config(&route, candidate)
            .map_err(|_| "verified_free_route_unavailable")?;
        let shared = self
            .shared_gateway
            .as_ref()
            .ok_or("verified_free_route_unavailable")?;
        let gateway = shared
            .read()
            .map_err(|_| "verified_free_route_unavailable")?
            .clone();
        if gateway.default_route_id() != route
            || gateway
                .verified_free_route_identity(&route, &model)
                .ok()
                .as_deref()
                != Some(&identity)
        {
            return Err("verified_free_route_unavailable");
        }
        Ok((gateway, route, model, identity))
    }
    pub(crate) fn configured_followup_authority_gateway(
        &self,
        authority: &crate::local_assistant_followup::Authority,
    ) -> Result<SignedOrdinaryRoute, &'static str> {
        let candidate =
            if crate::local_assistant_selected_seed::seed(&authority.origin_task_id).is_some() {
                self.configured_signed_ordinary_gateway(&authority.route)?
            } else {
                self.configured_signed_followup_gateway()?
            };
        if candidate.1 != authority.route
            || candidate.2 != authority.model
            || candidate.3 != authority.route_identity
        {
            return Err("verified_free_route_unavailable");
        }
        Ok(candidate)
    }

    pub(crate) fn signed_followup_liveness(
        &self,
        a: &crate::local_assistant_followup::Authority,
        chat: &str,
        project_scope: crate::local_assistant_followup::LivenessProject<'_>,
        source: std::sync::Arc<evohime_model_gateway::ModelGateway>,
    ) -> Result<crate::local_assistant_followup::Liveness, &'static str> {
        let shared = self
            .shared_gateway
            .clone()
            .ok_or("verified_free_route_unavailable")?;
        let config = self.gateway_config.clone();
        let selection = self.selected_model.clone();
        let a = a.clone();
        let version = project_scope.project_version;
        let (chat, project, digest, workspace) = (
            chat.to_owned(),
            project_scope.project_id.to_owned(),
            project_scope.identity_digest.to_owned(),
            project_scope.workspace_path.to_owned(),
        );
        let journal = self.journal.clone();
        let gate: crate::local_assistant_followup::Liveness = std::sync::Arc::new(move || {
            let (shared, config, selection, source, a, chat, project, digest, workspace, journal) = (
                shared.clone(),
                config.clone(),
                selection.clone(),
                source.clone(),
                a.clone(),
                chat.clone(),
                project.clone(),
                digest.clone(),
                workspace.clone(),
                journal.clone(),
            );
            Box::pin(async move {
                let selected =
                    crate::local_assistant_selected_seed::seed(&a.origin_task_id).is_some();
                let current = || {
                    if !shared
                        .read()
                        .ok()
                        .is_some_and(|g| std::sync::Arc::ptr_eq(&g, &source))
                        || (!selected
                            && selection
                                .get()
                                .is_some_and(|selected| selected.as_ref() != a.model.as_str()))
                    {
                        return false;
                    }
                    let Ok(config) = config.read() else {
                        return false;
                    };
                    let Some(config) = config.as_ref() else {
                        return false;
                    };
                    if !selected && config.default_route != a.route {
                        return false;
                    }
                    config.routes.get(&a.route).is_some_and(|candidate|candidate.literouter.model==a.model&&evohime_model_gateway::ModelGateway::verified_free_route_identity_for_config(&a.route,candidate).ok().as_deref()==Some(a.route_identity.as_str()))
                };
                if !current() {
                    return false;
                }
                let db = journal.database().lock().await;
                if !project_create_control::project_admitted(db.connection(), &project)
                    .unwrap_or(false)
                {
                    return false;
                }
                let Some(record) = db.get_project(&project).ok().flatten() else {
                    return false;
                };
                let Ok(identity) =
                    crate::typed_agent_handoff_contract::resolve_project_identity(&record)
                else {
                    return false;
                };
                if record.workspace_path != workspace
                    || identity.identity_digest != digest
                    || identity.project_version != version
                {
                    return false;
                }
                let valid = crate::local_assistant_followup::lineage(
                    db.connection(),
                    &a,
                    &chat,
                    &project,
                    &digest,
                    version,
                    &crate::task_memory::project_scope_id(&workspace),
                ) && !crate::local_assistant_chat_lifecycle::admission_fenced(
                    db.connection(),
                    Some(&chat),
                    &a.origin_task_id,
                )
                .unwrap_or(true);
                drop(db);
                valid && current()
            })
        });
        Ok(gate)
    }
    pub(crate) fn signed_followup_gateway_current(
        &self,
        turn: &crate::ordinary_chat_turn_queue::Turn,
    ) -> bool {
        turn.signed_authority.as_ref().is_none_or(|a| {
            self.configured_followup_authority_gateway(a).is_ok_and(
                |(gateway, route, model, identity)| {
                    route == a.route
                        && model == a.model
                        && identity == a.route_identity
                        && crate::local_assistant_followup::gateway_unchanged(
                            &turn.task_id,
                            &gateway,
                        )
                        && gateway
                            .restricted_verified_free_route(&route, &model)
                            .is_ok()
                },
            )
        })
    }
    pub(crate) async fn refresh_signed_followup_gateway(
        &self,
        task: &str,
        a: &crate::local_assistant_followup::Authority,
    ) -> Result<(), &'static str> {
        let (gateway, route, model, identity) = self.configured_followup_authority_gateway(a)?;
        if route != a.route
            || model != a.model
            || identity != a.route_identity
            || !crate::local_assistant_followup::gateway_unchanged(task, &gateway)
        {
            return Err("verified_free_route_unavailable");
        }
        let guard = crate::local_assistant_followup::gateway_guard(task)
            .ok_or("verified_free_route_unavailable")?;
        gateway
            .refresh_verified_free_route_with_guard(&route, &model, guard)
            .await
            .map_err(|_| "verified_free_route_unavailable")?;
        let (current, cur_route, cur_model, cur_identity) =
            self.configured_followup_authority_gateway(a)?;
        if cur_route != route
            || cur_model != model
            || cur_identity != identity
            || !std::sync::Arc::ptr_eq(&gateway, &current)
        {
            return Err("verified_free_route_unavailable");
        }
        gateway
            .restricted_verified_free_route(&route, &model)
            .map_err(|_| "verified_free_route_unavailable")?;
        Ok(())
    }
    pub(super) async fn local_assistant_bridge(
        &self,
        request_id: &str,
        request: &generated::RemoteConversationChannelsCommand,
        client: Option<&AuthenticatedIpcClient>,
    ) -> Vec<u8> {
        let outcome = self
            .local_assistant_bridge_inner(request_id, request, client)
            .await;
        serde_json::to_vec(&match outcome {
            Ok(value) => json!({"request_id":request_id,"accepted":true,"result":value}),
            Err(code) => json!({"request_id":request_id,"accepted":false,"error_code":code}),
        })
        .unwrap_or_default()
    }

    async fn local_assistant_bridge_inner(
        &self,
        request_id: &str,
        request: &generated::RemoteConversationChannelsCommand,
        client: Option<&AuthenticatedIpcClient>,
    ) -> Result<Value, &'static str> {
        if !cfg!(windows) {
            return Err("local_assistant_unavailable");
        }
        let client = client.ok_or("permission_denied")?;
        if client.is_hive_daemon()
            || (client.client_role == "shell" && !client.owner_shell_verified)
            || (client.client_role == "cli"
                && !client
                    .client_capabilities
                    .iter()
                    .any(|value| value == "local-assistant-bridge-v1"))
        {
            return Err("permission_denied");
        }
        if request.schema_version != 1
            || request.payload.len() > local_assistant_payload_limit(&request.operation, client)
            || uuid::Uuid::parse_str(request_id).is_err()
            || uuid::Uuid::parse_str(&request.idempotency_key).is_err()
        {
            return Err("invalid_request");
        }
        if request
            .operation
            .starts_with("local_bridge.owner_snapshot_")
            && (client.client_role != "shell"
                || !client
                    .client_capabilities
                    .iter()
                    .any(|value| value == "local_assistant_ui_snapshot"))
        {
            return Err("permission_denied");
        }
        if request
            .operation
            .starts_with("local_bridge.owner_chat_lifecycle_")
            && (client.client_role != "shell"
                || !client
                    .client_capabilities
                    .iter()
                    .any(|value| value == "local_assistant_chat_lifecycle"))
        {
            return Err("permission_denied");
        }
        if request.operation.starts_with("local_bridge.owner_effect_")
            && (client.client_role != "shell"
                || !client.owner_shell_verified
                || !client
                    .client_capabilities
                    .iter()
                    .any(|value| value == OWNER_EFFECT_CAPABILITY))
        {
            return Err("permission_denied");
        }
        // Core grant and write-authority mutations share the journal's effect
        // coordinator. The gate is acquired before either SQLite mutex.
        // Ask/Full execution is disabled until the matching worker-side permit
        // and terminal receipt path is available.
        let _owner_effect_gate = if matches!(
            (client.client_role.as_str(), request.operation.as_str()),
            ("shell", "local_bridge.approve")
                | ("shell", "local_bridge.owner_update_scope")
                | ("shell", "local_bridge.revoke")
                | ("shell", "local_bridge.owner_write_commit")
                | ("shell", "local_bridge.owner_write_revoke")
                | ("shell", "local_bridge.owner_write_invalidate")
        ) {
            Some(
                tokio::time::timeout(
                    std::time::Duration::from_millis(2_000),
                    self.journal.owner_effect_gate().lock_owned(),
                )
                .await
                .map_err(|_| "effect_busy")?,
            )
        } else {
            None
        };
        if request.operation == "local_bridge.owner_antigravity_probe" {
            #[derive(serde::Deserialize)]
            #[serde(deny_unknown_fields)]
            struct MetadataRequest {
                operation: String,
            }
            if client.client_role != "shell"
                || !client.owner_shell_verified
                || !client
                    .client_capabilities
                    .iter()
                    .any(|value| value == "antigravity_metadata_probe_v1")
                || !client
                    .client_capabilities
                    .iter()
                    .any(|value| value == "antigravity_login_status_v1")
            {
                return Err("permission_denied");
            }
            if request.connection_id != "antigravity-metadata"
                || request.expected_version != 0
                || request.idempotency_key != request_id
                || !serde_json::from_slice::<MetadataRequest>(&request.payload)
                    .is_ok_and(|value| value.operation == "probe")
            {
                return Err("invalid_request");
            }
            return Ok(
                serde_json::json!({"status": crate::antigravity_acp_probe::probe_antigravity().await}),
            );
        }
        let id = request.connection_id.as_str();
        let key = request.idempotency_key.as_str();
        match (client.client_role.as_str(), request.operation.as_str()) {
            ("cli", "local_bridge.request") => {
                if !id.is_empty() || request.expected_version != 0 {
                    return Err("invalid_request");
                }
                let input: PairRequest =
                    serde_json::from_slice(&request.payload).map_err(|_| "invalid_request")?;
                let db = self.journal.database().lock().await;
                request_pairing(
                    db.connection(),
                    &input.public_key,
                    key,
                    crate::task_memory::now_millis() as i64,
                )
            }
            ("shell", "local_bridge.owner_list") => {
                if id != "local-assistant-list" || !request.payload.is_empty() {
                    return Err("invalid_request");
                }
                let settings = self
                    .journal
                    .hive_settings()
                    .await
                    .map_err(|_| "storage_failed")?;
                let projects = settings.projects().iter().filter(|project| project_scope(&settings,&project.project_id,false).is_ok())
                    .take(64).map(|project| json!({"project_id":project.project_id,"label":project.name.chars().take(80).collect::<String>()}))
                    .collect::<Vec<_>>();
                let db = self.journal.database().lock().await;
                let now = crate::task_memory::now_millis() as i64;
                let ids = store::local_assistant_ids(
                    db.connection(),
                    channel::MAX_LOCAL_ASSISTANT_GRANTS,
                )
                .map_err(|_| "storage_failed")?;
                let mut grants = Vec::new();
                for id in ids {
                    let (_, record) = load_connection(db.connection(), &id)?;
                    grants.push(projection(&record, now)?);
                }
                Ok(json!({"grants":grants,"projects":projects,"projects_bounded":true}))
            }
            ("shell", "local_bridge.approve") => {
                let input: ApproveRequest =
                    serde_json::from_slice(&request.payload).map_err(|_| "invalid_request")?;
                let settings_db = self.journal.settings_database().lock().await;
                let settings = read_settings_locked(settings_db.connection())?;
                let scope = approved_scope(&settings, &input)?;
                let db = self.journal.database().lock().await;
                let result = approve_pairing(
                    db.connection(),
                    id,
                    request.expected_version,
                    key,
                    &input.fingerprint,
                    &scope,
                    crate::task_memory::now_millis() as i64,
                )?;
                crate::owner_effect_coordinator::invalidate_connection(
                    db.connection(),
                    id,
                    "parent_grant_changed",
                    crate::task_memory::now_millis() as i64,
                )?;
                Ok(result)
            }
            ("shell", "local_bridge.owner_update_scope") => {
                let input: UpdateScopeRequest =
                    serde_json::from_slice(&request.payload).map_err(|_| "invalid_request")?;
                let input = ApproveRequest::from(input);
                let settings_db = self.journal.settings_database().lock().await;
                let settings = read_settings_locked(settings_db.connection())?;
                let scope = approved_scope(&settings, &input)?;
                let db = self.journal.database().lock().await;
                let result = update_grant_scope(
                    db.connection(),
                    id,
                    request.expected_version,
                    key,
                    &input.fingerprint,
                    &scope,
                    crate::task_memory::now_millis() as i64,
                )?;
                crate::owner_effect_coordinator::invalidate_connection(
                    db.connection(),
                    id,
                    "parent_grant_changed",
                    crate::task_memory::now_millis() as i64,
                )?;
                Ok(result)
            }
            ("shell", "local_bridge.revoke") => {
                if !request.payload.is_empty() {
                    return Err("invalid_request");
                }
                let db = self.journal.database().lock().await;
                let result = revoke_grant(
                    db.connection(),
                    id,
                    request.expected_version,
                    key,
                    crate::task_memory::now_millis() as i64,
                )?;
                crate::owner_effect_coordinator::invalidate_connection(
                    db.connection(),
                    id,
                    "parent_grant_revoked",
                    crate::task_memory::now_millis() as i64,
                )?;
                Ok(result)
            }
            ("shell", "local_bridge.owner_proposals") => {
                if id != "local-assistant-list"
                    || request.expected_version != 0
                    || !request.payload.is_empty()
                {
                    return Err("invalid_request");
                }
                let settings_db = self.journal.settings_database().lock().await;
                let settings = read_settings_locked(settings_db.connection())?;
                let db = self.journal.database().lock().await;
                let now = crate::task_memory::now_millis() as i64;
                let mut proposals = Vec::new();
                for grant in
                    store::local_assistant_ids(db.connection(), channel::MAX_LOCAL_ASSISTANT_GRANTS)
                        .map_err(|_| "storage_failed")?
                {
                    let (_, record) = load_connection(db.connection(), &grant)?;
                    if record.state != channel::ConnectionState::Active
                        || record.expires_at_ms <= now
                    {
                        continue;
                    }
                    let record = load_active_connection(db.connection(), &grant, now)?;
                    let scope = active_scope(&record, now)?;
                    if !scope.scope_kind.can_target_project()
                        || (scope.scope_kind.has_project()
                            && !project_binding_matches(&settings, &scope).unwrap_or(false))
                    {
                        continue;
                    }
                    let rows = store::local_assistant_proposals(db.connection(), &grant)
                        .map_err(|_| "storage_failed")?;
                    if rows.len() > store::MAX_LOCAL_PROPOSALS_PER_GRANT {
                        return Err("invalid_proposal_record");
                    }
                    for p in rows {
                        if !proposal_owned_by_scope(&p, &record, &scope) {
                            return Err("invalid_proposal_record");
                        }
                        proposals.push((p.state != "pending", p.updated_at_ms, p, record.revision));
                    }
                }
                proposals.sort_by(|a, b| {
                    a.0.cmp(&b.0)
                        .then_with(|| b.1.cmp(&a.1))
                        .then_with(|| a.2.connection_id.cmp(&b.2.connection_id))
                        .then_with(|| a.2.proposal_id.cmp(&b.2.proposal_id))
                });
                let proposals = proposals
                    .into_iter()
                    .take(64)
                    .map(|(_, _, p, version)| owner_proposal_projection(&p, version))
                    .collect::<Vec<_>>();
                Ok(json!({"proposals":proposals,"bounded":true}))
            }
            (
                "shell",
                operation @ ("local_bridge.owner_review_proposal"
                | "local_bridge.owner_dismiss_proposal"),
            ) => {
                let input: OwnerProposalRequest =
                    serde_json::from_slice(&request.payload).map_err(|_| "invalid_request")?;
                let settings_db = self.journal.settings_database().lock().await;
                let settings = read_settings_locked(settings_db.connection())?;
                let db = self.journal.database().lock().await;
                let now = crate::task_memory::now_millis() as i64;
                let record = load_active_connection(db.connection(), id, now)?;
                if request.expected_version != record.revision {
                    return Err("revision_conflict");
                }
                let scope = active_scope(&record, now)?;
                let target = owner_proposal_target(
                    db.connection(),
                    &record,
                    &settings,
                    &scope,
                    &input.proposal_id,
                    input.project_id.as_deref(),
                )?;
                apply_targeted_proposal_intent(
                    db.connection(),
                    &record,
                    &scope,
                    &target,
                    &input.proposal_id,
                    ProposalIntent::Resolve(if operation == "local_bridge.owner_review_proposal" {
                        "reviewed"
                    } else {
                        "dismissed"
                    }),
                    now,
                )
            }
            (
                "cli",
                operation @ ("local_bridge.submit_proposal"
                | "local_bridge.get_proposal_status"
                | "local_bridge.cancel_proposal"),
            ) => {
                let (proposal_id, goal, signature, project_id) =
                    if operation == "local_bridge.submit_proposal" {
                        let input: SubmitProposalRequest = serde_json::from_slice(&request.payload)
                            .map_err(|_| "invalid_request")?;
                        if !valid_goal(&input.goal) {
                            return Err("invalid_request");
                        }
                        (
                            input.proposal_id,
                            Some(input.goal),
                            input.signature,
                            input.project_id,
                        )
                    } else {
                        let input: SignedProposalRequest = serde_json::from_slice(&request.payload)
                            .map_err(|_| "invalid_request")?;
                        (input.proposal_id, None, input.signature, input.project_id)
                    };
                if !valid_proposal_id(&proposal_id) {
                    return Err("invalid_request");
                }
                let digest = goal
                    .as_ref()
                    .map(|g| crate::sha256_hex(g.as_bytes()))
                    .unwrap_or_default();
                let nonce = take_nonce(&client.client_id, id)?;
                // Keep the canonical project settings stable until the proposal
                // transaction commits; no provider/model/tool call is made.
                let settings_db = self.journal.settings_database().lock().await;
                let settings = read_settings_locked(settings_db.connection())?;
                let db = self.journal.database().lock().await;
                let now = crate::task_memory::now_millis() as i64;
                let record = load_active_connection(db.connection(), id, now)?;
                let scope = active_scope(&record, now)?;
                if !scope.scope_kind.can_target_project() || !scope.allow_proposals {
                    return Err("permission_denied");
                }
                if request.expected_version != record.revision {
                    return Err("revision_conflict");
                }
                let proof = SignedProposal {
                    operation,
                    proposal_id: &proposal_id,
                    goal_sha256: &digest,
                    signature: &signature,
                };
                if scope.scope_kind.has_all_projects() {
                    verify_project_signature(
                        &record,
                        &client.client_id,
                        request_id,
                        &nonce,
                        project_id.as_deref().ok_or("project_id_required")?,
                        &proof,
                        now,
                    )?;
                } else {
                    if project_id.is_some() {
                        return Err("unexpected_project_id");
                    }
                    verify_proposal_signature(
                        &record,
                        &client.client_id,
                        request_id,
                        &nonce,
                        &proof,
                        now,
                    )?;
                }
                let target = target_project_scope(&settings, &scope, project_id.as_deref())?;
                status_admitted(id)?;
                let intent = if let Some(goal) = goal.as_deref() {
                    ProposalIntent::Submit(goal)
                } else if operation == "local_bridge.cancel_proposal" {
                    ProposalIntent::Resolve("cancelled")
                } else {
                    ProposalIntent::Inspect
                };
                apply_targeted_proposal_intent(
                    db.connection(),
                    &record,
                    &scope,
                    &target,
                    &proposal_id,
                    intent,
                    now,
                )
            }
            ("cli", "local_bridge.challenge") => {
                if !request.payload.is_empty() || request.expected_version != 0 {
                    return Err("invalid_request");
                }
                let record = {
                    let db = self.journal.database().lock().await;
                    load_active_connection(
                        db.connection(),
                        id,
                        crate::task_memory::now_millis() as i64,
                    )?
                };
                let scope = active_scope(&record, crate::task_memory::now_millis() as i64)?;
                if scope.scope_kind == GrantScopeKind::Project {
                    let settings = self
                        .journal
                        .hive_settings()
                        .await
                        .map_err(|_| "storage_failed")?;
                    if !project_binding_matches(&settings, &scope)? {
                        return Err("project_binding_changed");
                    }
                }
                let value = evohime_desktop_ipc::session::SessionSecret::generate()
                    .map_err(|_| "nonce_unavailable")?
                    .expose()
                    .to_owned();
                let mut pending = nonces().lock().map_err(|_| "nonce_unavailable")?;
                let now = crate::task_memory::now_millis() as i64;
                active_scope(&record, now)?;
                pending.retain(|_, nonce| nonce.expires_at_ms > now);
                let nonce_key = (client.client_id.clone(), id.to_owned());
                if !pending.contains_key(&nonce_key) && pending.len() >= MAX_NONCES {
                    return Err("nonce_capacity");
                }
                pending.insert(
                    nonce_key,
                    Nonce {
                        value: value.clone(),
                        grant_version: record.revision,
                        expires_at_ms: now.saturating_add(NONCE_TTL_MS),
                    },
                );
                Ok(
                    json!({"connection_id":id,"version":record.revision,"nonce":value,"expires_at_ms":now.saturating_add(NONCE_TTL_MS)}),
                )
            }
            ("cli", "local_bridge.inventory") => {
                let input: StatusRequest =
                    serde_json::from_slice(&request.payload).map_err(|_| "invalid_request")?;
                if input.project_id.is_some() {
                    return Err("unexpected_project_id");
                }
                let nonce = take_nonce(&client.client_id, id)?;
                let record = {
                    let db = self.journal.database().lock().await;
                    load_active_connection(
                        db.connection(),
                        id,
                        crate::task_memory::now_millis() as i64,
                    )?
                };
                let now = crate::task_memory::now_millis() as i64;
                let scope = active_scope(&record, now)?;
                if !scope.scope_kind.has_inventory() {
                    return Err("permission_denied");
                }
                if request.expected_version != record.revision {
                    return Err("revision_conflict");
                }
                // The operation itself is signed. Neither a legacy status proof
                // nor a proposal proof can be reused for a broader inventory read.
                verify_proposal_signature(
                    &record,
                    &client.client_id,
                    request_id,
                    &nonce,
                    &SignedProposal {
                        operation: "local_bridge.inventory",
                        proposal_id: "",
                        goal_sha256: "",
                        signature: &input.signature,
                    },
                    now,
                )?;
                status_admitted(id)?;
                let snapshot = self
                    .hive_state_snapshot_with_options(false)
                    .await
                    .map_err(|_| "status_unavailable")?;
                // Recheck authoritative settings and the revoked/expired grant
                // together after awaiting the runtime snapshot. No mutation.
                let settings_db = self.journal.settings_database().lock().await;
                let settings = read_settings_locked(settings_db.connection())?;
                let db = self.journal.database().lock().await;
                let observed_at_ms = crate::task_memory::now_millis() as i64;
                let current = load_active_connection(db.connection(), id, observed_at_ms)?;
                if current != record || active_scope(&current, observed_at_ms)? != scope {
                    return Err("grant_not_active");
                }
                inventory_projection(&settings, &snapshot, observed_at_ms)
            }
            ("cli", "local_bridge.project_inventory") => {
                let input: StatusRequest =
                    serde_json::from_slice(&request.payload).map_err(|_| "invalid_request")?;
                if input.project_id.is_some() {
                    return Err("unexpected_project_id");
                }
                let nonce = take_nonce(&client.client_id, id)?;
                let record = {
                    let db = self.journal.database().lock().await;
                    load_active_connection(
                        db.connection(),
                        id,
                        crate::task_memory::now_millis() as i64,
                    )?
                };
                let now = crate::task_memory::now_millis() as i64;
                let scope = active_scope(&record, now)?;
                if !scope.scope_kind.has_all_projects() {
                    return Err("permission_denied");
                }
                if request.expected_version != record.revision {
                    return Err("revision_conflict");
                }
                verify_proposal_signature(
                    &record,
                    &client.client_id,
                    request_id,
                    &nonce,
                    &SignedProposal {
                        operation: "local_bridge.project_inventory",
                        proposal_id: "",
                        goal_sha256: "",
                        signature: &input.signature,
                    },
                    now,
                )?;
                status_admitted(id)?;
                let mut result =
                    chat_control::project_inventory(self, |db| authorize_full_grant(db, &record))
                        .await?;
                // This reports the fixed supported route and the current grant's
                // task scope, not shell membership or an admission promise.
                result["ordinary_task_settings"] = chat_control::effective_task_settings();
                result["ordinary_task_scope_allowed"] = json!(scope.allow_ordinary_tasks);
                let readback_supported = client.has_capability(CHAT_READBACK_CAPABILITY);
                result["ordinary_chat_readback_supported"] = json!(readback_supported);
                result["ordinary_chat_readback_scope_allowed"] =
                    json!(readback_supported && scope.allow_ordinary_chat_readback);
                if selected_seed_negotiated(client) {
                    result["ordinary_task_selected_scope_allowed"] = json!(false);
                }
                if scope.allow_ordinary_tasks {
                    // Recheck the exact grant after the inventory await, and
                    // before exposing even this narrow diagnostic.
                    let db = self.journal.database().lock().await;
                    authorize_ordinary_task_grant(db.connection(), &record)?;
                    let selected_scope =
                        scope.allow_ordinary_task_selected && selected_seed_negotiated(client);
                    if selected_seed_negotiated(client) {
                        result["ordinary_task_selected_scope_allowed"] = json!(selected_scope);
                    }
                    let catalog =
                        chat_control::ordinary_route_catalog_snapshot(self, selected_scope);
                    result["ordinary_route_catalog"] =
                        chat_control::ordinary_legacy_route_catalog_snapshot(
                            self,
                            selected_scope,
                            &catalog,
                        );
                    result["ordinary_route_catalog_v2"] = catalog;
                }
                project_signed_followup_scope(
                    &mut result,
                    scope.allow_ordinary_tasks,
                    signed_followup_negotiated(client),
                    crate::local_assistant_followup::owner_ready()
                        && self.configured_signed_followup_gateway().is_ok(),
                );
                if client.has_capability(SELECTED_FOLLOWUP_CAPABILITY) {
                    let allowed = scope.allow_ordinary_tasks
                        && scope.allow_ordinary_task_selected
                        && signed_followup_negotiated(client)
                        && selected_seed_negotiated(client);
                    result["ordinary_selected_followup_status_scope_allowed"] = json!(allowed);
                    result["ordinary_selected_followup_scope_allowed"] = json!(
                        allowed
                            && crate::local_assistant_followup::selected_owner_ready(
                                &self.core_instance_id
                            )
                            && self
                                .configured_signed_ordinary_gateways()
                                .is_ok_and(|routes| !routes.is_empty())
                    );
                }
                result["chat_management_scope_allowed"] = json!(scope.allow_chat_management);
                result["chat_deletion_scope_allowed"] = json!(scope.allow_chat_deletion);
                result["ordinary_project_create_status_scope_allowed"] =
                    json!(scope.allow_project_create);
                result["ordinary_project_create_scope_allowed"] =
                    json!(scope.allow_project_create && project_create_control::owner_ready());
                Ok(result)
            }
            ("cli", "local_bridge.ordinary_project_create") => {
                let input: project_create_control::CreateRequest =
                    serde_json::from_slice(&request.payload).map_err(|_| "invalid_request")?;
                let digest = project_create_control::request_digest(&input)?;
                let nonce = take_nonce(&client.client_id, id)?;
                let record = {
                    let db = self.journal.database().lock().await;
                    load_active_connection(
                        db.connection(),
                        id,
                        crate::task_memory::now_millis() as i64,
                    )?
                };
                let now = crate::task_memory::now_millis() as i64;
                let scope = active_scope(&record, now)?;
                if !scope.scope_kind.has_all_projects() || !scope.allow_project_create {
                    return Err("permission_denied");
                }
                if request.expected_version != record.revision {
                    return Err("revision_conflict");
                }
                verify_proposal_signature(
                    &record,
                    &client.client_id,
                    request_id,
                    &nonce,
                    &SignedProposal {
                        operation: "local_bridge.ordinary_project_create",
                        proposal_id: &input.operation_id,
                        goal_sha256: &digest,
                        signature: &input.signature,
                    },
                    now,
                )?;
                status_admitted(id)?;
                project_create_control::submit(self, &record, &input, &digest).await
            }
            ("cli", "local_bridge.ordinary_project_create_status") => {
                let input: project_create_control::StatusRequest =
                    serde_json::from_slice(&request.payload).map_err(|_| "invalid_request")?;
                if input.schema_version != 1 || !valid_proposal_id(&input.operation_id) {
                    return Err("invalid_request");
                }
                let nonce = take_nonce(&client.client_id, id)?;
                let record = {
                    let db = self.journal.database().lock().await;
                    load_active_connection(
                        db.connection(),
                        id,
                        crate::task_memory::now_millis() as i64,
                    )?
                };
                let now = crate::task_memory::now_millis() as i64;
                let scope = active_scope(&record, now)?;
                if !scope.scope_kind.has_all_projects() || !scope.allow_project_create {
                    return Err("permission_denied");
                }
                if request.expected_version != record.revision {
                    return Err("revision_conflict");
                }
                verify_proposal_signature(
                    &record,
                    &client.client_id,
                    request_id,
                    &nonce,
                    &SignedProposal {
                        operation: "local_bridge.ordinary_project_create_status",
                        proposal_id: &input.operation_id,
                        goal_sha256: "",
                        signature: &input.signature,
                    },
                    now,
                )?;
                status_admitted(id)?;
                project_create_control::status(self, &record, &input.operation_id).await
            }
            ("cli", "local_bridge.control_task_submit") => {
                let input: OrdinaryTaskRequest =
                    serde_json::from_slice(&request.payload).map_err(|_| "invalid_request")?;
                if !valid_proposal_id(&input.operation_id) || !valid_goal(&input.goal) {
                    return Err("invalid_request");
                }
                let nonce = take_nonce(&client.client_id, id)?;
                let record = {
                    let db = self.journal.database().lock().await;
                    load_active_connection(
                        db.connection(),
                        id,
                        crate::task_memory::now_millis() as i64,
                    )?
                };
                let now = crate::task_memory::now_millis() as i64;
                let scope = active_scope(&record, now)?;
                if !scope.scope_kind.has_all_projects() || !scope.allow_ordinary_tasks {
                    return Err("permission_denied");
                }
                if request.expected_version != record.revision {
                    return Err("revision_conflict");
                }
                verify_project_signature(
                    &record,
                    &client.client_id,
                    request_id,
                    &nonce,
                    &input.project_id,
                    &SignedProposal {
                        operation: "local_bridge.control_task_submit",
                        proposal_id: &input.operation_id,
                        goal_sha256: &crate::sha256_hex(input.goal.as_bytes()),
                        signature: &input.signature,
                    },
                    now,
                )?;
                status_admitted(id)?;
                chat_control::submit(
                    self,
                    &record,
                    &input.project_id,
                    &input.operation_id,
                    &input.goal,
                )
                .await
            }
            ("cli", "local_bridge.control_task_submit_selected") => {
                if !selected_seed_negotiated(client) {
                    return Err("permission_denied");
                }
                let input: SelectedOrdinaryTaskRequest =
                    serde_json::from_slice(&request.payload).map_err(|_| "invalid_request")?;
                if !valid_proposal_id(&input.operation_id) || !valid_goal(&input.goal) {
                    return Err("invalid_request");
                }
                let digest = input.settings.signed_intent_digest(&input.goal)?;
                if input.settings.permission_mode
                    != crate::local_assistant_selected_seed::PermissionSelection::ReadOnly
                    && (!selected_permission_modes_negotiated(client)
                        || !crate::local_assistant_selected_seed::owner_mode_ready(
                            &self.core_instance_id,
                        ))
                {
                    return Err("permission_denied");
                }
                let nonce = take_nonce(&client.client_id, id)?;
                let record = {
                    let db = self.journal.database().lock().await;
                    let record = load_active_connection(
                        db.connection(),
                        id,
                        crate::task_memory::now_millis() as i64,
                    )?;
                    selected_task_mode_grant_allows(
                        db.connection(),
                        &record,
                        input.settings.permission_mode,
                    )?;
                    record
                };
                if request.expected_version != record.revision {
                    return Err("revision_conflict");
                }
                verify_project_signature(
                    &record,
                    &client.client_id,
                    request_id,
                    &nonce,
                    &input.project_id,
                    &SignedProposal {
                        operation: "local_bridge.control_task_submit_selected",
                        proposal_id: &input.operation_id,
                        goal_sha256: &digest,
                        signature: &input.signature,
                    },
                    crate::task_memory::now_millis() as i64,
                )?;
                status_admitted(id)?;
                chat_control::submit_selected(
                    self,
                    &record,
                    &input.project_id,
                    &input.operation_id,
                    &input.goal,
                    input.settings,
                )
                .await
            }
            ("cli", "local_bridge.control_task_status") => {
                let input: OrdinaryTaskStatusRequest =
                    serde_json::from_slice(&request.payload).map_err(|_| "invalid_request")?;
                if !valid_proposal_id(&input.operation_id) {
                    return Err("invalid_request");
                }
                let nonce = take_nonce(&client.client_id, id)?;
                let record = {
                    let db = self.journal.database().lock().await;
                    load_active_connection(
                        db.connection(),
                        id,
                        crate::task_memory::now_millis() as i64,
                    )?
                };
                let now = crate::task_memory::now_millis() as i64;
                let scope = active_scope(&record, now)?;
                if !scope.scope_kind.has_all_projects() || !scope.allow_ordinary_tasks {
                    return Err("permission_denied");
                }
                if request.expected_version != record.revision {
                    return Err("revision_conflict");
                }
                verify_project_signature(
                    &record,
                    &client.client_id,
                    request_id,
                    &nonce,
                    &input.project_id,
                    &SignedProposal {
                        operation: "local_bridge.control_task_status",
                        proposal_id: &input.operation_id,
                        goal_sha256: "",
                        signature: &input.signature,
                    },
                    now,
                )?;
                status_admitted(id)?;
                chat_control::status(self, &record, &input.project_id, &input.operation_id).await
            }
            (
                "cli",
                "local_bridge.control_task_enqueue" | "local_bridge.control_task_enqueue_selected",
            ) => {
                let selected = request.operation == "local_bridge.control_task_enqueue_selected";
                if !signed_followup_negotiated(client)
                    || (selected
                        && (!client.has_capability(SELECTED_FOLLOWUP_CAPABILITY)
                            || !selected_seed_negotiated(client)))
                {
                    return Err("permission_denied");
                }
                let input: FollowupRequest =
                    serde_json::from_slice(&request.payload).map_err(|_| "invalid_request")?;
                if !valid_proposal_id(&input.operation_id)
                    || !valid_goal(&input.goal)
                    || crate::local_assistant_followup::chat_seed(&input.chat_id).is_none()
                    || input.expected_model.is_some() != selected
                    || input.expected_model.as_deref().is_some_and(|model| {
                        !crate::local_assistant_selected_seed::valid_selected_model(model)
                    })
                {
                    return Err("invalid_request");
                }
                let nonce = take_nonce(&client.client_id, id)?;
                let record = {
                    let db = self.journal.database().lock().await;
                    load_active_connection(
                        db.connection(),
                        id,
                        crate::task_memory::now_millis() as i64,
                    )?
                };
                let now = crate::task_memory::now_millis() as i64;
                let scope = active_scope(&record, now)?;
                if !scope.scope_kind.has_all_projects()
                    || !scope.allow_ordinary_tasks
                    || (selected && !scope.allow_ordinary_task_selected)
                {
                    return Err("permission_denied");
                }
                if request.expected_version != record.revision {
                    return Err("revision_conflict");
                }
                // Canonical field order is explicit; never depend on map insertion.
                #[derive(Serialize)]
                struct Intent<'a> {
                    chat_id: &'a str,
                    goal_sha256: String,
                    #[serde(skip_serializing_if = "Option::is_none")]
                    expected_model: Option<&'a str>,
                }
                let intent = serde_json::to_vec(&Intent {
                    chat_id: &input.chat_id,
                    goal_sha256: crate::sha256_hex(input.goal.as_bytes()),
                    expected_model: input.expected_model.as_deref(),
                })
                .map_err(|_| "invalid_request")?;
                verify_project_signature(
                    &record,
                    &client.client_id,
                    request_id,
                    &nonce,
                    &input.project_id,
                    &SignedProposal {
                        operation: &request.operation,
                        proposal_id: &input.operation_id,
                        goal_sha256: &crate::sha256_hex(&intent),
                        signature: &input.signature,
                    },
                    now,
                )?;
                status_admitted(id)?;
                followup_control::submit(
                    self,
                    &record,
                    &input.project_id,
                    &input.chat_id,
                    &input.operation_id,
                    &input.goal,
                    input.expected_model.as_deref(),
                )
                .await
            }
            (
                "cli",
                "local_bridge.control_task_queue_status"
                | "local_bridge.control_task_queue_status_selected",
            ) => {
                let selected =
                    request.operation == "local_bridge.control_task_queue_status_selected";
                if !signed_followup_negotiated(client)
                    || (selected
                        && (!client.has_capability(SELECTED_FOLLOWUP_CAPABILITY)
                            || !selected_seed_negotiated(client)))
                {
                    return Err("permission_denied");
                }
                let input: FollowupStatusRequest =
                    serde_json::from_slice(&request.payload).map_err(|_| "invalid_request")?;
                if !valid_proposal_id(&input.operation_id)
                    || crate::local_assistant_followup::chat_seed(&input.chat_id).is_none()
                    || input.expected_model.is_some() != selected
                    || input.expected_model.as_deref().is_some_and(|model| {
                        !crate::local_assistant_selected_seed::valid_selected_model(model)
                    })
                {
                    return Err("invalid_request");
                }
                let nonce = take_nonce(&client.client_id, id)?;
                let record = {
                    let db = self.journal.database().lock().await;
                    load_active_connection(
                        db.connection(),
                        id,
                        crate::task_memory::now_millis() as i64,
                    )?
                };
                let now = crate::task_memory::now_millis() as i64;
                let scope = active_scope(&record, now)?;
                if !scope.scope_kind.has_all_projects()
                    || !scope.allow_ordinary_tasks
                    || (selected && !scope.allow_ordinary_task_selected)
                {
                    return Err("permission_denied");
                }
                if request.expected_version != record.revision {
                    return Err("revision_conflict");
                }
                let digest = if let Some(model) = input.expected_model.as_deref() {
                    #[derive(Serialize)]
                    struct Intent<'a> {
                        chat_id: &'a str,
                        expected_model: &'a str,
                    }
                    crate::sha256_hex(
                        &serde_json::to_vec(&Intent {
                            chat_id: &input.chat_id,
                            expected_model: model,
                        })
                        .map_err(|_| "invalid_request")?,
                    )
                } else {
                    crate::sha256_hex(input.chat_id.as_bytes())
                };
                verify_project_signature(
                    &record,
                    &client.client_id,
                    request_id,
                    &nonce,
                    &input.project_id,
                    &SignedProposal {
                        operation: &request.operation,
                        proposal_id: &input.operation_id,
                        goal_sha256: &digest,
                        signature: &input.signature,
                    },
                    now,
                )?;
                status_admitted(id)?;
                followup_control::status(
                    self,
                    &record,
                    &input.project_id,
                    &input.chat_id,
                    &input.operation_id,
                    input.expected_model.as_deref(),
                )
                .await
            }
            (
                "shell",
                "local_bridge.owner_native_hello_v2"
                | "local_bridge.owner_native_prepare_v2"
                | "local_bridge.owner_native_commit_v2"
                | "local_bridge.owner_native_cancel_v2",
            ) => {
                if !client.owner_shell_verified
                    || client.is_hive_daemon()
                    || !client.has_capability("ordinary_chat_turn_queue")
                    || !client.has_capability("ordinary_chat_native_owner_v2")
                    || !self
                        .journal
                        .owner_shell_is_live(&client.connection_generation)
                    || id != "local-assistant-ordinary-queue"
                    || request.expected_version != 0
                {
                    return Err("permission_denied");
                }
                if request.operation == "local_bridge.owner_native_hello_v2" {
                    if !request.payload.is_empty() {
                        return Err("invalid_request");
                    }
                    crate::ordinary_chat_turn_queue::native_hello_v2(
                        &self.journal,
                        &client.connection_generation,
                    )
                    .await
                } else if request.operation == "local_bridge.owner_native_cancel_v2" {
                    let input =
                        serde_json::from_slice(&request.payload).map_err(|_| "invalid_request")?;
                    crate::ordinary_chat_turn_queue::native_cancel_v2(
                        &self.journal,
                        &client.connection_generation,
                        input,
                    )
                    .await
                } else if request.operation == "local_bridge.owner_native_prepare_v2" {
                    let input: crate::ordinary_chat_turn_queue::NativePrepareV2 =
                        serde_json::from_slice(&request.payload).map_err(|_| "invalid_request")?;
                    if input.private_chat_context_id.is_some()
                        && !client.has_capability("ordinary_chat_native_private_context_v1")
                    {
                        return Err("permission_denied");
                    }
                    crate::ordinary_chat_turn_queue::native_prepare_v2(
                        &self.journal,
                        &client.connection_generation,
                        input,
                    )
                    .await
                } else {
                    let input =
                        serde_json::from_slice(&request.payload).map_err(|_| "invalid_request")?;
                    let coordinator = self
                        .coordinator
                        .as_ref()
                        .ok_or("task_runtime_unavailable")?;
                    crate::ordinary_chat_turn_queue::native_commit_v2(
                        &self.journal,
                        coordinator,
                        &client.connection_generation,
                        input,
                    )
                    .await
                }
            }
            ("shell", "local_bridge.owner_queue_poll") => {
                if !client
                    .client_capabilities
                    .iter()
                    .any(|cap| cap == "ordinary_chat_turn_queue")
                    || id != "local-assistant-ordinary-queue"
                    || request.expected_version != 0
                    || !request.payload.is_empty()
                {
                    return Err("invalid_request");
                }
                let coordinator = self
                    .coordinator
                    .as_ref()
                    .ok_or("task_runtime_unavailable")?;
                if client
                    .client_capabilities
                    .iter()
                    .any(|cap| cap == "ordinary_chat_signed_followup")
                {
                    crate::local_assistant_followup::owner_seen()
                }
                let supports_selected_followup = client
                    .has_capability(SELECTED_FOLLOWUP_CAPABILITY)
                    && client.owner_shell_verified
                    && !client.is_hive_daemon()
                    && self
                        .journal
                        .owner_shell_is_live(&client.connection_generation);
                if supports_selected_followup {
                    crate::local_assistant_followup::selected_owner_seen(&self.core_instance_id);
                }
                crate::ordinary_chat_turn_queue::owner_poll(
                    &self.journal,
                    coordinator,
                    &client.connection_generation,
                    self,
                    client
                        .client_capabilities
                        .iter()
                        .any(|cap| cap == "ordinary_chat_signed_followup"),
                    supports_selected_followup,
                    client.has_capability("ordinary_chat_native_owner_v2")
                        && self
                            .journal
                            .owner_shell_is_live(&client.connection_generation),
                )
                .await
            }
            ("shell", "local_bridge.owner_queue_resume") => {
                if !client
                    .client_capabilities
                    .iter()
                    .any(|cap| cap == "ordinary_chat_turn_queue")
                    || id != "local-assistant-ordinary-queue"
                    || request.expected_version != 0
                {
                    return Err("invalid_request");
                }
                let input: crate::ordinary_chat_turn_queue::Resume =
                    serde_json::from_slice(&request.payload).map_err(|_| "invalid_request")?;
                let coordinator = self
                    .coordinator
                    .as_ref()
                    .ok_or("task_runtime_unavailable")?;
                crate::ordinary_chat_turn_queue::owner_resume(&self.journal, coordinator, input)
                    .await
            }
            ("shell", "local_bridge.owner_queue_ack") => {
                if !client
                    .client_capabilities
                    .iter()
                    .any(|cap| cap == "ordinary_chat_turn_queue")
                    || id != "local-assistant-ordinary-queue"
                    || request.expected_version != 0
                {
                    return Err("invalid_request");
                }
                let input: crate::ordinary_chat_turn_queue::OwnerAck =
                    serde_json::from_slice(&request.payload).map_err(|_| "invalid_request")?;
                // Native confirmations/status require the separately negotiated
                // native Main capability. A generic ordinary queue owner is
                // never a native authority.
                if input.is_native()
                    && (!client.has_capability("ordinary_chat_native_owner_v2")
                        || !self
                            .journal
                            .owner_shell_is_live(&client.connection_generation))
                {
                    return Err("permission_denied");
                }
                let coordinator = self
                    .coordinator
                    .as_ref()
                    .ok_or("task_runtime_unavailable")?;
                crate::ordinary_chat_turn_queue::owner_ack(
                    &self.journal,
                    coordinator,
                    &client.connection_generation,
                    input,
                    self,
                    client
                        .client_capabilities
                        .iter()
                        .any(|cap| cap == "ordinary_chat_signed_followup"),
                    client.has_capability(SELECTED_FOLLOWUP_CAPABILITY)
                        && client.owner_shell_verified
                        && !client.is_hive_daemon()
                        && self
                            .journal
                            .owner_shell_is_live(&client.connection_generation),
                )
                .await
            }
            ("shell", "local_bridge.owner_write_prepare") => {
                if !client
                    .client_capabilities
                    .iter()
                    .any(|cap| cap == OWNER_WRITE_POLICY_CAPABILITY)
                    || !valid_id(id)
                    || !valid_owner_policy_revision(request.expected_version)
                {
                    return Err("permission_denied");
                }
                #[derive(Deserialize)]
                #[serde(deny_unknown_fields)]
                struct Input {
                    project_id: String,
                }
                let input: Input =
                    serde_json::from_slice(&request.payload).map_err(|_| "invalid_request")?;
                let db = self.journal.database().lock().await;
                let mut challenges = owner_write_challenges()
                    .lock()
                    .map_err(|_| "storage_failed")?;
                challenges.prepare(
                    &db,
                    client,
                    id,
                    request.expected_version,
                    &input.project_id,
                    || crate::task_memory::now_millis() as i64,
                )
            }
            ("shell", "local_bridge.owner_write_commit") => {
                if !client
                    .client_capabilities
                    .iter()
                    .any(|cap| cap == OWNER_WRITE_POLICY_CAPABILITY)
                    || !valid_id(id)
                    || !valid_owner_policy_revision(request.expected_version)
                {
                    return Err("permission_denied");
                }
                let input: write_grant::Confirm =
                    serde_json::from_slice(&request.payload).map_err(|_| "invalid_request")?;
                let project_id = input.policy.project_id.clone();
                let db = self.journal.database().lock().await;
                let mut challenges = owner_write_challenges()
                    .lock()
                    .map_err(|_| "storage_failed")?;
                let result =
                    challenges.confirm(&db, client, id, request.expected_version, input, || {
                        crate::task_memory::now_millis() as i64
                    })?;
                crate::owner_effect_coordinator::invalidate_project(
                    db.connection(),
                    &project_id,
                    "write_policy_changed",
                    crate::task_memory::now_millis() as i64,
                )?;
                Ok(result)
            }
            ("shell", "local_bridge.owner_write_revoke") => {
                if !client
                    .client_capabilities
                    .iter()
                    .any(|cap| cap == OWNER_WRITE_POLICY_CAPABILITY)
                    || !valid_id(id)
                    || !valid_owner_policy_revision(request.expected_version)
                {
                    return Err("permission_denied");
                }
                #[derive(Deserialize)]
                #[serde(deny_unknown_fields)]
                struct Input {
                    fingerprint: String,
                    project_id: String,
                }
                let input: Input =
                    serde_json::from_slice(&request.payload).map_err(|_| "invalid_request")?;
                let db = self.journal.database().lock().await;
                let result = write_grant::revoke(
                    &db,
                    client,
                    id,
                    &input.fingerprint,
                    &input.project_id,
                    request.expected_version,
                    crate::task_memory::now_millis() as i64,
                )?;
                crate::owner_effect_coordinator::invalidate_project(
                    db.connection(),
                    &input.project_id,
                    "write_grant_revoked",
                    crate::task_memory::now_millis() as i64,
                )?;
                Ok(result)
            }
            ("shell", "local_bridge.owner_write_invalidate") => {
                if !client
                    .client_capabilities
                    .iter()
                    .any(|cap| cap == OWNER_WRITE_POLICY_CAPABILITY)
                    || !valid_project_id(id)
                    || !valid_owner_policy_revision(request.expected_version)
                {
                    return Err("permission_denied");
                }
                #[derive(Deserialize)]
                #[serde(deny_unknown_fields)]
                struct Input {
                    expected_digest: String,
                }
                let input: Input =
                    serde_json::from_slice(&request.payload).map_err(|_| "invalid_request")?;
                let db = self.journal.database().lock().await;
                let revision = write_grant::invalidate(
                    &db,
                    client,
                    id,
                    request.expected_version,
                    &input.expected_digest,
                    crate::task_memory::now_millis() as i64,
                )?;
                crate::owner_effect_coordinator::invalidate_project(
                    db.connection(),
                    id,
                    "write_policy_invalidated",
                    crate::task_memory::now_millis() as i64,
                )?;
                Ok(
                    json!({"schema_version":1,"state":"invalidated","project_id":id,"policy_revision":revision,"write_execution_available":false}),
                )
            }
            ("shell", "local_bridge.owner_write_inspect") => {
                if !client
                    .client_capabilities
                    .iter()
                    .any(|cap| cap == OWNER_WRITE_POLICY_CAPABILITY)
                    || !valid_id(id)
                    || request.expected_version != 0
                {
                    return Err("permission_denied");
                }
                #[derive(Deserialize)]
                #[serde(deny_unknown_fields)]
                struct Input {
                    fingerprint: String,
                    project_id: String,
                }
                let input: Input =
                    serde_json::from_slice(&request.payload).map_err(|_| "invalid_request")?;
                let db = self.journal.database().lock().await;
                write_grant::inspect(
                    &db,
                    client,
                    id,
                    &input.fingerprint,
                    &input.project_id,
                    crate::task_memory::now_millis() as i64,
                )
            }
            ("shell", "local_bridge.owner_effect_poll") => {
                if request.expected_version != 0 {
                    return Err("invalid_request");
                }
                let input: crate::owner_effect_coordinator::OwnerEffectPollTarget =
                    serde_json::from_slice(&request.payload).map_err(|_| "invalid_request")?;
                let db = self.journal.database().lock().await;
                crate::owner_effect_coordinator::poll(
                    &self.journal,
                    &db,
                    client,
                    id,
                    &input,
                    crate::task_memory::now_millis() as i64,
                )
            }
            ("shell", "local_bridge.owner_effect_ack") => {
                let parent_revision = request.expected_version;
                if parent_revision == 0 {
                    return Err("invalid_request");
                }
                let input: crate::owner_effect_coordinator::OwnerEffectAck =
                    serde_json::from_slice(&request.payload).map_err(|_| "invalid_request")?;
                let db = self.journal.database().lock().await;
                crate::owner_effect_coordinator::acknowledge(
                    &self.journal,
                    &db,
                    client,
                    id,
                    parent_revision,
                    input,
                    crate::task_memory::now_millis() as i64,
                )
            }
            ("shell", "local_bridge.owner_effect_inspect") => {
                #[derive(Deserialize)]
                #[serde(deny_unknown_fields)]
                struct Inspect {
                    effect_id: String,
                    request_digest: String,
                }
                if request.expected_version != 0 {
                    return Err("invalid_request");
                }
                let input: Inspect =
                    serde_json::from_slice(&request.payload).map_err(|_| "invalid_request")?;
                let db = self.journal.database().lock().await;
                crate::owner_effect_coordinator::inspect(
                    &self.journal,
                    &db,
                    client,
                    id,
                    &input.effect_id,
                    &input.request_digest,
                )
            }
            ("shell", "local_bridge.owner_task_requests") => {
                if id != "local-assistant-list"
                    || request.expected_version != 0
                    || !request.payload.is_empty()
                {
                    return Err("invalid_request");
                }
                chat_control::owner_request(
                    self,
                    &client.connection_generation,
                    selected_seed_negotiated(client),
                    selected_permission_modes_negotiated(client),
                )
                .await
            }
            ("shell", "local_bridge.owner_task_ack") => {
                let input: chat_control::Acknowledge =
                    serde_json::from_slice(&request.payload).map_err(|_| "invalid_request")?;
                chat_control::owner_ack(
                    self,
                    &client.connection_generation,
                    id,
                    request.expected_version,
                    input,
                    selected_seed_negotiated(client),
                    selected_permission_modes_negotiated(client),
                )
                .await
            }
            (
                "shell",
                operation @ ("local_bridge.owner_project_root_status"
                | "local_bridge.owner_project_root_approve"
                | "local_bridge.owner_project_root_revoke"),
            ) => {
                if !project_create_control::OWNER_ROOT_CAPABILITY_ENABLED
                    || !client.has_capability(project_create_control::OWNER_ROOT_CAPABILITY)
                    || !client.has_capability("ordinary_project_create_queue")
                    || !client.owner_shell_verified
                    || id != "local-assistant-ordinary-queue"
                    || request.expected_version != 0
                    || !self
                        .journal
                        .owner_shell_is_live(&client.connection_generation)
                {
                    return Err("permission_denied");
                }
                match operation {
                    "local_bridge.owner_project_root_status" => {
                        let input: project_create_control::RootStatus =
                            serde_json::from_slice(&request.payload)
                                .map_err(|_| "invalid_request")?;
                        project_create_control::owner_status(
                            self,
                            &client.connection_generation,
                            input,
                        )
                        .await
                    }
                    "local_bridge.owner_project_root_approve" => {
                        let input: project_create_control::RootApprove =
                            serde_json::from_slice(&request.payload)
                                .map_err(|_| "invalid_request")?;
                        project_create_control::owner_approve(
                            self,
                            &client.connection_generation,
                            input,
                        )
                        .await
                    }
                    "local_bridge.owner_project_root_revoke" => {
                        let input: project_create_control::RootRevoke =
                            serde_json::from_slice(&request.payload)
                                .map_err(|_| "invalid_request")?;
                        project_create_control::owner_revoke(
                            self,
                            &client.connection_generation,
                            input,
                        )
                        .await
                    }
                    _ => Err("invalid_request"),
                }
            }
            ("shell", "local_bridge.owner_project_create_poll") => {
                if !client.has_capability("ordinary_project_create_queue")
                    || id != "local-assistant-ordinary-queue"
                    || request.expected_version != 0
                    || !request.payload.is_empty()
                {
                    return Err("invalid_request");
                }
                project_create_control::owner_poll(
                    self,
                    &client.connection_generation,
                    project_create_control::OWNER_ROOT_CAPABILITY_ENABLED
                        && client.has_capability(project_create_control::OWNER_ROOT_CAPABILITY),
                )
                .await
            }
            ("shell", "local_bridge.owner_project_create_commit") => {
                if !client.has_capability("ordinary_project_create_queue")
                    || id != "local-assistant-ordinary-queue"
                    || request.expected_version != 0
                {
                    return Err("invalid_request");
                }
                let input: project_create_control::OwnerCommit =
                    serde_json::from_slice(&request.payload).map_err(|_| "invalid_request")?;
                project_create_control::owner_commit(
                    self,
                    &client.connection_generation,
                    project_create_control::OWNER_ROOT_CAPABILITY_ENABLED
                        && client.has_capability(project_create_control::OWNER_ROOT_CAPABILITY),
                    input,
                )
                .await
            }
            ("shell", "local_bridge.owner_project_create_ack") => {
                if !client.has_capability("ordinary_project_create_queue")
                    || id != "local-assistant-ordinary-queue"
                    || request.expected_version != 0
                {
                    return Err("invalid_request");
                }
                let input: project_create_control::OwnerAck =
                    serde_json::from_slice(&request.payload).map_err(|_| "invalid_request")?;
                project_create_control::owner_ack(
                    self,
                    &client.connection_generation,
                    project_create_control::OWNER_ROOT_CAPABILITY_ENABLED
                        && client.has_capability(project_create_control::OWNER_ROOT_CAPABILITY),
                    input,
                )
                .await
            }
            (
                "cli",
                operation @ ("local_bridge.ui_view_request" | "local_bridge.ui_view_receipt"),
            ) => {
                let (operation_id, target, signature) = if operation
                    == "local_bridge.ui_view_request"
                {
                    let input: ui_view_control::ViewRequest =
                        serde_json::from_slice(&request.payload).map_err(|_| "invalid_request")?;
                    let target = input.target();
                    (input.operation_id, Some(target), input.signature)
                } else {
                    let input: ui_view_control::ReceiptRequest =
                        serde_json::from_slice(&request.payload).map_err(|_| "invalid_request")?;
                    (input.operation_id, None, input.signature)
                };
                if !valid_proposal_id(&operation_id) {
                    return Err("invalid_request");
                }
                let digest = target
                    .as_ref()
                    .map(ui_view_control::Target::digest)
                    .transpose()?
                    .unwrap_or_default();
                let nonce = take_nonce(&client.client_id, id)?;
                let db = self.journal.database().lock().await;
                let now = crate::task_memory::now_millis() as i64;
                let record = load_active_connection(db.connection(), id, now)?;
                if !active_scope(&record, now)?.scope_kind.has_all_projects() {
                    return Err("permission_denied");
                }
                if request.expected_version != record.revision {
                    return Err("revision_conflict");
                }
                verify_proposal_signature(
                    &record,
                    &client.client_id,
                    request_id,
                    &nonce,
                    &SignedProposal {
                        operation,
                        proposal_id: &operation_id,
                        goal_sha256: &digest,
                        signature: &signature,
                    },
                    now,
                )?;
                status_admitted(id)?;
                ui_view_control::submit_or_inspect(
                    &db,
                    &record,
                    &operation_id,
                    target.as_ref(),
                    now,
                )
            }
            (
                "cli",
                operation @ ("local_bridge.ui_snapshot_request"
                | "local_bridge.ui_snapshot_receipt"),
            ) => {
                let (operation_id, target, receipt_window, signature) = if operation
                    == "local_bridge.ui_snapshot_request"
                {
                    let input: snapshot_control::SnapshotRequest =
                        serde_json::from_slice(&request.payload).map_err(|_| "invalid_request")?;
                    let target = input.target()?;
                    (input.operation_id, Some(target), false, input.signature)
                } else {
                    let input: snapshot_control::SnapshotReceipt =
                        serde_json::from_slice(&request.payload).map_err(|_| "invalid_request")?;
                    let receipt_window = input.window_requested()?;
                    (input.operation_id, None, receipt_window, input.signature)
                };
                if !valid_proposal_id(&operation_id) {
                    return Err("invalid_request");
                }
                let digest = if receipt_window {
                    snapshot_control::Target::AppWindow.digest()?
                } else {
                    target
                        .as_ref()
                        .map(snapshot_control::Target::digest)
                        .transpose()?
                        .unwrap_or_default()
                };
                let nonce = take_nonce(&client.client_id, id)?;
                let db = self.journal.database().lock().await;
                let now = crate::task_memory::now_millis() as i64;
                let record = load_active_connection(db.connection(), id, now)?;
                let scope = active_scope(&record, now)?;
                let region_allowed = match target.as_ref() {
                    Some(snapshot_control::Target::AppWindow) => scope.allow_ui_window_snapshot,
                    Some(snapshot_control::Target::Appearance { .. }) => scope.allow_ui_snapshot,
                    None if receipt_window => scope.allow_ui_window_snapshot,
                    None => scope.allow_ui_snapshot,
                };
                if !scope.scope_kind.has_all_projects() || !region_allowed {
                    return Err("permission_denied");
                }
                if request.expected_version != record.revision {
                    return Err("revision_conflict");
                }
                verify_proposal_signature(
                    &record,
                    &client.client_id,
                    request_id,
                    &nonce,
                    &SignedProposal {
                        operation,
                        proposal_id: &operation_id,
                        goal_sha256: &digest,
                        signature: &signature,
                    },
                    now,
                )?;
                status_admitted(id)?;
                snapshot_control::submit_or_receipt(
                    &db,
                    &record,
                    &operation_id,
                    target.as_ref(),
                    receipt_window,
                    now,
                )
            }
            ("shell", "local_bridge.owner_snapshot_poll") => {
                if id != "local-assistant-list"
                    || request.expected_version != 0
                    || !request.payload.is_empty()
                {
                    return Err("invalid_request");
                }
                let supports_window = client
                    .client_capabilities
                    .iter()
                    .any(|value| value == "local_assistant_ui_window_snapshot");
                let db = self.journal.database().lock().await;
                snapshot_control::owner_request(&db, &client.connection_generation, supports_window)
            }
            ("shell", "local_bridge.owner_snapshot_authorize") => {
                let input: snapshot_control::OwnerLease =
                    serde_json::from_slice(&request.payload).map_err(|_| "invalid_request")?;
                let supports_window = client
                    .client_capabilities
                    .iter()
                    .any(|value| value == "local_assistant_ui_window_snapshot");
                let db = self.journal.database().lock().await;
                snapshot_control::owner_authorize(
                    &db,
                    &client.connection_generation,
                    supports_window,
                    id,
                    request.expected_version,
                    input,
                )
            }
            ("shell", "local_bridge.owner_snapshot_begin") => {
                let input: snapshot_control::OwnerBegin =
                    serde_json::from_slice(&request.payload).map_err(|_| "invalid_request")?;
                let supports_window = client
                    .client_capabilities
                    .iter()
                    .any(|value| value == "local_assistant_ui_window_snapshot");
                let db = self.journal.database().lock().await;
                snapshot_control::owner_begin(
                    &db,
                    &client.connection_generation,
                    supports_window,
                    id,
                    request.expected_version,
                    input,
                )
            }
            ("shell", "local_bridge.owner_snapshot_chunk") => {
                let input: snapshot_control::OwnerChunk =
                    serde_json::from_slice(&request.payload).map_err(|_| "invalid_request")?;
                let supports_window = client
                    .client_capabilities
                    .iter()
                    .any(|value| value == "local_assistant_ui_window_snapshot");
                let db = self.journal.database().lock().await;
                snapshot_control::owner_chunk(
                    &db,
                    &client.connection_generation,
                    supports_window,
                    id,
                    request.expected_version,
                    input,
                )
            }
            ("shell", "local_bridge.owner_snapshot_finish") => {
                let input: snapshot_control::OwnerFinish =
                    serde_json::from_slice(&request.payload).map_err(|_| "invalid_request")?;
                let supports_window = client
                    .client_capabilities
                    .iter()
                    .any(|value| value == "local_assistant_ui_window_snapshot");
                let db = self.journal.database().lock().await;
                snapshot_control::owner_finish(
                    &db,
                    &client.connection_generation,
                    supports_window,
                    id,
                    request.expected_version,
                    input,
                )
            }
            (
                "cli",
                operation @ ("local_bridge.chat_lifecycle_request"
                | "local_bridge.chat_lifecycle_receipt"),
            ) => {
                let (operation_id, project_id, chat_id, target, signature) = if operation
                    == "local_bridge.chat_lifecycle_request"
                {
                    let input: chat_lifecycle::Request =
                        serde_json::from_slice(&request.payload).map_err(|_| "invalid_request")?;
                    let target = input.target();
                    (
                        input.operation_id,
                        input.project_id,
                        target.chat_id.clone(),
                        Some(target),
                        input.signature,
                    )
                } else {
                    let input: chat_lifecycle::Receipt =
                        serde_json::from_slice(&request.payload).map_err(|_| "invalid_request")?;
                    (
                        input.operation_id,
                        input.project_id,
                        input.chat_id,
                        None,
                        input.signature,
                    )
                };
                if !valid_proposal_id(&operation_id)
                    || !valid_project_id(&project_id)
                    || !valid_chat_lifecycle_id(&chat_id)
                {
                    return Err("invalid_request");
                }
                let digest = match target.as_ref() {
                    Some(target) => target.digest()?,
                    None => crate::sha256_hex(chat_id.as_bytes()),
                };
                let nonce = take_nonce(&client.client_id, id)?;
                let db = self.journal.database().lock().await;
                let now = crate::task_memory::now_millis() as i64;
                let grant = load_active_connection(db.connection(), id, now)?;
                let scope = active_scope(&grant, now)?;
                if !scope.scope_kind.has_all_projects()
                    || !scope.allow_ordinary_tasks
                    || !scope.allow_chat_management
                {
                    return Err("permission_denied");
                }
                if request.expected_version != grant.revision {
                    return Err("revision_conflict");
                }
                verify_project_signature(
                    &grant,
                    &client.client_id,
                    request_id,
                    &nonce,
                    &project_id,
                    &SignedProposal {
                        operation,
                        proposal_id: &operation_id,
                        goal_sha256: &digest,
                        signature: &signature,
                    },
                    now,
                )?;
                status_admitted(id)?;
                chat_lifecycle::submit_or_receipt(
                    &db,
                    &grant,
                    &operation_id,
                    &project_id,
                    &chat_id,
                    target.as_ref(),
                    now,
                )
            }
            ("shell", "local_bridge.owner_chat_lifecycle_poll") => {
                if id != "local-assistant-list"
                    || request.expected_version != 0
                    || !request.payload.is_empty()
                {
                    return Err("invalid_request");
                }
                let db = self.journal.database().lock().await;
                chat_lifecycle::owner_poll(&db, &client.connection_generation)
            }
            ("shell", "local_bridge.owner_chat_lifecycle_authorize") => {
                let input: chat_lifecycle::Authorize =
                    serde_json::from_slice(&request.payload).map_err(|_| "invalid_request")?;
                chat_lifecycle::owner_authorize(
                    self,
                    &client.connection_generation,
                    id,
                    request.expected_version,
                    input,
                )
                .await
            }
            ("shell", "local_bridge.owner_chat_lifecycle_ack") => {
                let input: chat_lifecycle::Ack =
                    serde_json::from_slice(&request.payload).map_err(|_| "invalid_request")?;
                let db = self.journal.database().lock().await;
                chat_lifecycle::owner_ack(
                    &db,
                    &client.connection_generation,
                    id,
                    request.expected_version,
                    input,
                )
            }
            ("shell", "local_bridge.owner_chat_lifecycle_reconcile") => {
                let input: chat_lifecycle::Reconcile =
                    serde_json::from_slice(&request.payload).map_err(|_| "invalid_request")?;
                let db = self.journal.database().lock().await;
                chat_lifecycle::owner_reconcile(
                    &db,
                    &client.connection_generation,
                    id,
                    request.expected_version,
                    input,
                )
            }
            ("shell", "local_bridge.owner_ui_view_poll") => {
                if id != "local-assistant-list"
                    || request.expected_version != 0
                    || !request.payload.is_empty()
                {
                    return Err("invalid_request");
                }
                let db = self.journal.database().lock().await;
                ui_view_control::owner_request(&db, &client.connection_generation)
            }
            ("shell", "local_bridge.owner_ui_view_authorize") => {
                let input: ui_view_control::Authorize =
                    serde_json::from_slice(&request.payload).map_err(|_| "invalid_request")?;
                let db = self.journal.database().lock().await;
                ui_view_control::owner_authorize(
                    &db,
                    &client.connection_generation,
                    id,
                    request.expected_version,
                    input,
                )
            }
            ("shell", "local_bridge.owner_ui_view_ack") => {
                let input: ui_view_control::Acknowledge =
                    serde_json::from_slice(&request.payload).map_err(|_| "invalid_request")?;
                let db = self.journal.database().lock().await;
                ui_view_control::owner_ack(
                    &db,
                    &client.connection_generation,
                    id,
                    request.expected_version,
                    input,
                )
            }
            (
                "cli",
                operation @ ("local_bridge.update_request" | "local_bridge.update_receipt"),
            ) => {
                let (operation_id, action, signature) = if operation
                    == "local_bridge.update_request"
                {
                    let input: AppUpdateRequest =
                        serde_json::from_slice(&request.payload).map_err(|_| "invalid_request")?;
                    if !matches!(input.action.as_str(), "status" | "check") {
                        return Err("invalid_request");
                    }
                    (input.operation_id, Some(input.action), input.signature)
                } else {
                    let input: AppUpdateReceiptRequest =
                        serde_json::from_slice(&request.payload).map_err(|_| "invalid_request")?;
                    (input.operation_id, None, input.signature)
                };
                if !valid_proposal_id(&operation_id) {
                    return Err("invalid_request");
                }
                let digest = action
                    .as_ref()
                    .map(|value| crate::sha256_hex(value.as_bytes()))
                    .unwrap_or_default();
                let nonce = take_nonce(&client.client_id, id)?;
                let settings_db = self.journal.settings_database().lock().await;
                let db = self.journal.database().lock().await;
                let now = crate::task_memory::now_millis() as i64;
                let record = load_active_connection(db.connection(), id, now)?;
                let scope = active_scope(&record, now)?;
                if !scope.scope_kind.has_all_projects() || !scope.allow_app_updates {
                    return Err("permission_denied");
                }
                if request.expected_version != record.revision {
                    return Err("revision_conflict");
                }
                verify_proposal_signature(
                    &record,
                    &client.client_id,
                    request_id,
                    &nonce,
                    &SignedProposal {
                        operation,
                        proposal_id: &operation_id,
                        goal_sha256: &digest,
                        signature: &signature,
                    },
                    now,
                )?;
                status_admitted(id)?;
                update_control::submit_or_inspect(
                    settings_db.connection(),
                    &record,
                    &operation_id,
                    action.as_deref(),
                    now,
                )
            }
            ("shell", "local_bridge.owner_update_poll") => {
                // Only the verified main-process owner may claim this queue.
                // The renderer bridge does not expose these internal operations.
                if id != "local-assistant-update"
                    || request.expected_version != 0
                    || !request.payload.is_empty()
                {
                    return Err("invalid_request");
                }
                let settings_db = self.journal.settings_database().lock().await;
                let db = self.journal.database().lock().await;
                update_control::claim(
                    settings_db.connection(),
                    db.connection(),
                    &client.connection_generation,
                    crate::task_memory::now_millis() as i64,
                )
            }
            ("shell", "local_bridge.owner_update_ack") => {
                if id != "local-assistant-update" || request.expected_version != 0 {
                    return Err("invalid_request");
                }
                let ack: update_control::Acknowledge =
                    serde_json::from_slice(&request.payload).map_err(|_| "invalid_request")?;
                let settings_db = self.journal.settings_database().lock().await;
                let db = self.journal.database().lock().await;
                update_control::acknowledge(
                    settings_db.connection(),
                    db.connection(),
                    &client.connection_generation,
                    ack,
                    crate::task_memory::now_millis() as i64,
                )
            }
            ("cli", "local_bridge.schedule_inventory") => {
                let input: ProjectReadRequest =
                    serde_json::from_slice(&request.payload).map_err(|_| "invalid_request")?;
                let nonce = take_nonce(&client.client_id, id)?;
                let settings_db = self.journal.settings_database().lock().await;
                let settings = read_settings_locked(settings_db.connection())?;
                let db = self.journal.database().lock().await;
                let now = crate::task_memory::now_millis() as i64;
                let record = load_active_connection(db.connection(), id, now)?;
                let scope = active_scope(&record, now)?;
                if !scope.scope_kind.has_all_projects() {
                    return Err("permission_denied");
                }
                if request.expected_version != record.revision {
                    return Err("revision_conflict");
                }
                verify_project_signature(
                    &record,
                    &client.client_id,
                    request_id,
                    &nonce,
                    &input.project_id,
                    &SignedProposal {
                        operation: "local_bridge.schedule_inventory",
                        proposal_id: "",
                        goal_sha256: "",
                        signature: &input.signature,
                    },
                    now,
                )?;
                let target = target_project_scope(&settings, &scope, Some(&input.project_id))?;
                let project = settings
                    .project_by_id(&target.project_id)
                    .ok_or("project_not_available")?;
                status_admitted(id)?;
                let mut result = schedule_control::list_project_schedules(
                    db.connection(),
                    &project.path,
                    &target.project_id,
                    &target.binding_digest,
                )?;
                let fields = result.as_object_mut().ok_or("storage_failed")?;
                fields.insert("schema_version".into(), json!(1));
                fields.insert("project_id".into(), json!(target.project_id));
                Ok(result)
            }
            ("cli", "local_bridge.ordinary_chat_readback") => {
                if !client.has_capability(CHAT_READBACK_CAPABILITY) {
                    return Err("permission_denied");
                }
                let input: chat_readback::SignedOrdinaryChatReadback =
                    serde_json::from_slice(&request.payload).map_err(|_| "invalid_request")?;
                let intent = input.intent();
                chat_readback::validate_intent(&intent)?;
                let digest = chat_readback::request_digest(&intent)?;
                let nonce = take_nonce(&client.client_id, id)?;
                let db = self.journal.database().lock().await;
                let now = crate::task_memory::now_millis() as i64;
                let record = load_active_connection(db.connection(), id, now)?;
                let scope = active_scope(&record, now)?;
                if !scope.allow_ordinary_chat_readback {
                    return Err("permission_denied");
                }
                if request.expected_version != record.revision {
                    return Err("revision_conflict");
                }
                verify_project_signature(
                    &record,
                    &client.client_id,
                    request_id,
                    &nonce,
                    &intent.project_id,
                    &SignedProposal {
                        operation: "local_bridge.ordinary_chat_readback",
                        proposal_id: intent.chat_id.as_deref().unwrap_or(""),
                        goal_sha256: &digest,
                        signature: &input.signature,
                    },
                    now,
                )?;
                status_admitted(id)?;
                chat_readback::readback_value(&db, &scope, &intent)
            }
            ("cli", "local_bridge.schedule_set_enabled") => {
                let input: ScheduleSetRequest =
                    serde_json::from_slice(&request.payload).map_err(|_| "invalid_request")?;
                if !valid_proposal_id(&input.operation_id) {
                    return Err("invalid_request");
                }
                // The typed struct fixes field order for the cross-client signed digest.
                let body = serde_json::to_string(&input.request).map_err(|_| "invalid_request")?;
                let nonce = take_nonce(&client.client_id, id)?;
                let settings_db = self.journal.settings_database().lock().await;
                let settings = read_settings_locked(settings_db.connection())?;
                let db = self.journal.database().lock().await;
                let now = crate::task_memory::now_millis() as i64;
                let record = load_active_connection(db.connection(), id, now)?;
                let scope = active_scope(&record, now)?;
                if !scope.scope_kind.has_all_projects() {
                    return Err("permission_denied");
                }
                if request.expected_version != record.revision {
                    return Err("revision_conflict");
                }
                verify_project_signature(
                    &record,
                    &client.client_id,
                    request_id,
                    &nonce,
                    &input.project_id,
                    &SignedProposal {
                        operation: "local_bridge.schedule_set_enabled",
                        proposal_id: &input.operation_id,
                        goal_sha256: &crate::sha256_hex(body.as_bytes()),
                        signature: &input.signature,
                    },
                    now,
                )?;
                let target = target_project_scope(&settings, &scope, Some(&input.project_id))?;
                let project = settings
                    .project_by_id(&target.project_id)
                    .ok_or("project_not_available")?;
                status_admitted(id)?;
                let mut result = schedule_control::set_project_schedule_enabled(
                    db.connection(),
                    &project.path,
                    &target.project_id,
                    &body,
                    id,
                    &public_fingerprint(&record.external_identity)?,
                    &target.binding_digest,
                    &input.operation_id,
                    now,
                )?;
                let fields = result.as_object_mut().ok_or("storage_failed")?;
                fields.insert("schema_version".into(), json!(1));
                fields.insert("project_id".into(), json!(target.project_id));
                fields.insert("operation_id".into(), json!(input.operation_id));
                Ok(result)
            }
            ("cli", "local_bridge.hive_lifecycle") => {
                let input: HiveLifecycleRequest =
                    serde_json::from_slice(&request.payload).map_err(|_| "invalid_request")?;
                if !valid_proposal_id(&input.operation_id)
                    || !valid_project_id(&input.project_id)
                    || !matches!(input.action.as_str(), "pause" | "resume")
                {
                    return Err("invalid_request");
                }
                let nonce = take_nonce(&client.client_id, id)?;
                let settings_db = self.journal.settings_database().lock().await;
                let settings = read_settings_locked(settings_db.connection())?;
                let db = self.journal.database().lock().await;
                let now = crate::task_memory::now_millis() as i64;
                let record = load_active_connection(db.connection(), id, now)?;
                let scope = active_scope(&record, now)?;
                if !scope.scope_kind.has_all_projects() {
                    return Err("permission_denied");
                }
                if request.expected_version != record.revision {
                    return Err("revision_conflict");
                }
                verify_project_signature(
                    &record,
                    &client.client_id,
                    request_id,
                    &nonce,
                    &input.project_id,
                    &SignedProposal {
                        operation: "local_bridge.hive_lifecycle",
                        proposal_id: &input.operation_id,
                        goal_sha256: &crate::sha256_hex(input.action.as_bytes()),
                        signature: &input.signature,
                    },
                    now,
                )?;
                let target = target_project_scope(&settings, &scope, Some(&input.project_id))?;
                status_admitted(id)?;
                let result = lifecycle::apply_hive_lifecycle(
                    settings_db.connection(),
                    db.connection(),
                    id,
                    &public_fingerprint(&record.external_identity)?,
                    &target.project_id,
                    &target.binding_digest,
                    &input.operation_id,
                    &input.action,
                    record.revision,
                    record.expires_at_ms,
                    now,
                )?;
                drop(db);
                drop(settings_db);
                self.notify_observation_settings_changed();
                Ok(result)
            }
            ("cli", "local_bridge.hive_project_specialists") => {
                let input: HiveSpecialistsRequest =
                    serde_json::from_slice(&request.payload).map_err(|_| "invalid_request")?;
                if !valid_proposal_id(&input.operation_id)
                    || !valid_project_id(&input.project_id)
                    || !matches!(
                        input.action.as_str(),
                        "list" | "create" | "revise" | "pause" | "retire"
                    )
                    || input.payload.is_empty()
                    || input.payload.len() > 32 * 1024
                {
                    return Err("invalid_request");
                }
                let parsed: Value =
                    serde_json::from_str(&input.payload).map_err(|_| "invalid_request")?;
                if parsed["operation"].as_str()
                    != Some(match input.action.as_str() {
                        "list" => "list",
                        "create" | "revise" => "save",
                        "pause" | "retire" => "set_state",
                        _ => return Err("invalid_request"),
                    })
                    || (input.action == "create"
                        && (parsed["specialist_id"].is_string() || !parsed["expected"].is_null()))
                    || parsed["project_id"].as_str() != Some(input.project_id.as_str())
                    || (input.action != "list"
                        && parsed["operation_id"].as_str() != Some(input.operation_id.as_str()))
                    || (input.action == "create" && parsed["draft"]["state"] != "active")
                    || (matches!(input.action.as_str(), "revise" | "pause" | "retire")
                        && (!parsed["specialist_id"].is_string() || parsed["expected"].is_null()))
                    || (input.action == "pause" && parsed["state"] != "paused")
                    || (input.action == "retire" && parsed["state"] != "archived")
                {
                    return Err("invalid_request");
                }
                let nonce = take_nonce(&client.client_id, id)?;
                let settings_db = self.journal.settings_database().lock().await;
                let settings = read_settings_locked(settings_db.connection())?;
                let mut db = self.journal.database().lock().await;
                let now = crate::task_memory::now_millis() as i64;
                let record = load_active_connection(db.connection(), id, now)?;
                let scope = active_scope(&record, now)?;
                if !scope.scope_kind.has_all_projects() || !scope.allow_project_specialists {
                    return Err("permission_denied");
                }
                if request.expected_version != record.revision {
                    return Err("revision_conflict");
                }
                let digest =
                    crate::sha256_hex(format!("{}\0{}", input.action, input.payload).as_bytes());
                verify_project_signature(
                    &record,
                    &client.client_id,
                    request_id,
                    &nonce,
                    &input.project_id,
                    &SignedProposal {
                        operation: "local_bridge.hive_project_specialists",
                        proposal_id: &input.operation_id,
                        goal_sha256: &digest,
                        signature: &input.signature,
                    },
                    now,
                )?;
                let project_scope = project_scope(&settings, &input.project_id, false)?;
                status_admitted(id)?;
                let authenticated_request_hash = signed_specialist_request_hash(
                    id,
                    record.revision,
                    &input.project_id,
                    &input.operation_id,
                    &input.action,
                    &digest,
                )?;
                let result = crate::hive_project_specialists::execute_signed(
                    db.connection_mut(),
                    &settings,
                    self.gateway_config
                        .read()
                        .ok()
                        .and_then(|value| value.clone())
                        .as_ref(),
                    &input.payload,
                    now,
                    &authenticated_request_hash,
                );
                let mut result = result;
                result["request_id"] = json!(request_id);
                result["project_id"] = json!(project_scope.project_id);
                result["operation_id"] = json!(input.operation_id);
                Ok(result)
            }
            ("cli", "local_bridge.hive_autonomy") => {
                let input: HiveAutonomyRequest =
                    serde_json::from_slice(&request.payload).map_err(|_| "invalid_request")?;
                if !valid_proposal_id(&input.operation_id)
                    || !matches!(input.action.as_str(), "status" | "run" | "drain" | "stop")
                {
                    return Err("invalid_request");
                }
                let nonce = take_nonce(&client.client_id, id)?;
                let settings_db = self.journal.settings_database().lock().await;
                let db = self.journal.database().lock().await;
                let now = crate::task_memory::now_millis() as i64;
                let record = load_active_connection(db.connection(), id, now)?;
                let scope = active_scope(&record, now)?;
                if !scope.scope_kind.has_all_projects() || !scope.allow_global_autonomy {
                    return Err("permission_denied");
                }
                if request.expected_version != record.revision {
                    return Err("revision_conflict");
                }
                let digest = crate::sha256_hex(
                    format!("{}\0{}", input.action, input.expected_settings_revision).as_bytes(),
                );
                verify_proposal_signature(
                    &record,
                    &client.client_id,
                    request_id,
                    &nonce,
                    &SignedProposal {
                        operation: "local_bridge.hive_autonomy",
                        proposal_id: &input.operation_id,
                        goal_sha256: &digest,
                        signature: &input.signature,
                    },
                    now,
                )?;
                status_admitted(id)?;
                let result = if input.action == "status" {
                    let stored_revision =
                        evohime_local_storage::schema_driven_agent_configuration_store::load(
                            settings_db.connection(),
                            crate::hive_settings::HIVE_SETTINGS_SCOPE,
                        )
                        .map_err(|_| "storage_failed")?
                        .map(|(_, _, revision)| revision)
                        .unwrap_or(0);
                    // Zero is the signed read-current sentinel; nonzero reads
                    // are fenced to the exact caller-observed settings revision.
                    if input.expected_settings_revision != 0
                        && stored_revision != input.expected_settings_revision
                    {
                        return Err("revision_conflict");
                    }
                    let mut state = autonomy_control::status(settings_db.connection())?;
                    if let Some(fields) = state.as_object_mut() {
                        fields.insert("operation_id".into(), json!(input.operation_id));
                        fields.insert("action".into(), json!("status"));
                    }
                    state
                } else {
                    let result = autonomy_control::apply(
                        settings_db.connection(),
                        db.connection(),
                        id,
                        &public_fingerprint(&record.external_identity)?,
                        &input.operation_id,
                        &input.action,
                        record.revision,
                        record.expires_at_ms,
                        input.expected_settings_revision,
                        now,
                    )?;
                    result
                };
                drop(db);
                drop(settings_db);
                if input.action != "status" {
                    self.notify_observation_settings_changed();
                    let settings_db = self.journal.settings_database().lock().await;
                    let state = autonomy_control::status(settings_db.connection())?;
                    drop(settings_db);
                    let mut result = result;
                    if let Some(fields) = result.as_object_mut() {
                        fields.insert("read_back".into(), state);
                    }
                    Ok(result)
                } else {
                    let snapshot = self
                        .hive_state_snapshot_with_options(true)
                        .await
                        .map_err(|_| "hive_state_unavailable")?;
                    let mut active_roots = 0usize;
                    let coordinator_available = if let Some(coordinator) = &self.coordinator {
                        for project in &snapshot.projects {
                            active_roots = active_roots.saturating_add(
                                coordinator
                                    .active_hive_task_ids(&project.project_id)
                                    .await
                                    .len(),
                            );
                        }
                        true
                    } else {
                        false
                    };
                    let active_children: usize = snapshot
                        .projects
                        .iter()
                        .map(|project| usize::from(project.active_agents_count))
                        .sum();
                    let attention: usize = snapshot
                        .projects
                        .iter()
                        .map(|project| usize::from(project.attention_count))
                        .sum();
                    let settings_match = snapshot.proactive_evolution_enabled
                        == result["proactive_evolution_enabled"]
                            .as_bool()
                            .unwrap_or(false)
                        && snapshot.autonomous_admission_paused
                            == result["autonomous_admission_paused"]
                                .as_bool()
                                .unwrap_or(false);
                    let drain_state = if result["mode"] != "drain" {
                        "not_draining"
                    } else if !coordinator_available || !settings_match {
                        "unknown"
                    } else if active_roots > 0 || active_children > 0 {
                        "draining"
                    } else {
                        // No independent durable delivery owner/epoch is
                        // currently available, so zero live workers is not
                        // proof that commit/push/CI work has settled.
                        "unknown"
                    };
                    let mut result = result;
                    if let Some(fields) = result.as_object_mut() {
                        fields.insert("drain_observation".into(), json!({
                            "state": drain_state,
                            "idle_confirmed": false,
                            "active_root_tasks": active_roots,
                            "active_child_workers": active_children,
                            "attention_observations": attention,
                            "delivery_status": if drain_state == "draining" { "pending" } else { "unknown" },
                            "evidence": "coordinator_activity_only"
                        }));
                    }
                    Ok(result)
                }
            }
            ("cli", "local_bridge.status") => {
                let input: StatusRequest =
                    serde_json::from_slice(&request.payload).map_err(|_| "invalid_request")?;
                let nonce = take_nonce(&client.client_id, id)?;
                let record = {
                    let db = self.journal.database().lock().await;
                    load_active_connection(
                        db.connection(),
                        id,
                        crate::task_memory::now_millis() as i64,
                    )?
                };
                let scope = active_scope(&record, crate::task_memory::now_millis() as i64)?;
                if !scope.scope_kind.can_target_project() {
                    return Err("permission_denied");
                }
                if request.expected_version != record.revision {
                    return Err("revision_conflict");
                }
                let now = crate::task_memory::now_millis() as i64;
                if scope.scope_kind.has_all_projects() {
                    verify_project_signature(
                        &record,
                        &client.client_id,
                        request_id,
                        &nonce,
                        input.project_id.as_deref().ok_or("project_id_required")?,
                        &SignedProposal {
                            operation: "local_bridge.status",
                            proposal_id: "",
                            goal_sha256: "",
                            signature: &input.signature,
                        },
                        now,
                    )?;
                } else {
                    if input.project_id.is_some() {
                        return Err("unexpected_project_id");
                    }
                    verify_signature(
                        &record,
                        &client.client_id,
                        request_id,
                        &nonce,
                        &input.signature,
                        now,
                    )?;
                }
                status_admitted(id)?;
                let settings = self
                    .journal
                    .hive_settings()
                    .await
                    .map_err(|_| "storage_failed")?;
                let target = target_project_scope(&settings, &scope, input.project_id.as_deref())?;
                let snapshot = self
                    .hive_state_snapshot_with_options(false)
                    .await
                    .map_err(|_| "status_unavailable")?;
                let mut matching_projects = snapshot
                    .projects
                    .iter()
                    .filter(|project| project.project_id == target.project_id);
                let project = matching_projects.next().ok_or("status_unavailable")?;
                if matching_projects.next().is_some() {
                    return Err("status_unavailable");
                }
                if project_binding_digest(&target.project_id, &project.path)?
                    != target.binding_digest
                {
                    return Err("project_binding_changed");
                }
                // Recheck both the canonical target and grant after all awaits.
                // Keep the established settings-then-events lock order.
                let settings_db = self.journal.settings_database().lock().await;
                let settings = read_settings_locked(settings_db.connection())?;
                if target_project_scope(&settings, &scope, input.project_id.as_deref())? != target {
                    return Err("project_binding_changed");
                }
                let db = self.journal.database().lock().await;
                let observed_at_ms = crate::task_memory::now_millis() as i64;
                let current = load_active_connection(db.connection(), id, observed_at_ms)?;
                if current != record || active_scope(&current, observed_at_ms)? != scope {
                    return Err("grant_not_active");
                }
                let mut capabilities = if scope.allow_proposals {
                    vec![
                        "project_status",
                        "submit_proposal",
                        "get_proposal_status",
                        "cancel_proposal",
                    ]
                } else {
                    vec!["project_status"]
                };
                if scope.allow_project_specialists {
                    capabilities.push("project_specialists");
                }
                Ok(json!({"schema_version":1,"observed_at_ms":observed_at_ms,
                    "project_id":target.project_id,"label":project.name.chars().take(80).collect::<String>(),
                    "paused":project.paused,"queen_status":safe_reason(&project.queen.status),
                    "reason_code":safe_reason(&project.queen.reason),"active_agents":project.active_agents_count,
                    "attention_count":project.attention_count,"survey_stale":project.survey_stale,
                    "last_scan_ms":project.last_scanned_at_ms,"capabilities":capabilities}))
            }
            _ => Err("permission_denied"),
        }
    }
}

#[cfg(test)]
mod signed_followup_scope_tests {
    use super::*;
    #[test]
    fn status_stays_visible_when_enqueue_route_or_owner_unavailable() {
        let mut result = json!({"ordinary_task_scope_allowed":true});
        project_signed_followup_scope(&mut result, true, true, false);
        assert_eq!(result["ordinary_followup_status_scope_allowed"], true);
        assert_eq!(result["ordinary_followup_scope_allowed"], false);
        project_signed_followup_scope(&mut result, true, true, true);
        assert_eq!(result["ordinary_followup_status_scope_allowed"], true);
        assert_eq!(result["ordinary_followup_scope_allowed"], true);
    }
    #[test]
    fn revoked_scope_and_legacy_handshake_do_not_expose_signed_tools() {
        let mut revoked = json!({"ordinary_task_scope_allowed":false});
        project_signed_followup_scope(&mut revoked, false, true, true);
        assert_eq!(revoked["ordinary_followup_status_scope_allowed"], false);
        assert_eq!(revoked["ordinary_followup_scope_allowed"], false);
        let mut legacy = json!({"ordinary_task_scope_allowed":true});
        project_signed_followup_scope(&mut legacy, true, false, true);
        assert!(legacy
            .get("ordinary_followup_status_scope_allowed")
            .is_none());
        assert!(legacy.get("ordinary_followup_scope_allowed").is_none());
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lifecycle_ipc_accepts_only_canonical_prefixed_or_ordinary_chat_ids() {
        assert!(valid_chat_lifecycle_id(
            "local-assistant-chat-eeeeeeee-eeee-4eee-8eee-eeeeeeeeeeee"
        ));
        assert!(valid_chat_lifecycle_id(
            "eeeeeeee-eeee-4eee-8eee-eeeeeeeeeeee"
        ));
        assert!(!valid_chat_lifecycle_id(
            "selected-chat-eeeeeeee-eeee-4eee-8eee-eeeeeeeeeeee"
        ));
        assert!(!valid_chat_lifecycle_id(
            "eeeeeeee-eeee-4eee-8eee-eeeeeeeeeeee-extra"
        ));
    }

    #[test]
    fn specialist_outer_payload_limit_requires_exact_authenticated_cli_capability() {
        let mut client = AuthenticatedIpcClient {
            connection_generation: "test-connection".into(),
            owner_shell_verified: false,
            client_id: "test-cli".into(),
            client_role: "cli".into(),
            client_capabilities: vec!["local-assistant-bridge-v1".into()],
        };
        let operation = "local_bridge.hive_project_specialists";
        assert_eq!(local_assistant_payload_limit(operation, &client), 72 * 1024);
        assert!(
            local_assistant_payload_limit(operation, &client)
                < evohime_desktop_ipc::MAX_FRAME_BYTES
        );
        assert_eq!(
            local_assistant_payload_limit("local_bridge.hive_status", &client),
            8192
        );
        assert_eq!(
            local_assistant_payload_limit("local_bridge.hive_project_specialists_extra", &client),
            8192
        );
        client.client_capabilities.clear();
        assert_eq!(local_assistant_payload_limit(operation, &client), 8192);
        client
            .client_capabilities
            .push("local-assistant-bridge-v1".into());
        client.client_role = "shell".into();
        client.owner_shell_verified = true;
        assert_eq!(local_assistant_payload_limit(operation, &client), 8192);
    }

    #[test]
    fn signed_specialist_receipt_hash_is_bound_to_exact_grant_revision_and_domain() {
        let payload = r#"{"operation":"list","project_id":"project-a","limit":1}"#;
        let digest = crate::sha256_hex(format!("list\0{payload}").as_bytes());
        let hash = |grant, revision, project, operation, action| {
            signed_specialist_request_hash(grant, revision, project, operation, action, &digest)
                .unwrap()
        };
        let original = hash("grant-a", 1, "project-a", "op-a", "list");
        assert_eq!(original, hash("grant-a", 1, "project-a", "op-a", "list"));
        assert_ne!(original, hash("grant-b", 1, "project-a", "op-a", "list"));
        assert_ne!(original, hash("grant-a", 2, "project-a", "op-a", "list"));
        assert_ne!(original, hash("grant-a", 1, "project-b", "op-a", "list"));
        assert_ne!(original, hash("grant-a", 1, "project-a", "op-b", "list"));
        assert_ne!(original, hash("grant-a", 1, "project-a", "op-a", "create"));
        assert_ne!(original, crate::sha256_hex(payload.as_bytes()));
    }

    use ring::signature::{Ed25519KeyPair, KeyPair};

    fn key() -> Ed25519KeyPair {
        let bytes = Ed25519KeyPair::generate_pkcs8(&ring::rand::SystemRandom::new()).unwrap();
        Ed25519KeyPair::from_pkcs8(bytes.as_ref()).unwrap()
    }
    fn scope() -> GrantScope {
        GrantScope {
            scope_kind: GrantScopeKind::Project,
            project_id: "project-a".into(),
            binding_digest: "a".repeat(64),
            allow_proposals: false,
            allow_app_updates: false,
            allow_global_autonomy: false,
            allow_ordinary_tasks: false,
            allow_ordinary_task_selected: false,
            allow_ordinary_task_ask: false,
            allow_ordinary_task_full: false,
            allow_ui_snapshot: false,
            allow_ui_window_snapshot: false,
            allow_chat_management: false,
            allow_ordinary_chat_readback: false,
            allow_chat_deletion: false,
            allow_project_create: false,
            allow_project_specialists: false,
        }
    }
    fn db() -> rusqlite::Connection {
        let db = rusqlite::Connection::open_in_memory().unwrap();
        store::install_schema(&db).unwrap();
        db
    }
    #[test]
    fn snapshot_scope_is_explicit_and_never_implicit_in_full_control() {
        let legacy = all_projects_scope();
        assert!(!legacy.allow_ui_snapshot);
        assert!(!legacy.allow_ordinary_chat_readback);
        let serialized = encode_scope(&legacy).unwrap();
        assert!(!serialized.contains("allow_ui_snapshot"));
        assert!(!serialized.contains("allow_project_specialists"));
        let decoded: GrantScope = serde_json::from_str(&serialized).unwrap();
        assert!(!decoded.allow_ui_snapshot);
        let mut explicit = legacy;
        explicit.allow_ui_snapshot = true;
        explicit.allow_ordinary_chat_readback = true;
        explicit.allow_project_create = true;
        explicit.allow_project_specialists = true;
        let encoded = encode_scope(&explicit).unwrap();
        let recovered: GrantScope = serde_json::from_str(&encoded).unwrap();
        assert!(recovered.allow_ui_snapshot);
        assert!(recovered.allow_ordinary_chat_readback);
        assert!(recovered.allow_project_specialists);
        let approved: ApproveRequest = serde_json::from_value(json!({
            "fingerprint":"f","scope_kind":"full_control","allow_proposals":true
        }))
        .unwrap();
        assert!(!approved.allow_ui_snapshot);
        assert!(!approved.allow_ordinary_chat_readback);
        let update: UpdateScopeRequest = serde_json::from_value(json!({
            "fingerprint":"f","scope_kind":"full_control","allow_proposals":true
        }))
        .unwrap();
        let updated_legacy = ApproveRequest::from(update);
        assert!(!updated_legacy.allow_ui_snapshot);
        assert!(!updated_legacy.allow_ordinary_chat_readback);
        let explicit_approved: ApproveRequest = serde_json::from_value(json!({
            "fingerprint":"f","scope_kind":"full_control","allow_proposals":true,
            "allow_ordinary_chat_readback":true
        }))
        .unwrap();
        assert!(explicit_approved.allow_ordinary_chat_readback);
        assert!(
            approved_scope(
                &crate::hive_settings::HiveSettings::default(),
                &explicit_approved
            )
            .unwrap()
            .allow_ordinary_chat_readback
        );
        let project_readback: ApproveRequest = serde_json::from_value(json!({
            "fingerprint":"f","scope_kind":"project","project_id":"project-a",
            "allow_proposals":false,"allow_ordinary_chat_readback":true
        }))
        .unwrap();
        assert!(approved_scope(
            &crate::hive_settings::HiveSettings::default(),
            &project_readback
        )
        .is_err());
        let mut combined_inventory = all_projects_scope();
        combined_inventory.scope_kind = GrantScopeKind::ProjectAndHiveInventory;
        combined_inventory.project_id = format!("shell-project-{}", "c".repeat(64));
        combined_inventory.binding_digest = "d".repeat(64);
        let combined_encoded = encode_scope(&combined_inventory).unwrap();
        assert!(!combined_encoded.contains("\"r\":"));
        assert_eq!(
            serde_json::from_str::<GrantScope>(&combined_encoded).unwrap(),
            combined_inventory
        );
        combined_inventory.allow_ordinary_chat_readback = true;
        assert_eq!(encode_scope(&combined_inventory), Err("invalid_request"));

        let mut maximal = all_projects_scope();
        maximal.allow_app_updates = true;
        maximal.allow_global_autonomy = true;
        maximal.allow_ordinary_tasks = true;
        maximal.allow_ordinary_task_selected = true;
        maximal.allow_ui_snapshot = true;
        maximal.allow_ui_window_snapshot = true;
        maximal.allow_chat_management = true;
        maximal.allow_ordinary_chat_readback = true;
        maximal.allow_chat_deletion = true;
        maximal.allow_project_create = true;
        let encoded = encode_scope(&maximal).unwrap();
        assert!(encoded.len() <= 256);
        assert!(encoded.contains("\"g\":true"));
        assert!(encoded.contains("\"s\":true"));
        assert!(encoded.contains("\"i\":true"));
        assert!(encoded.contains("\"r\":true"));
        assert!(encoded.contains("\"c\":true"));
        assert!(!encoded.contains("allow_global_autonomy"));
        assert_eq!(
            serde_json::from_str::<GrantScope>(&encoded).unwrap(),
            maximal
        );
        let update: UpdateScopeRequest = serde_json::from_value(json!({
            "fingerprint":"f","scope_kind":"full_control","allow_proposals":true,
            "allow_project_create":true
        }))
        .unwrap();
        assert!(ApproveRequest::from(update).allow_project_create);
    }

    #[test]
    fn window_snapshot_scope_is_independent_explicit_and_revision_fenced() {
        let settings = crate::hive_settings::HiveSettings::default();
        let mut input: ApproveRequest = serde_json::from_value(json!({
            "fingerprint":"f","scope_kind":"full_control","allow_proposals":true,
            "allow_app_updates":true,"allow_ordinary_tasks":true,"allow_ui_snapshot":true,
            "allow_chat_management":true,"allow_chat_deletion":true
        }))
        .unwrap();
        let legacy = approved_scope(&settings, &input).unwrap();
        assert!(legacy.allow_ui_snapshot);
        assert!(!legacy.allow_ui_window_snapshot);
        let serialized = encode_scope(&legacy).unwrap();
        assert!(!serde_json::from_str::<Value>(&serialized)
            .unwrap()
            .as_object()
            .unwrap()
            .contains_key("w"));
        assert!(
            !serde_json::from_str::<GrantScope>(&serialized)
                .unwrap()
                .allow_ui_window_snapshot
        );
        let unchanged: UpdateScopeRequest = serde_json::from_value(json!({
            "fingerprint":"f","scope_kind":"full_control","allow_proposals":true
        }))
        .unwrap();
        assert!(!ApproveRequest::from(unchanged).allow_ui_window_snapshot);
        input.allow_ui_window_snapshot = true;
        input.allow_ui_snapshot = false;
        let independent = approved_scope(&settings, &input).unwrap();
        assert!(independent.allow_ui_window_snapshot);
        assert!(!independent.allow_ui_snapshot);
        input.allow_ui_snapshot = true;
        let both = approved_scope(&settings, &input).unwrap();
        let encoded = encode_scope(&both).unwrap();
        assert!(encoded.len() <= 256);
        assert_eq!(serde_json::from_str::<Value>(&encoded).unwrap()["w"], true);
        assert_eq!(serde_json::from_str::<GrantScope>(&encoded).unwrap(), both);
        input.scope_kind = GrantScopeKind::Project;
        assert_eq!(approved_scope(&settings, &input), Err("invalid_request"));
        input.scope_kind = GrantScopeKind::HiveInventory;
        assert_eq!(approved_scope(&settings, &input), Err("invalid_request"));

        let database = db();
        let kp = key();
        let pending = request_pairing(
            &database,
            &hex::encode(kp.public_key().as_ref()),
            "request-window",
            10,
        )
        .unwrap();
        let id = pending["connection_id"].as_str().unwrap();
        let fingerprint = pending["fingerprint"].as_str().unwrap();
        approve_pairing(
            &database,
            id,
            1,
            "approve-window-old",
            fingerprint,
            &legacy,
            11,
        )
        .unwrap();
        let before = load_active_connection(&database, id, 12).unwrap();
        assert!(!active_scope(&before, 12).unwrap().allow_ui_window_snapshot);
        assert_eq!(
            projection(&before, 12).unwrap()["allow_ui_window_snapshot"],
            false
        );
        assert!(public_pairing_projection(&before, 12)
            .unwrap()
            .get("allow_ui_window_snapshot")
            .is_none());
        assert_eq!(
            update_grant_scope(&database, id, 2, "wrong", "mismatch", &both, 13),
            Err("fingerprint_mismatch")
        );
        assert_eq!(
            update_grant_scope(&database, id, 2, "approve-window", fingerprint, &both, 13).unwrap()
                ["allow_ui_window_snapshot"],
            true
        );
        let granted = load_active_connection(&database, id, 14).unwrap();
        assert_eq!(granted.revision, 3);
        assert_eq!(granted.expires_at_ms, before.expires_at_ms);
        assert!(active_scope(&granted, 14).unwrap().allow_ui_window_snapshot);
        assert!(public_pairing_projection(&granted, 14)
            .unwrap()
            .get("allow_ui_window_snapshot")
            .is_none());
        assert_eq!(
            update_grant_scope(&database, id, 2, "stale-window", fingerprint, &legacy, 15),
            Err("revision_conflict")
        );
        update_grant_scope(&database, id, 3, "remove-window", fingerprint, &legacy, 15).unwrap();
        let removed = load_active_connection(&database, id, 16).unwrap();
        assert!(!active_scope(&removed, 16).unwrap().allow_ui_window_snapshot);
        assert!(active_scope(&removed, 16).unwrap().allow_ui_snapshot);
        update_grant_scope(&database, id, 4, "restore-window", fingerprint, &both, 17).unwrap();
        revoke_grant(&database, id, 5, "revoke-window", 18).unwrap();
        let (_, revoked) = load_connection(&database, id).unwrap();
        assert_eq!(active_scope(&revoked, 19), Err("grant_not_active"));
    }

    #[test]
    fn selected_modes_require_independent_live_grants() {
        use crate::local_assistant_selected_seed::PermissionSelection::{Ask, Full, ReadOnly};

        for (ask, full) in [(false, false), (true, false), (false, true), (true, true)] {
            let database = db();
            let kp = key();
            let now = crate::task_memory::now_millis() as i64;
            let pending = request_pairing(
                &database,
                &hex::encode(kp.public_key().as_ref()),
                "request",
                now,
            )
            .unwrap();
            let id = pending["connection_id"].as_str().unwrap();
            let fingerprint = pending["fingerprint"].as_str().unwrap();
            let mut scope = all_projects_scope();
            scope.allow_ordinary_tasks = true;
            scope.allow_ordinary_task_selected = true;
            scope.allow_ordinary_task_ask = ask;
            scope.allow_ordinary_task_full = full;
            approve_pairing(&database, id, 1, "approve", fingerprint, &scope, now).unwrap();
            let record = load_active_connection(&database, id, now).unwrap();
            for (mode, allowed) in [(ReadOnly, true), (Ask, ask), (Full, full)] {
                assert_eq!(
                    selected_task_mode_grant_allows(&database, &record, mode),
                    if allowed {
                        Ok(())
                    } else {
                        Err("permission_denied")
                    }
                );
            }
            assert_eq!(
                active_scope(&record, record.expires_at_ms),
                Err("grant_not_active")
            );
        }
    }

    #[test]
    fn selected_seed_scope_is_explicit_owner_only_and_fits_full_scope() {
        let settings = crate::hive_settings::HiveSettings::default();
        let mut input: ApproveRequest = serde_json::from_value(json!({
            "fingerprint":"f","scope_kind":"full_control","allow_proposals":true,
            "allow_ordinary_tasks":true,"allow_app_updates":true,"allow_ui_snapshot":true,
            "allow_ui_window_snapshot":true,"allow_chat_management":true,"allow_chat_deletion":true,
            "allow_project_create":true
        }))
        .unwrap();
        assert!(
            !approved_scope(&settings, &input)
                .unwrap()
                .allow_ordinary_task_selected
        );
        input.allow_ordinary_task_selected = true;
        input.allow_ordinary_task_ask = true;
        input.allow_ordinary_task_full = true;
        let scope = approved_scope(&settings, &input).unwrap();
        let encoded = encode_scope(&scope).unwrap();
        assert!(encoded.len() <= 256);
        let round_trip = serde_json::from_str::<GrantScope>(&encoded).unwrap();
        assert!(round_trip.allow_ordinary_task_selected);
        assert!(round_trip.allow_ordinary_task_ask);
        assert!(round_trip.allow_ordinary_task_full);
        assert!(round_trip.allow_project_create);
        let database = db();
        let kp = key();
        let pending = request_pairing(
            &database,
            &hex::encode(kp.public_key().as_ref()),
            "request",
            10,
        )
        .unwrap();
        let id = pending["connection_id"].as_str().unwrap();
        let fingerprint = pending["fingerprint"].as_str().unwrap();
        approve_pairing(&database, id, 1, "approve", fingerprint, &scope, 11).unwrap();
        let record = load_active_connection(&database, id, 12).unwrap();
        assert_eq!(
            projection(&record, 12).unwrap()["allow_ordinary_task_selected"],
            true
        );
        assert!(public_pairing_projection(&record, 12)
            .unwrap()
            .get("allow_ordinary_task_selected")
            .is_none());
        assert!(public_pairing_projection(&record, 12)
            .unwrap()
            .get("allow_project_create")
            .is_none());
        input.allow_ordinary_tasks = false;
        input.allow_chat_management = false;
        input.allow_chat_deletion = false;
        assert_eq!(approved_scope(&settings, &input), Err("invalid_request"));
    }

    #[test]
    fn chat_management_requires_separate_full_control_ordinary_opt_in() {
        let settings = crate::hive_settings::HiveSettings::default();
        let mut input: ApproveRequest = serde_json::from_value(json!({
            "fingerprint":"f","scope_kind":"full_control","allow_proposals":true,"allow_ordinary_tasks":true
        })).unwrap();
        assert!(
            !approved_scope(&settings, &input)
                .unwrap()
                .allow_chat_management
        );
        input.allow_chat_management = true;
        let scope = approved_scope(&settings, &input).unwrap();
        assert!(scope.allow_chat_management);
        assert!(!scope.allow_chat_deletion);
        assert!(encode_scope(&scope).unwrap().len() <= 256);
        input.allow_chat_deletion = true;
        let scope = approved_scope(&settings, &input).unwrap();
        assert!(scope.allow_chat_deletion);
        assert!(encode_scope(&scope).unwrap().len() <= 256);
        input.allow_chat_management = false;
        assert_eq!(approved_scope(&settings, &input), Err("invalid_request"));
        input.allow_chat_management = true;
        input.allow_ordinary_tasks = false;
        assert_eq!(approved_scope(&settings, &input), Err("invalid_request"));
        input.scope_kind = GrantScopeKind::Project;
        input.allow_ordinary_tasks = true;
        assert_eq!(approved_scope(&settings, &input), Err("invalid_request"));
    }

    #[test]
    fn combined_visual_archive_and_delete_scope_stays_bounded_and_owner_only() {
        let settings = crate::hive_settings::HiveSettings::default();
        let input: ApproveRequest = serde_json::from_value(json!({
            "fingerprint":"f","scope_kind":"full_control","allow_proposals":true,
            "allow_app_updates":true,"allow_ordinary_tasks":true,"allow_ui_snapshot":true,
            "allow_chat_management":true,"allow_chat_deletion":true
        }))
        .unwrap();
        let scope = approved_scope(&settings, &input).unwrap();
        let encoded = encode_scope(&scope).unwrap();
        assert!(encoded.len() <= 256);
        assert_eq!(serde_json::from_str::<GrantScope>(&encoded).unwrap(), scope);
        let database = db();
        let kp = key();
        let pending = request_pairing(
            &database,
            &hex::encode(kp.public_key().as_ref()),
            "request",
            10,
        )
        .unwrap();
        let id = pending["connection_id"].as_str().unwrap();
        let fingerprint = pending["fingerprint"].as_str().unwrap();
        approve_pairing(&database, id, 1, "approve", fingerprint, &scope, 11).unwrap();
        let record = load_active_connection(&database, id, 12).unwrap();
        let owner = projection(&record, 12).unwrap();
        let public = public_pairing_projection(&record, 12).unwrap();
        assert_eq!(public["ordinary_chat_readback_supported"], true);
        assert!(public.get("allow_ordinary_chat_readback").is_none());
        for field in [
            "allow_ui_snapshot",
            "allow_chat_management",
            "allow_chat_deletion",
        ] {
            assert_eq!(owner[field], true);
            assert!(public.get(field).is_none());
        }
    }

    #[test]
    fn full_scope_requires_explicit_target_and_preserves_old_project_history() {
        let dir = tempfile::tempdir().unwrap();
        let mut settings = crate::hive_settings::HiveSettings::default();
        for name in ["one", "two"] {
            let path = dir.path().join(name);
            std::fs::create_dir(&path).unwrap();
            settings
                .register_project(&path.to_string_lossy(), Some(name), Default::default())
                .unwrap();
        }
        let one = settings.projects()[0].project_id.clone();
        let two = settings.projects()[1].project_id.clone();
        let full = all_projects_scope();
        let input: ApproveRequest = serde_json::from_value(json!({
            "fingerprint":"f","scope_kind":"full_control","allow_proposals":true
        }))
        .unwrap();
        assert_eq!(approved_scope(&settings, &input), Ok(full.clone()));
        let mut autonomy_input = input;
        autonomy_input.allow_global_autonomy = true;
        let autonomy_scope = approved_scope(&settings, &autonomy_input).unwrap();
        assert!(autonomy_scope.allow_global_autonomy);
        assert!(!all_projects_scope().allow_global_autonomy);
        autonomy_input.scope_kind = GrantScopeKind::Project;
        assert_eq!(
            approved_scope(&settings, &autonomy_input),
            Err("invalid_request")
        );
        autonomy_input.scope_kind = GrantScopeKind::FullControl;
        let mut invalid = autonomy_input;
        invalid.project_id = one.clone();
        assert_eq!(approved_scope(&settings, &invalid), Err("invalid_request"));
        assert_eq!(
            target_project_scope(&settings, &full, None),
            Err("project_id_required")
        );
        assert_eq!(
            target_project_scope(&settings, &full, Some("unknown")),
            Err("project_not_available")
        );
        let target_one = target_project_scope(&settings, &full, Some(&one)).unwrap();
        let target_two = target_project_scope(&settings, &full, Some(&two)).unwrap();
        assert_ne!(target_one.binding_digest, target_two.binding_digest);
        assert_eq!(
            target_project_scope(&settings, &target_one, Some(&one)),
            Err("unexpected_project_id")
        );
        assert_eq!(
            serde_json::from_str::<GrantScope>(&encode_scope(&full).unwrap()).unwrap(),
            full
        );

        let database = db();
        let kp = key();
        let pending = request_pairing(
            &database,
            &hex::encode(kp.public_key().as_ref()),
            "request",
            10,
        )
        .unwrap();
        let id = pending["connection_id"].as_str().unwrap();
        let fingerprint = pending["fingerprint"].as_str().unwrap();
        approve_pairing(&database, id, 1, "approve", fingerprint, &target_one, 11).unwrap();
        let record = load_active_connection(&database, id, 12).unwrap();
        let old_proposal_id = uuid::Uuid::new_v4().to_string();
        apply_proposal_intent(
            &database,
            &record,
            &target_one,
            &old_proposal_id,
            ProposalIntent::Submit("historical"),
            12,
        )
        .unwrap();
        let changed = update_grant_scope(&database, id, 2, "full", fingerprint, &full, 13).unwrap();
        assert_eq!(changed["scope_kind"], "full_control");
        assert!(changed["project_id"].is_null());
        assert_eq!(changed["allow_proposals"], true);
        let record = load_active_connection(&database, id, 13).unwrap();
        assert_eq!(
            apply_targeted_proposal_intent(
                &database,
                &record,
                &full,
                &target_one,
                &old_proposal_id,
                ProposalIntent::Inspect,
                13
            )
            .unwrap()["state"],
            "pending"
        );
        assert_eq!(
            apply_targeted_proposal_intent(
                &database,
                &record,
                &full,
                &target_two,
                &old_proposal_id,
                ProposalIntent::Inspect,
                13
            ),
            Err("proposal_id_conflict")
        );
        let owner_target = owner_proposal_target(
            &database,
            &record,
            &settings,
            &full,
            &old_proposal_id,
            Some(&one),
        )
        .unwrap();
        apply_targeted_proposal_intent(
            &database,
            &record,
            &full,
            &owner_target,
            &old_proposal_id,
            ProposalIntent::Resolve("reviewed"),
            14,
        )
        .unwrap();
        let new_id = uuid::Uuid::new_v4().to_string();
        let second = apply_targeted_proposal_intent(
            &database,
            &record,
            &full,
            &target_two,
            &new_id,
            ProposalIntent::Submit("second"),
            15,
        )
        .unwrap();
        assert_eq!(second["project_id"].as_str(), Some(two.as_str()));
        assert_eq!(
            apply_targeted_proposal_intent(
                &database,
                &record,
                &full,
                &target_one,
                &old_proposal_id,
                ProposalIntent::Inspect,
                15
            )
            .unwrap()["state"],
            "reviewed"
        );
        assert_eq!(
            update_grant_scope(&database, id, 3, "narrow", fingerprint, &target_one, 16),
            Err("proposal_binding_locked")
        );
        // Even removed projects retain their owner-review record; no new
        // external access to the removed target is possible.
        assert!(settings.remove_project(&two).is_some());
        assert_eq!(
            target_project_scope(&settings, &full, Some(&two)),
            Err("project_not_available")
        );
        let owner_target =
            owner_proposal_target(&database, &record, &settings, &full, &new_id, Some(&two))
                .unwrap();
        assert_eq!(
            apply_targeted_proposal_intent(
                &database,
                &record,
                &full,
                &owner_target,
                &new_id,
                ProposalIntent::Resolve("dismissed"),
                17
            )
            .unwrap()["state"],
            "dismissed"
        );
        // New registrations are covered by explicit all-project consent.
        let third = dir.path().join("third");
        std::fs::create_dir(&third).unwrap();
        let three = settings
            .register_project(&third.to_string_lossy(), Some("third"), Default::default())
            .unwrap()
            .project_id
            .clone();
        assert!(target_project_scope(&settings, &full, Some(&three)).is_ok());
    }

    #[test]
    fn schedule_signature_body_has_exact_canonical_field_order() {
        let body = ScheduleSetBody {
            schedule_id: "schedule-1".into(),
            expected_revision: "a".repeat(64),
            enabled: false,
        };
        let encoded = serde_json::to_string(&body).unwrap();
        assert_eq!(
            encoded,
            format!(
                "{{\"schedule_id\":\"schedule-1\",\"expected_revision\":\"{}\",\"enabled\":false}}",
                "a".repeat(64)
            )
        );
        let malformed = serde_json::from_value::<ScheduleSetBody>(json!({
            "schedule_id":"schedule-1","expected_revision":"a".repeat(64),"enabled":false,"command":"run"
        }));
        assert!(malformed.is_err());
    }

    #[test]
    fn targeted_signature_binds_project_operation_and_revision() {
        let database = db();
        let kp = key();
        let pending = request_pairing(
            &database,
            &hex::encode(kp.public_key().as_ref()),
            "request",
            10,
        )
        .unwrap();
        let id = pending["connection_id"].as_str().unwrap();
        let fingerprint = pending["fingerprint"].as_str().unwrap();
        approve_pairing(
            &database,
            id,
            1,
            "approve",
            fingerprint,
            &all_projects_scope(),
            11,
        )
        .unwrap();
        let record = load_active_connection(&database, id, 12).unwrap();
        let request_id = uuid::Uuid::new_v4().to_string();
        let nonce = Nonce {
            value: "a".repeat(64),
            grant_version: record.revision,
            expires_at_ms: 100,
        };
        let operation = "local_bridge.status";
        let message = evohime_desktop_ipc::session::local_assistant_project_challenge_message(
            id,
            "client",
            record.revision,
            &request_id,
            &nonce.value,
            operation,
            "one",
            "",
            "",
        );
        let signature = hex::encode(kp.sign(&message).as_ref());
        let proof = SignedProposal {
            operation,
            proposal_id: "",
            goal_sha256: "",
            signature: &signature,
        };
        assert!(verify_project_signature(
            &record,
            "client",
            &request_id,
            &nonce,
            "one",
            &proof,
            12
        )
        .is_ok());
        assert!(verify_project_signature(
            &record,
            "client",
            &request_id,
            &nonce,
            "two",
            &proof,
            12
        )
        .is_err());
        assert!(verify_signature(&record, "client", &request_id, &nonce, &signature, 12).is_err());
        let other = SignedProposal {
            operation: "local_bridge.submit_proposal",
            ..proof
        };
        assert!(verify_project_signature(
            &record,
            "client",
            &request_id,
            &nonce,
            "one",
            &other,
            12
        )
        .is_err());
        update_grant_scope(&database, id, 2, "new", fingerprint, &inventory_scope(), 13).unwrap();
        let latest = load_active_connection(&database, id, 14).unwrap();
        assert!(verify_project_signature(
            &latest,
            "client",
            &request_id,
            &nonce,
            "one",
            &other,
            14
        )
        .is_err());
    }

    #[test]
    fn combined_scope_keeps_legacy_encoding_and_fences_old_proofs() {
        let project = scope();
        let old_json = serde_json::to_string(&project).unwrap();
        assert_eq!(encode_scope(&project).unwrap(), old_json);
        assert!(serde_json::from_str::<GrantScope>(&old_json)
            .unwrap()
            .scope_kind
            .is_project());
        assert_eq!(
            encode_scope(&inventory_scope()).unwrap(),
            serde_json::to_string(&inventory_scope()).unwrap()
        );
        let mut combined = project.clone();
        combined.scope_kind = GrantScopeKind::ProjectAndHiveInventory;
        assert!(combined.scope_kind.has_inventory() && combined.scope_kind.has_project());
        let mut longest = combined.clone();
        longest.project_id = "p".repeat(128);
        let compact = encode_scope(&longest).unwrap();
        assert!(compact.len() <= 256);
        assert_eq!(
            serde_json::from_str::<GrantScope>(&compact).unwrap(),
            longest
        );

        let database = db();
        let kp = key();
        let public = hex::encode(kp.public_key().as_ref());
        let pending = request_pairing(&database, &public, "request", 10).unwrap();
        let id = pending["connection_id"].as_str().unwrap();
        let fingerprint = pending["fingerprint"].as_str().unwrap();
        let grant =
            approve_pairing(&database, id, 1, "approve", fingerprint, &project, 11).unwrap();
        let old = load_active_connection(&database, id, 12).unwrap();
        let request_id = uuid::Uuid::new_v4().to_string();
        let nonce = Nonce {
            value: "b".repeat(64),
            grant_version: old.revision,
            expires_at_ms: 100,
        };
        let message = evohime_desktop_ipc::session::local_assistant_status_challenge_message(
            id,
            "client",
            old.revision,
            &request_id,
            &nonce.value,
        );
        let signature = hex::encode(kp.sign(&message).as_ref());
        assert!(verify_signature(&old, "client", &request_id, &nonce, &signature, 12).is_ok());
        assert_eq!(
            update_grant_scope(&database, id, 2, "wrong", &"0".repeat(64), &combined, 13),
            Err("fingerprint_mismatch")
        );
        let updated =
            update_grant_scope(&database, id, 2, "update", fingerprint, &combined, 13).unwrap();
        assert_eq!(updated["version"], 3);
        assert_eq!(updated["scope_kind"], "project_and_hive_inventory");
        assert_eq!(updated["expires_at_ms"], grant["expires_at_ms"]);
        assert_eq!(
            update_grant_scope(&database, id, 2, "update", fingerprint, &combined, 14).unwrap(),
            updated
        );
        assert!(
            update_grant_scope(&database, id, 2, "changed", fingerprint, &project, 14).is_err()
        );
        let current = load_active_connection(&database, id, 14).unwrap();
        assert_eq!(active_scope(&current, 14), Ok(combined));
        assert_eq!(current.external_identity, old.external_identity);
        assert!(verify_signature(&current, "client", &request_id, &nonce, &signature, 14).is_err());
        assert!(serde_json::from_value::<UpdateScopeRequest>(
            json!({"fingerprint":fingerprint,"project_id":"project-a"})
        )
        .is_err());
        revoke_grant(&database, id, 3, "revoke", 15).unwrap();
        assert!(update_grant_scope(&database, id, 4, "reopen", fingerprint, &project, 16).is_err());
    }

    #[test]
    fn scope_narrowing_preserves_the_owner_inbox_and_never_rebinds_proposals() {
        let database = db();
        let kp = key();
        let pending = request_pairing(
            &database,
            &hex::encode(kp.public_key().as_ref()),
            "request",
            10,
        )
        .unwrap();
        let id = pending["connection_id"].as_str().unwrap();
        let fingerprint = pending["fingerprint"].as_str().unwrap();
        let mut project = scope();
        project.allow_proposals = true;
        approve_pairing(&database, id, 1, "approve", fingerprint, &project, 11).unwrap();
        let record = load_active_connection(&database, id, 12).unwrap();
        let proposal = uuid::Uuid::new_v4().to_string();
        apply_proposal_intent(
            &database,
            &record,
            &project,
            &proposal,
            ProposalIntent::Submit("owner review"),
            12,
        )
        .unwrap();
        let mut narrowed = project.clone();
        narrowed.scope_kind = GrantScopeKind::ProjectAndHiveInventory;
        narrowed.allow_proposals = false;
        update_grant_scope(&database, id, 2, "narrow", fingerprint, &narrowed, 13).unwrap();
        let record = load_active_connection(&database, id, 13).unwrap();
        assert_eq!(
            apply_proposal_intent(
                &database,
                &record,
                &narrowed,
                &proposal,
                ProposalIntent::Inspect,
                13
            ),
            Err("permission_denied")
        );
        assert_eq!(
            apply_proposal_intent(
                &database,
                &record,
                &narrowed,
                &proposal,
                ProposalIntent::Resolve("cancelled"),
                13
            ),
            Err("permission_denied")
        );
        let reviewed = apply_proposal_intent(
            &database,
            &record,
            &narrowed,
            &proposal,
            ProposalIntent::Resolve("dismissed"),
            14,
        )
        .unwrap();
        assert_eq!(reviewed["state"], "dismissed");
        let mut other = narrowed.clone();
        other.project_id = "project-b".into();
        assert_eq!(
            update_grant_scope(&database, id, 3, "rebind", fingerprint, &other, 15),
            Err("proposal_binding_locked")
        );
        assert_eq!(
            update_grant_scope(
                &database,
                id,
                3,
                "unbind",
                fingerprint,
                &inventory_scope(),
                15
            ),
            Err("proposal_binding_locked")
        );
        assert_eq!(
            load_active_connection(&database, id, 15).unwrap().revision,
            3
        );
    }

    #[test]
    fn inventory_consent_never_broadens_legacy_grants_or_enables_proposals() {
        let old: GrantScope = serde_json::from_value(json!({
            "project_id":"project-a","binding_digest":"a".repeat(64),"allow_proposals":true
        }))
        .unwrap();
        assert_eq!(old.scope_kind, GrantScopeKind::Project);
        let settings = crate::hive_settings::HiveSettings::default();
        let request: ApproveRequest = serde_json::from_value(json!({
            "fingerprint":"f", "scope_kind":"hive_inventory"
        }))
        .unwrap();
        assert_eq!(approved_scope(&settings, &request), Ok(inventory_scope()));
        let mut invalid = request;
        invalid.allow_proposals = true;
        assert_eq!(approved_scope(&settings, &invalid), Err("invalid_request"));
        invalid.allow_proposals = false;
        invalid.project_id = "project-a".into();
        assert_eq!(approved_scope(&settings, &invalid), Err("invalid_request"));

        let database = db();
        let kp = key();
        let public = hex::encode(kp.public_key().as_ref());
        let pending = request_pairing(&database, &public, "request", 10).unwrap();
        let id = pending["connection_id"].as_str().unwrap();
        let fingerprint = pending["fingerprint"].as_str().unwrap();
        let grant = approve_pairing(
            &database,
            id,
            1,
            "approve",
            fingerprint,
            &inventory_scope(),
            11,
        )
        .unwrap();
        assert_eq!(grant["scope_kind"], "hive_inventory");
        assert!(grant["project_id"].is_null());
        assert_eq!(grant["allow_proposals"], false);
        assert!(request_pairing(&database, &public, "unsigned", 12)
            .unwrap()
            .get("scope_kind")
            .is_none());
        assert!(approve_pairing(&database, id, 2, "upgrade", fingerprint, &scope(), 12).is_err());
        let record = load_active_connection(&database, id, 12).unwrap();
        assert_eq!(active_scope(&record, 12), Ok(inventory_scope()));
        let proposal = uuid::Uuid::new_v4().to_string();
        assert!(apply_proposal_intent(
            &database,
            &record,
            &inventory_scope(),
            &proposal,
            ProposalIntent::Submit("not allowed"),
            12
        )
        .is_err());
        revoke_grant(&database, id, record.revision, "revoke", 13).unwrap();
        assert!(load_active_connection(&database, id, 14).is_err());
    }

    #[test]
    fn inventory_returns_bounded_registered_metadata_and_no_unmatched_status() {
        let mut settings = crate::hive_settings::HiveSettings::default();
        for index in 0..65 {
            settings
                .projects
                .push(evohime_hive_contract::settings::HiveProject {
                    project_id: format!("project-{index}"),
                    path: format!("/private/not-exposed/{index}"),
                    name: format!("Fixture {index}"),
                    permissions: Default::default(),
                    max_parallel_subagents: None,
                });
        }
        let mut snapshot = crate::hive_state::HiveStateSnapshot::default();
        snapshot
            .projects
            .push(evohime_hive_contract::state::HiveProjectSummary {
                project_id: "project-1".into(),
                path: settings.projects[1].path.clone(),
                name: "untrusted runtime label".into(),
                permissions: Default::default(),
                max_parallel_subagents: None,
                direct_batch_ceiling: None,
                paused: false,
                queen: snapshot.queen.clone(),
                metrics: Default::default(),
                active_agents_count: 7,
                attention_count: 2,
                daily_cost_nano_usd: None,
                requests_today: 0,
                survey_stale: false,
                survey_phase: None,
                last_scanned_at_ms: None,
            });
        let result = inventory_projection(&settings, &snapshot, 20).unwrap();
        assert_eq!(result["total_projects"], 65);
        assert_eq!(result["truncated"], true);
        let rows = result["projects"].as_array().unwrap();
        assert_eq!(rows.len(), 64);
        assert_eq!(rows[0]["status_available"], false);
        assert!(rows[0]["active_agents"].is_null());
        assert_eq!(rows[1]["status_available"], true);
        assert_eq!(rows[1]["active_agents"], 7);
        assert_eq!(rows[1]["label"], "Fixture 1");
        assert!(!result.to_string().contains("/private/not-exposed"));
        snapshot.projects[0].path = "/old/changed/path".into();
        assert_eq!(
            inventory_projection(&settings, &snapshot, 21).unwrap()["projects"][1]
                ["status_available"],
            false
        );
        assert_eq!(result["capabilities"], json!(["hive_inventory"]));
    }

    #[test]
    fn canonical_project_paths_preserve_distinct_case_and_project_identity() {
        assert_ne!(
            canonical_binding_digest("p", r"C:\\work\\Foo"),
            canonical_binding_digest("p", r"C:\\work\\foo")
        );
        assert_ne!(
            canonical_binding_digest("p1", r"C:\\work\\Foo"),
            canonical_binding_digest("p2", r"C:\\work\\Foo")
        );
    }
    #[test]
    fn actual_owner_approval_is_atomic_fenced_and_never_exposes_public_key_as_principal() {
        let db = db();
        let keypair = key();
        let public = hex::encode(keypair.public_key().as_ref());
        let pending = request_pairing(&db, &public, "request", 10).unwrap();
        let id = pending["connection_id"].as_str().unwrap();
        let expected = pending["version"].as_u64().unwrap();
        let fingerprint = pending["fingerprint"].as_str().unwrap();
        assert_ne!(fingerprint, public);
        assert!(!pending.to_string().contains(&public));
        assert_eq!(request_pairing(&db, &public, "retry", 11).unwrap(), pending);
        assert!(load_active_connection(&db, id, 11).is_err());
        assert_eq!(
            approve_pairing(&db, id, expected, "wrong", &"0".repeat(64), &scope(), 12),
            Err("fingerprint_mismatch")
        );
        assert!(
            !store::local_assistant_claim(&db, id)
                .unwrap()
                .unwrap()
                .consumed
        );
        db.execute_batch("CREATE TRIGGER reject_activation BEFORE UPDATE ON remote_conversation_channels BEGIN SELECT RAISE(ABORT,'test'); END;").unwrap();
        assert!(approve_pairing(&db, id, expected, "approve", fingerprint, &scope(), 12).is_err());
        assert!(
            !store::local_assistant_claim(&db, id)
                .unwrap()
                .unwrap()
                .consumed
        );
        assert_eq!(
            load_connection(&db, id).unwrap().1.state,
            channel::ConnectionState::Pairing
        );
        db.execute_batch("DROP TRIGGER reject_activation;").unwrap();
        let active =
            approve_pairing(&db, id, expected, "approve", fingerprint, &scope(), 13).unwrap();
        assert_eq!(active["state"], "active");
        assert_eq!(active["project_id"], "project-a");
        let unsigned = request_pairing(&db, &public, "unsigned-retry", 14).unwrap();
        assert_eq!(unsigned["connection_id"], active["connection_id"]);
        assert_eq!(unsigned["version"], active["version"]);
        assert_eq!(unsigned["expires_at_ms"], active["expires_at_ms"]);
        assert_eq!(unsigned["state"], "active");
        assert!(unsigned.get("project_id").is_none());
        assert!(unsigned.get("allow_proposals").is_none());
        assert!(!active.to_string().contains(&public));
        assert_eq!(
            approve_pairing(&db, id, expected, "approve", fingerprint, &scope(), 14).unwrap(),
            active
        );
        let mut other = scope();
        other.project_id = "project-b".into();
        assert!(approve_pairing(&db, id, expected, "approve", fingerprint, &other, 14).is_err());
        let record = load_active_connection(&db, id, 14).unwrap();
        assert_eq!(active_scope(&record, 14).unwrap(), scope());
        assert!(load_active_connection(&db, id, record.expires_at_ms).is_err());
        let revoked = revoke_grant(&db, id, record.revision, "revoke", 15).unwrap();
        assert_eq!(revoked["state"], "revoked");
        assert!(load_active_connection(&db, id, 16).is_err());
        assert!(request_pairing(&db, &public, "replay", 16).is_err());
    }
    #[test]
    fn expired_grant_cleanup_keeps_revocation_until_expiry_and_never_reuses_id() {
        let db = db();
        let kp = key();
        let public = hex::encode(kp.public_key().as_ref());
        let pending = request_pairing(&db, &public, "request", 10).unwrap();
        let id = pending["connection_id"].as_str().unwrap();
        let grant = approve_pairing(
            &db,
            id,
            1,
            "approve",
            pending["fingerprint"].as_str().unwrap(),
            &scope(),
            11,
        )
        .unwrap();
        let expiry = grant["expires_at_ms"].as_i64().unwrap();
        revoke_grant(&db, id, 2, "revoke", 12).unwrap();
        assert_eq!(
            request_pairing(&db, &public, "retry", expiry - 1),
            Err("fresh_key_required")
        );
        let fresh = request_pairing(&db, &public, "new-pairing", expiry).unwrap();
        assert_ne!(fresh["connection_id"], id);
        assert!(store::load(&db, id).unwrap().is_none());
        assert!(store::local_assistant_claim(&db, id).unwrap().is_none());
        assert!(
            load_active_connection(&db, fresh["connection_id"].as_str().unwrap(), expiry).is_err()
        );
    }

    #[test]
    fn expired_active_grant_requires_new_owner_pairing_without_renewing_scope() {
        let db = db();
        let kp = key();
        let public = hex::encode(kp.public_key().as_ref());
        let pending = request_pairing(&db, &public, "request", 10).unwrap();
        let id = pending["connection_id"].as_str().unwrap();
        let active = approve_pairing(
            &db,
            id,
            1,
            "approve",
            pending["fingerprint"].as_str().unwrap(),
            &scope(),
            11,
        )
        .unwrap();
        let expiry = active["expires_at_ms"].as_i64().unwrap();

        let before_expiry =
            request_pairing(&db, &public, "same-owner-before-expiry", expiry - 1).unwrap();
        assert_eq!(before_expiry["connection_id"], active["connection_id"]);
        assert_eq!(before_expiry["version"], active["version"]);
        assert_eq!(before_expiry["expires_at_ms"], active["expires_at_ms"]);
        assert_eq!(before_expiry["state"], "active");
        assert!(before_expiry.get("scope_kind").is_none());

        let after_expiry = request_pairing(&db, &public, "new-owner-pairing", expiry).unwrap();
        assert_ne!(after_expiry["connection_id"], active["connection_id"]);
        assert_eq!(after_expiry["state"], "pairing");
        assert_eq!(after_expiry["version"], 1);
        assert!(after_expiry.get("scope_kind").is_none());
        assert!(load_active_connection(
            &db,
            after_expiry["connection_id"].as_str().unwrap(),
            expiry
        )
        .is_err());
    }

    #[test]
    fn expired_pending_claim_cannot_be_approved() {
        let db = db();
        let keypair = key();
        let pending = request_pairing(
            &db,
            &hex::encode(keypair.public_key().as_ref()),
            "request",
            10,
        )
        .unwrap();
        let id = pending["connection_id"].as_str().unwrap();
        assert_eq!(
            approve_pairing(
                &db,
                id,
                1,
                "approve",
                pending["fingerprint"].as_str().unwrap(),
                &scope(),
                pending["expires_at_ms"].as_i64().unwrap()
            ),
            Err("grant_not_pending")
        );
        assert!(
            !store::local_assistant_claim(&db, id)
                .unwrap()
                .unwrap()
                .consumed
        );
    }
    #[test]
    fn nonce_and_ed25519_proof_bind_actual_session_grant_revision_and_request() {
        let db = db();
        let keypair = key();
        let pending = request_pairing(
            &db,
            &hex::encode(keypair.public_key().as_ref()),
            "request",
            10,
        )
        .unwrap();
        let id = pending["connection_id"].as_str().unwrap();
        approve_pairing(
            &db,
            id,
            1,
            "approve",
            pending["fingerprint"].as_str().unwrap(),
            &scope(),
            11,
        )
        .unwrap();
        let record = load_active_connection(&db, id, 12).unwrap();
        let nonce = Nonce {
            value: "b".repeat(64),
            grant_version: record.revision,
            expires_at_ms: 30,
        };
        let request_id = "request-id";
        let client_id = "cli-actual";
        let message = evohime_desktop_ipc::session::local_assistant_status_challenge_message(
            id,
            client_id,
            record.revision,
            request_id,
            &nonce.value,
        );
        let sig = hex::encode(keypair.sign(&message).as_ref());
        assert!(verify_signature(&record, client_id, request_id, &nonce, &sig, 12).is_ok());
        assert!(verify_signature(&record, "cli-other", request_id, &nonce, &sig, 12).is_err());
        assert!(verify_signature(&record, client_id, "other-request", &nonce, &sig, 12).is_err());
        assert!(verify_signature(&record, client_id, request_id, &nonce, &sig, 30).is_err());
        let mut changed = record.clone();
        changed.revision += 1;
        assert!(verify_signature(&changed, client_id, request_id, &nonce, &sig, 12).is_err());
        let wrong = key();
        assert!(verify_signature(
            &record,
            client_id,
            request_id,
            &nonce,
            &hex::encode(wrong.sign(&message).as_ref()),
            12
        )
        .is_err());
        nonces()
            .lock()
            .unwrap()
            .insert((client_id.into(), id.into()), nonce);
        assert!(take_nonce("cli-other", id).is_err());
        assert!(take_nonce(client_id, id).is_ok());
        assert!(take_nonce(client_id, id).is_err());
    }
    #[test]
    fn proposal_requires_explicit_scope_and_replay_survives_database_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("local-proposals.db");
        let db = rusqlite::Connection::open(&path).unwrap();
        store::install_schema(&db).unwrap();
        let keypair = key();
        let pending =
            request_pairing(&db, &hex::encode(keypair.public_key().as_ref()), "pair", 1).unwrap();
        let connection = pending["connection_id"].as_str().unwrap();
        let fingerprint = pending["fingerprint"].as_str().unwrap();
        let mut allowed_scope = scope();
        allowed_scope.allow_proposals = true;
        let read_only_pending = request_pairing(
            &db,
            &hex::encode(key().public_key().as_ref()),
            "read-only",
            1,
        )
        .unwrap();
        let read_only_id = read_only_pending["connection_id"].as_str().unwrap();
        approve_pairing(
            &db,
            read_only_id,
            1,
            "approve-read",
            read_only_pending["fingerprint"].as_str().unwrap(),
            &scope(),
            2,
        )
        .unwrap();
        let read_only = load_active_connection(&db, read_only_id, 3).unwrap();
        let proposal_id = uuid::Uuid::new_v4().to_string();
        assert_eq!(
            apply_proposal_intent(
                &db,
                &read_only,
                &scope(),
                &proposal_id,
                ProposalIntent::Submit("read-only cannot submit"),
                3
            ),
            Err("permission_denied")
        );
        approve_pairing(
            &db,
            connection,
            1,
            "approve",
            fingerprint,
            &allowed_scope,
            2,
        )
        .unwrap();
        let record = load_active_connection(&db, connection, 3).unwrap();
        let goal = "Неисполняемое предложение\nдля владельца";
        let first = apply_proposal_intent(
            &db,
            &record,
            &allowed_scope,
            &proposal_id,
            ProposalIntent::Submit(goal),
            3,
        )
        .unwrap();
        assert_eq!(first["state"], "pending");
        assert!(first.get("goal").is_none());
        assert!(!first.to_string().contains(goal));
        assert_eq!(
            apply_proposal_intent(
                &db,
                &record,
                &allowed_scope,
                &proposal_id,
                ProposalIntent::Submit("изменённый текст"),
                4
            ),
            Err("proposal_id_conflict")
        );
        assert_eq!(
            apply_proposal_intent(
                &db,
                &record,
                &allowed_scope,
                &uuid::Uuid::new_v4().to_string(),
                ProposalIntent::Submit("overflow"),
                4
            ),
            Err("proposal_capacity")
        );
        assert!(
            store::local_assistant_proposal(&db, read_only_id, &proposal_id)
                .unwrap()
                .is_none()
        );
        drop(db);
        let db = rusqlite::Connection::open(&path).unwrap();
        store::install_schema(&db).unwrap();
        let record = load_active_connection(&db, connection, 5).unwrap();
        assert_eq!(
            apply_proposal_intent(
                &db,
                &record,
                &allowed_scope,
                &proposal_id,
                ProposalIntent::Submit(goal),
                5
            )
            .unwrap(),
            first
        );
        let reviewed = apply_proposal_intent(
            &db,
            &record,
            &allowed_scope,
            &proposal_id,
            ProposalIntent::Resolve("reviewed"),
            6,
        )
        .unwrap();
        assert_eq!(reviewed["state"], "reviewed");
        assert_eq!(
            apply_proposal_intent(
                &db,
                &record,
                &allowed_scope,
                &proposal_id,
                ProposalIntent::Resolve("reviewed"),
                7
            )
            .unwrap(),
            reviewed
        );
        assert_eq!(
            apply_proposal_intent(
                &db,
                &record,
                &allowed_scope,
                &proposal_id,
                ProposalIntent::Resolve("cancelled"),
                7
            ),
            Err("proposal_already_resolved")
        );
        assert_eq!(
            apply_proposal_intent(
                &db,
                &record,
                &allowed_scope,
                &proposal_id,
                ProposalIntent::Submit(goal),
                7
            )
            .unwrap(),
            reviewed
        );
        let another_id = uuid::Uuid::new_v4().to_string();
        apply_proposal_intent(
            &db,
            &record,
            &allowed_scope,
            &another_id,
            ProposalIntent::Submit("another"),
            8,
        )
        .unwrap();
        assert_eq!(
            apply_proposal_intent(
                &db,
                &record,
                &allowed_scope,
                &another_id,
                ProposalIntent::Resolve("cancelled"),
                9
            )
            .unwrap()["state"],
            "cancelled"
        );
        assert_eq!(
            store::local_assistant_proposals(&db, connection)
                .unwrap()
                .len(),
            2
        );
        revoke_grant(&db, connection, record.revision, "revoke", 10).unwrap();
        assert!(apply_proposal_intent(
            &db,
            &record,
            &allowed_scope,
            &proposal_id,
            ProposalIntent::Inspect,
            11
        )
        .is_err());
        assert!(!valid_goal("\u{0}command"));
        assert!(!valid_goal(
            &"x".repeat(store::MAX_LOCAL_PROPOSAL_GOAL_BYTES + 1)
        ));
        assert!(!valid_proposal_id("00000000-0000-4000-0000-000000000000"));
    }

    #[test]
    fn proposal_signature_binds_intent_uuid_and_payload_digest() {
        let db = db();
        let keypair = key();
        let pending =
            request_pairing(&db, &hex::encode(keypair.public_key().as_ref()), "pair", 1).unwrap();
        let id = pending["connection_id"].as_str().unwrap();
        let mut scope = scope();
        scope.allow_proposals = true;
        approve_pairing(
            &db,
            id,
            1,
            "approve",
            pending["fingerprint"].as_str().unwrap(),
            &scope,
            2,
        )
        .unwrap();
        let record = load_active_connection(&db, id, 3).unwrap();
        let proposal_id = uuid::Uuid::new_v4().to_string();
        let nonce = Nonce {
            value: "b".repeat(64),
            grant_version: record.revision,
            expires_at_ms: 10,
        };
        let request_id = uuid::Uuid::new_v4().to_string();
        let digest = crate::sha256_hex(b"goal");
        let operation = "local_bridge.submit_proposal";
        let signed = evohime_desktop_ipc::session::local_assistant_proposal_challenge_message(
            id,
            "actual-client",
            record.revision,
            &request_id,
            &nonce.value,
            operation,
            &proposal_id,
            &digest,
        );
        let signature = hex::encode(keypair.sign(&signed).as_ref());
        let proof = SignedProposal {
            operation,
            proposal_id: &proposal_id,
            goal_sha256: &digest,
            signature: &signature,
        };
        assert!(verify_proposal_signature(
            &record,
            "actual-client",
            &request_id,
            &nonce,
            &proof,
            3
        )
        .is_ok());
        assert!(
            verify_proposal_signature(&record, "other-client", &request_id, &nonce, &proof, 3)
                .is_err()
        );
        assert!(verify_proposal_signature(
            &record,
            "actual-client",
            &request_id,
            &nonce,
            &proof,
            10
        )
        .is_err());
        assert!(verify_proposal_signature(
            &record,
            "actual-client",
            &request_id,
            &nonce,
            &SignedProposal {
                operation: "local_bridge.cancel_proposal",
                ..proof
            },
            3
        )
        .is_err());
        assert!(verify_proposal_signature(
            &record,
            "actual-client",
            &request_id,
            &nonce,
            &SignedProposal {
                proposal_id: "7f6eef8e-f891-4aeb-aaa9-42e86cc42634",
                ..proof
            },
            3
        )
        .is_err());
        assert!(verify_proposal_signature(
            &record,
            "actual-client",
            &request_id,
            &nonce,
            &SignedProposal {
                goal_sha256: "",
                ..proof
            },
            3
        )
        .is_err());
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn update_wire_requires_explicit_upgrade_consent_and_verified_owner_ack() {
        let dir = tempfile::tempdir().unwrap();
        let journal = EventJournal::open(dir.path().join("update-wire.db")).unwrap();
        let bridge = IpcBridge::new(journal);
        let cli = AuthenticatedIpcClient {
            connection_generation: "test-update-cli".into(),
            owner_shell_verified: false,
            client_id: uuid::Uuid::new_v4().to_string(),
            client_role: "cli".into(),
            client_capabilities: vec!["local-assistant-bridge-v1".into()],
        };
        let owner = AuthenticatedIpcClient {
            connection_generation: "test-update-owner".into(),
            owner_shell_verified: true,
            client_id: uuid::Uuid::new_v4().to_string(),
            client_role: "shell".into(),
            client_capabilities: vec![],
        };
        let command = |op: &str, id: &str, rev: u64, body: Option<Value>| {
            generated::RemoteConversationChannelsCommand {
                schema_version: 1,
                operation: op.into(),
                connection_id: id.into(),
                expected_version: rev,
                idempotency_key: uuid::Uuid::new_v4().to_string(),
                payload: body
                    .map(|body| serde_json::to_vec(&body).unwrap())
                    .unwrap_or_default(),
            }
        };
        let request_id = || uuid::Uuid::new_v4().to_string();
        let kp = key();
        let pending = bridge
            .local_assistant_bridge_inner(
                &request_id(),
                &command(
                    "local_bridge.request",
                    "",
                    0,
                    Some(json!({"public_key":hex::encode(kp.public_key().as_ref())})),
                ),
                Some(&cli),
            )
            .await
            .unwrap();
        let id = pending["connection_id"].as_str().unwrap();
        let approve = command(
            "local_bridge.approve",
            id,
            1,
            Some(
                json!({"fingerprint":pending["fingerprint"],"scope_kind":"full_control","allow_proposals":true}),
            ),
        );
        let old = bridge
            .local_assistant_bridge_inner(&request_id(), &approve, Some(&owner))
            .await
            .unwrap();
        assert_eq!(old["allow_app_updates"], false);
        assert_eq!(old["allow_ordinary_tasks"], false);
        {
            let db = bridge.journal.database().lock().await;
            let record = load_active_connection(
                db.connection(),
                id,
                crate::task_memory::now_millis() as i64,
            )
            .unwrap();
            assert_eq!(
                authorize_ordinary_task_grant(db.connection(), &record),
                Err("permission_denied")
            );
        }
        let operation_id = uuid::Uuid::new_v4().to_string();
        let challenge = command("local_bridge.challenge", id, 0, None);
        let old_nonce = bridge
            .local_assistant_bridge_inner(&request_id(), &challenge, Some(&cli))
            .await
            .unwrap();
        let op = "local_bridge.update_request";
        let old_req = request_id();
        let sign = |request: &str, nonce: &Value, operation: &str, digest: &str| {
            let bytes = evohime_desktop_ipc::session::local_assistant_proposal_challenge_message(
                id,
                &cli.client_id,
                nonce["version"].as_u64().unwrap(),
                request,
                nonce["nonce"].as_str().unwrap(),
                operation,
                &operation_id,
                digest,
            );
            hex::encode(kp.sign(&bytes).as_ref())
        };
        let digest = crate::sha256_hex(b"check");
        let body = |req: &str, nonce: &Value| {
            Some(
                json!({"operation_id":operation_id,"action":"check","signature":sign(req,nonce,op,&digest)}),
            )
        };
        assert_eq!(
            bridge
                .local_assistant_bridge_inner(
                    &old_req,
                    &command(op, id, 2, body(&old_req, &old_nonce)),
                    Some(&cli)
                )
                .await,
            Err("permission_denied")
        );
        let upgrade = command(
            "local_bridge.owner_update_scope",
            id,
            2,
            Some(
                json!({"fingerprint":pending["fingerprint"],"scope_kind":"full_control","allow_proposals":true,"allow_app_updates":true}),
            ),
        );
        let new = bridge
            .local_assistant_bridge_inner(&request_id(), &upgrade, Some(&owner))
            .await
            .unwrap();
        assert_eq!(new["allow_app_updates"], true);
        assert_eq!(new["allow_ordinary_tasks"], false);
        let nonce = bridge
            .local_assistant_bridge_inner(&request_id(), &challenge, Some(&cli))
            .await
            .unwrap();
        let req = request_id();
        let queued = bridge
            .local_assistant_bridge_inner(&req, &command(op, id, 3, body(&req, &nonce)), Some(&cli))
            .await
            .unwrap();
        assert_eq!(queued["state"], "queued");
        let poll = command(
            "local_bridge.owner_update_poll",
            "local-assistant-update",
            0,
            None,
        );
        assert!(bridge
            .local_assistant_bridge_inner(&request_id(), &poll, Some(&cli))
            .await
            .is_err());
        let claimed = bridge
            .local_assistant_bridge_inner(&request_id(), &poll, Some(&owner))
            .await
            .unwrap();
        assert_eq!(claimed["command"]["operation_id"], operation_id);
        let ack = command(
            "local_bridge.owner_update_ack",
            "local-assistant-update",
            0,
            Some(json!({
                "connection_id":id,"operation_id":operation_id,"grant_revision":3,
                "result":{"phase":"available","installed_modules":[{"module":"core","version":"0.0.999"}],"available_modules":[],
                    "restart_required":false,"observed_at_ms":crate::task_memory::now_millis(),"check_outcome":"observed"}
            })),
        );
        assert!(bridge
            .local_assistant_bridge_inner(&request_id(), &ack, Some(&cli))
            .await
            .is_err());
        assert_eq!(
            bridge
                .local_assistant_bridge_inner(&request_id(), &ack, Some(&owner))
                .await
                .unwrap()["acknowledged"],
            true
        );
        tokio::time::sleep(std::time::Duration::from_millis(1050)).await;
        let nonce = bridge
            .local_assistant_bridge_inner(&request_id(), &challenge, Some(&cli))
            .await
            .unwrap();
        let receipt_op = "local_bridge.update_receipt";
        let receipt_req = request_id();
        let result=bridge.local_assistant_bridge_inner(&receipt_req,&command(receipt_op,id,3,Some(json!({
            "operation_id":operation_id,"signature":sign(&receipt_req,&nonce,receipt_op,"")
        }))),Some(&cli)).await.unwrap();
        assert_eq!(result["state"], "completed");
        assert_eq!(
            result["result"]["installed_modules"][0]["version"],
            "0.0.999"
        );
        assert!(bridge
            .local_assistant_bridge_inner(&request_id(), &poll, Some(&owner))
            .await
            .unwrap()["command"]
            .is_null());
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn inventory_wire_requires_explicit_owner_scope_and_operation_bound_proof() {
        let dir = tempfile::tempdir().unwrap();
        let journal = EventJournal::open(dir.path().join("inventory-wire.db")).unwrap();
        let mut settings = crate::hive_settings::HiveSettings::default();
        for name in ["one", "two"] {
            let path = dir.path().join(name);
            std::fs::create_dir(&path).unwrap();
            settings
                .register_project(&path.to_string_lossy(), Some(name), Default::default())
                .unwrap();
        }
        journal.save_hive_settings(&settings).await.unwrap();
        let (coordinator, _events) = TaskCoordinator::new_with_journal(16, None, journal.clone());
        let bridge = IpcBridge::with_coordinator(journal.clone(), coordinator);
        let cli = AuthenticatedIpcClient {
            connection_generation: "test-connection".into(),
            owner_shell_verified: false,
            client_id: uuid::Uuid::new_v4().to_string(),
            client_role: "cli".into(),
            client_capabilities: vec!["local-assistant-bridge-v1".into()],
        };
        let owner = AuthenticatedIpcClient {
            connection_generation: "test-connection".into(),
            owner_shell_verified: true,
            client_id: "installed-owner".into(),
            client_role: "shell".into(),
            client_capabilities: vec![],
        };
        let command = |operation: &str, id: &str, expected_version: u64, payload: Vec<u8>| {
            generated::RemoteConversationChannelsCommand {
                schema_version: 1,
                operation: operation.into(),
                connection_id: id.into(),
                expected_version,
                idempotency_key: uuid::Uuid::new_v4().to_string(),
                payload,
            }
        };
        let envelope = || uuid::Uuid::new_v4().to_string();
        let kp = key();
        let pair = command(
            "local_bridge.request",
            "",
            0,
            serde_json::to_vec(&json!({
                "public_key":hex::encode(kp.public_key().as_ref())
            }))
            .unwrap(),
        );
        let pending = bridge
            .local_assistant_bridge_inner(&envelope(), &pair, Some(&cli))
            .await
            .unwrap();
        let id = pending["connection_id"].as_str().unwrap();
        let challenge = command("local_bridge.challenge", id, 0, vec![]);
        assert!(bridge
            .local_assistant_bridge_inner(&envelope(), &challenge, Some(&cli))
            .await
            .is_err());
        let approve = command(
            "local_bridge.approve",
            id,
            1,
            serde_json::to_vec(&json!({
                "fingerprint":pending["fingerprint"],"scope_kind":"hive_inventory"
            }))
            .unwrap(),
        );
        assert_eq!(
            bridge
                .local_assistant_bridge_inner(&envelope(), &approve, Some(&cli))
                .await,
            Err("permission_denied")
        );
        let approved = bridge
            .local_assistant_bridge_inner(&envelope(), &approve, Some(&owner))
            .await
            .unwrap();
        assert_eq!(approved["scope_kind"], "hive_inventory");
        let nonce = bridge
            .local_assistant_bridge_inner(&envelope(), &challenge, Some(&cli))
            .await
            .unwrap();
        let version = nonce["version"].as_u64().unwrap();
        let operation = "local_bridge.inventory";
        let request_id = envelope();
        // A legacy status signature cannot authorize an inventory read.
        let legacy = evohime_desktop_ipc::session::local_assistant_status_challenge_message(
            id,
            &cli.client_id,
            version,
            &request_id,
            nonce["nonce"].as_str().unwrap(),
        );
        let invalid = command(
            operation,
            id,
            version,
            serde_json::to_vec(&json!({
                "signature":hex::encode(kp.sign(&legacy).as_ref())
            }))
            .unwrap(),
        );
        assert_eq!(
            bridge
                .local_assistant_bridge_inner(&request_id, &invalid, Some(&cli))
                .await,
            Err("proof_rejected")
        );
        let nonce = bridge
            .local_assistant_bridge_inner(&envelope(), &challenge, Some(&cli))
            .await
            .unwrap();
        let message = evohime_desktop_ipc::session::local_assistant_proposal_challenge_message(
            id,
            &cli.client_id,
            version,
            &request_id,
            nonce["nonce"].as_str().unwrap(),
            operation,
            "",
            "",
        );
        let read = command(
            operation,
            id,
            version,
            serde_json::to_vec(&json!({
                "signature":hex::encode(kp.sign(&message).as_ref())
            }))
            .unwrap(),
        );
        let result = bridge
            .local_assistant_bridge_inner(&request_id, &read, Some(&cli))
            .await
            .unwrap();
        assert_eq!(result["total_projects"], 2);
        assert_eq!(result["projects"].as_array().unwrap().len(), 2);
        assert_eq!(result["capabilities"], json!(["hive_inventory"]));
        assert!(result["projects"]
            .as_array()
            .unwrap()
            .iter()
            .all(|row| row.get("path").is_none()));
        assert_eq!(
            bridge
                .local_assistant_bridge_inner(&request_id, &read, Some(&cli))
                .await,
            Err("proof_rejected")
        );
        let nonce = bridge
            .local_assistant_bridge_inner(&envelope(), &challenge, Some(&cli))
            .await
            .unwrap();
        let legacy_request = envelope();
        let message = evohime_desktop_ipc::session::local_assistant_status_challenge_message(
            id,
            &cli.client_id,
            version,
            &legacy_request,
            nonce["nonce"].as_str().unwrap(),
        );
        let status = command(
            "local_bridge.status",
            id,
            version,
            serde_json::to_vec(&json!({
                "signature":hex::encode(kp.sign(&message).as_ref())
            }))
            .unwrap(),
        );
        assert_eq!(
            bridge
                .local_assistant_bridge_inner(&legacy_request, &status, Some(&cli))
                .await,
            Err("permission_denied")
        );
        // One explicit owner update grants both endpoints to this same key.
        let selected = &settings.projects()[0].project_id;
        let update = command(
            "local_bridge.owner_update_scope",
            id,
            version,
            serde_json::to_vec(&json!({
                "fingerprint":pending["fingerprint"], "scope_kind":"project_and_hive_inventory",
                "project_id":selected, "allow_proposals":false,
            }))
            .unwrap(),
        );
        assert_eq!(
            bridge
                .local_assistant_bridge_inner(&envelope(), &update, Some(&cli))
                .await,
            Err("permission_denied")
        );
        let combined = bridge
            .local_assistant_bridge_inner(&envelope(), &update, Some(&owner))
            .await
            .unwrap();
        assert_eq!(combined["scope_kind"], "project_and_hive_inventory");
        let version = combined["version"].as_u64().unwrap();
        let nonce = bridge
            .local_assistant_bridge_inner(&envelope(), &challenge, Some(&cli))
            .await
            .unwrap();
        let status_request = envelope();
        let message = evohime_desktop_ipc::session::local_assistant_status_challenge_message(
            id,
            &cli.client_id,
            version,
            &status_request,
            nonce["nonce"].as_str().unwrap(),
        );
        let status = command(
            "local_bridge.status",
            id,
            version,
            serde_json::to_vec(&json!({
                "signature":hex::encode(kp.sign(&message).as_ref())
            }))
            .unwrap(),
        );
        // Both valid views still use the same per-connection rate limiter.
        tokio::time::sleep(std::time::Duration::from_millis(1050)).await;
        let result = bridge
            .local_assistant_bridge_inner(&status_request, &status, Some(&cli))
            .await
            .unwrap();
        assert_eq!(result["project_id"].as_str(), Some(selected.as_str()));
        assert_eq!(result["capabilities"], json!(["project_status"]));
        let nonce = bridge
            .local_assistant_bridge_inner(&envelope(), &challenge, Some(&cli))
            .await
            .unwrap();
        let inventory_request = envelope();
        let message = evohime_desktop_ipc::session::local_assistant_proposal_challenge_message(
            id,
            &cli.client_id,
            version,
            &inventory_request,
            nonce["nonce"].as_str().unwrap(),
            operation,
            "",
            "",
        );
        let read = command(
            operation,
            id,
            version,
            serde_json::to_vec(&json!({
                "signature":hex::encode(kp.sign(&message).as_ref())
            }))
            .unwrap(),
        );
        tokio::time::sleep(std::time::Duration::from_millis(1050)).await;
        let result = bridge
            .local_assistant_bridge_inner(&inventory_request, &read, Some(&cli))
            .await
            .unwrap();
        assert_eq!(result["total_projects"], 2);
        assert_eq!(result["capabilities"], json!(["hive_inventory"]));
        let full_update = command("local_bridge.owner_update_scope",id,version,serde_json::to_vec(&json!({
            "fingerprint":pending["fingerprint"],"scope_kind":"full_control","allow_proposals":true,"allow_ordinary_tasks":true
        })).unwrap());
        let full = bridge
            .local_assistant_bridge_inner(&envelope(), &full_update, Some(&owner))
            .await
            .unwrap();
        assert_eq!(full["scope_kind"], "full_control");
        let version = full["version"].as_u64().unwrap();
        let other_project = &settings.projects()[1].project_id;
        let specialist_operation = "local_bridge.hive_project_specialists";
        let specialist_id = uuid::Uuid::new_v4().to_string();
        // Valid JSON whitespace forces the signed wire request past the old
        // global 8 KiB outer limit, without introducing any specialist effects.
        let specialist_payload = format!(
            "{}{}",
            json!({"operation":"list","project_id":other_project,"limit":1,"include_route_catalog":true}),
            "\n".repeat(12 * 1024)
        );
        let specialist_digest = crate::sha256_hex(format!("list\0{specialist_payload}").as_bytes());
        let signed_specialist = |revision, request: &str, nonce: &Value, payload: &str| {
            let message = evohime_desktop_ipc::session::local_assistant_project_challenge_message(
                id,
                &cli.client_id,
                revision,
                request,
                nonce["nonce"].as_str().unwrap(),
                specialist_operation,
                other_project,
                &specialist_id,
                &specialist_digest,
            );
            command(
                specialist_operation,
                id,
                revision,
                serde_json::to_vec(&json!({
                    "project_id":other_project,
                    "operation_id":specialist_id,
                    "action":"list",
                    "payload":payload,
                    "signature":hex::encode(kp.sign(&message).as_ref())
                }))
                .unwrap(),
            )
        };
        let nonce = bridge
            .local_assistant_bridge_inner(&envelope(), &challenge, Some(&cli))
            .await
            .unwrap();
        let request = envelope();
        assert_eq!(
            bridge
                .local_assistant_bridge_inner(
                    &request,
                    &signed_specialist(version, &request, &nonce, &specialist_payload),
                    Some(&cli)
                )
                .await,
            Err("permission_denied")
        );
        let explicit = command(
            "local_bridge.owner_update_scope",
            id,
            version,
            serde_json::to_vec(&json!({
                "fingerprint":pending["fingerprint"],"scope_kind":"full_control",
                "allow_proposals":true,"allow_ordinary_tasks":true,
                "allow_project_specialists":true
            }))
            .unwrap(),
        );
        let updated = bridge
            .local_assistant_bridge_inner(&envelope(), &explicit, Some(&owner))
            .await
            .unwrap();
        assert_eq!(updated["allow_project_specialists"], true);
        let version = updated["version"].as_u64().unwrap();
        let nonce = bridge
            .local_assistant_bridge_inner(&envelope(), &challenge, Some(&cli))
            .await
            .unwrap();
        let request = envelope();
        let altered_payload = json!({
            "operation":"list","project_id":other_project,"limit":2
        })
        .to_string();
        assert_eq!(
            bridge
                .local_assistant_bridge_inner(
                    &request,
                    &signed_specialist(version, &request, &nonce, &altered_payload),
                    Some(&cli)
                )
                .await,
            Err("proof_rejected")
        );
        let nonce = bridge
            .local_assistant_bridge_inner(&envelope(), &challenge, Some(&cli))
            .await
            .unwrap();
        let request = envelope();
        tokio::time::sleep(std::time::Duration::from_millis(1050)).await;
        let signed_long = signed_specialist(version, &request, &nonce, &specialist_payload);
        let mut oversized = signed_long.clone();
        oversized.payload = vec![b' '; 72 * 1024 + 1];
        assert_eq!(
            bridge
                .local_assistant_bridge_inner(&request, &oversized, Some(&cli))
                .await,
            Err("invalid_request")
        );
        let oversized_inner = format!("{specialist_payload}{}", " ".repeat(32 * 1024));
        let oversized_inner = signed_specialist(version, &request, &nonce, &oversized_inner);
        assert!(oversized_inner.payload.len() < 72 * 1024);
        assert_eq!(
            bridge
                .local_assistant_bridge_inner(&request, &oversized_inner, Some(&cli))
                .await,
            Err("invalid_request")
        );
        let mut other_operation = signed_long.clone();
        other_operation.operation = "local_bridge.status".into();
        assert_eq!(
            bridge
                .local_assistant_bridge_inner(&request, &other_operation, Some(&cli))
                .await,
            Err("invalid_request")
        );
        assert_eq!(
            bridge
                .local_assistant_bridge_inner(&request, &signed_long, Some(&owner))
                .await,
            Err("invalid_request")
        );
        assert!(signed_long.payload.len() > 8192);
        assert!(specialist_payload.len() <= 32 * 1024);
        let listed = bridge
            .local_assistant_bridge_inner(&request, &signed_long, Some(&cli))
            .await
            .unwrap();
        assert_eq!(listed["accepted"], true);
        assert_eq!(listed["request_id"], request);
        assert_eq!(listed["project_id"].as_str(), Some(other_project.as_str()));
        assert_eq!(listed["operation_id"], specialist_id);
        assert_eq!(listed["result"]["kind"], "list");
        assert_eq!(listed["result"]["page"]["rows"], json!([]));
        assert_eq!(listed["result"]["page"]["configured_routes"], json!([]));
        assert!(listed["result"]["page"]
            .get("inherited_runtime_unavailable_reason")
            .is_some());
        let nonce = bridge
            .local_assistant_bridge_inner(&envelope(), &challenge, Some(&cli))
            .await
            .unwrap();
        let targeted_request = envelope();
        let message = evohime_desktop_ipc::session::local_assistant_project_challenge_message(
            id,
            &cli.client_id,
            version,
            &targeted_request,
            nonce["nonce"].as_str().unwrap(),
            "local_bridge.status",
            other_project,
            "",
            "",
        );
        let wrong_target = command(
            "local_bridge.status",
            id,
            version,
            serde_json::to_vec(&json!({
                "project_id":selected,"signature":hex::encode(kp.sign(&message).as_ref())
            }))
            .unwrap(),
        );
        assert_eq!(
            bridge
                .local_assistant_bridge_inner(&targeted_request, &wrong_target, Some(&cli))
                .await,
            Err("proof_rejected")
        );
        let nonce = bridge
            .local_assistant_bridge_inner(&envelope(), &challenge, Some(&cli))
            .await
            .unwrap();
        let targeted_request = envelope();
        let message = evohime_desktop_ipc::session::local_assistant_project_challenge_message(
            id,
            &cli.client_id,
            version,
            &targeted_request,
            nonce["nonce"].as_str().unwrap(),
            "local_bridge.status",
            other_project,
            "",
            "",
        );
        let targeted = command(
            "local_bridge.status",
            id,
            version,
            serde_json::to_vec(&json!({
                "project_id":other_project,"signature":hex::encode(kp.sign(&message).as_ref())
            }))
            .unwrap(),
        );
        tokio::time::sleep(std::time::Duration::from_millis(1050)).await;
        let result = bridge
            .local_assistant_bridge_inner(&targeted_request, &targeted, Some(&cli))
            .await
            .unwrap();
        assert_eq!(result["project_id"].as_str(), Some(other_project.as_str()));
        assert!(result["capabilities"]
            .as_array()
            .unwrap()
            .contains(&json!("project_specialists")));

        let nonce = bridge
            .local_assistant_bridge_inner(&envelope(), &challenge, Some(&cli))
            .await
            .unwrap();
        let lifecycle_request = envelope();
        let operation_id = uuid::Uuid::new_v4().to_string();
        let message = evohime_desktop_ipc::session::local_assistant_project_challenge_message(
            id,
            &cli.client_id,
            version,
            &lifecycle_request,
            nonce["nonce"].as_str().unwrap(),
            "local_bridge.hive_lifecycle",
            other_project,
            &operation_id,
            &crate::sha256_hex(b"pause"),
        );
        let pause = command(
            "local_bridge.hive_lifecycle",
            id,
            version,
            serde_json::to_vec(&json!({
                "project_id":other_project,"operation_id":operation_id,"action":"pause",
                "signature":hex::encode(kp.sign(&message).as_ref())
            }))
            .unwrap(),
        );
        tokio::time::sleep(std::time::Duration::from_millis(1050)).await;
        let result = bridge
            .local_assistant_bridge_inner(&lifecycle_request, &pause, Some(&cli))
            .await
            .unwrap();
        assert_eq!(result["paused"], true);
        assert!(journal
            .hive_settings()
            .await
            .unwrap()
            .is_project_paused(other_project));
        assert!(!journal
            .hive_settings()
            .await
            .unwrap()
            .is_project_paused(selected));
        // A signed request against a missing native registration cannot be admitted.
        let nonce = bridge
            .local_assistant_bridge_inner(&envelope(), &challenge, Some(&cli))
            .await
            .unwrap();
        let task_request = envelope();
        let task_operation_id = uuid::Uuid::new_v4().to_string();
        let ordinary_project = format!("shell-project-{}", "a".repeat(64));
        let goal = "Read the project";
        let message = evohime_desktop_ipc::session::local_assistant_project_challenge_message(
            id,
            &cli.client_id,
            version,
            &task_request,
            nonce["nonce"].as_str().unwrap(),
            "local_bridge.control_task_submit",
            &ordinary_project,
            &task_operation_id,
            &crate::sha256_hex(goal.as_bytes()),
        );
        let submit = command(
            "local_bridge.control_task_submit",
            id,
            version,
            serde_json::to_vec(&json!({
                "project_id":ordinary_project,"operation_id":task_operation_id,"goal":goal,
                "signature":hex::encode(kp.sign(&message).as_ref())
            }))
            .unwrap(),
        );
        tokio::time::sleep(std::time::Duration::from_millis(1050)).await;
        assert_eq!(
            bridge
                .local_assistant_bridge_inner(&task_request, &submit, Some(&cli))
                .await,
            Err("project_not_available")
        );
        let status = command("local_bridge.control_task_status", id, version, vec![]);
        assert_eq!(
            bridge
                .local_assistant_bridge_inner(&envelope(), &status, Some(&cli))
                .await,
            Err("invalid_request")
        );
        let db = journal.database().lock().await;
        assert_eq!(
            db.connection()
                .query_row(
                    "SELECT count(*) FROM events WHERE event_type='task.started'",
                    [],
                    |row| row.get::<_, i64>(0)
                )
                .unwrap(),
            0
        );

        drop(db);
        let native_path = dir.path().join("native");
        std::fs::create_dir(&native_path).unwrap();
        let native_path = native_path.to_str().unwrap();
        let native_id = format!(
            "shell-project-{}",
            crate::task_memory::project_scope_id(native_path)
        );
        {
            let db = journal.database().lock().await;
            crate::typed_agent_handoff_contract::register_shell_project(
                &db,
                &native_id,
                0,
                serde_json::from_value(json!({"title":"Native","workspace_path":native_path}))
                    .unwrap(),
            )
            .unwrap();
        }
        let nonce = bridge
            .local_assistant_bridge_inner(&envelope(), &challenge, Some(&cli))
            .await
            .unwrap();
        let task_request = envelope();
        let op = uuid::Uuid::new_v4().to_string();
        let proof = evohime_desktop_ipc::session::local_assistant_project_challenge_message(
            id,
            &cli.client_id,
            version,
            &task_request,
            nonce["nonce"].as_str().unwrap(),
            "local_bridge.control_task_submit",
            &native_id,
            &op,
            &crate::sha256_hex(goal.as_bytes()),
        );
        let submit=command("local_bridge.control_task_submit",id,version,serde_json::to_vec(&json!({
            "project_id":native_id,"operation_id":op,"goal":goal,"signature":hex::encode(kp.sign(&proof).as_ref())
        })).unwrap());
        tokio::time::sleep(std::time::Duration::from_millis(1050)).await;
        let pending = bridge
            .local_assistant_bridge_inner(&task_request, &submit, Some(&cli))
            .await
            .unwrap();
        assert_eq!(pending["state"], "pending");
        assert!(pending.get("task_id").is_none());
        let poll = command(
            "local_bridge.owner_task_requests",
            "local-assistant-list",
            0,
            vec![],
        );
        assert_eq!(
            bridge
                .local_assistant_bridge_inner(&envelope(), &poll, Some(&cli))
                .await,
            Err("permission_denied")
        );
        let lease = bridge
            .local_assistant_bridge_inner(&envelope(), &poll, Some(&owner))
            .await
            .unwrap()["request"]
            .clone();
        assert_eq!(lease["operation_id"], op);
        assert!(bridge
            .local_assistant_bridge_inner(&envelope(), &poll, Some(&owner))
            .await
            .unwrap()["request"]
            .is_null());
        let ack = command(
            "local_bridge.owner_task_ack",
            id,
            version,
            serde_json::to_vec(&json!({
                "operation_id":op,"project_id":native_id,"identity_digest":lease["identity_digest"],
                "goal_digest":lease["goal_digest"],"lease":lease["lease"],"outcome":"reserved"
            }))
            .unwrap(),
        );
        let other_socket = AuthenticatedIpcClient {
            connection_generation: "different-socket".into(),
            ..owner.clone()
        };
        assert_eq!(
            bridge
                .local_assistant_bridge_inner(&envelope(), &ack, Some(&other_socket))
                .await,
            Err("reservation_stale")
        );
        let admitted = bridge
            .local_assistant_bridge_inner(&envelope(), &ack, Some(&owner))
            .await
            .unwrap();
        assert_eq!(admitted["state"], "admitted");
        assert_eq!(admitted["task_id"], lease["task_id"]);
        assert_eq!(admitted["chat_id"], lease["chat_id"]);
        assert!(admitted.get("goal").is_none());
        assert_eq!(
            bridge
                .local_assistant_bridge_inner(&envelope(), &ack, Some(&owner))
                .await,
            Err("reservation_stale")
        );
        {
            let db = journal.database().lock().await;
            assert!(
                evohime_local_storage::domains::audit::is_bound_message_dispatched(
                    db.connection(),
                    lease["task_id"].as_str().unwrap(),
                    lease["chat_id"].as_str().unwrap(),
                    lease["client_message_id"].as_str().unwrap(),
                    &crate::task_memory::project_scope_id(native_path),
                )
                .unwrap()
            );
        }
        let revoke = command("local_bridge.revoke", id, version, vec![]);
        bridge
            .local_assistant_bridge_inner(&envelope(), &revoke, Some(&owner))
            .await
            .unwrap();
        assert!(bridge
            .local_assistant_bridge_inner(&envelope(), &challenge, Some(&cli))
            .await
            .is_err());
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn proposal_dispatch_requires_owner_scope_and_never_automatically_launches() {
        let dir = tempfile::tempdir().unwrap();
        let journal = EventJournal::open(dir.path().join("proposal-wire.db")).unwrap();
        let mut settings = crate::hive_settings::HiveSettings::default();
        let project_id = settings
            .register_project(
                &dir.path().to_string_lossy(),
                Some("project"),
                Default::default(),
            )
            .unwrap()
            .project_id
            .clone();
        journal.save_hive_settings(&settings).await.unwrap();
        let bridge = IpcBridge::new(journal.clone());
        let cli = AuthenticatedIpcClient {
            connection_generation: "test-connection".into(),
            owner_shell_verified: false,
            client_id: uuid::Uuid::new_v4().to_string(),
            client_role: "cli".to_owned(),
            client_capabilities: vec!["local-assistant-bridge-v1".to_owned()],
        };
        let owner = AuthenticatedIpcClient {
            connection_generation: "test-connection".into(),
            owner_shell_verified: true,
            client_id: "installed-owner".to_owned(),
            client_role: "shell".to_owned(),
            client_capabilities: vec![],
        };
        let unverified_owner = AuthenticatedIpcClient {
            connection_generation: "test-connection".into(),
            owner_shell_verified: false,
            ..owner.clone()
        };
        let command = |operation: &str, id: &str, expected_version: u64, payload: Vec<u8>| {
            generated::RemoteConversationChannelsCommand {
                schema_version: 1,
                operation: operation.into(),
                connection_id: id.into(),
                expected_version,
                idempotency_key: uuid::Uuid::new_v4().to_string(),
                payload,
            }
        };
        let envelope = || uuid::Uuid::new_v4().to_string();
        let kp = key();
        let pair = command(
            "local_bridge.request",
            "",
            0,
            serde_json::to_vec(&json!({"public_key":hex::encode(kp.public_key().as_ref())}))
                .unwrap(),
        );
        let pending = bridge
            .local_assistant_bridge_inner(&envelope(), &pair, Some(&cli))
            .await
            .unwrap();
        let id = pending["connection_id"].as_str().unwrap();
        let approve = command("local_bridge.approve",id,1,serde_json::to_vec(&json!({"fingerprint":pending["fingerprint"],"project_id":project_id,"allow_proposals":true})).unwrap());
        assert_eq!(
            bridge
                .local_assistant_bridge_inner(&envelope(), &approve, Some(&unverified_owner))
                .await,
            Err("permission_denied")
        );
        let active = bridge
            .local_assistant_bridge_inner(&envelope(), &approve, Some(&owner))
            .await
            .unwrap();
        assert_eq!(active["allow_proposals"], true);
        let challenge = command("local_bridge.challenge", id, 0, vec![]);
        let nonce = bridge
            .local_assistant_bridge_inner(&envelope(), &challenge, Some(&cli))
            .await
            .unwrap();
        let version = nonce["version"].as_u64().unwrap();
        let proposal_id = uuid::Uuid::new_v4().to_string();
        let request_id = envelope();
        let goal = "review only: do not run this text";
        let operation = "local_bridge.submit_proposal";
        let message = evohime_desktop_ipc::session::local_assistant_proposal_challenge_message(
            id,
            &cli.client_id,
            version,
            &request_id,
            nonce["nonce"].as_str().unwrap(),
            operation,
            &proposal_id,
            &crate::sha256_hex(goal.as_bytes()),
        );
        let submit = command(operation,id,version,serde_json::to_vec(&json!({"proposal_id":proposal_id,"goal":goal,"signature":hex::encode(kp.sign(&message).as_ref())})).unwrap());
        let result = bridge
            .local_assistant_bridge_inner(&request_id, &submit, Some(&cli))
            .await
            .unwrap();
        assert_eq!(result["state"], "pending");
        assert!(result.get("goal").is_none());
        assert_eq!(
            bridge
                .local_assistant_bridge_inner(&request_id, &submit, Some(&cli))
                .await,
            Err("proof_rejected")
        );
        let list = command(
            "local_bridge.owner_proposals",
            "local-assistant-list",
            0,
            vec![],
        );
        assert_eq!(
            bridge
                .local_assistant_bridge_inner(&envelope(), &list, Some(&cli))
                .await,
            Err("permission_denied")
        );
        let rows = bridge
            .local_assistant_bridge_inner(&envelope(), &list, Some(&owner))
            .await
            .unwrap();
        assert_eq!(rows["proposals"][0]["goal"], goal);
        let dismiss = command(
            "local_bridge.owner_dismiss_proposal",
            id,
            version,
            serde_json::to_vec(&json!({"proposal_id":proposal_id})).unwrap(),
        );
        let result = bridge
            .local_assistant_bridge_inner(&envelope(), &dismiss, Some(&owner))
            .await
            .unwrap();
        assert_eq!(result["state"], "dismissed");
        let db = journal.database().lock().await;
        assert_eq!(
            db.connection()
                .query_row(
                    "SELECT count(*) FROM events WHERE event_type='task.started'",
                    [],
                    |r| r.get::<_, i64>(0)
                )
                .unwrap(),
            0
        );
    }
}
