//! Inventory and durable admission of ordinary owner-authorized project chats.
//! A native registry record alone never authorizes dispatch: the authenticated
//! installed Shell must reserve the exact chat under current project membership.

use super::{
    active_scope, authorize_ordinary_task_grant, authorize_selected_task_grant,
    load_active_connection, selected_task_mode_grant_allows, valid_goal, valid_proposal_id,
    IpcBridge,
};
use crate::local_assistant_selected_seed as selected;
use evohime_local_storage::{domains::audit, LocalDatabase};
use evohime_model_gateway::ModelGateway;
use evohime_service_contract::remote_conversation_channels::ChannelConnection;
use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, OnceLock},
};

const MAX_PROJECTS: usize = 64;

// These are observations of configured verified-free candidates, not pricing
// evidence. Keep public generation identifiers independent of the private
// route name, credential, account and endpoint.
struct RouteObservation<T> {
    gateway: std::sync::Weak<T>,
    identity: String,
    handle: uuid::Uuid,
    revision: uuid::Uuid,
}

fn observed_generation<T>(
    slot: &mut Option<RouteObservation<T>>,
    gateway: &std::sync::Arc<T>,
    identity: &str,
) -> (String, String) {
    if let Some(entry) = slot.as_ref().filter(|entry| {
        entry.identity == identity
            && entry
                .gateway
                .upgrade()
                .is_some_and(|previous| std::sync::Arc::ptr_eq(&previous, gateway))
    }) {
        return (entry.handle.to_string(), entry.revision.to_string());
    }
    let handle = uuid::Uuid::new_v4();
    let revision = uuid::Uuid::new_v4();
    *slot = Some(RouteObservation {
        gateway: std::sync::Arc::downgrade(gateway),
        identity: identity.to_owned(),
        handle,
        revision,
    });
    (handle.to_string(), revision.to_string())
}

fn unavailable_route_catalog() -> Value {
    json!({
        "scope": "configured_verified_free_candidates",
        "selection_available": false,
        "state": "unavailable",
        "truncated": false,
        "routes": []
    })
}

/// The caller verifies the signed ordinary-task grant before observing metadata.
/// Admission still refreshes zero-price proof for the exact selected route.
type RouteSlots = HashMap<String, Option<RouteObservation<ModelGateway>>>;
type RouteGenerations = HashMap<String, RouteSlots>;
fn generation_slot() -> &'static Mutex<RouteGenerations> {
    static GENERATION: OnceLock<Mutex<RouteGenerations>> = OnceLock::new();
    GENERATION.get_or_init(|| Mutex::new(HashMap::new()))
}

pub(super) fn ordinary_route_catalog_snapshot(bridge: &IpcBridge, selectable: bool) -> Value {
    let Ok(mut slots) = generation_slot().lock() else {
        return unavailable_route_catalog();
    };
    let Ok(candidates) = bridge.configured_signed_ordinary_gateways() else {
        slots.remove(&bridge.core_instance_id);
        return unavailable_route_catalog();
    };
    if candidates.is_empty() {
        slots.remove(&bridge.core_instance_id);
        return unavailable_route_catalog();
    }
    slots.retain(|_, routes| {
        routes.retain(|_, slot| {
            slot.as_ref()
                .is_some_and(|entry| entry.gateway.strong_count() > 0)
        });
        !routes.is_empty()
    });
    if slots.len() >= 32 && !slots.contains_key(&bridge.core_instance_id) {
        return unavailable_route_catalog();
    }
    let slots = slots.entry(bridge.core_instance_id.clone()).or_default();
    slots.retain(|name, _| candidates.iter().any(|(_, route, _, _)| route == name));
    let routes: Vec<_> = candidates
        .into_iter()
        .map(|(gateway, route, model, identity)| {
            let (route_id, revision) =
                observed_generation(slots.entry(route).or_default(), &gateway, &identity);
            json!({
                "route_id": route_id,
                "revision": revision,
                "provider": "openai_compatible",
                "profile_id": "rout",
                "model": model,
                "availability": "configured",
                "reasoning_effort_configurable": false
            })
        })
        .collect();
    json!({
        "scope": "configured_verified_free_candidates",
        "selection_available": selectable && selected::owner_ready(&bridge.core_instance_id),
        "state": "configured",
        "truncated": false,
        "routes": routes
    })
}

/// Preserve the original single-default Rout/Qwen projection for older pinned
/// CLI/MCP clients. The additive v2 projection is never substituted for v1.
pub(super) fn ordinary_legacy_route_catalog_snapshot(
    bridge: &IpcBridge,
    selectable: bool,
    catalog: &Value,
) -> Value {
    let unavailable = || {
        json!({
            "scope":"configured_followup_compatible_default_only", "selection_available":false,
            "state":"unavailable", "truncated":false, "routes":[]
        })
    };
    let Ok((gateway, route, model, identity)) = bridge.configured_signed_rout_gateway(false) else {
        return unavailable();
    };
    if model != "qwen/qwen4-35b" {
        return unavailable();
    }
    let Ok(slots) = generation_slot().lock() else {
        return unavailable();
    };
    let Some(entry) = slots
        .get(&bridge.core_instance_id)
        .and_then(|routes| routes.get(&route))
        .and_then(Option::as_ref)
    else {
        return unavailable();
    };
    if entry.identity != identity
        || !entry
            .gateway
            .upgrade()
            .is_some_and(|previous| Arc::ptr_eq(&previous, &gateway))
    {
        return unavailable();
    }
    let handle = entry.handle.to_string();
    let revision = entry.revision.to_string();
    let Some(row) = catalog["routes"].as_array().and_then(|rows| {
        rows.iter().find(|row| {
            row["route_id"].as_str() == Some(handle.as_str())
                && row["revision"].as_str() == Some(revision.as_str())
                && row["model"] == "qwen/qwen4-35b"
        })
    }) else {
        return unavailable();
    };
    json!({
        "scope":"configured_followup_compatible_default_only",
        "selection_available":selectable && selected::owner_ready(&bridge.core_instance_id),
        "state":"configured", "truncated":false, "routes":[row]
    })
}

struct PreparedSelection {
    pin: selected::Pin,
    gateway: Arc<ModelGateway>,
    guard: crate::local_assistant_followup::Liveness,
}

fn resolve_selection(
    bridge: &IpcBridge,
    settings: selected::Settings,
    goal_digest: &str,
) -> Result<(selected::Pin, Arc<ModelGateway>), &'static str> {
    let slot = generation_slot()
        .lock()
        .map_err(|_| "verified_free_route_unavailable")?;
    if !settings.valid() {
        return Err("verified_free_task_authority_stale");
    }
    let (route, entry) = slot
        .get(&bridge.core_instance_id)
        .and_then(|routes| {
            routes.iter().find_map(|(route, entry)| {
                let entry = entry.as_ref()?;
                (entry.handle.to_string() == settings.route_id
                    && entry.revision.to_string() == settings.revision)
                    .then_some((route, entry))
            })
        })
        .ok_or("verified_free_task_authority_stale")?;
    let (gateway, route, model, identity) = bridge.configured_signed_ordinary_gateway(route)?;
    if entry.identity != identity
        || model != settings.model
        || !entry
            .gateway
            .upgrade()
            .is_some_and(|previous| Arc::ptr_eq(&previous, &gateway))
    {
        return Err("verified_free_task_authority_stale");
    }
    let pin = selected::Pin {
        settings_digest: settings.settings_digest()?,
        intent_digest: settings.intent_digest_from_goal_hash(goal_digest)?,
        settings,
        route,
        route_identity: identity,
        owner_write_policy: None,
    };
    Ok((pin, gateway))
}

fn selected_gateway_status(bridge: &IpcBridge, request: &Request) -> Result<(), &'static str> {
    let Some(pin) = request.pin.as_ref() else {
        return Ok(());
    };
    let (gateway, route, model, identity) = bridge
        .configured_signed_ordinary_gateway(&pin.route)
        .map_err(|_| "verified_free_task_authority_stale")?;
    if route != pin.route
        || model != pin.settings.model
        || identity != pin.route_identity
        || !crate::local_assistant_followup::gateway_unchanged(&request.task, &gateway)
    {
        return Err("verified_free_task_authority_stale");
    }
    // A selected owner lease cannot be admitted with expired pricing proof.
    // The execution path refreshes/rechecks again before every provider send.
    gateway
        .restricted_verified_free_route(&route, &model)
        .map_err(|_| "verified_free_route_unavailable")?;
    Ok(())
}

// The legacy public ordinary-task contract remains unchanged. Selected tasks
// use their own immutable receipt and never fall back to these defaults.
pub(super) fn effective_task_settings() -> Value {
    json!({
        "permission_mode": "read_only",
        "isolation_mode": "shared_workspace",
        "provider_selection": "core_default",
        "model_selection": "core_default",
        "reasoning_selection": "core_default"
    })
}

fn shell_project_id(value: &str) -> bool {
    value.strip_prefix("shell-project-").is_some_and(|digest| {
        digest.len() == 64
            && digest
                .bytes()
                .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
    })
}

