//! Durable, view-only local assistant navigation. No tool dispatch or raw UI control.
//!
//! Authorization linearizes at redemption of the short owner-Shell lease.
//! Delivery and rendering occur across processes and cannot be atomically coupled
//! to SQLite. A missing, late, revoked or ambiguous acknowledgement is never
//! replayed or labelled applied. Receipts attest a historical view selection,
//! not the current screen or permission state.

use super::{active_scope, load_active_connection, public_fingerprint, valid_proposal_id};
use evohime_local_storage::LocalDatabase;
use evohime_service_contract::remote_conversation_channels::ChannelConnection;
use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

const REQUEST_TTL_MS: i64 = 60_000;
const LEASE_TTL_MS: i64 = 15_000;
const AUTHORIZED_TTL_MS: i64 = 5_000;
const MAX_REQUESTS: i64 = 4096;
const MAX_PER_CONNECTION: i64 = 128;

fn now() -> i64 {
    crate::task_memory::now_millis() as i64
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum View {
    Scheduled,
    Operations,
    Listening,
    Hive,
    Settings,
    Chat,
    ChatContext,
    ChatSummary,
}

impl View {
    fn as_str(self) -> &'static str {
        match self {
            Self::Scheduled => "scheduled",
            Self::Operations => "operations",
            Self::Listening => "listening",
            Self::Hive => "hive",
            Self::Settings => "settings",
            Self::Chat => "chat",
            Self::ChatContext => "chat_context",
            Self::ChatSummary => "chat_summary",
        }
    }

    fn requires_chat(self) -> bool {
        matches!(self, Self::Chat | Self::ChatContext | Self::ChatSummary)
    }
}

/// Struct field order is the signed canonical JSON contract. Even absent chats
/// serialize as null. The owner Shell receives only these fixed view choices.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Target {
    view: View,
    chat_id: Option<String>,
}

impl Target {
    pub(super) fn digest(&self) -> Result<String, &'static str> {
        self.validate()?;
        serde_json::to_vec(self)
            .map(|bytes| crate::sha256_hex(&bytes))
            .map_err(|_| "invalid_request")
    }

    fn validate(&self) -> Result<(), &'static str> {
        if self.view.requires_chat() != self.chat_id.is_some()
            || self.chat_id.as_deref().is_some_and(|chat| {
                !chat
                    .strip_prefix("local-assistant-chat-")
                    .is_some_and(valid_proposal_id)
            })
        {
            return Err("invalid_request");
        }
        Ok(())
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ViewRequest {
    pub(super) operation_id: String,
    view: View,
    #[serde(default)]
    chat_id: Option<String>,
    pub(super) signature: String,
}

