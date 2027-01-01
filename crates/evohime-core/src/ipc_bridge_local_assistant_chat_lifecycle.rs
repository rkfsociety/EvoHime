//! Signed archive for exact ordinary chats and separately consented removal of
//! the same grant's marked disposable chat. Owner Main proves exact chat identity
//! and renderer readiness. Core fences exact admissions; unknown effects remain fenced.
use super::{
    active_scope, load_active_connection, public_fingerprint, valid_hex, valid_proposal_id,
};
use crate::local_assistant_chat_lifecycle as fence;
use evohime_local_storage::LocalDatabase;
use evohime_service_contract::remote_conversation_channels::ChannelConnection;
use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

const TTL_MS: i64 = 60_000;
const LEASE_MS: i64 = 15_000;
const AUTHORIZED_MS: i64 = 5_000;
const MAX_ROWS: i64 = 4096;
const MAX_PER_GRANT: i64 = 128;
fn now() -> i64 {
    crate::task_memory::now_millis() as i64
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Action {
    Inspect,
    Archive,
    Unarchive,
    Delete,
}
impl Action {
    fn code(self) -> &'static str {
        match self {
            Self::Inspect => "inspect",
            Self::Archive => "archive",
            Self::Unarchive => "unarchive",
            Self::Delete => "delete",
        }
    }
}
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Target {
    pub(super) project_id: String,
    pub(super) chat_id: String,
    action: Action,
}
impl Target {
    fn validate(&self) -> Result<(), &'static str> {
        let disposable_chat = self
            .chat_id
            .strip_prefix("local-assistant-chat-")
            .is_some_and(valid_proposal_id);
        let existing_ui_chat = self.action != Action::Delete
            && crate::ordinary_chat_turn_queue::ordinary_chat_id(&self.chat_id);
        if !self
            .project_id
            .strip_prefix("shell-project-")
            .is_some_and(|id| valid_hex(id, 32))
            || !(disposable_chat || existing_ui_chat)
        {
            return Err("invalid_request");
        }
        Ok(())
    }
    pub(super) fn digest(&self) -> Result<String, &'static str> {
        self.validate()?;
        serde_json::to_vec(self)
            .map(|b| crate::sha256_hex(&b))
            .map_err(|_| "invalid_request")
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Request {
    pub(super) operation_id: String,
    pub(super) project_id: String,
    chat_id: String,
    action: Action,
    pub(super) signature: String,
}
impl Request {
    pub(super) fn target(&self) -> Target {
        Target {
            project_id: self.project_id.clone(),
            chat_id: self.chat_id.clone(),
            action: self.action,
        }
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Receipt {
    pub(super) operation_id: String,
    pub(super) project_id: String,
    pub(super) chat_id: String,
    pub(super) signature: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Authorize {
    operation_id: String,
    generation: String,
    lease: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Ack {
    operation_id: String,
    generation: String,
    lease: String,
    outcome: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Reconcile {
    operation_id: String,
    generation: String,
    observed: String,
}

#[derive(Debug)]
struct Row {
    seed: fence::DisposableSeed,
    operation: String,
    fingerprint: String,
    grant_expires: i64,
    action: String,
    state: String,
    created: i64,
    updated: i64,
    expires: i64,
    generation: Option<String>,
    lease: Option<String>,
    owner: Option<String>,
    lease_expires: Option<i64>,
    reconcile_generation: Option<String>,
    reconcile_owner: Option<String>,
    reconcile_expires: Option<i64>,
    fenced: bool,
    observed: Option<String>,
}
fn schema(db: &Connection) -> Result<(), &'static str> {
    fence::schema(db).map_err(|_| "storage_failed")?;
    db.execute_batch("CREATE TABLE IF NOT EXISTS local_assistant_chat_lifecycle_operations (
        connection_id TEXT NOT NULL, operation_id TEXT NOT NULL, grant_revision INTEGER NOT NULL,
        fingerprint TEXT NOT NULL, grant_expires_at INTEGER NOT NULL,
        project_id TEXT NOT NULL, project_version INTEGER NOT NULL, identity_digest TEXT NOT NULL,
        chat_id TEXT NOT NULL, task_id TEXT NOT NULL, message_id TEXT NOT NULL, goal_digest TEXT NOT NULL,
        action TEXT NOT NULL CHECK(action IN ('inspect','archive','unarchive','delete')),
        state TEXT NOT NULL CHECK(state IN ('pending','leased','authorized','applied','blocked','stale','expired','unknown')),
        created_at INTEGER NOT NULL,updated_at INTEGER NOT NULL,expires_at INTEGER NOT NULL,
        generation TEXT UNIQUE,lease TEXT,owner_session TEXT,lease_expires INTEGER,
        reconcile_generation TEXT UNIQUE,reconcile_owner TEXT,reconcile_expires INTEGER,
        fenced INTEGER NOT NULL DEFAULT 0,observed TEXT CHECK(observed IN ('archived','unarchived','deleted')),
        reconcile_deferred INTEGER NOT NULL DEFAULT 0,
        PRIMARY KEY(connection_id,operation_id))").map_err(|_|"storage_failed")?;
    Ok(())
}
fn load(db: &Connection, connection: &str, operation: &str) -> Result<Option<Row>, &'static str> {
    db.query_row("SELECT connection_id,operation_id,grant_revision,fingerprint,grant_expires_at,
        project_id,project_version,identity_digest,chat_id,task_id,message_id,goal_digest,action,state,created_at,updated_at,expires_at,
        generation,lease,owner_session,lease_expires,reconcile_generation,reconcile_owner,reconcile_expires,fenced,observed
        FROM local_assistant_chat_lifecycle_operations WHERE connection_id=?1 AND operation_id=?2",params![connection,operation],|r| Ok(Row{
            seed:fence::DisposableSeed{connection_id:r.get(0)?,grant_revision:r.get(2)?,project_id:r.get(5)?,project_version:r.get(6)?,identity_digest:r.get(7)?,chat_id:r.get(8)?,task_id:r.get(9)?,message_id:r.get(10)?,goal_digest:r.get(11)?},
            operation:r.get(1)?,fingerprint:r.get(3)?,grant_expires:r.get(4)?,action:r.get(12)?,state:r.get(13)?,created:r.get(14)?,updated:r.get(15)?,expires:r.get(16)?,generation:r.get(17)?,lease:r.get(18)?,owner:r.get(19)?,lease_expires:r.get(20)?,reconcile_generation:r.get(21)?,reconcile_owner:r.get(22)?,reconcile_expires:r.get(23)?,fenced:r.get(24)?,observed:r.get(25)?
        })).optional().map_err(|_|"storage_failed")
}
fn grant_ok(grant: &ChannelConnection, current: i64) -> bool {
    active_scope(grant, current).is_ok_and(|scope| {
        scope.scope_kind.has_all_projects()
            && scope.allow_ordinary_tasks
            && scope.allow_chat_management
    })
}
fn delete_grant_ok(grant: &ChannelConnection, current: i64) -> bool {
    grant_ok(grant, current)
        && active_scope(grant, current).is_ok_and(|scope| scope.allow_chat_deletion)
}
fn same_grant(row: &Row, grant: &ChannelConnection, current: i64) -> bool {
    grant_ok(grant, current)
        && (row.action != "delete" || delete_grant_ok(grant, current))
        && grant.connection_id == row.seed.connection_id
        && grant.revision == row.seed.grant_revision
        && grant.expires_at_ms == row.grant_expires
        && public_fingerprint(&grant.external_identity).is_ok_and(|fp| fp == row.fingerprint)
}
fn binding_matches(db: &LocalDatabase, row: &Row, current: i64) -> bool {
    let seed_matches = if row.action == "delete" {
        fence::sole_terminal_seed(
            db,
            &row.seed.connection_id,
            row.seed.grant_revision,
            &row.seed.project_id,
            &row.seed.chat_id,
        )
    } else {
        fence::existing_ordinary_chat_seed(
            db,
            &row.seed.connection_id,
            row.seed.grant_revision,
            &row.seed.project_id,
            &row.seed.chat_id,
        )
    };
    load_active_connection(db.connection(), &row.seed.connection_id, current)
        .is_ok_and(|grant| same_grant(row, &grant, current))
        && seed_matches.is_ok_and(|seed| seed.as_ref() == Some(&row.seed))
}
fn projection(row: &Row) -> Value {
    json!({"schema_version":1,"operation_id":row.operation,"project_id":row.seed.project_id,"chat_id":row.seed.chat_id,
        "action":row.action,"state":row.state,
        "archived":match row.observed.as_deref(){Some("archived")=>Some(true),Some("unarchived")=>Some(false),_=>None},
        "deleted":row.observed.as_deref().map(|value|value=="deleted"),
        "created_at_ms":row.created,"updated_at_ms":row.updated})
}
fn finish(
    db: &Connection,
    row: &Row,
    state: &str,
    observed: Option<&str>,
    fenced: bool,
    current: i64,
) -> Result<Value, &'static str> {
    if db.execute("UPDATE local_assistant_chat_lifecycle_operations SET state=?3,observed=?4,fenced=?5,updated_at=?6
        WHERE connection_id=?1 AND operation_id=?2 AND state=?7",params![row.seed.connection_id,row.operation,state,observed,fenced,current,row.state]).map_err(|_|"storage_failed")?!=1 {return Err("chat_lifecycle_stale");}
    Ok(projection(
        &load(db, &row.seed.connection_id, &row.operation)?.ok_or("storage_failed")?,
    ))
}
fn mark_unknown(db: &Connection, row: &Row, current: i64) -> Result<Value, &'static str> {
    if row.state == "authorized"
        && row.fenced
        && !fence::mark_unknown(
            db,
            &row.seed.chat_id,
            row.generation.as_deref().ok_or("storage_failed")?,
            row.owner.as_deref().ok_or("storage_failed")?,
        )
        .map_err(|_| "storage_failed")?
    {
        return Err("storage_failed");
    }
    finish(db, row, "unknown", None, row.fenced, current)
}
fn expire(db: &Connection, current: i64) -> Result<(), &'static str> {
    let mut statement = db
        .prepare(
            "SELECT connection_id,operation_id FROM local_assistant_chat_lifecycle_operations
        WHERE state='authorized' AND (expires_at<=?1 OR lease_expires<=?1)",
        )
        .map_err(|_| "storage_failed")?;
    let ids = statement
        .query_map([current], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })
        .map_err(|_| "storage_failed")?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| "storage_failed")?;
    drop(statement);
    for (connection, operation) in ids {
        let row = load(db, &connection, &operation)?.ok_or("storage_failed")?;
        mark_unknown(db, &row, current)?;
    }
    db.execute("UPDATE local_assistant_chat_lifecycle_operations SET state='expired',updated_at=?1
        WHERE state IN ('pending','leased') AND (expires_at<=?1 OR (state='leased' AND lease_expires<=?1))",[current]).map_err(|_|"storage_failed")?;
    db.execute("UPDATE local_assistant_chat_lifecycle_operations SET reconcile_generation=NULL,reconcile_owner=NULL,reconcile_expires=NULL
        WHERE state='unknown' AND reconcile_expires<=?1",[current]).map_err(|_|"storage_failed")?;
    Ok(())
}

pub(super) fn submit_or_receipt(
    db: &LocalDatabase,
    grant: &ChannelConnection,
    operation: &str,
    project: &str,
    chat: &str,
    target: Option<&Target>,
    current: i64,
) -> Result<Value, &'static str> {
    if !valid_proposal_id(operation)
        || !project
            .strip_prefix("shell-project-")
            .is_some_and(|id| valid_hex(id, 32))
        || !(chat
            .strip_prefix("local-assistant-chat-")
            .is_some_and(valid_proposal_id)
            || crate::ordinary_chat_turn_queue::ordinary_chat_id(chat))
    {
        return Err("invalid_request");
    }
    super::authorize_ordinary_task_grant(db.connection(), grant)?;
    if !grant_ok(grant, current) {
        return Err("permission_denied");
    }
    if let Some(target) = target {
        target.validate()?;
        if target.project_id != project || target.chat_id != chat {
            return Err("invalid_request");
        }
        if target.action == Action::Delete && !delete_grant_ok(grant, current) {
            return Err("permission_denied");
        }
    }
    schema(db.connection())?;
    let tx = Transaction::new_unchecked(db.connection(), TransactionBehavior::Immediate)
        .map_err(|_| "storage_failed")?;
    expire(&tx, current)?;
    let result = if let Some(row) = load(&tx, &grant.connection_id, operation)? {
        if !same_grant(&row, grant, current)
            || row.seed.project_id != project
            || row.seed.chat_id != chat
            || target.is_some_and(|target| target.action.code() != row.action)
        {
            return Err("operation_id_conflict");
        }
        if matches!(row.state.as_str(), "pending" | "leased") && !binding_matches(db, &row, current)
        {
            finish(&tx, &row, "stale", None, false, current)?
        } else if row.state == "authorized" && !binding_matches(db, &row, current) {
            mark_unknown(&tx, &row, current)?
        } else {
            projection(&row)
        }
    } else {
        let target = target.ok_or("operation_not_available")?;
        let seed_result = if target.action == Action::Delete {
            fence::sole_terminal_seed(db, &grant.connection_id, grant.revision, project, chat)
        } else {
            fence::existing_ordinary_chat_seed(
                db,
                &grant.connection_id,
                grant.revision,
                project,
                chat,
            )
        };
        let seed = seed_result
            .map_err(|_| "storage_failed")?
            .ok_or("chat_not_available")?;
        if fence::admission_fenced(&tx, Some(chat), &seed.task_id).map_err(|_| "storage_failed")? {
            return Err("chat_lifecycle_busy");
        }
        let (total,count):(i64,i64)=tx.query_row("SELECT count(*),count(CASE WHEN connection_id=?1 THEN 1 END) FROM local_assistant_chat_lifecycle_operations",[&grant.connection_id],|r|Ok((r.get(0)?,r.get(1)?))).map_err(|_|"storage_failed")?;
        let busy:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM local_assistant_chat_lifecycle_operations WHERE chat_id=?1 AND (state IN ('pending','leased','authorized') OR fenced=1))",[chat],|r|r.get(0)).map_err(|_|"storage_failed")?;
        if busy {
            return Err("chat_lifecycle_busy");
        }
        if total >= MAX_ROWS || count >= MAX_PER_GRANT {
            return Err("operation_capacity");
        }
        let admitted = now();
        super::authorize_ordinary_task_grant(&tx, grant)?;
        if !grant_ok(grant, admitted)
            || (target.action == Action::Delete && !delete_grant_ok(grant, admitted))
        {
            return Err("grant_not_active");
        }
        let expires = grant.expires_at_ms.min(admitted.saturating_add(TTL_MS));
        tx.execute("INSERT INTO local_assistant_chat_lifecycle_operations (connection_id,operation_id,grant_revision,fingerprint,grant_expires_at,project_id,project_version,identity_digest,chat_id,task_id,message_id,goal_digest,action,state,created_at,updated_at,expires_at)
            VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,'pending',?14,?14,?15)",params![seed.connection_id,operation,seed.grant_revision,public_fingerprint(&grant.external_identity)?,grant.expires_at_ms,seed.project_id,seed.project_version,seed.identity_digest,seed.chat_id,seed.task_id,seed.message_id,seed.goal_digest,target.action.code(),admitted,expires]).map_err(|_|"storage_failed")?;
        projection(&load(&tx, &grant.connection_id, operation)?.ok_or("storage_failed")?)
    };
    tx.commit().map_err(|_| "storage_failed")?;
    Ok(result)
}
fn owner_fields(
    db: &Connection,
    row: &Row,
    generation: &str,
    deadline: i64,
) -> Result<Value, &'static str> {
    let mut statement = db
        .prepare(
            "SELECT task_id FROM conversation_log_events WHERE conversation_id=?1 AND task_id IS NOT NULL GROUP BY task_id ORDER BY MIN(sequence)",
        )
        .map_err(|_| "storage_failed")?;
    let task_ids = statement
        .query_map([&row.seed.chat_id], |record| record.get::<_, String>(0))
        .map_err(|_| "storage_failed")?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| "storage_failed")?;
    drop(statement);
    if task_ids.len() > 160 {
        return Err("chat_not_available");
    }
    Ok(
        json!({"connection_id":row.seed.connection_id,"grant_revision":row.seed.grant_revision,"operation_id":row.operation,
        "project_id":row.seed.project_id,"project_version":row.seed.project_version,"identity_digest":row.seed.identity_digest,
        "chat_id":row.seed.chat_id,"task_id":row.seed.task_id,"client_message_id":row.seed.message_id,"goal_digest":row.seed.goal_digest,
        "task_ids":task_ids,"action":row.action,"generation":generation,"lease_expires_at_ms":deadline}),
    )
}
pub(super) fn owner_poll(db: &LocalDatabase, session: &str) -> Result<Value, &'static str> {
    if session.is_empty() {
        return Err("permission_denied");
    }
    schema(db.connection())?;
    let tx = Transaction::new_unchecked(db.connection(), TransactionBehavior::Immediate)
        .map_err(|_| "storage_failed")?;
    let current = now();
    expire(&tx, current)?;
    let busy:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM local_assistant_chat_lifecycle_operations WHERE state IN ('leased','authorized') OR reconcile_generation IS NOT NULL)",[],|r|r.get(0)).map_err(|_|"storage_failed")?;
    let mut request = Value::Null;
    let mut reconciliation = Value::Null;
    if !busy {
        let unknown:Option<(String,String)>=tx.query_row("SELECT connection_id,operation_id FROM local_assistant_chat_lifecycle_operations WHERE state='unknown' AND fenced=1 AND reconcile_deferred=0 ORDER BY updated_at,operation_id LIMIT 1",[],|r|Ok((r.get(0)?,r.get(1)?))).optional().map_err(|_|"storage_failed")?;
        if let Some((connection, operation)) = unknown {
            let row = load(&tx, &connection, &operation)?.ok_or("storage_failed")?;
            let generation = uuid::Uuid::new_v4().to_string();
            let deadline = current.saturating_add(LEASE_MS);
            if tx.execute("UPDATE local_assistant_chat_lifecycle_operations SET reconcile_generation=?3,reconcile_owner=?4,reconcile_expires=?5 WHERE connection_id=?1 AND operation_id=?2 AND state='unknown' AND fenced=1 AND reconcile_generation IS NULL",params![connection,operation,generation,session,deadline]).map_err(|_|"storage_failed")?!=1{return Err("chat_lifecycle_stale");}
            reconciliation = owner_fields(db.connection(), &row, &generation, deadline)?;
        } else {
            let pending:Option<(String,String)>=tx.query_row("SELECT connection_id,operation_id FROM local_assistant_chat_lifecycle_operations WHERE state='pending' ORDER BY created_at,operation_id LIMIT 1",[],|r|Ok((r.get(0)?,r.get(1)?))).optional().map_err(|_|"storage_failed")?;
            if let Some((connection, operation)) = pending {
                let row = load(&tx, &connection, &operation)?.ok_or("storage_failed")?;
                if !binding_matches(db, &row, current) {
                    finish(&tx, &row, "stale", None, false, current)?;
                } else {
                    let generation = uuid::Uuid::new_v4().to_string();
                    let lease = uuid::Uuid::new_v4().to_string();
                    let deadline = row.expires.min(current.saturating_add(LEASE_MS));
                    if deadline <= current {
                        return Err("chat_lifecycle_stale");
                    }
                    if tx.execute("UPDATE local_assistant_chat_lifecycle_operations SET state='leased',generation=?3,lease=?4,owner_session=?5,lease_expires=?6,updated_at=?7 WHERE connection_id=?1 AND operation_id=?2 AND state='pending'",params![connection,operation,generation,lease,session,deadline,current]).map_err(|_|"storage_failed")?!=1{return Err("chat_lifecycle_stale");}
                    request = owner_fields(db.connection(), &row, &generation, deadline)?;
                    request["lease"] = json!(lease);
                }
            }
        }
    }
    tx.commit().map_err(|_| "storage_failed")?;
    Ok(json!({"schema_version":1,"request":request,"reconciliation":reconciliation}))
}
fn exact_lease(row: &Row, session: &str, revision: u64, generation: &str, lease: &str) -> bool {
    !session.is_empty()
        && valid_proposal_id(generation)
        && valid_proposal_id(lease)
        && row.seed.grant_revision == revision
        && row.generation.as_deref() == Some(generation)
        && row.lease.as_deref() == Some(lease)
        && row.owner.as_deref() == Some(session)
}
fn live_lease(row: &Row, current: i64) -> bool {
    row.expires > current && row.lease_expires.is_some_and(|deadline| deadline > current)
}