/// The backend supplies an authenticated recheck of the exact full-grant revision.
/// Returns only Core native registration metadata, never a path or a live chat
/// list. Missing/moved directories are excluded; forgotten Shell projects may
/// still have a durable Core record, so this projection is not an admission gate.
pub(super) async fn project_inventory<F>(
    bridge: &IpcBridge,
    authorize: F,
) -> Result<Value, &'static str>
where
    F: Fn(&Connection) -> Result<(), &'static str>,
{
    let database = bridge.journal.database().lock().await;
    authorize(database.connection())?;
    super::project_create_control::schema(database.connection())?;
    let mut statement = database
        .connection()
        .prepare(
            "SELECT p.id FROM projects p WHERE p.id LIKE 'shell-project-%'
          AND NOT EXISTS (SELECT 1 FROM local_assistant_project_create_operations o
            WHERE o.project_id=p.id AND o.state<>'completed') ORDER BY p.id LIMIT 65",
        )
        .map_err(|_| "storage_failed")?;
    let mut ids = statement
        .query_map([], |row| row.get::<_, String>(0))
        .map_err(|_| "storage_failed")?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| "storage_failed")?;
    let truncated = ids.len() > MAX_PROJECTS;
    ids.truncate(MAX_PROJECTS);
    let mut projects = Vec::new();
    for id in ids {
        if !shell_project_id(&id)
            || !super::project_create_control::project_admitted(database.connection(), &id)?
        {
            continue;
        }
        let Some(project) = database.get_project(&id).map_err(|_| "storage_failed")? else {
            continue;
        };
        let Ok(identity) = crate::typed_agent_handoff_contract::resolve_project_identity(&project)
        else {
            continue;
        };
        let label: String = identity
            .project_title
            .chars()
            .filter(|ch| !ch.is_control())
            .take(80)
            .collect();
        projects.push(json!({"project_id":identity.project_id,"label":label,"identity_digest":identity.identity_digest}));
    }
    Ok(json!({"schema_version":1,"projects":projects,"truncated":truncated}))
}

const REQUEST_TTL_MS: i64 = 90_000;
const LEASE_TTL_MS: i64 = 15_000;
const MAX_REQUESTS: u32 = 4096;
const MAX_PER_CONNECTION: u32 = 128;

fn now() -> i64 {
    crate::task_memory::now_millis() as i64
}

struct Request {
    connection: String,
    operation: String,
    revision: u64,
    project: String,
    identity_digest: String,
    project_version: i64,
    goal_digest: String,
    goal: String,
    chat: String,
    task: String,
    message: String,
    state: String,
    error: Option<String>,
    expires: i64,
    lease: Option<String>,
    session: Option<String>,
    lease_expires: Option<i64>,
    pin: Option<selected::Pin>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Acknowledge {
    operation_id: String,
    project_id: String,
    identity_digest: String,
    goal_digest: String,
    lease: String,
    outcome: String,
    #[serde(default)]
    settings_digest: Option<String>,
    #[serde(default)]
    owner_write_policy: Option<selected::OwnerWritePolicyReceipt>,
}

fn schema(db: &Connection) -> Result<(), &'static str> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS local_assistant_chat_requests (
            connection_id TEXT NOT NULL, operation_id TEXT NOT NULL,
            grant_revision INTEGER NOT NULL, project_id TEXT NOT NULL,
            identity_digest TEXT NOT NULL, project_version INTEGER NOT NULL,
            goal_digest TEXT NOT NULL, goal TEXT NOT NULL,
            chat_id TEXT NOT NULL UNIQUE, task_id TEXT NOT NULL UNIQUE,
            message_id TEXT NOT NULL UNIQUE,
            state TEXT NOT NULL CHECK(state IN ('pending','leased','dispatch_unknown','admitted','rejected','expired')),
            error_code TEXT, created_at INTEGER NOT NULL, expires_at INTEGER NOT NULL,
            lease TEXT, owner_session TEXT, lease_expires INTEGER,
            selected_pin_json TEXT,
            PRIMARY KEY(connection_id,operation_id)
        )",
    ).map_err(|_| "storage_failed")?;
    selected::install_pin_column(db).map_err(|_| "storage_failed")
}

fn load(
    db: &Connection,
    connection: &str,
    operation: &str,
) -> Result<Option<Request>, &'static str> {
    let mut request = db.query_row(
        "SELECT connection_id,operation_id,grant_revision,project_id,identity_digest,project_version,goal_digest,goal,
                chat_id,task_id,message_id,state,error_code,expires_at,lease,owner_session,lease_expires
         FROM local_assistant_chat_requests WHERE connection_id=?1 AND operation_id=?2",
        params![connection,operation],
        |r| Ok(Request {
            connection:r.get(0)?, operation:r.get(1)?, revision:r.get(2)?, project:r.get(3)?,
            identity_digest:r.get(4)?, project_version:r.get(5)?, goal_digest:r.get(6)?, goal:r.get(7)?,
            chat:r.get(8)?, task:r.get(9)?, message:r.get(10)?, state:r.get(11)?, error:r.get(12)?,
            expires:r.get(13)?, lease:r.get(14)?, session:r.get(15)?, lease_expires:r.get(16)?, pin:None,
        }),
    ).optional().map_err(|_| "storage_failed")?;
    if let Some(request) = request.as_mut() {
        request.pin = selected::pin_for_request(db, connection, operation)?;
        if request.pin.is_some() != selected::matches_chat(&request.task, &request.chat)
            || request.pin.as_ref().is_some_and(|pin| {
                selected::message_for(&request.task).as_deref() != Some(request.message.as_str())
                    || !pin.matches_goal(&request.goal_digest)
            })
        {
            return Err("storage_failed");
        }
    }
    Ok(request)
}

fn expire(db: &Connection, current: i64) -> Result<(), &'static str> {
    // A disconnected or expired owner lease is never reissued. A fresh request
    // needs a new signed operation id; the old receipt remains a tombstone.
    let mut expired = db
        .prepare(
            "SELECT task_id FROM local_assistant_chat_requests
        WHERE selected_pin_json IS NOT NULL AND state IN ('pending','leased')
          AND (expires_at<=?1 OR (state='leased' AND lease_expires<=?1))",
        )
        .map_err(|_| "storage_failed")?;
    let tasks = expired
        .query_map([current], |r| r.get::<_, String>(0))
        .map_err(|_| "storage_failed")?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| "storage_failed")?;
    drop(expired);
    db.execute("UPDATE local_assistant_chat_requests SET state='expired',
        error_code='owner_shell_unavailable',goal='',lease=NULL,owner_session=NULL
        WHERE state IN ('pending','leased') AND (expires_at<=?1 OR (state='leased' AND lease_expires<=?1))", [current])
        .map_err(|_| "storage_failed")?;
    for task in tasks {
        crate::local_assistant_followup::forget_gateway(&task);
    }
    Ok(())
}

fn project(
    db: &LocalDatabase,
    id: &str,
) -> Result<crate::typed_agent_handoff_contract::ProjectHandoffIdentity, &'static str> {
    if !shell_project_id(id) {
        return Err("project_not_available");
    }
    if !crate::ipc_bridge::ipc_bridge_ambient_workflow::local_assistant_project_admitted(
        db.connection(),
        id,
    )? {
        return Err("project_not_available");
    }
    let record = db
        .get_project(id)
        .map_err(|_| "storage_failed")?
        .ok_or("project_not_available")?;
    crate::typed_agent_handoff_contract::resolve_project_identity(&record)
        .map_err(|_| "project_not_available")
}

fn same_project(db: &LocalDatabase, request: &Request) -> bool {
    project(db, &request.project).is_ok_and(|value| {
        value.project_version == request.project_version
            && value.identity_digest == request.identity_digest
    })
}

fn same_grant(db: &Connection, request: &Request, current: i64) -> bool {
    load_active_connection(db, &request.connection, current).is_ok_and(|grant| {
        grant.revision == request.revision
            && active_scope(&grant, current).is_ok_and(|scope| {
                scope.scope_kind.has_all_projects()
                    && scope.allow_ordinary_tasks
                    && request.pin.as_ref().is_none_or(|pin| {
                        pin.settings.permission_mode.grant_allows(
                            scope.allow_ordinary_task_selected,
                            scope.allow_ordinary_task_ask,
                            scope.allow_ordinary_task_full,
                        )
                    })
            })
    })
}