impl ViewRequest {
    pub(super) fn target(&self) -> Target {
        Target {
            view: self.view,
            chat_id: self.chat_id.clone(),
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ReceiptRequest {
    pub(super) operation_id: String,
    pub(super) signature: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Authorize {
    operation_id: String,
    view_generation: String,
    lease: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Acknowledge {
    operation_id: String,
    view_generation: String,
    lease: String,
    outcome: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Binding {
    project: String,
    identity_digest: String,
    version: i64,
}

#[derive(Debug)]
struct Request {
    connection: String,
    operation: String,
    revision: u64,
    grant_expires: i64,
    fingerprint: String,
    view: String,
    chat: Option<String>,
    project: Option<String>,
    identity_digest: Option<String>,
    project_version: Option<i64>,
    state: String,
    created: i64,
    updated: i64,
    expires: i64,
    generation: Option<String>,
    lease: Option<String>,
    owner_session: Option<String>,
    lease_expires: Option<i64>,
}

fn schema(db: &Connection) -> Result<(), &'static str> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS local_assistant_ui_views (
            connection_id TEXT NOT NULL, operation_id TEXT NOT NULL,
            grant_revision INTEGER NOT NULL, grant_expires_at INTEGER NOT NULL, fingerprint TEXT NOT NULL,
            view TEXT NOT NULL CHECK(view IN ('scheduled','operations','listening','hive','settings','chat','chat_context','chat_summary')),
            chat_id TEXT, project_id TEXT, identity_digest TEXT, project_version INTEGER,
            state TEXT NOT NULL CHECK(state IN ('pending','leased','authorized','applied','blocked','stale','expired','unknown')),
            created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL, expires_at INTEGER NOT NULL,
            view_generation TEXT UNIQUE, lease TEXT, owner_session TEXT, lease_expires INTEGER,
            CHECK ((view IN ('chat','chat_context','chat_summary') AND chat_id IS NOT NULL AND project_id IS NOT NULL AND identity_digest IS NOT NULL AND project_version IS NOT NULL)
                OR (view NOT IN ('chat','chat_context','chat_summary') AND chat_id IS NULL AND project_id IS NULL AND identity_digest IS NULL AND project_version IS NULL)),
            PRIMARY KEY(connection_id,operation_id)
        )",
    )
    .map_err(|_| "storage_failed")
}

fn load(
    db: &Connection,
    connection: &str,
    operation: &str,
) -> Result<Option<Request>, &'static str> {
    db.query_row(
        "SELECT connection_id,operation_id,grant_revision,grant_expires_at,fingerprint,view,chat_id,project_id,identity_digest,project_version,
                state,created_at,updated_at,expires_at,view_generation,lease,owner_session,lease_expires
         FROM local_assistant_ui_views WHERE connection_id=?1 AND operation_id=?2",
        params![connection,operation],
        |row| Ok(Request {
            connection: row.get(0)?, operation: row.get(1)?, revision: row.get(2)?, grant_expires: row.get(3)?,
            fingerprint: row.get(4)?, view: row.get(5)?, chat: row.get(6)?, project: row.get(7)?,
            identity_digest: row.get(8)?, project_version: row.get(9)?, state: row.get(10)?,
            created: row.get(11)?, updated: row.get(12)?, expires: row.get(13)?, generation: row.get(14)?,
            lease: row.get(15)?, owner_session: row.get(16)?, lease_expires: row.get(17)?,
        }),
    ).optional().map_err(|_| "storage_failed")
}

fn expire(db: &Connection, current: i64) -> Result<(), &'static str> {
    // Tombstones are never deleted or reissued. A redeemed lease that loses
    // acknowledgement is unknown, not another navigation attempt.
    db.execute(
        "UPDATE local_assistant_ui_views SET state=CASE WHEN state='authorized' THEN 'unknown' ELSE 'expired' END,
         updated_at=?1,lease=NULL,owner_session=NULL,lease_expires=NULL
         WHERE state IN ('pending','leased','authorized') AND
           (expires_at<=?1 OR (state IN ('leased','authorized') AND lease_expires<=?1))",
        [current],
    ).map_err(|_| "storage_failed")?;
    Ok(())
}

fn project_binding(
    db: &LocalDatabase,
    grant: &ChannelConnection,
    chat: Option<&str>,
) -> Result<Option<Binding>, &'static str> {
    let Some(chat) = chat else { return Ok(None) };
    // Only the grant that originally admitted this exact ordinary chat may
    // request its view. No arbitrary conversation inventory or path lookup.
    if !active_scope(grant, now())?.allow_ordinary_tasks {
        return Err("permission_denied");
    }
    let binding = db
        .connection()
        .query_row(
            "SELECT project_id,identity_digest,project_version FROM local_assistant_chat_requests
         WHERE connection_id=?1 AND grant_revision=?2 AND chat_id=?3 AND state='admitted'",
            params![grant.connection_id, grant.revision, chat],
            |row| {
                Ok(Binding {
                    project: row.get(0)?,
                    identity_digest: row.get(1)?,
                    version: row.get(2)?,
                })
            },
        )
        .optional()
        .map_err(|_| "chat_not_available")?
        .ok_or("chat_not_available")?;
    if !crate::ipc_bridge::ipc_bridge_ambient_workflow::local_assistant_project_admitted(
        db.connection(),
        &binding.project,
    )
    .map_err(|_| "chat_not_available")?
    {
        return Err("chat_not_available");
    }
    let record = db
        .get_project(&binding.project)
        .map_err(|_| "chat_not_available")?
        .ok_or("chat_not_available")?;
    let identity = crate::typed_agent_handoff_contract::resolve_project_identity(&record)
        .map_err(|_| "chat_not_available")?;
    if identity.project_id != binding.project
        || identity.project_version != binding.version
        || identity.identity_digest != binding.identity_digest
    {
        return Err("chat_not_available");
    }
    Ok(Some(binding))
}