pub(super) async fn owner_authorize(
    bridge: &super::IpcBridge,
    session: &str,
    connection: &str,
    revision: u64,
    input: Authorize,
) -> Result<Value, &'static str> {
    if !valid_proposal_id(&input.operation_id) {
        return Err("invalid_request");
    }
    let task = {
        let db = bridge.journal.database().lock().await;
        schema(db.connection())?;
        let tx = Transaction::new_unchecked(db.connection(), TransactionBehavior::Immediate)
            .map_err(|_| "storage_failed")?;
        let current = now();
        expire(&tx, current)?;
        let row = load(&tx, connection, &input.operation_id)?.ok_or("operation_not_available")?;
        if row.state != "leased"
            || !exact_lease(&row, session, revision, &input.generation, &input.lease)
            || !live_lease(&row, current)
        {
            return Err("chat_lifecycle_stale");
        }
        if !binding_matches(&db, &row, current)
            || !fence::acquire_fence_in_transaction(
                &db,
                &tx,
                &row.seed,
                &row.operation,
                &input.generation,
                session,
                current,
            )
            .map_err(|_| "storage_failed")?
        {
            let result = finish(&tx, &row, "stale", None, false, current)?;
            tx.commit().map_err(|_| "storage_failed")?;
            return Ok(result);
        }
        let deadline = row
            .lease_expires
            .ok_or("chat_lifecycle_stale")?
            .min(current.saturating_add(AUTHORIZED_MS));
        if tx.execute("UPDATE local_assistant_chat_lifecycle_operations SET state='authorized',fenced=1,lease_expires=?3,updated_at=?4 WHERE connection_id=?1 AND operation_id=?2 AND state='leased'",params![connection,input.operation_id,deadline,current]).map_err(|_|"storage_failed")?!=1{return Err("chat_lifecycle_stale");}
        tx.commit().map_err(|_| "storage_failed")?;
        row.seed.task_id
    };
    // No DB mutex while awaiting state mutex. New message/run/model admission is fenced.
    let busy = match &bridge.coordinator {
        Some(coordinator) => coordinator.has_active_task(&task).await,
        None => true,
    };
    let db = bridge.journal.database().lock().await;
    let tx = Transaction::new_unchecked(db.connection(), TransactionBehavior::Immediate)
        .map_err(|_| "storage_failed")?;
    let current = now();
    expire(&tx, current)?;
    let row = load(&tx, connection, &input.operation_id)?.ok_or("operation_not_available")?;
    if row.state != "authorized"
        || !exact_lease(&row, session, revision, &input.generation, &input.lease)
    {
        return Err("chat_lifecycle_stale");
    }
    let result = if busy || !live_lease(&row, current) || !binding_matches(&db, &row, current) {
        if !fence::release_after_verified_completion(
            &tx,
            &row.seed.chat_id,
            &input.generation,
            session,
        )
        .map_err(|_| "storage_failed")?
        {
            return Err("storage_failed");
        }
        finish(&tx, &row, "blocked", None, false, current)?
    } else {
        json!({"schema_version":1,"operation_id":input.operation_id,"generation":input.generation,"state":"authorized","lease_expires_at_ms":row.lease_expires})
    };
    tx.commit().map_err(|_| "storage_failed")?;
    Ok(result)
}