fn view(db: &Connection, request: &Request) -> Result<Value, &'static str> {
    let state = match request.state.as_str() {
        "leased" => "pending",
        value => value,
    };
    let mut result = json!({"schema_version":1,"project_id":request.project,"operation_id":request.operation,"state":state,"effective_settings":effective_task_settings()});
    if let Some(pin) = request.pin.as_ref() {
        result["effective_settings"] = pin.settings.effective();
        result["settings_digest"] = json!(pin.settings_digest);
    }
    if let Some(error) = &request.error {
        result["error_code"] = json!(error);
    }
    if state == "admitted" || state == "dispatch_unknown" {
        result["task_id"] = json!(request.task);
        result["chat_id"] = json!(request.chat);
    }
    if state == "admitted" {
        let row: Option<(String, Vec<u8>)> = db
            .query_row(
                "SELECT kind,renderer_payload FROM conversation_log_events
             WHERE conversation_id=?1 AND task_id=?2
             AND kind IN ('task_started','task_completed','task_failed','task_stopped')
             ORDER BY sequence DESC LIMIT 1",
                params![request.chat, request.task],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(|_| "storage_failed")?;
        let execution = match row.as_ref().map(|(kind, _)| kind.as_str()) {
            Some("task_started") => "started",
            Some("task_failed") => "failed",
            Some("task_stopped") => "stopped",
            Some("task_completed") => {
                let payload = row
                    .as_ref()
                    .and_then(|(_, bytes)| serde_json::from_slice::<Value>(bytes).ok());
                match payload
                    .as_ref()
                    .and_then(|value| value.get("terminal_status"))
                {
                    // CoreEvent::TaskCompleted with None serializes an explicit
                    // null for normal completion. Missing/malformed status is
                    // not equivalent to that authoritative terminal receipt.
                    Some(Value::Null) => "completed",
                    Some(Value::String(status)) => match status.as_str() {
                        "success" => "completed",
                        crate::core_protocol::TASK_TERMINAL_PARTIAL => "partial",
                        crate::core_protocol::TASK_TERMINAL_WAITING_FOR_CI => "waiting_for_ci",
                        crate::core_protocol::TASK_TERMINAL_BUDGET_EXHAUSTED => "budget_exhausted",
                        _ => "unknown",
                    },
                    _ => "unknown",
                }
            }
            _ => "queued",
        };
        result["execution_state"] = json!(execution);
    }
    Ok(result)
}

/// Owner-private admission readback. The signed CLI continues to use `view`;
/// its legacy/public projection never contains owner policy authority fields.
fn owner_view(
    db: &Connection,
    request: &Request,
    mode_capable: bool,
) -> Result<Value, &'static str> {
    let mut result = view(db, request)?;
    if mode_capable && request.pin.is_some() {
        result["project_version"] = json!(request.project_version);
        result["identity_digest"] = json!(request.identity_digest);
        if request.state == "admitted" {
            let pin = request.pin.as_ref().ok_or("storage_failed")?;
            if pin.settings.permission_mode != selected::PermissionSelection::ReadOnly {
                result["owner_route"] = json!(pin.route);
                result["owner_route_identity"] = json!(pin.route_identity);
            }
            if let Some(receipt) = pin.owner_write_policy.as_ref() {
                result["owner_write_policy"] = json!(receipt);
            }
        }
    }
    Ok(result)
}

/// Signed submit only records a short-lived pending intent; it cannot start a task.
pub(super) async fn submit(
    bridge: &IpcBridge,
    grant: &ChannelConnection,
    project_id: &str,
    operation: &str,
    goal: &str,
) -> Result<Value, &'static str> {
    submit_inner(bridge, grant, project_id, operation, goal, None).await
}

pub(super) async fn submit_selected(
    bridge: &IpcBridge,
    grant: &ChannelConnection,
    project_id: &str,
    operation: &str,
    goal: &str,
    settings: selected::Settings,
) -> Result<Value, &'static str> {
    submit_inner(bridge, grant, project_id, operation, goal, Some(settings)).await
}

fn replay(
    db: &Connection,
    previous: &Request,
    grant: &ChannelConnection,
    project_id: &str,
    goal_digest: &str,
    settings: Option<&selected::Settings>,
) -> Result<Value, &'static str> {
    if previous.revision != grant.revision
        || previous.project != project_id
        || previous.goal_digest != goal_digest
        || previous.pin.as_ref().map(|pin| &pin.settings) != settings
    {
        return Err("operation_conflict");
    }
    view(db, previous)
}

async fn submit_inner(
    bridge: &IpcBridge,
    grant: &ChannelConnection,
    project_id: &str,
    operation: &str,
    goal: &str,
    settings: Option<selected::Settings>,
) -> Result<Value, &'static str> {
    if !valid_proposal_id(operation) || !valid_goal(goal) {
        return Err("invalid_request");
    }
    if settings.as_ref().is_some_and(|selection| {
        selection.permission_mode != selected::PermissionSelection::ReadOnly
    }) {
        // Durable owner effect reservations and worker terminal reconciliation
        // are not wired yet. Keep this internal path closed even if a caller
        // bypasses capability negotiation.
        return Err("permission_denied");
    }
    let digest = crate::sha256_hex(goal.as_bytes());
    let identity = {
        let db = bridge.journal.database().lock().await;
        authorize_ordinary_task_grant(db.connection(), grant)?;
        if settings.is_some() {
            authorize_selected_task_grant(db.connection(), grant)?;
        }
        if let Some(settings) = settings.as_ref() {
            selected_task_mode_grant_allows(db.connection(), grant, settings.permission_mode)?;
        }
        schema(db.connection())?;
        expire(db.connection(), now())?;
        let identity = project(&db, project_id)?;
        if let Some(previous) = load(db.connection(), &grant.connection_id, operation)? {
            if previous.identity_digest != identity.identity_digest
                || previous.project_version != identity.project_version
            {
                return Err("operation_conflict");
            }
            return replay(
                db.connection(),
                &previous,
                grant,
                project_id,
                &digest,
                settings.as_ref(),
            );
        }
        identity
    };

    let prepared = if let Some(settings) = settings.as_ref() {
        if !selected::owner_ready(&bridge.core_instance_id) {
            return Err("owner_worker_unavailable");
        }
        let (pin, gateway) = resolve_selection(bridge, settings.clone(), &digest)?;
        let guard = bridge.selected_seed_gate(grant, &identity, &pin, gateway.clone())?;
        // GET-only pricing proof, under existing owner-authorized probe policy.
        // No local DB lock is held while the gateway awaits the guarded refresh.
        gateway
            .refresh_verified_free_route_with_guard(&pin.route, &pin.settings.model, guard.clone())
            .await
            .map_err(|_| "verified_free_route_unavailable")?;
        gateway
            .restricted_verified_free_route_with_guard(
                &pin.route,
                &pin.settings.model,
                guard.clone(),
            )
            .map_err(|_| "verified_free_route_unavailable")?;
        if !guard().await {
            return Err("verified_free_task_authority_stale");
        }
        Some(PreparedSelection {
            pin,
            gateway,
            guard,
        })
    } else {
        None
    };
    let db = bridge.journal.database().lock().await;
    authorize_ordinary_task_grant(db.connection(), grant)?;
    if prepared.is_some() {
        authorize_selected_task_grant(db.connection(), grant)?;
        if let Some(settings) = settings.as_ref() {
            selected_task_mode_grant_allows(db.connection(), grant, settings.permission_mode)?;
        }
    }
    schema(db.connection())?;
    let current = now();
    expire(db.connection(), current)?;
    if project(&db, project_id)? != identity {
        return Err("project_or_grant_changed");
    }
    let tx = Transaction::new_unchecked(db.connection(), TransactionBehavior::Immediate)
        .map_err(|_| "storage_failed")?;
    if let Some(previous) = load(&tx, &grant.connection_id, operation)? {
        if previous.identity_digest != identity.identity_digest
            || previous.project_version != identity.project_version
        {
            return Err("operation_conflict");
        }
        let result = replay(
            &tx,
            &previous,
            grant,
            project_id,
            &digest,
            settings.as_ref(),
        )?;
        tx.commit().map_err(|_| "storage_failed")?;
        return Ok(result);
    }
    if let Some(prepared) = prepared.as_ref() {
        let (gateway, route, model, identity) =
            bridge.configured_signed_ordinary_gateway(&prepared.pin.route)?;
        if !Arc::ptr_eq(&gateway, &prepared.gateway)
            || route != prepared.pin.route
            || model != prepared.pin.settings.model
            || identity != prepared.pin.route_identity
        {
            return Err("verified_free_task_authority_stale");
        }
        gateway
            .restricted_verified_free_route(&route, &model)
            .map_err(|_| "verified_free_route_unavailable")?;
    }
    let (all, own, pending):(u32,u32,u32)=tx.query_row(
        "SELECT COUNT(*),COUNT(CASE WHEN connection_id=?1 THEN 1 END),
         COUNT(CASE WHEN connection_id=?1 AND state IN ('pending','leased','dispatch_unknown') THEN 1 END)
         FROM local_assistant_chat_requests", [&grant.connection_id], |r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))
    ).map_err(|_|"storage_failed")?;
    if all >= MAX_REQUESTS || own >= MAX_PER_CONNECTION {
        return Err("task_receipt_limit");
    }
    if pending > 0 {
        return Err("task_request_pending");
    }
    let id = uuid::Uuid::new_v4().to_string();
    let chat = format!("local-assistant-chat-{id}");
    let (task, message) = if prepared.is_some() {
        (
            format!("local-assistant-task-selected-{id}"),
            format!("local-assistant-message-selected-{id}"),
        )
    } else {
        (
            format!("local-assistant-task-{id}"),
            format!("local-assistant-message-{id}"),
        )
    };
    let selected_pin = prepared
        .as_ref()
        .map(|prepared| serde_json::to_string(&prepared.pin))
        .transpose()
        .map_err(|_| "storage_failed")?;
    tx.execute("INSERT INTO local_assistant_chat_requests
        (connection_id,operation_id,grant_revision,project_id,identity_digest,project_version,goal_digest,goal,
        chat_id,task_id,message_id,state,created_at,expires_at,selected_pin_json)
        VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,'pending',?12,?13,?14)",
        params![grant.connection_id,operation,grant.revision,project_id,identity.identity_digest,identity.project_version,
        digest,goal,chat,task,message,current,current.saturating_add(REQUEST_TTL_MS),selected_pin]
    ).map_err(|_|"storage_failed")?;
    let result = view(
        &tx,
        &load(&tx, &grant.connection_id, operation)?.ok_or("storage_failed")?,
    )?;
    if let Some(prepared) = prepared {
        let expected = selected::Authority {
            route_id: prepared.pin.settings.route_id.clone(),
            route: crate::local_assistant_followup::Authority {
                connection_id: grant.connection_id.clone(),
                operation_id: operation.to_owned(),
                grant_revision: grant.revision,
                origin_task_id: task.clone(),
                route: prepared.pin.route.clone(),
                model: prepared.pin.settings.model.clone(),
                route_identity: prepared.pin.route_identity.clone(),
            },
            settings_digest: prepared.pin.settings_digest.clone(),
            intent_digest: prepared.pin.intent_digest.clone(),
            goal_digest: digest.clone(),
            permission_mode: prepared.pin.settings.permission_mode,
            owner_write_policy: None, // Only known after the exact owner ACK.
        };
        let workspace = db
            .get_project(project_id)
            .map_err(|_| "storage_failed")?
            .ok_or("project_not_available")?
            .workspace_path;
        let journal = bridge.journal.clone();
        let authority_guard = prepared.guard;
        let bound_task = task.clone();
        let bound_chat = chat.clone();
        let guard: crate::local_assistant_followup::Liveness = Arc::new(move || {
            let (expected, journal, workspace, task, chat, authority_guard) = (
                expected.clone(),
                journal.clone(),
                workspace.clone(),
                bound_task.clone(),
                bound_chat.clone(),
                authority_guard.clone(),
            );
            Box::pin(async move {
                if !authority_guard().await {
                    return false;
                }
                let db = journal.database().lock().await;
                let admitted = selected::admitted_authority(&db, &task, &chat, &workspace)
                    .is_some_and(|mut admitted| {
                        let owner_policy = admitted.owner_write_policy.take();
                        let owner_policy_live = match expected.permission_mode {
                            selected::PermissionSelection::Full => {
                                owner_policy.as_ref().is_some_and(|receipt| {
                                    super::selected_write_policy_receipt_matches(
                                        &db,
                                        &expected.route.connection_id,
                                        expected.route.grant_revision,
                                        receipt,
                                        now(),
                                    )
                                })
                            }
                            selected::PermissionSelection::ReadOnly
                            | selected::PermissionSelection::Ask => owner_policy.is_none(),
                        };
                        owner_policy_live && admitted == expected
                    });
                drop(db);
                admitted && authority_guard().await
            })
        });
        if !crate::local_assistant_followup::bind_gateway(&task, prepared.gateway, guard) {
            return Err("task_queue_unavailable");
        }
    }
    if tx.commit().is_err() {
        crate::local_assistant_followup::forget_gateway(&task);
        return Err("storage_failed");
    }
    Ok(result)
}