fn same_grant(row: &Request, grant: &ChannelConnection, current: i64) -> bool {
    grant.connection_id == row.connection
        && grant.revision == row.revision
        && grant.expires_at_ms == row.grant_expires
        && public_fingerprint(&grant.external_identity)
            .is_ok_and(|fingerprint| fingerprint == row.fingerprint)
        && active_scope(grant, current).is_ok_and(|scope| {
            scope.scope_kind.has_all_projects()
                && (row.chat.is_none() || scope.allow_ordinary_tasks)
        })
}

fn binding_matches(db: &LocalDatabase, row: &Request, current: i64) -> bool {
    let Ok(grant) = load_active_connection(db.connection(), &row.connection, current) else {
        return false;
    };
    if !same_grant(row, &grant, current) {
        return false;
    }
    match project_binding(db, &grant, row.chat.as_deref()) {
        Ok(Some(binding)) => {
            row.project.as_ref() == Some(&binding.project)
                && row.identity_digest.as_ref() == Some(&binding.identity_digest)
                && row.project_version == Some(binding.version)
        }
        Ok(None) => {
            row.project.is_none() && row.identity_digest.is_none() && row.project_version.is_none()
        }
        Err(_) => false,
    }
}

fn projection(row: &Request) -> Value {
    // No lease, socket identity, project path, screen, transcript or credentials.
    json!({"schema_version":1,"operation_id":row.operation,"view":row.view,"chat_id":row.chat,
        "state":row.state,"created_at_ms":row.created,"updated_at_ms":row.updated,"view_generation":row.generation})
}

fn finish(
    db: &Connection,
    row: &Request,
    state: &str,
    current: i64,
) -> Result<Value, &'static str> {
    if db.execute(
        "UPDATE local_assistant_ui_views SET state=?3,updated_at=?4,lease=NULL,owner_session=NULL,lease_expires=NULL
         WHERE connection_id=?1 AND operation_id=?2 AND state=?5",
        params![row.connection,row.operation,state,current,row.state],
    ).map_err(|_| "storage_failed")? != 1 {
        return Err("view_request_stale");
    }
    Ok(projection(
        &load(db, &row.connection, &row.operation)?.ok_or("storage_failed")?,
    ))
}

pub(super) fn submit_or_inspect(
    db: &LocalDatabase,
    grant: &ChannelConnection,
    operation: &str,
    target: Option<&Target>,
    current: i64,
) -> Result<Value, &'static str> {
    if !valid_proposal_id(operation) {
        return Err("invalid_request");
    }
    super::authorize_full_grant(db.connection(), grant)?;
    schema(db.connection())?;
    if let Some(target) = target {
        target.validate()?;
    }
    let tx = Transaction::new_unchecked(db.connection(), TransactionBehavior::Immediate)
        .map_err(|_| "storage_failed")?;
    expire(&tx, current)?;
    let result = if let Some(row) = load(&tx, &grant.connection_id, operation)? {
        if !same_grant(&row, grant, current)
            || target.is_some_and(|target| {
                target.view.as_str() != row.view || target.chat_id != row.chat
            })
        {
            return Err("operation_id_conflict");
        }
        if matches!(row.state.as_str(), "pending" | "leased" | "authorized")
            && !binding_matches(db, &row, current)
        {
            finish(
                &tx,
                &row,
                if row.state == "authorized" {
                    "unknown"
                } else {
                    "stale"
                },
                current,
            )?
        } else {
            projection(&row)
        }
    } else {
        let target = target.ok_or("operation_not_available")?;
        let binding = project_binding(db, grant, target.chat_id.as_deref())?;
        let (total, count): (i64, i64) = tx.query_row(
            "SELECT count(*), count(CASE WHEN connection_id=?1 THEN 1 END) FROM local_assistant_ui_views",
            [&grant.connection_id], |row| Ok((row.get(0)?, row.get(1)?)),
        ).map_err(|_| "storage_failed")?;
        if total >= MAX_REQUESTS || count >= MAX_PER_CONNECTION {
            return Err("view_capacity");
        }
        let fingerprint = public_fingerprint(&grant.external_identity)?;
        let admitted_at = now();
        super::authorize_full_grant(&tx, grant)?;
        if admitted_at >= grant.expires_at_ms {
            return Err("grant_not_active");
        }
        let expires = grant
            .expires_at_ms
            .min(admitted_at.saturating_add(REQUEST_TTL_MS));
        tx.execute(
            "INSERT INTO local_assistant_ui_views
                (connection_id,operation_id,grant_revision,grant_expires_at,fingerprint,view,chat_id,project_id,identity_digest,project_version,state,created_at,updated_at,expires_at)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,'pending',?11,?11,?12)",
            params![grant.connection_id,operation,grant.revision,grant.expires_at_ms,fingerprint,target.view.as_str(),target.chat_id,
                binding.as_ref().map(|value| &value.project),binding.as_ref().map(|value| &value.identity_digest),
                binding.as_ref().map(|value| value.version),admitted_at,expires],
        ).map_err(|_| "storage_failed")?;
        projection(&load(&tx, &grant.connection_id, operation)?.ok_or("storage_failed")?)
    };
    tx.commit().map_err(|_| "storage_failed")?;
    Ok(result)
}