pub(super) fn owner_ack(
    db: &LocalDatabase,
    session: &str,
    connection: &str,
    revision: u64,
    input: Ack,
) -> Result<Value, &'static str> {
    if !valid_proposal_id(&input.operation_id)
        || !matches!(
            input.outcome.as_str(),
            "archived" | "unarchived" | "deleted" | "blocked" | "unknown"
        )
    {
        return Err("invalid_request");
    }
    schema(db.connection())?;
    let tx = Transaction::new_unchecked(db.connection(), TransactionBehavior::Immediate)
        .map_err(|_| "storage_failed")?;
    let current = now();
    expire(&tx, current)?;
    let row = load(&tx, connection, &input.operation_id)?.ok_or("operation_not_available")?;
    if !exact_lease(&row, session, revision, &input.generation, &input.lease)
        || !matches!(row.state.as_str(), "leased" | "authorized" | "unknown")
        || row.reconcile_generation.is_some()
    {
        return Err("chat_lifecycle_stale");
    }
    let mut result = match (row.state.as_str(), input.outcome.as_str()) {
        ("leased", "blocked") => finish(&tx, &row, "blocked", None, false, current)?,
        ("authorized", "unknown") => mark_unknown(&tx, &row, current)?,
        ("unknown", "unknown") => projection(&row),
        ("authorized" | "unknown", "archived" | "unarchived" | "deleted" | "blocked") => {
            if !row.fenced
                || input.outcome == "archived" && row.action == "unarchive"
                || input.outcome == "unarchived" && row.action == "archive"
                || input.outcome == "deleted" && row.action != "delete"
                || row.action == "delete"
                    && matches!(input.outcome.as_str(), "archived" | "unarchived")
            {
                return Err("invalid_request");
            }
            let released = if input.outcome == "deleted" {
                // Even a lost/late historical receipt must not allow the removed
                // exact ID to be used again. The owner attested the durable list
                // tombstone, and this transaction preserves a Core admission tombstone.
                fence::retain_deleted_tombstone(
                    &tx,
                    &row.seed.chat_id,
                    &input.generation,
                    Some(session),
                    None,
                )
            } else {
                fence::release_after_verified_completion(
                    &tx,
                    &row.seed.chat_id,
                    &input.generation,
                    session,
                )
            }
            .map_err(|_| "storage_failed")?;
            if !released {
                return Err("storage_failed");
            }
            if row.state == "unknown"
                || !live_lease(&row, current)
                || !binding_matches(db, &row, current)
            {
                finish(&tx, &row, "unknown", None, false, current)?
            } else if input.outcome == "blocked" {
                finish(&tx, &row, "blocked", None, false, current)?
            } else {
                finish(&tx, &row, "applied", Some(&input.outcome), false, current)?
            }
        }
        _ => return Err("invalid_request"),
    };
    tx.commit().map_err(|_| "storage_failed")?;
    result["generation"] = json!(input.generation);
    Ok(result)
}