/// Read-only exact receipt; no prompt, workspace path or conversation text.
pub(super) async fn status(
    bridge: &IpcBridge,
    grant: &ChannelConnection,
    project_id: &str,
    operation: &str,
) -> Result<Value, &'static str> {
    if !valid_proposal_id(operation) || !shell_project_id(project_id) {
        return Err("invalid_request");
    }
    let db = bridge.journal.database().lock().await;
    authorize_ordinary_task_grant(db.connection(), grant)?;
    schema(db.connection())?;
    expire(db.connection(), now())?;
    let request = load(db.connection(), &grant.connection_id, operation)?
        .ok_or("task_request_not_available")?;
    if request.revision != grant.revision || request.project != project_id {
        return Err("task_request_not_available");
    }
    if request.pin.is_some() {
        selected_task_mode_grant_allows(
            db.connection(),
            grant,
            request
                .pin
                .as_ref()
                .ok_or("storage_failed")?
                .settings
                .permission_mode,
        )?;
    }
    view(db.connection(), &request)
}

/// Lease one pending request to the exact authenticated owner socket. The
/// message and identifiers travel only to that owner main process.
pub(super) async fn owner_request(
    bridge: &IpcBridge,
    session: &str,
    selected_capable: bool,
    mode_capable: bool,
) -> Result<Value, &'static str> {
    if session.is_empty() {
        return Err("permission_denied");
    }
    if selected_capable {
        selected::owner_seen(&bridge.core_instance_id);
    }
    if selected_capable && mode_capable {
        selected::owner_mode_seen(&bridge.core_instance_id);
    }
    let db = bridge.journal.database().lock().await;
    schema(db.connection())?;
    let current = now();
    expire(db.connection(), current)?;
    let row: Option<(String, String)> = db
        .connection()
        .query_row(
            "SELECT connection_id,operation_id FROM local_assistant_chat_requests
        WHERE state='pending' AND (?1 OR selected_pin_json IS NULL)
          AND (?2 OR selected_pin_json IS NULL OR json_extract(selected_pin_json, '$.settings.permission_mode') IS NULL
               OR json_extract(selected_pin_json, '$.settings.permission_mode') = 'read_only')
        ORDER BY created_at,operation_id LIMIT 1",
            params![selected_capable, mode_capable],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(|_| "storage_failed")?;
    let Some((connection, operation)) = row else {
        return Ok(json!({"schema_version":1,"request":null}));
    };
    let request = load(db.connection(), &connection, &operation)?.ok_or("storage_failed")?;
    let error = if !same_grant(db.connection(), &request, current) || !same_project(&db, &request) {
        Some("project_or_grant_changed")
    } else {
        selected_gateway_status(bridge, &request).err()
    };
    if let Some(error) = error {
        db.connection()
            .execute(
                "UPDATE local_assistant_chat_requests SET state='rejected',error_code=?3,goal=''
          WHERE connection_id=?1 AND operation_id=?2 AND state='pending'",
                params![connection, operation, error],
            )
            .map_err(|_| "storage_failed")?;
        crate::local_assistant_followup::forget_gateway(&request.task);
        return Ok(json!({"schema_version":1,"request":null}));
    }
    let lease = uuid::Uuid::new_v4().to_string();
    let deadline = request.expires.min(current.saturating_add(LEASE_TTL_MS));
    if db.connection().execute("UPDATE local_assistant_chat_requests SET state='leased',lease=?3,owner_session=?4,lease_expires=?5
         WHERE connection_id=?1 AND operation_id=?2 AND state='pending'", params![connection,operation,lease,session,deadline]).map_err(|_|"storage_failed")? != 1 {
        return Err("task_request_conflict");
    }
    let mut result = json!({"schema_version":1,"request":{
        "connection_id":connection,"operation_id":operation,"grant_revision":request.revision,
        "project_id":request.project,"identity_digest":request.identity_digest,"project_version":request.project_version,
        "goal":request.goal,"goal_digest":request.goal_digest,
        "chat_id":request.chat,"task_id":request.task,"client_message_id":request.message,
        "lease":lease,"lease_expires_at_ms":deadline
    }});
    if let Some(pin) = request.pin.as_ref() {
        result["request"]["selected_settings"] = json!(pin.settings);
        result["request"]["settings_digest"] = json!(pin.settings_digest);
    }
    Ok(result)
}