pub(super) fn owner_request(db: &LocalDatabase, session: &str) -> Result<Value, &'static str> {
    if session.is_empty() {
        return Err("permission_denied");
    }
    schema(db.connection())?;
    let current = now();
    let tx = Transaction::new_unchecked(db.connection(), TransactionBehavior::Immediate)
        .map_err(|_| "storage_failed")?;
    expire(&tx, current)?;
    // Serialize pending UI presentation operations globally; a live owner
    // lease cannot be superseded by another assistant or replayed on restart.
    let busy: i64 = tx
        .query_row(
            "SELECT count(*) FROM local_assistant_ui_views WHERE state IN ('leased','authorized')",
            [],
            |row| row.get(0),
        )
        .map_err(|_| "storage_failed")?;
    let entry = if busy == 0 {
        tx.query_row(
            "SELECT connection_id,operation_id FROM local_assistant_ui_views WHERE state='pending' ORDER BY created_at,operation_id LIMIT 1",
            [], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
        ).optional().map_err(|_| "storage_failed")?
    } else {
        None
    };
    let request = if let Some((connection, operation)) = entry {
        let row = load(&tx, &connection, &operation)?.ok_or("storage_failed")?;
        if !binding_matches(db, &row, current) {
            finish(&tx, &row, "stale", current)?;
            Value::Null
        } else {
            let claim_at = now();
            let lease = uuid::Uuid::new_v4().to_string();
            let generation = uuid::Uuid::new_v4().to_string();
            let deadline = row.expires.min(claim_at.saturating_add(LEASE_TTL_MS));
            if deadline <= claim_at {
                return Err("view_request_stale");
            }
            if tx.execute(
                "UPDATE local_assistant_ui_views SET state='leased',view_generation=?3,lease=?4,owner_session=?5,lease_expires=?6,updated_at=?7
                 WHERE connection_id=?1 AND operation_id=?2 AND state='pending'",
                params![connection,operation,generation,lease,session,deadline,claim_at],
            ).map_err(|_| "storage_failed")? != 1 { return Err("view_request_stale"); }
            json!({"connection_id":connection,"operation_id":operation,"grant_revision":row.revision,
                "view":row.view,"chat_id":row.chat,"project_id":row.project,"identity_digest":row.identity_digest,"project_version":row.project_version,
                "view_generation":generation,"lease":lease,"lease_expires_at_ms":deadline})
        }
    } else {
        Value::Null
    };
    tx.commit().map_err(|_| "storage_failed")?;
    Ok(json!({"schema_version":1,"request":request}))
}