pub(super) fn owner_reconcile(
    db: &LocalDatabase,
    session: &str,
    connection: &str,
    revision: u64,
    input: Reconcile,
) -> Result<Value, &'static str> {
    if session.is_empty()
        || !valid_proposal_id(&input.operation_id)
        || !valid_proposal_id(&input.generation)
        || !matches!(
            input.observed.as_str(),
            "archived" | "unarchived" | "unavailable" | "deleted"
        )
    {
        return Err("invalid_request");
    }
    schema(db.connection())?;
    let tx = Transaction::new_unchecked(db.connection(), TransactionBehavior::Immediate)
        .map_err(|_| "storage_failed")?;
    let current = now();
    expire(&tx, current)?;
    let row = load(&tx, connection, &input.operation_id)?.ok_or("operation_not_available")?;
    if row.state != "unknown"
        || !row.fenced
        || row.seed.grant_revision != revision
        || row.reconcile_generation.as_deref() != Some(&input.generation)
        || row.reconcile_owner.as_deref() != Some(session)
        || !row
            .reconcile_expires
            .is_some_and(|deadline| deadline > current)
    {
        return Err("chat_lifecycle_stale");
    }
    // Verified installed single-instance Main attests its mutation queue drained.
    // Reconciliation does not replay or upgrade the historical unknown receipt.
    if input.observed == "deleted" && row.action != "delete" {
        return Err("invalid_request");
    }
    if row.action == "delete" && input.observed == "unavailable" {
        // Absence without the exact durable Shell tombstone is not proof of
        // removal or of an intact chat. Keep only this identity fenced; defer
        // further polling so an ambiguous deletion cannot block other chats.
        if tx.execute("UPDATE local_assistant_chat_lifecycle_operations SET reconcile_deferred=1,reconcile_generation=NULL,reconcile_owner=NULL,reconcile_expires=NULL,updated_at=?3 WHERE connection_id=?1 AND operation_id=?2 AND state='unknown' AND fenced=1",
            params![connection,input.operation_id,current]).map_err(|_|"storage_failed")?!=1{return Err("chat_lifecycle_stale");}
        let mut result =
            projection(&load(&tx, connection, &input.operation_id)?.ok_or("storage_failed")?);
        tx.commit().map_err(|_| "storage_failed")?;
        result["generation"] = json!(input.generation);
        return Ok(result);
    }
    let generation = row.generation.as_deref().ok_or("storage_failed")?;
    let released = if input.observed == "deleted" {
        fence::retain_deleted_tombstone(
            &tx,
            &row.seed.chat_id,
            generation,
            None,
            Some(&row.operation),
        )
    } else {
        fence::release_after_verified_owner_reconciliation(
            &tx,
            &row.seed.chat_id,
            generation,
            &row.operation,
            session,
        )
    }
    .map_err(|_| "storage_failed")?;
    if !released {
        return Err("storage_failed");
    }
    if tx.execute("UPDATE local_assistant_chat_lifecycle_operations SET fenced=0,reconcile_generation=NULL,reconcile_owner=NULL,reconcile_expires=NULL,updated_at=?3 WHERE connection_id=?1 AND operation_id=?2 AND state='unknown' AND fenced=1",params![connection,input.operation_id,current]).map_err(|_|"storage_failed")?!=1{return Err("chat_lifecycle_stale");}
    let mut result =
        projection(&load(&tx, connection, &input.operation_id)?.ok_or("storage_failed")?);
    tx.commit().map_err(|_| "storage_failed")?;
    result["generation"] = json!(input.generation);
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn exact_target_digest_has_fixed_field_order_and_distinct_delete() {
        let project = format!("shell-project-{}", "a".repeat(64));
        let chat = "local-assistant-chat-12345678-1234-4234-8234-123456789abc";
        let target: Target =
            serde_json::from_value(json!({"project_id":project,"chat_id":chat,"action":"archive"}))
                .unwrap();
        let canonical = format!(
            r#"{{"project_id":"{}","chat_id":"{}","action":"archive"}}"#,
            project, chat
        );
        assert_eq!(
            target.digest().unwrap(),
            crate::sha256_hex(canonical.as_bytes())
        );
        let ordinary: Target = serde_json::from_value(
            json!({"project_id":project,"chat_id":"eeeeeeee-eeee-4eee-8eee-eeeeeeeeeeee","action":"archive"}),
        )
        .unwrap();
        assert!(ordinary.digest().is_ok());
        let ordinary_delete: Target = serde_json::from_value(
            json!({"project_id":project,"chat_id":"eeeeeeee-eeee-4eee-8eee-eeeeeeeeeeee","action":"delete"}),
        )
        .unwrap();
        assert!(ordinary_delete.digest().is_err());
        let delete: Target =
            serde_json::from_value(json!({"project_id":project,"chat_id":chat,"action":"delete"}))
                .unwrap();
        assert_ne!(delete.digest().unwrap(), target.digest().unwrap());
        assert_eq!(
            delete.digest().unwrap(),
            crate::sha256_hex(
                format!(
                    r#"{{"project_id":"{}","chat_id":"{}","action":"delete"}}"#,
                    project, chat
                )
                .as_bytes()
            )
        );
        assert!(serde_json::from_value::<Target>(
            json!({"project_id":project,"chat_id":chat,"action":"archive","path":"C:/secret"})
        )
        .is_err());
        let bad: Target = serde_json::from_value(
            json!({"project_id":project,"chat_id":"user-chat","action":"archive"}),
        )
        .unwrap();
        assert!(bad.digest().is_err());
    }

    #[tokio::test]
    async fn uncertain_list_removal_never_reopens_admission_without_exact_owner_tombstone() {
        let temp = tempfile::tempdir().unwrap();
        let journal = crate::EventJournal::open(temp.path().join("delete-lifecycle.db")).unwrap();
        let db = journal.database().lock().await;
        let conn = db.connection();
        schema(conn).unwrap();
        let connection = format!("local-assistant-{}", uuid::Uuid::new_v4());
        let operation = uuid::Uuid::new_v4().to_string();
        let generation = uuid::Uuid::new_v4().to_string();
        let lease = uuid::Uuid::new_v4().to_string();
        let seed = uuid::Uuid::new_v4().to_string();
        let chat = format!("local-assistant-chat-{seed}");
        let task = format!("local-assistant-task-{seed}");
        let message = format!("local-assistant-message-{seed}");
        let project = format!("shell-project-{}", "b".repeat(64));
        conn.execute("INSERT INTO local_assistant_chat_lifecycle_operations (connection_id,operation_id,grant_revision,fingerprint,grant_expires_at,project_id,project_version,identity_digest,chat_id,task_id,message_id,goal_digest,action,state,created_at,updated_at,expires_at,generation,lease,owner_session,lease_expires,fenced)
            VALUES(?1,?2,2,?3,100,?4,1,?5,?6,?7,?8,?9,'delete','authorized',1,1,100,?10,?11,'old-owner',2,1)",
            params![connection,operation,"f".repeat(64),project,"a".repeat(64),chat,task,message,"c".repeat(64),generation,lease]).unwrap();
        conn.execute("INSERT INTO local_assistant_chat_lifecycle_fences (chat_id,task_id,fence_id,connection_id,operation_id,grant_revision,project_id,identity_digest,project_version,owner_generation,state,acquired_at_ms)
            VALUES(?1,?2,?3,?4,?5,2,?6,?7,1,'old-owner','held',1)",params![chat,task,generation,connection,operation,project,"a".repeat(64)]).unwrap();
        expire(conn, 3).unwrap();
        let poll = owner_poll(&db, "new-owner").unwrap();
        let reconciliation = poll["reconciliation"]["generation"].as_str().unwrap();
        let result = owner_reconcile(
            &db,
            "new-owner",
            &connection,
            2,
            Reconcile {
                operation_id: operation.clone(),
                generation: reconciliation.into(),
                observed: "unavailable".into(),
            },
        )
        .unwrap();
        assert_eq!(result["state"], "unknown");
        assert_eq!(result["archived"], Value::Null);
        assert_eq!(result["deleted"], Value::Null);
        assert!(fence::admission_fenced(conn, Some(&chat), &task).unwrap());
        assert_eq!(
            owner_poll(&db, "new-owner").unwrap()["reconciliation"],
            Value::Null
        );
        assert!(!fence::admission_fenced(
            conn,
            Some("local-assistant-chat-other"),
            "local-assistant-task-other"
        )
        .unwrap());
        let result = owner_ack(
            &db,
            "old-owner",
            &connection,
            2,
            Ack {
                operation_id: operation.clone(),
                generation,
                lease,
                outcome: "deleted".into(),
            },
        )
        .unwrap();
        assert_eq!(result["state"], "unknown");
        assert_eq!(result["deleted"], Value::Null);
        assert!(fence::admission_fenced(conn, Some(&chat), &task).unwrap());
        assert!(!load(conn, &connection, &operation).unwrap().unwrap().fenced);
        let deleted:i64=conn.query_row("SELECT count(*) FROM local_assistant_chat_lifecycle_deleted WHERE chat_id=?1 AND task_id=?2",params![chat,task],|r|r.get(0)).unwrap();
        assert_eq!(deleted, 1);
    }

    #[tokio::test]
    async fn expired_authorized_effect_stays_unknown_and_fenced_until_verified_owner_reconciliation(
    ) {
        let temp = tempfile::tempdir().unwrap();
        let journal = crate::EventJournal::open(temp.path().join("lifecycle.db")).unwrap();
        let db = journal.database().lock().await;
        let conn = db.connection();
        schema(conn).unwrap();
        let connection = format!("local-assistant-{}", uuid::Uuid::new_v4());
        let operation = uuid::Uuid::new_v4().to_string();
        let generation = uuid::Uuid::new_v4().to_string();
        let lease = uuid::Uuid::new_v4().to_string();
        let seed = uuid::Uuid::new_v4().to_string();
        let chat = format!("local-assistant-chat-{seed}");
        let task = format!("local-assistant-task-{seed}");
        let message = format!("local-assistant-message-{seed}");
        let project = format!("shell-project-{}", "b".repeat(64));
        conn.execute("INSERT INTO local_assistant_chat_lifecycle_operations (connection_id,operation_id,grant_revision,fingerprint,grant_expires_at,project_id,project_version,identity_digest,chat_id,task_id,message_id,goal_digest,action,state,created_at,updated_at,expires_at,generation,lease,owner_session,lease_expires,fenced)
            VALUES(?1,?2,2,?3,100,?4,1,?5,?6,?7,?8,?9,'archive','authorized',1,1,100,?10,?11,'old-owner',2,1)",
            params![connection,operation,"f".repeat(64),project,"a".repeat(64),chat,task,message,"c".repeat(64),generation,lease]).unwrap();
        conn.execute("INSERT INTO local_assistant_chat_lifecycle_fences (chat_id,task_id,fence_id,connection_id,operation_id,grant_revision,project_id,identity_digest,project_version,owner_generation,state,acquired_at_ms)
            VALUES(?1,?2,?3,?4,?5,2,?6,?7,1,'old-owner','held',1)",params![chat,task,generation,connection,operation,project,"a".repeat(64)]).unwrap();
        expire(conn, 3).unwrap();
        let row = load(conn, &connection, &operation).unwrap().unwrap();
        assert_eq!(row.state, "unknown");
        assert!(row.fenced);
        assert!(fence::admission_fenced(conn, Some(&chat), &task).unwrap());
        let public = projection(&row);
        assert_eq!(public["archived"], Value::Null);
        assert_eq!(public["deleted"], Value::Null);
        assert!(public.get("generation").is_none());
        assert!(public.get("lease").is_none());
        assert!(public.get("goal_digest").is_none());
        let poll = owner_poll(&db, "new-owner").unwrap();
        assert_eq!(poll["request"], Value::Null);
        let rec = &poll["reconciliation"];
        assert_eq!(rec["chat_id"], chat);
        let rec_generation = rec["generation"].as_str().unwrap();
        assert_ne!(rec_generation, generation);
        let bad = Reconcile {
            operation_id: operation.clone(),
            generation: rec_generation.into(),
            observed: "archived".into(),
        };
        assert_eq!(
            owner_reconcile(&db, "forged-owner", &connection, 2, bad),
            Err("chat_lifecycle_stale")
        );
        let exact = Reconcile {
            operation_id: operation.clone(),
            generation: rec_generation.into(),
            observed: "archived".into(),
        };
        let result = owner_reconcile(&db, "new-owner", &connection, 2, exact).unwrap();
        assert_eq!(result["state"], "unknown");
        assert_eq!(result["archived"], Value::Null);
        assert_eq!(result["generation"], rec_generation);
        assert!(!fence::admission_fenced(conn, Some(&chat), &task).unwrap());
        assert!(!load(conn, &connection, &operation).unwrap().unwrap().fenced);
    }
}