/// Acknowledgement is only accepted from the exact attested owner socket during
/// its lease. The Shell holds the membership and chat reservation locks until
/// this admission commits or the lease expires.
pub(super) async fn owner_ack(
    bridge: &IpcBridge,
    session: &str,
    connection: &str,
    revision: u64,
    input: Acknowledge,
    selected_capable: bool,
    mode_capable: bool,
) -> Result<Value, &'static str> {
    if session.is_empty()
        || !valid_proposal_id(&input.operation_id)
        || !valid_proposal_id(&input.lease)
        || !matches!(
            input.outcome.as_str(),
            "reserved" | "project_not_available" | "chat_capacity" | "reservation_failed"
        )
    {
        return Err("invalid_request");
    }
    let db = bridge.journal.database().lock().await;
    schema(db.connection())?;
    let current = now();
    expire(db.connection(), current)?;
    let mut request = load(db.connection(), connection, &input.operation_id)?
        .ok_or("task_request_not_available")?;
    if request.revision != revision
        || request.project != input.project_id
        || request.identity_digest != input.identity_digest
        || request.goal_digest != input.goal_digest
        || request.pin.as_ref().map(|pin| pin.settings_digest.as_str())
            != input.settings_digest.as_deref()
        || (request.pin.is_some() && !selected_capable)
        || (request.pin.as_ref().is_some_and(|pin| {
            pin.settings.permission_mode != selected::PermissionSelection::ReadOnly
        }) && !mode_capable)
        || request.state != "leased"
        || request.lease.as_deref() != Some(input.lease.as_str())
        || request.session.as_deref() != Some(session)
        || request.lease_expires.is_none_or(|value| value <= current)
    {
        return Err("reservation_stale");
    }
    let mode = request
        .pin
        .as_ref()
        .map(|pin| pin.settings.permission_mode)
        .unwrap_or(selected::PermissionSelection::ReadOnly);
    let write_policy_matches = match mode {
        selected::PermissionSelection::Full => {
            input.owner_write_policy.as_ref().is_some_and(|receipt| {
                receipt.project_id == request.project
                    && receipt.project_version == request.project_version
                    && receipt.identity_digest == request.identity_digest
                    && super::selected_write_policy_receipt_matches(
                        &db,
                        &request.connection,
                        request.revision,
                        receipt,
                        current,
                    )
            })
        }
        selected::PermissionSelection::ReadOnly | selected::PermissionSelection::Ask => {
            input.owner_write_policy.is_none()
        }
    };
    let failure = if !same_grant(db.connection(), &request, current) || !same_project(&db, &request)
    {
        Some("project_or_grant_changed")
    } else if !write_policy_matches {
        Some("source_write_policy_stale")
    } else if input.outcome != "reserved" {
        Some(input.outcome.as_str())
    } else if let Err(error) = selected_gateway_status(bridge, &request) {
        Some(error)
    } else if bridge.coordinator.is_none() {
        Some("task_runtime_unavailable")
    } else {
        None
    };
    if let Some(error) = failure {
        db.connection()
            .execute(
                "UPDATE local_assistant_chat_requests SET state='rejected',error_code=?3,goal=''
           WHERE connection_id=?1 AND operation_id=?2 AND state='leased'",
                params![connection, input.operation_id, error],
            )
            .map_err(|_| "storage_failed")?;
        crate::local_assistant_followup::forget_gateway(&request.task);
        return owner_view(
            db.connection(),
            &load(db.connection(), connection, &input.operation_id)?.ok_or("storage_failed")?,
            mode_capable,
        );
    }
    let coordinator = bridge
        .coordinator
        .as_ref()
        .ok_or("task_runtime_unavailable")?;
    let record = db
        .get_project(&request.project)
        .map_err(|_| "storage_failed")?
        .ok_or("project_not_available")?;
    // Use the original registered workspace string, identical to the Shell's
    // path namespace; canonical identity is separately verified above.
    let workspace_id = crate::task_memory::project_scope_id(&record.workspace_path);
    let draft = crate::conversation_event_log::user_message_draft(&request.goal)
        .map_err(|_| "invalid_request")?;
    if crate::sha256_hex(request.goal.as_bytes()) != request.goal_digest {
        return Err("storage_failed");
    }
    if let Some(pin) = request.pin.as_mut() {
        pin.owner_write_policy = input.owner_write_policy.clone();
    }
    let tx = Transaction::new_unchecked(db.connection(), TransactionBehavior::Immediate)
        .map_err(|_| "storage_failed")?;
    if let Some(pin) = request.pin.as_ref() {
        let pin_json = serde_json::to_string(pin).map_err(|_| "storage_failed")?;
        if tx
            .execute(
                "UPDATE local_assistant_chat_requests SET selected_pin_json=?3
             WHERE connection_id=?1 AND operation_id=?2 AND state='leased' AND lease=?4",
                params![connection, input.operation_id, pin_json, input.lease],
            )
            .map_err(|_| "storage_failed")?
            != 1
        {
            return Err("reservation_stale");
        }
    }
    // The local filesystem lookup may have taken time. Recheck the grant and
    // lease at the actual transaction boundary, not just on receipt.
    let admission_time = now();
    if request
        .lease_expires
        .is_none_or(|value| value <= admission_time)
        || !same_grant(&tx, &request, admission_time)
        || (request
            .pin
            .as_ref()
            .is_some_and(|pin| pin.settings.permission_mode == selected::PermissionSelection::Full)
            && request
                .pin
                .as_ref()
                .and_then(|pin| pin.owner_write_policy.as_ref())
                .is_none_or(|receipt| {
                    !super::selected_write_policy_receipt_matches(
                        &db,
                        &request.connection,
                        request.revision,
                        receipt,
                        admission_time,
                    )
                }))
        || selected_gateway_status(bridge, &request).is_err()
        || crate::local_assistant_chat_lifecycle::admission_fenced(
            &tx,
            Some(&request.chat),
            &request.task,
        )
        .unwrap_or(true)
    {
        return Err("reservation_stale");
    }
    let accepted = audit::accept_message_in_transaction(
        &tx,
        audit::AcceptMessageInput {
            conversation_id: &request.chat,
            workspace_id: &workspace_id,
            task_id: &request.task,
            client_message_id: &request.message,
            authoritative_payload: &draft.authoritative_payload,
            renderer_payload: &draft.renderer_payload,
            content_hash: &request.goal_digest,
            timestamp_ms: current,
        },
    )
    .map_err(|_| "conversation_accept_failed")?;
    if accepted.deduplicated
        || accepted.task_id != request.task
        || !audit::claim_message_dispatch(&tx, &request.chat, &request.message)
            .map_err(|_| "conversation_accept_failed")?
    {
        return Err("conversation_accept_failed");
    }
    let event = crate::conversation_event_log::renderer_event(&accepted.event)
        .map_err(|_| "storage_failed")?;
    let payload = serde_json::to_vec(&event).map_err(|_| "storage_failed")?;
    let sequence = LocalDatabase::append_event_in_transaction(
        &tx,
        &request.task,
        "conversation.event",
        &payload,
    )
    .map_err(|_| "storage_failed")?;
    // Commit a non-retriable fence before dispatch. A process failure in the
    // following window is honestly unknown, not another task attempt.
    if tx.execute("UPDATE local_assistant_chat_requests SET state='dispatch_unknown',goal='',lease=NULL,owner_session=NULL
        WHERE connection_id=?1 AND operation_id=?2 AND state='leased'",params![connection,input.operation_id]).map_err(|_|"storage_failed")?!=1 {
        return Err("reservation_stale");
    }
    tx.commit().map_err(|_| "storage_failed")?;
    // Still holding the grant database lock, perform a bounded nonwaiting
    // enqueue so revocation cannot slip between grant recheck and dispatch.
    // The coordinator cannot block us waiting for the journal lock.
    let route_error = selected_gateway_status(bridge, &request).err();
    let still_authorized = route_error.is_none()
        && same_project(&db, &request)
        && same_grant(db.connection(), &request, now())
        && request
            .lease_expires
            .is_some_and(|deadline| deadline > now());
    let dispatched = still_authorized
        && coordinator
            .try_dispatch(crate::CoreCommand::StartTask {
                task_id: request.task.clone(),
                prompt: request.goal,
                workspace_root: Some(std::path::PathBuf::from(&record.workspace_path)),
                hive_project_root: None,
                hive_project_id: None,
                preferred_route_hint: Some("cloud".into()),
                conversation: Some(crate::ConversationTaskContext {
                    conversation_id: request.chat.clone(),
                    before_sequence: accepted.event.sequence,
                }),
                goal_id: None,
                session_binding: Some(request.pin.as_ref().map_or_else(
                    || crate::SessionBinding {
                        permission_mode: Some(evohime_permissions::PermissionMode::Deny),
                        ..Default::default()
                    },
                    |pin| pin.settings.binding(),
                )),
            })
            .is_ok();
    let tx = Transaction::new_unchecked(db.connection(), TransactionBehavior::Immediate)
        .map_err(|_| "storage_failed")?;
    audit::finish_message_dispatch(&tx, &request.chat, &request.message, dispatched)
        .map_err(|_| "storage_failed")?;
    tx.execute(
        "UPDATE local_assistant_chat_requests SET state=?3,error_code=?4
        WHERE connection_id=?1 AND operation_id=?2 AND state='dispatch_unknown'",
        params![
            connection,
            input.operation_id,
            if dispatched { "admitted" } else { "rejected" },
            if dispatched {
                None
            } else if still_authorized {
                Some("task_queue_unavailable")
            } else if route_error.is_some() {
                route_error
            } else {
                Some("project_or_grant_changed")
            }
        ],
    )
    .map_err(|_| "storage_failed")?;
    tx.commit().map_err(|_| "storage_failed")?;
    if !dispatched {
        crate::local_assistant_followup::forget_gateway(&request.task);
    }
    coordinator.notify_journalled(sequence.max(0) as u64);
    owner_view(
        db.connection(),
        &load(db.connection(), connection, &input.operation_id)?.ok_or("storage_failed")?,
        mode_capable,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_generation_is_opaque_and_rotates_on_gateway_or_identity_change() {
        let first = std::sync::Arc::new(());
        let next = std::sync::Arc::new(());
        let mut slot = None;
        let old = observed_generation(&mut slot, &first, "private-config-name");
        assert_eq!(
            old,
            observed_generation(&mut slot, &first, "private-config-name")
        );
        let changed = observed_generation(&mut slot, &first, "changed-private-config");
        assert_ne!(old, changed);
        let replaced = observed_generation(&mut slot, &next, "changed-private-config");
        assert_ne!(changed, replaced);
        assert!(super::valid_proposal_id(&replaced.0));
        assert!(super::valid_proposal_id(&replaced.1));
        assert_ne!(replaced.0, replaced.1);
        assert!(!format!("{replaced:?}").contains("private"));
        let unavailable = unavailable_route_catalog();
        assert_eq!(unavailable["selection_available"], false);
        assert_eq!(unavailable["routes"], json!([]));
    }

    #[test]
    fn only_native_shell_registration_ids_are_eligible() {
        assert!(!shell_project_id("project-name"));
        assert!(!shell_project_id("shell-project-../../repo"));
        assert!(shell_project_id(&format!(
            "shell-project-{}",
            "a".repeat(64)
        )));
        assert!(!shell_project_id(&format!(
            "shell-project-{}",
            "A".repeat(64)
        )));
    }

    #[test]
    fn expired_owner_lease_is_non_retriable_and_clears_prompt() {
        let db = Connection::open_in_memory().unwrap();
        schema(&db).unwrap();
        db.execute("INSERT INTO local_assistant_chat_requests
            (connection_id,operation_id,grant_revision,project_id,identity_digest,project_version,goal_digest,goal,
            chat_id,task_id,message_id,state,created_at,expires_at,lease,owner_session,lease_expires)
            VALUES('c','o',1,'p','i',1,'digest','private goal','chat','task','message','leased',1,100,'lease','session',10)",[]).unwrap();
        expire(&db, 10).unwrap();
        let receipt = load(&db, "c", "o").unwrap().unwrap();
        assert_eq!(receipt.state, "expired");
        assert!(receipt.goal.is_empty());
        assert!(receipt.lease.is_none());
        assert!(receipt.session.is_none());
        let value = view(&db, &receipt).unwrap();
        assert_eq!(value["error_code"], "owner_shell_unavailable");
        assert!(value.get("task_id").is_none());
        assert_eq!(value["effective_settings"], effective_task_settings());
    }

    #[test]
    fn owner_mode_ack_projects_exact_private_pins_without_changing_cli_view() {
        let db = Connection::open_in_memory().unwrap();
        schema(&db).unwrap();
        db.execute_batch(
            "CREATE TABLE conversation_log_events (
                conversation_id TEXT NOT NULL, task_id TEXT NOT NULL,
                sequence INTEGER NOT NULL, kind TEXT NOT NULL, renderer_payload BLOB NOT NULL
            );
            INSERT INTO local_assistant_chat_requests
                (connection_id,operation_id,grant_revision,project_id,identity_digest,project_version,goal_digest,goal,
                chat_id,task_id,message_id,state,created_at,expires_at)
                VALUES('connection','operation',1,'project','identity',3,'digest','',
                'chat','task','message','admitted',1,100)",
        ).unwrap();
        let mut request = load(&db, "connection", "operation").unwrap().unwrap();
        let settings: selected::Settings = serde_json::from_value(json!({
            "route_id":"aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa",
            "revision":"bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb",
            "provider":"openai_compatible","profile_id":"rout",
            "model":"qwen/qwen4-35b","reasoning_selection":"core_default","permission_mode":"full"
        }))
        .unwrap();
        let receipt = selected::OwnerWritePolicyReceipt {
            project_id: request.project.clone(),
            project_version: request.project_version,
            identity_digest: request.identity_digest.clone(),
            owner_policy_epoch: 2,
            owner_policy_lineage: "cccccccc-cccc-4ccc-8ccc-cccccccccccc".into(),
            owner_policy_digest: "d".repeat(64),
            permission_mode: selected::PermissionSelection::Full,
            policy_revision: 4,
            write_revision: 5,
        };
        request.pin = Some(selected::Pin {
            settings_digest: settings.settings_digest().unwrap(),
            settings,
            intent_digest: "e".repeat(64),
            route: "internal-gateway".into(),
            route_identity: "f".repeat(64),
            owner_write_policy: Some(receipt.clone()),
        });
        let public = view(&db, &request).unwrap();
        for field in [
            "project_version",
            "identity_digest",
            "owner_route",
            "owner_route_identity",
            "owner_write_policy",
        ] {
            assert!(public.get(field).is_none());
        }
        assert_eq!(owner_view(&db, &request, false).unwrap(), public);
        let owner = owner_view(&db, &request, true).unwrap();
        assert_eq!(owner["project_version"], 3);
        assert_eq!(owner["identity_digest"], "identity");
        assert_eq!(owner["owner_route"], "internal-gateway");
        assert_eq!(owner["owner_route_identity"], "f".repeat(64));
        assert_eq!(owner["owner_write_policy"], json!(receipt));
        request.state = "rejected".into();
        let rejected = owner_view(&db, &request, true).unwrap();
        assert_eq!(rejected["project_version"], 3);
        assert!(rejected.get("owner_route").is_none());
        assert!(rejected.get("owner_write_policy").is_none());
    }

    #[test]
    fn admitted_execution_state_uses_exact_durable_terminal_projection() {
        let db = Connection::open_in_memory().unwrap();
        schema(&db).unwrap();
        db.execute_batch(
            "CREATE TABLE conversation_log_events (
                conversation_id TEXT NOT NULL, task_id TEXT NOT NULL,
                sequence INTEGER NOT NULL, kind TEXT NOT NULL, renderer_payload BLOB NOT NULL
            );
            INSERT INTO local_assistant_chat_requests
                (connection_id,operation_id,grant_revision,project_id,identity_digest,project_version,goal_digest,goal,
                chat_id,task_id,message_id,state,created_at,expires_at)
                VALUES('connection','operation',1,'project','identity',1,'digest','',
                'chat','task','message','admitted',1,100)",
        )
        .unwrap();
        let request = load(&db, "connection", "operation").unwrap().unwrap();
        let insert = |chat: &str, task: &str, sequence: i64, kind: &str, payload: &[u8]| {
            db.execute(
                "INSERT INTO conversation_log_events VALUES(?1,?2,?3,?4,?5)",
                params![chat, task, sequence, kind, payload],
            )
            .unwrap();
        };
        let state = || view(&db, &request).unwrap()["execution_state"].clone();
        assert_eq!(state(), "queued");
        assert_eq!(
            owner_view(&db, &request, false).unwrap(),
            view(&db, &request).unwrap()
        );
        assert_eq!(
            owner_view(&db, &request, true).unwrap(),
            view(&db, &request).unwrap()
        );
        insert("chat", "task", 1, "task_started", b"{}");
        let projected = crate::conversation_event_log::project_core_event(
            "task.completed",
            &serde_json::to_vec(&crate::CoreEvent::TaskCompleted {
                task_id: "task".into(),
                final_message: "private answer".into(),
                terminal_status: None,
            })
            .unwrap(),
        )
        .unwrap();
        let terminal = projected
            .iter()
            .find(|event| event.kind == "task_completed")
            .unwrap();
        let terminal_payload: Value = serde_json::from_slice(&terminal.renderer_payload).unwrap();
        assert_eq!(terminal_payload.get("terminal_status"), Some(&Value::Null));
        insert(
            "other-chat",
            "task",
            100,
            &terminal.kind,
            &terminal.renderer_payload,
        );
        insert(
            "chat",
            "other-task",
            101,
            &terminal.kind,
            &terminal.renderer_payload,
        );
        assert_eq!(state(), "started");
        insert(
            "chat",
            "task",
            2,
            &terminal.kind,
            &terminal.renderer_payload,
        );
        assert_eq!(state(), "completed");
        assert!(!view(&db, &request)
            .unwrap()
            .to_string()
            .contains("private answer"));

        for (index, (payload, expected)) in [
            (json!({}), "unknown"),
            (json!({"terminal_status":false}), "unknown"),
            (json!({"terminal_status":"unrecognized"}), "unknown"),
            (json!({"terminal_status":"partial"}), "partial"),
            (
                json!({"terminal_status":"waiting_for_ci"}),
                "waiting_for_ci",
            ),
            (
                json!({"terminal_status":"budget_exhausted"}),
                "budget_exhausted",
            ),
            (json!({"terminal_status":"success"}), "completed"),
        ]
        .into_iter()
        .enumerate()
        {
            insert(
                "chat",
                "task",
                index as i64 + 3,
                "task_completed",
                &serde_json::to_vec(&payload).unwrap(),
            );
            assert_eq!(state(), expected);
        }
        insert("chat", "task", 20, "task_completed", b"not-json");
        assert_eq!(state(), "unknown");
        insert("chat", "task", 21, "task_failed", b"{}");
        assert_eq!(state(), "failed");
        insert("chat", "task", 22, "task_stopped", b"{}");
        assert_eq!(state(), "stopped");
    }

    #[tokio::test]
    async fn selected_seed_reserves_exact_settings_never_leases_legacy_and_revocation_fences() {
        use evohime_model_gateway::{
            config::{ModelRouteConfig, ProviderProfileId},
            providers::ProviderError,
            ModelGatewayConfig, RoutePreflight,
        };
        use ring::signature::{Ed25519KeyPair, KeyPair};
        struct Evidence(String);
        impl RoutePreflight for Evidence {
            fn check(&self, _r: &str, _m: Option<&str>, _now: u64) -> Result<(), ProviderError> {
                Ok(())
            }
            fn verified_free_route_identity_matches(
                &self,
                route: &str,
                model: &str,
                identity: &str,
            ) -> bool {
                route == "test-rout" && model == "qwen/qwen4-35b" && identity == self.0
            }
            fn is_verified_free_route(&self, route: &str, model: &str, _now: u64) -> bool {
                route == "test-rout" && model == "qwen/qwen4-35b"
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let workspace = dir.path().to_str().unwrap();
        let project_id = format!(
            "shell-project-{}",
            crate::task_memory::project_scope_id(workspace)
        );
        let journal = crate::EventJournal::open(dir.path().join("selected-test.db")).unwrap();
        let grant = {
            let db = journal.database().lock().await;
            crate::typed_agent_handoff_contract::register_shell_project(
                &db,
                &project_id,
                0,
                serde_json::from_value(json!({"title":"Synthetic","workspace_path":workspace}))
                    .unwrap(),
            )
            .unwrap();
            let bytes = Ed25519KeyPair::generate_pkcs8(&ring::rand::SystemRandom::new()).unwrap();
            let key = Ed25519KeyPair::from_pkcs8(bytes.as_ref()).unwrap();
            let current = now();
            let pending = super::super::request_pairing(
                db.connection(),
                &hex::encode(key.public_key().as_ref()),
                "selected-test-pair",
                current,
            )
            .unwrap();
            let id = pending["connection_id"].as_str().unwrap();
            let fingerprint = pending["fingerprint"].as_str().unwrap();
            let mut scope = super::super::all_projects_scope();
            scope.allow_ordinary_tasks = true;
            scope.allow_ordinary_task_selected = true;
            super::super::approve_pairing(
                db.connection(),
                id,
                1,
                "selected-test-approve",
                fingerprint,
                &scope,
                current,
            )
            .unwrap();
            load_active_connection(db.connection(), id, current).unwrap()
        };
        // Synthetic exact fresh pricing evidence. No network refresh or model
        // inference is needed; the coordinator below has no model executor.
        let route = ModelRouteConfig::openai_compatible(
            "dummy-key",
            "https://api.rout.my/v1",
            "qwen/qwen4-35b",
        )
        .with_provider_profile(ProviderProfileId::Rout, None)
        .with_credential_binding(Some(
            "credential:00000000-0000-4000-8000-000000000001".into(),
        ));
        let identity =
            ModelGateway::verified_free_route_identity_for_config("test-rout", &route).unwrap();
        let other = ModelRouteConfig::openai_compatible(
            "dummy-key",
            "https://api.rout.my/v1",
            "fixture/other-model",
        )
        .with_provider_profile(ProviderProfileId::Rout, None)
        .with_credential_binding(Some(
            "credential:00000000-0000-4000-8000-000000000002".into(),
        ));
        let config = ModelGatewayConfig {
            default_route: "test-other".into(),
            routes: std::collections::HashMap::from([
                ("test-rout".into(), route),
                ("test-other".into(), other),
            ]),
        };
        let gateway = Arc::new(
            ModelGateway::from_config(&config)
                .unwrap()
                .with_route_preflight(Arc::new(Evidence(identity))),
        );
        let shared = Arc::new(std::sync::RwLock::new(gateway));
        let (coordinator, _events) =
            crate::TaskCoordinator::new_with_journal(16, None, journal.clone());
        let bridge = IpcBridge::with_coordinator(journal.clone(), coordinator)
            .with_shared_gateway(shared.clone());
        *bridge.gateway_config.write().unwrap() = Some(config);
        // Ordinary route selection is frozen per task and remains available
        // while the user's independent global model choice is different.
        bridge.selected_model.set("user-global-model-fixture");
        assert!(owner_request(&bridge, "modern", true, false).await.unwrap()["request"].is_null());
        let catalog = ordinary_route_catalog_snapshot(&bridge, true);
        assert_eq!(catalog["selection_available"], true);
        assert_eq!(catalog["scope"], "configured_verified_free_candidates");
        let old_catalog = ordinary_legacy_route_catalog_snapshot(&bridge, true, &catalog);
        assert_eq!(
            old_catalog["scope"],
            "configured_followup_compatible_default_only"
        );
        assert_eq!(old_catalog["state"], "unavailable");
        let rows = catalog["routes"].as_array().unwrap();
        assert_eq!(rows.len(), 2);
        let row = rows
            .iter()
            .find(|row| row["model"] == "qwen/qwen4-35b")
            .unwrap();
        let other_row = rows
            .iter()
            .find(|row| row["model"] == "fixture/other-model")
            .unwrap();
        assert_ne!(row["route_id"], other_row["route_id"]);
        assert!(!catalog.to_string().contains("test-rout"));
        assert!(!catalog.to_string().contains("dummy-key"));
        let settings: selected::Settings = serde_json::from_value(json!({
            "route_id":row["route_id"],"revision":row["revision"],"provider":"openai_compatible",
            "profile_id":"rout","model":"qwen/qwen4-35b","reasoning_selection":"core_default"
        }))
        .unwrap();
        let mut wrong_model = settings.clone();
        wrong_model.model = "fixture/other-model".into();
        assert!(resolve_selection(&bridge, wrong_model, &crate::sha256_hex(b"goal")).is_err());
        let other_settings: selected::Settings = serde_json::from_value(json!({
            "route_id":other_row["route_id"],"revision":other_row["revision"],"provider":"openai_compatible",
            "profile_id":"rout","model":"fixture/other-model","reasoning_selection":"core_default"
        })).unwrap();
        let (other_pin, _) =
            resolve_selection(&bridge, other_settings, &crate::sha256_hex(b"goal")).unwrap();
        assert_eq!(other_pin.route, "test-other");
        // The metadata observation alone cannot authorize an inference: only
        // test-rout has fresh synthetic zero-price evidence in this fixture.
        assert!(bridge
            .configured_signed_ordinary_gateway("test-other")
            .unwrap()
            .0
            .restricted_verified_free_route("test-other", "fixture/other-model")
            .is_err());
        let binding = settings.binding();
        assert_eq!(binding.provider.as_deref(), Some("openai_compatible"));
        assert_eq!(binding.profile_id.as_deref(), Some("rout"));
        assert_eq!(binding.model.as_deref(), Some("qwen/qwen4-35b"));
        let op = uuid::Uuid::new_v4().to_string();
        let goal = "Read the synthetic project";
        let pending = submit_selected(&bridge, &grant, &project_id, &op, goal, settings.clone())
            .await
            .unwrap();
        assert_eq!(pending["state"], "pending");
        assert_eq!(
            pending["settings_digest"],
            settings.settings_digest().unwrap()
        );
        assert_eq!(pending["effective_settings"], settings.effective());
        assert!(owner_request(&bridge, "legacy", false, false)
            .await
            .unwrap()["request"]
            .is_null());
        let lease = owner_request(&bridge, "modern", true, false).await.unwrap()["request"].clone();
        let chat = lease["chat_id"].as_str().unwrap();
        let task = lease["task_id"].as_str().unwrap();
        assert!(selected::matches_chat(task, chat));
        assert_eq!(
            lease["client_message_id"],
            selected::message_for(task).unwrap()
        );
        assert_eq!(
            lease["selected_settings"],
            serde_json::to_value(&settings).unwrap()
        );
        let ack = |settings_digest: Option<&str>| Acknowledge {
            operation_id: op.clone(),
            project_id: project_id.clone(),
            identity_digest: lease["identity_digest"].as_str().unwrap().into(),
            goal_digest: lease["goal_digest"].as_str().unwrap().into(),
            lease: lease["lease"].as_str().unwrap().into(),
            outcome: "reserved".into(),
            settings_digest: settings_digest.map(str::to_owned),
            owner_write_policy: None,
        };
        assert_eq!(
            owner_ack(
                &bridge,
                "modern",
                &grant.connection_id,
                grant.revision,
                ack(None),
                true,
                false
            )
            .await,
            Err("reservation_stale")
        );
        let settings_digest = settings.settings_digest().unwrap();
        assert_eq!(
            owner_ack(
                &bridge,
                "modern",
                &grant.connection_id,
                grant.revision,
                ack(Some(&settings_digest)),
                false,
                false
            )
            .await,
            Err("reservation_stale")
        );
        let admitted = owner_ack(
            &bridge,
            "modern",
            &grant.connection_id,
            grant.revision,
            ack(Some(&settings_digest)),
            true,
            false,
        )
        .await
        .unwrap();
        assert_eq!(admitted["state"], "admitted");
        assert_eq!(admitted["task_id"], task);
        assert_eq!(admitted["settings_digest"], settings_digest);
        let guard = crate::local_assistant_followup::gateway_guard(task).unwrap();
        assert!(guard().await);
        {
            let db = journal.database().lock().await;
            let authority = selected::admitted_authority(&db, task, chat, workspace).unwrap();
            assert_eq!(authority.settings_digest, settings_digest);
            assert_eq!(authority.goal_digest, crate::sha256_hex(goal.as_bytes()));
            let record = db.get_project(&project_id).unwrap().unwrap();
            let project =
                crate::typed_agent_handoff_contract::resolve_project_identity(&record).unwrap();
            let workspace_id = crate::task_memory::project_scope_id(workspace);
            crate::local_assistant_followup::schema(db.connection()).unwrap();
            crate::ordinary_chat_turn_queue::schema(db.connection()).unwrap();
            assert!(crate::local_assistant_followup::lineage(
                db.connection(),
                &authority.route,
                chat,
                &project_id,
                &project.identity_digest,
                project.project_version,
                &workspace_id,
            ));
            let mut forged = authority.route.clone();
            forged.model = "fixture/other-model".into();
            assert!(!crate::local_assistant_followup::lineage(
                db.connection(),
                &forged,
                chat,
                &project_id,
                &project.identity_digest,
                project.project_version,
                &workspace_id,
            ));

            assert!(crate::local_assistant_chat_lifecycle::sole_terminal_seed(
                &db,
                &grant.connection_id,
                grant.revision,
                &project_id,
                chat
            )
            .unwrap()
            .is_none());
        }
        assert_eq!(
            submit(&bridge, &grant, &project_id, &op, goal).await,
            Err("operation_conflict")
        );
        let mut changed = settings.clone();
        changed.revision = uuid::Uuid::new_v4().to_string();
        assert_eq!(
            submit_selected(&bridge, &grant, &project_id, &op, goal, changed).await,
            Err("operation_conflict")
        );
        let followup_operation = uuid::Uuid::new_v4().to_string();
        let followup_goal = "Continue the same read-only synthetic project";
        crate::local_assistant_followup::selected_owner_seen(&bridge.core_instance_id);
        assert!(super::super::followup_control::submit(
            &bridge,
            &grant,
            &project_id,
            chat,
            &followup_operation,
            followup_goal,
            None
        )
        .await
        .is_err());
        assert!(super::super::followup_control::submit(
            &bridge,
            &grant,
            &project_id,
            chat,
            &followup_operation,
            followup_goal,
            Some("fixture/other-model")
        )
        .await
        .is_err());
        let next = super::super::followup_control::submit(
            &bridge,
            &grant,
            &project_id,
            chat,
            &followup_operation,
            followup_goal,
            Some("qwen/qwen4-35b"),
        )
        .await
        .unwrap();
        assert_eq!(next["state"], "queued");
        assert_eq!(next["effective_settings"]["model"], "qwen/qwen4-35b");
        assert!(super::super::followup_control::status(
            &bridge,
            &grant,
            &project_id,
            chat,
            &followup_operation,
            None
        )
        .await
        .is_err());
        assert!(super::super::followup_control::status(
            &bridge,
            &grant,
            &project_id,
            chat,
            &followup_operation,
            Some("fixture/other-model")
        )
        .await
        .is_err());
        assert_eq!(
            super::super::followup_control::status(
                &bridge,
                &grant,
                &project_id,
                chat,
                &followup_operation,
                Some("qwen/qwen4-35b")
            )
            .await
            .unwrap()["state"],
            "queued"
        );
        let next_task: String = {
            let db = journal.database().lock().await;
            db.connection().query_row("SELECT task_id FROM local_assistant_followup_requests WHERE connection_id=?1 AND operation_id=?2",
                params![grant.connection_id,followup_operation],|row|row.get(0)).unwrap()
        };
        crate::local_assistant_followup::forget_gateway(&next_task);
        // Loss of the exact route/gateway cannot change a historical receipt or
        // silently pick an alternative route.
        *shared.write().unwrap() = Arc::new(evohime_model_gateway::mock_gateway(vec![]));
        assert!(!guard().await);
        let replayed = submit_selected(&bridge, &grant, &project_id, &op, goal, settings.clone())
            .await
            .unwrap();
        assert_eq!(replayed["task_id"], task);
        assert_eq!(replayed["settings_digest"], settings_digest);
        assert!(submit_selected(
            &bridge,
            &grant,
            &project_id,
            &uuid::Uuid::new_v4().to_string(),
            goal,
            settings
        )
        .await
        .is_err());
        {
            let db = journal.database().lock().await;
            super::super::revoke_grant(
                db.connection(),
                &grant.connection_id,
                grant.revision,
                "selected-test-revoke",
                now(),
            )
            .unwrap();
            assert!(selected::admitted_authority(&db, task, chat, workspace).is_none());
        }
        assert!(!guard().await);
        drop(guard);
        // Actual executor entry after the grant was revoked and the route was
        // removed. This mock-only executor must reject before any provider
        // call, and cannot retain the old selected gateway witness.
        let agent = crate::ToolAgent::new(
            Arc::new(evohime_model_gateway::mock_gateway(vec![])),
            Arc::new(evohime_tool_runtime::ToolRegistry::bootstrap()),
        )
        .with_journal(journal.clone());
        let (sender, _receiver) = tokio::sync::mpsc::channel(16);
        let result = crate::TaskExecutor::execute_in_conversation(
            &agent,
            task.to_owned(),
            goal.to_owned(),
            std::path::PathBuf::from(workspace),
            crate::ConversationExecutionContext {
                preferred_route_hint: Some("cloud".into()),
                conversation_id: Some(chat.to_owned()),
                session_binding: Some(crate::SessionBinding {
                    provider: Some("openai_compatible".into()),
                    profile_id: Some("rout".into()),
                    model: Some("qwen/qwen4-35b".into()),
                    permission_mode: Some(evohime_permissions::PermissionMode::Deny),
                    ..Default::default()
                }),
                ..Default::default()
            },
            tokio_util::sync::CancellationToken::new(),
            crate::EventSink::new(sender),
        )
        .await;
        assert!(
            matches!(result, Err(crate::AgentRunError::Internal(ref code)) if code == "local_assistant_admission_missing")
        );
        assert!(crate::local_assistant_followup::gateway_guard(task).is_none());
    }

    #[tokio::test]
    async fn inventory_rechecks_authorization_and_excludes_stale_or_generic_records() {
        let dir = tempfile::tempdir().unwrap();
        let good = dir.path().join("good");
        let stale = dir.path().join("stale");
        let generic = dir.path().join("generic");
        for path in [&good, &stale, &generic] {
            std::fs::create_dir(path).unwrap();
        }
        let journal = crate::EventJournal::open(dir.path().join("events.db")).unwrap();
        let good_path = good.to_str().unwrap();
        let stale_path = stale.to_str().unwrap();
        let good_id = format!(
            "shell-project-{}",
            crate::task_memory::project_scope_id(good_path)
        );
        let stale_id = format!(
            "shell-project-{}",
            crate::task_memory::project_scope_id(stale_path)
        );
        {
            let database = journal.database().lock().await;
            for (id, path, title) in [
                (&good_id, good_path, "Available"),
                (&stale_id, stale_path, "Missing"),
            ] {
                let request =
                    serde_json::from_value(json!({"title":title,"workspace_path":path})).unwrap();
                crate::typed_agent_handoff_contract::register_shell_project(
                    &database, id, 0, request,
                )
                .unwrap();
            }
            database
                .create_project("generic-id", "Not native", generic.to_str().unwrap(), None)
                .unwrap();
        }
        std::fs::remove_dir(&stale).unwrap();
        let bridge = IpcBridge::new(journal);
        assert_eq!(
            project_inventory(&bridge, |_| Err("permission_denied")).await,
            Err("permission_denied")
        );
        let result = project_inventory(&bridge, |_| Ok(())).await.unwrap();
        let projects = result["projects"].as_array().unwrap();
        assert_eq!(projects.len(), 1);
        assert_eq!(projects[0]["project_id"].as_str(), Some(good_id.as_str()));
        assert_eq!(projects[0]["label"], "Available");
        assert_eq!(projects[0]["identity_digest"].as_str().unwrap().len(), 64);
        assert!(!result.to_string().contains(good_path));
        assert!(!result.to_string().contains(stale_path));
        assert!(!result.to_string().contains("generic-id"));
    }
}