fn lease_matches(
    row: &Request,
    session: &str,
    revision: u64,
    generation: &str,
    lease: &str,
    current: i64,
) -> bool {
    !session.is_empty()
        && valid_proposal_id(generation)
        && valid_proposal_id(lease)
        && row.revision == revision
        && row.generation.as_deref() == Some(generation)
        && row.lease.as_deref() == Some(lease)
        && row.owner_session.as_deref() == Some(session)
        && row.lease_expires.is_some_and(|deadline| deadline > current)
        && row.expires > current
}

pub(super) fn owner_authorize(
    db: &LocalDatabase,
    session: &str,
    connection: &str,
    revision: u64,
    input: Authorize,
) -> Result<Value, &'static str> {
    if !valid_proposal_id(&input.operation_id) {
        return Err("invalid_request");
    }
    schema(db.connection())?;
    let tx = Transaction::new_unchecked(db.connection(), TransactionBehavior::Immediate)
        .map_err(|_| "storage_failed")?;
    let current = now();
    expire(&tx, current)?;
    let row = load(&tx, connection, &input.operation_id)?.ok_or("operation_not_available")?;
    if row.state != "leased"
        || !lease_matches(
            &row,
            session,
            revision,
            &input.view_generation,
            &input.lease,
            current,
        )
    {
        return Err("view_request_stale");
    }
    let result = if !binding_matches(db, &row, current) {
        finish(&tx, &row, "stale", current)?
    } else {
        let authorized_at = now();
        let deadline = row
            .lease_expires
            .ok_or("view_request_stale")?
            .min(authorized_at.saturating_add(AUTHORIZED_TTL_MS));
        if deadline <= authorized_at
            || !lease_matches(
                &row,
                session,
                revision,
                &input.view_generation,
                &input.lease,
                authorized_at,
            )
        {
            return Err("view_request_stale");
        }
        if tx.execute(
            "UPDATE local_assistant_ui_views SET state='authorized',updated_at=?3,lease_expires=?4
             WHERE connection_id=?1 AND operation_id=?2 AND state='leased'",
             params![connection,input.operation_id,authorized_at,deadline],
        ).map_err(|_| "storage_failed")? != 1 {
            return Err("view_request_stale");
        }
        json!({"schema_version":1,"operation_id":input.operation_id,"view_generation":input.view_generation,
            "state":"authorized","lease_expires_at_ms":deadline})
    };
    tx.commit().map_err(|_| "storage_failed")?;
    Ok(result)
}

pub(super) fn owner_ack(
    db: &LocalDatabase,
    session: &str,
    connection: &str,
    revision: u64,
    input: Acknowledge,
) -> Result<Value, &'static str> {
    if !valid_proposal_id(&input.operation_id)
        || !matches!(input.outcome.as_str(), "applied" | "blocked" | "stale")
    {
        return Err("invalid_request");
    }
    schema(db.connection())?;
    let tx = Transaction::new_unchecked(db.connection(), TransactionBehavior::Immediate)
        .map_err(|_| "storage_failed")?;
    let current = now();
    expire(&tx, current)?;
    let row = load(&tx, connection, &input.operation_id)?.ok_or("operation_not_available")?;
    if !matches!(row.state.as_str(), "leased" | "authorized")
        || (input.outcome == "applied" && row.state != "authorized")
        || !lease_matches(
            &row,
            session,
            revision,
            &input.view_generation,
            &input.lease,
            current,
        )
    {
        return Err("view_request_stale");
    }
    let same_binding = binding_matches(db, &row, current);
    let received_at = now();
    let same_lease = lease_matches(
        &row,
        session,
        revision,
        &input.view_generation,
        &input.lease,
        received_at,
    );
    let outcome = if !same_binding || !same_lease {
        if row.state == "authorized" {
            "unknown"
        } else {
            "stale"
        }
    } else {
        input.outcome.as_str()
    };
    let result = finish(&tx, &row, outcome, received_at)?;
    tx.commit().map_err(|_| "storage_failed")?;
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::super::{
        all_projects_scope, approve_pairing, inventory_scope, request_pairing, revoke_grant,
        GrantScope,
    };
    use super::*;

    const CHAT: &str = "local-assistant-chat-12345678-1234-4234-8234-123456789abc";
    fn id() -> String {
        uuid::Uuid::new_v4().to_string()
    }

    fn make_grant(db: &LocalDatabase, scope: &GrantScope, key: char) -> ChannelConnection {
        let pending =
            request_pairing(db.connection(), &key.to_string().repeat(64), &id(), now()).unwrap();
        let connection = pending["connection_id"].as_str().unwrap();
        approve_pairing(
            db.connection(),
            connection,
            pending["version"].as_u64().unwrap(),
            &id(),
            pending["fingerprint"].as_str().unwrap(),
            scope,
            now(),
        )
        .unwrap();
        load_active_connection(db.connection(), connection, now()).unwrap()
    }

    fn auth(value: &Value) -> Authorize {
        serde_json::from_value(json!({"operation_id":value["operation_id"],
            "view_generation":value["view_generation"],"lease":value["lease"]}))
        .unwrap()
    }
    fn ack(value: &Value, outcome: &str) -> Acknowledge {
        serde_json::from_value(json!({"operation_id":value["operation_id"],
            "view_generation":value["view_generation"],"lease":value["lease"],"outcome":outcome}))
        .unwrap()
    }

    #[test]
    fn exact_finite_target_and_cross_client_digest() {
        for invalid in [
            json!({"view":"open_url","chat_id":null}),
            json!({"view":"operations","chat_id":CHAT}),
            json!({"view":"chat","chat_id":"hive-system-chat"}),
            json!({"view":"chat","chat_id":null}),
            json!({"view":"settings","chat_id":null,"path":"secret"}),
        ] {
            let parsed = serde_json::from_value::<Target>(invalid);
            assert!(parsed.is_err() || parsed.is_ok_and(|value| value.digest().is_err()));
        }
        let target = Target {
            view: View::ChatContext,
            chat_id: Some(CHAT.into()),
        };
        let expected = format!(r#"{{"view":"chat_context","chat_id":"{CHAT}"}}"#);
        assert_eq!(
            target.digest().unwrap(),
            crate::sha256_hex(expected.as_bytes())
        );
        let target = Target {
            view: View::Hive,
            chat_id: None,
        };
        assert_eq!(
            target.digest().unwrap(),
            crate::sha256_hex(br#"{"view":"hive","chat_id":null}"#)
        );
    }

    #[tokio::test]
    async fn exact_grant_and_owner_lease_are_one_shot_with_durable_receipt() {
        let dir = tempfile::tempdir().unwrap();
        let journal = crate::EventJournal::open(dir.path().join("events.db")).unwrap();
        let db = journal.database().lock().await;
        let grant = make_grant(&db, &all_projects_scope(), 'a');
        let operation = id();
        let target = Target {
            view: View::Operations,
            chat_id: None,
        };
        let row = submit_or_inspect(&db, &grant, &operation, Some(&target), now()).unwrap();
        assert_eq!(row["state"], "pending");
        assert_eq!(row["view_generation"], Value::Null);
        assert_eq!(
            row,
            submit_or_inspect(&db, &grant, &operation, Some(&target), now()).unwrap()
        );
        assert_eq!(
            submit_or_inspect(
                &db,
                &grant,
                &operation,
                Some(&Target {
                    view: View::Scheduled,
                    chat_id: None
                }),
                now()
            ),
            Err("operation_id_conflict")
        );
        let lease = owner_request(&db, "owner-session").unwrap()["request"].clone();
        assert_eq!(lease["operation_id"], operation);
        assert_eq!(
            owner_request(&db, "another-session").unwrap()["request"],
            Value::Null
        );
        assert_eq!(
            owner_authorize(
                &db,
                "another-session",
                &grant.connection_id,
                grant.revision,
                auth(&lease)
            ),
            Err("view_request_stale")
        );
        let mut wrong_generation = auth(&lease);
        wrong_generation.view_generation = id();
        assert_eq!(
            owner_authorize(
                &db,
                "owner-session",
                &grant.connection_id,
                grant.revision,
                wrong_generation
            ),
            Err("view_request_stale")
        );
        assert_eq!(
            owner_ack(
                &db,
                "owner-session",
                &grant.connection_id,
                grant.revision,
                ack(&lease, "applied")
            ),
            Err("view_request_stale")
        );
        let authorized = owner_authorize(
            &db,
            "owner-session",
            &grant.connection_id,
            grant.revision,
            auth(&lease),
        )
        .unwrap();
        assert_eq!(authorized["state"], "authorized");
        assert_eq!(authorized["view_generation"], lease["view_generation"]);
        assert!(
            authorized["lease_expires_at_ms"].as_i64().unwrap()
                <= lease["lease_expires_at_ms"].as_i64().unwrap()
        );
        assert_eq!(
            owner_authorize(
                &db,
                "owner-session",
                &grant.connection_id,
                grant.revision,
                auth(&lease)
            ),
            Err("view_request_stale")
        );
        let result = owner_ack(
            &db,
            "owner-session",
            &grant.connection_id,
            grant.revision,
            ack(&lease, "applied"),
        )
        .unwrap();
        assert_eq!(result["state"], "applied");
        assert_eq!(result["view_generation"], lease["view_generation"]);
        assert!(result.get("lease").is_none());
        assert!(result.get("owner_session").is_none());
        assert_eq!(
            submit_or_inspect(&db, &grant, &operation, None, now()).unwrap(),
            result
        );
        assert_eq!(
            owner_ack(
                &db,
                "owner-session",
                &grant.connection_id,
                grant.revision,
                ack(&lease, "applied")
            ),
            Err("view_request_stale")
        );

        let rejected = id();
        submit_or_inspect(&db, &grant, &rejected, Some(&target), now()).unwrap();
        let lease = owner_request(&db, "owner-session").unwrap()["request"].clone();
        let blocked = owner_ack(
            &db,
            "owner-session",
            &grant.connection_id,
            grant.revision,
            ack(&lease, "blocked"),
        )
        .unwrap();
        assert_eq!(blocked["state"], "blocked");
        assert_eq!(
            owner_request(&db, "owner-session").unwrap()["request"],
            Value::Null
        );
    }

    #[tokio::test]
    async fn revoked_or_expired_delivery_is_unknown_not_replayed() {
        let dir = tempfile::tempdir().unwrap();
        let journal = crate::EventJournal::open(dir.path().join("events.db")).unwrap();
        let db = journal.database().lock().await;
        let grant = make_grant(&db, &all_projects_scope(), 'b');
        let target = Target {
            view: View::Hive,
            chat_id: None,
        };
        let operation = id();
        submit_or_inspect(&db, &grant, &operation, Some(&target), now()).unwrap();
        let lease = owner_request(&db, "owner-session").unwrap()["request"].clone();
        owner_authorize(
            &db,
            "owner-session",
            &grant.connection_id,
            grant.revision,
            auth(&lease),
        )
        .unwrap();
        revoke_grant(
            db.connection(),
            &grant.connection_id,
            grant.revision,
            &id(),
            now(),
        )
        .unwrap();
        let result = owner_ack(
            &db,
            "owner-session",
            &grant.connection_id,
            grant.revision,
            ack(&lease, "applied"),
        )
        .unwrap();
        assert_eq!(result["state"], "unknown");
        assert!(submit_or_inspect(&db, &grant, &operation, None, now()).is_err());
        assert_eq!(
            owner_request(&db, "owner-session").unwrap()["request"],
            Value::Null
        );

        let before = make_grant(&db, &all_projects_scope(), '2');
        let operation = id();
        submit_or_inspect(&db, &before, &operation, Some(&target), now()).unwrap();
        let lease = owner_request(&db, "owner-session").unwrap()["request"].clone();
        revoke_grant(
            db.connection(),
            &before.connection_id,
            before.revision,
            &id(),
            now(),
        )
        .unwrap();
        let refused = owner_authorize(
            &db,
            "owner-session",
            &before.connection_id,
            before.revision,
            auth(&lease),
        )
        .unwrap();
        assert_eq!(refused["state"], "stale");
        let other = make_grant(&db, &all_projects_scope(), 'c');
        let operation = id();
        submit_or_inspect(&db, &other, &operation, Some(&target), now()).unwrap();
        let lease = owner_request(&db, "owner-session").unwrap()["request"].clone();
        let authorized = owner_authorize(
            &db,
            "owner-session",
            &other.connection_id,
            other.revision,
            auth(&lease),
        )
        .unwrap();
        expire(
            db.connection(),
            authorized["lease_expires_at_ms"].as_i64().unwrap(),
        )
        .unwrap();
        assert_eq!(
            load(db.connection(), &other.connection_id, &operation)
                .unwrap()
                .unwrap()
                .state,
            "unknown"
        );
        assert_eq!(
            owner_ack(
                &db,
                "owner-session",
                &other.connection_id,
                other.revision,
                ack(&lease, "applied")
            ),
            Err("view_request_stale")
        );
        assert_eq!(
            owner_request(&db, "owner-session").unwrap()["request"],
            Value::Null
        );
    }

    #[tokio::test]
    async fn inventory_grant_and_unadmitted_chat_are_not_ui_access() {
        let dir = tempfile::tempdir().unwrap();
        let journal = crate::EventJournal::open(dir.path().join("events.db")).unwrap();
        let db = journal.database().lock().await;
        let readonly = make_grant(&db, &inventory_scope(), 'd');
        let ordinary = Target {
            view: View::Chat,
            chat_id: Some(CHAT.into()),
        };
        let global = Target {
            view: View::Listening,
            chat_id: None,
        };
        assert!(submit_or_inspect(&db, &readonly, &id(), Some(&global), now()).is_err());
        let full = make_grant(&db, &all_projects_scope(), 'e');
        assert_eq!(
            submit_or_inspect(&db, &full, &id(), Some(&ordinary), now()),
            Err("permission_denied")
        );
        let with_tasks = GrantScope {
            allow_ordinary_tasks: true,
            ..all_projects_scope()
        };
        let owner = make_grant(&db, &with_tasks, 'f');
        assert_eq!(
            submit_or_inspect(&db, &owner, &id(), Some(&ordinary), now()),
            Err("chat_not_available")
        );
        let path = dir.path().to_str().unwrap();
        let project_id = format!(
            "shell-project-{}",
            crate::task_memory::project_scope_id(path)
        );
        let input = serde_json::from_value(json!({"title":"Test","workspace_path":path})).unwrap();
        crate::typed_agent_handoff_contract::register_shell_project(&db, &project_id, 0, input)
            .unwrap();
        let record = db.get_project(&project_id).unwrap().unwrap();
        let identity =
            crate::typed_agent_handoff_contract::resolve_project_identity(&record).unwrap();
        // This fixture represents only an already admitted private receipt;
        // it does not dispatch a task or create a chat.
        db.connection().execute_batch("CREATE TABLE local_assistant_chat_requests(connection_id TEXT,grant_revision INTEGER,chat_id TEXT,state TEXT,project_id TEXT,identity_digest TEXT,project_version INTEGER)").unwrap();
        db.connection()
            .execute(
                "INSERT INTO local_assistant_chat_requests VALUES(?1,?2,?3,'admitted',?4,?5,?6)",
                params![
                    owner.connection_id,
                    owner.revision,
                    CHAT,
                    project_id,
                    identity.identity_digest,
                    identity.project_version
                ],
            )
            .unwrap();
        let second = make_grant(&db, &with_tasks, '1');
        assert_eq!(
            submit_or_inspect(&db, &second, &id(), Some(&ordinary), now()),
            Err("chat_not_available")
        );
        let operation = id();
        let pending = submit_or_inspect(&db, &owner, &operation, Some(&ordinary), now()).unwrap();
        assert_eq!(pending["state"], "pending");
        let lease = owner_request(&db, "owner-session").unwrap()["request"].clone();
        assert_eq!(lease["chat_id"], CHAT);
        assert_eq!(lease["project_id"], project_id);
        assert_eq!(lease["identity_digest"], identity.identity_digest);
        db.connection()
            .execute(
                "UPDATE local_assistant_chat_requests SET project_version=project_version+1",
                [],
            )
            .unwrap();
        let stale = owner_authorize(
            &db,
            "owner-session",
            &owner.connection_id,
            owner.revision,
            auth(&lease),
        )
        .unwrap();
        assert_eq!(stale["state"], "stale");
    }
}
