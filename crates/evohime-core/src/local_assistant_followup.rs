//! Durable provenance for a signed continuation of its own ordinary API chat.
//! Never use the initial disposable/lifecycle marker as an authorization for a new turn.
use evohime_model_gateway::ModelGateway;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, OnceLock},
};

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Authority {
    pub connection_id: String,
    pub operation_id: String,
    pub grant_revision: u64,
    pub origin_task_id: String,
    pub route: String,
    pub model: String,
    pub route_identity: String,
}

/// Exact registered project fields bound by a signed follow-up liveness guard.
pub(crate) struct LivenessProject<'a> {
    pub project_id: &'a str,
    pub identity_digest: &'a str,
    pub project_version: i64,
    pub workspace_path: &'a str,
}

fn canonical_uuid(value: &str) -> bool {
    uuid::Uuid::parse_str(value).is_ok_and(|id| {
        id.get_version_num() == 4
            && id.get_variant() == uuid::Variant::RFC4122
            && id.to_string() == value
    })
}
pub(crate) fn chat_seed(chat: &str) -> Option<&str> {
    let seed = chat.strip_prefix("local-assistant-chat-")?;
    canonical_uuid(seed).then_some(seed)
}
pub(crate) fn task_ids(task: &str) -> Option<(&str, &str)> {
    let suffix = task.strip_prefix("local-assistant-task-followup-")?;
    if suffix.len() != 73 {
        return None;
    }
    let (seed, rest) = suffix.split_at_checked(36)?;
    let turn = rest.strip_prefix('-')?;
    (canonical_uuid(seed) && canonical_uuid(turn)).then_some((seed, turn))
}
pub(crate) fn message_for(task: &str) -> Option<String> {
    let (seed, turn) = task_ids(task)?;
    Some(format!("local-assistant-message-followup-{seed}-{turn}"))
}
pub(crate) fn matches_chat(task: &str, chat: &str) -> bool {
    task_ids(task).is_some_and(|(seed, _)| chat_seed(chat) == Some(seed))
}
pub(crate) fn schema(db: &Connection) -> rusqlite::Result<()> {
    db.execute_batch("CREATE TABLE IF NOT EXISTS local_assistant_followup_requests (
      connection_id TEXT NOT NULL, operation_id TEXT NOT NULL, grant_revision INTEGER NOT NULL,
      project_id TEXT NOT NULL, identity_digest TEXT NOT NULL, project_version INTEGER NOT NULL,
      origin_task_id TEXT NOT NULL, chat_id TEXT NOT NULL, task_id TEXT NOT NULL UNIQUE,
      message_id TEXT NOT NULL UNIQUE, goal_digest TEXT NOT NULL, route TEXT NOT NULL,
      model TEXT NOT NULL, route_identity TEXT NOT NULL,
      PRIMARY KEY(connection_id,operation_id));
      CREATE INDEX IF NOT EXISTS idx_local_assistant_followup_chat ON local_assistant_followup_requests(chat_id,task_id);")
}

/// A selected seed has a distinct durable origin namespace. Only the exact
/// previously admitted read-only selection may become a follow-up authority.
pub(crate) fn selected_origin_pin(
    db: &Connection,
    authority: &Authority,
    chat: &str,
    project: &str,
    digest: &str,
    version: i64,
    workspace_id: &str,
) -> Option<crate::local_assistant_selected_seed::Pin> {
    use crate::local_assistant_selected_seed as selected;
    if !selected::matches_chat(&authority.origin_task_id, chat)
        || !crate::IpcBridge::selected_seed_active_grant(
            db,
            &authority.connection_id,
            authority.grant_revision,
            selected::PermissionSelection::ReadOnly,
        )
        || crate::local_assistant_chat_lifecycle::admission_fenced(
            db,
            Some(chat),
            &authority.origin_task_id,
        )
        .unwrap_or(true)
    {
        return None;
    }
    let initial_message = selected::message_for(&authority.origin_task_id)?;
    let (goal_digest, raw_pin): (String, String) = db
        .query_row(
            "SELECT goal_digest,selected_pin_json FROM local_assistant_chat_requests
         WHERE connection_id=?1 AND grant_revision=?2 AND project_id=?3 AND identity_digest=?4
         AND project_version=?5 AND chat_id=?6 AND task_id=?7 AND message_id=?8
         AND state='admitted' AND selected_pin_json IS NOT NULL",
            params![
                authority.connection_id,
                authority.grant_revision,
                project,
                digest,
                version,
                chat,
                authority.origin_task_id,
                initial_message
            ],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .ok()?;
    let pin = selected::Pin::decode(&raw_pin).ok()?;
    if pin.settings.permission_mode != selected::PermissionSelection::ReadOnly
        || pin.owner_write_policy.is_some()
        || !pin.matches_goal(&goal_digest)
        || !evohime_local_storage::domains::audit::is_bound_message_dispatched(
            db,
            &authority.origin_task_id,
            chat,
            &initial_message,
            workspace_id,
        )
        .unwrap_or(false)
        || !db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM conversation_log_client_messages
              WHERE conversation_id=?1 AND client_message_id=?2 AND task_id=?3
                AND content_hash=?4 AND dispatch_state='dispatched')",
                params![chat, initial_message, authority.origin_task_id, goal_digest],
                |row| row.get::<_, bool>(0),
            )
            .unwrap_or(false)
    {
        return None;
    }
    Some(pin)
}

fn selected_route_matches(
    pin: &crate::local_assistant_selected_seed::Pin,
    authority: &Authority,
) -> bool {
    pin.route == authority.route
        && pin.settings.model == authority.model
        && pin.route_identity == authority.route_identity
}

/// Origin must still be exactly owned and every accepted turn must be an admitted
/// member of this one lineage (a single local/manual turn permanently retires it).
pub(crate) fn lineage(
    db: &Connection,
    authority: &Authority,
    chat: &str,
    project: &str,
    digest: &str,
    version: i64,
    workspace_id: &str,
) -> bool {
    let Some(seed) = chat_seed(chat) else {
        return false;
    };
    if crate::local_assistant_selected_seed::matches_chat(&authority.origin_task_id, chat) {
        let Some(pin) =
            selected_origin_pin(db, authority, chat, project, digest, version, workspace_id)
        else {
            return false;
        };
        let Some(initial_message) =
            crate::local_assistant_selected_seed::message_for(&authority.origin_task_id)
        else {
            return false;
        };
        return selected_route_matches(&pin, authority)
            && lineage_membership(
                db,
                authority,
                chat,
                project,
                digest,
                version,
                &initial_message,
            );
    }
    // A selected seed can never be treated as a legacy origin.
    if crate::local_assistant_selected_seed::selected_origin(db, chat).unwrap_or(true) {
        return false;
    }
    let origin = format!("local-assistant-task-{seed}");
    let initial_message = format!("local-assistant-message-{seed}");
    if authority.origin_task_id != origin
        || !crate::IpcBridge::signed_followup_active_grant(
            db,
            &authority.connection_id,
            authority.grant_revision,
        )
    {
        return false;
    }
    let origin_ok=db.query_row("SELECT EXISTS(SELECT 1 FROM local_assistant_chat_requests WHERE connection_id=?1 AND grant_revision=?2 AND project_id=?3 AND identity_digest=?4 AND project_version=?5 AND chat_id=?6 AND task_id=?7 AND message_id=?8 AND state='admitted')",params![authority.connection_id,authority.grant_revision,project,digest,version,chat,origin,initial_message],|r|r.get::<_,bool>(0)).unwrap_or(false);
    if !origin_ok
        || !evohime_local_storage::domains::audit::is_bound_message_dispatched(
            db,
            &origin,
            chat,
            &initial_message,
            workspace_id,
        )
        .unwrap_or(false)
    {
        return false;
    }
    lineage_membership(
        db,
        authority,
        chat,
        project,
        digest,
        version,
        &initial_message,
    )
}
fn lineage_membership(
    db: &Connection,
    authority: &Authority,
    chat: &str,
    project: &str,
    digest: &str,
    version: i64,
    initial_message: &str,
) -> bool {
    // The following anti-join also rejects unknown/foreign/malformed history.
    db.query_row("SELECT NOT EXISTS(SELECT 1 FROM conversation_log_task_bindings b
      WHERE b.conversation_id=?1 AND NOT (b.task_id=?2 AND b.client_message_id=?3) AND NOT EXISTS(
      SELECT 1 FROM local_assistant_followup_requests f JOIN ordinary_chat_turn_queue q ON q.task_id=f.task_id
      WHERE f.chat_id=?1 AND f.task_id=b.task_id AND f.message_id=b.client_message_id
      AND f.connection_id=?4 AND f.grant_revision=?5 AND f.project_id=?6 AND f.identity_digest=?7 AND f.project_version=?8
      AND f.origin_task_id=?2 AND q.conversation_id=?1 AND q.client_message_id=b.client_message_id AND q.state IN ('dispatched','settled')
      AND (?9=0 OR (f.route=?10 AND f.model=?11 AND f.route_identity=?12))))",params![chat,authority.origin_task_id,initial_message,authority.connection_id,authority.grant_revision,project,digest,version,
        crate::local_assistant_selected_seed::seed(&authority.origin_task_id).is_some(),authority.route,authority.model,authority.route_identity],|r|r.get::<_,bool>(0)).unwrap_or(false)
}

pub(crate) fn row_matches(
    db: &Connection,
    authority: &Authority,
    turn: &crate::ordinary_chat_turn_queue::Turn,
) -> bool {
    db.query_row("SELECT EXISTS(SELECT 1 FROM local_assistant_followup_requests WHERE connection_id=?1 AND operation_id=?2 AND grant_revision=?3 AND origin_task_id=?4 AND route=?5 AND model=?6 AND route_identity=?7 AND chat_id=?8 AND task_id=?9 AND message_id=?10 AND project_id=?11 AND identity_digest=?12 AND project_version=?13 AND goal_digest=?14)",params![authority.connection_id,authority.operation_id,authority.grant_revision,authority.origin_task_id,authority.route,authority.model,authority.route_identity,turn.conversation_id,turn.task_id,turn.client_message_id,turn.project_id,turn.identity_digest,turn.project_version,crate::sha256_hex(turn.prompt.as_bytes())],|r|r.get::<_,bool>(0)).unwrap_or(false)
}

// A signed turn needs the installed authenticated Shell worker, not merely
// a Core capability. A bounded recent owner poll is a liveness witness.
fn owner_heartbeat() -> &'static Mutex<Option<std::time::Instant>> {
    static LAST: OnceLock<Mutex<Option<std::time::Instant>>> = OnceLock::new();
    LAST.get_or_init(|| Mutex::new(None))
}
pub(crate) fn owner_seen() {
    if let Ok(mut last) = owner_heartbeat().lock() {
        *last = Some(std::time::Instant::now())
    }
}
pub(crate) fn owner_ready() -> bool {
    owner_heartbeat()
        .lock()
        .ok()
        .and_then(|last| {
            last.as_ref()
                .map(|time| time.elapsed() <= std::time::Duration::from_secs(30))
        })
        .unwrap_or(false)
}

// A separately negotiated owner queue generation can reserve selected
// origins. Older Shells are not given those leases.
fn selected_owner_heartbeats() -> &'static Mutex<HashMap<String, std::time::Instant>> {
    static LAST: OnceLock<Mutex<HashMap<String, std::time::Instant>>> = OnceLock::new();
    LAST.get_or_init(|| Mutex::new(HashMap::new()))
}
pub(crate) fn selected_owner_seen(core: &str) {
    if let Ok(mut last) = selected_owner_heartbeats().lock() {
        last.retain(|_, time| time.elapsed() <= std::time::Duration::from_secs(30));
        if last.len() < 32 || last.contains_key(core) {
            last.insert(core.to_owned(), std::time::Instant::now());
        }
    }
}
pub(crate) fn selected_owner_ready(core: &str) -> bool {
    selected_owner_heartbeats().lock().ok().is_some_and(|last| {
        last.get(core)
            .is_some_and(|time| time.elapsed() <= std::time::Duration::from_secs(30))
    })
}

/// In-memory route generation binding. No persistent credential or gateway
/// object is written. Restart loses the witness and must never auto-resume.
pub(crate) type Liveness = std::sync::Arc<
    dyn Fn() -> std::pin::Pin<Box<dyn std::future::Future<Output = bool> + Send + 'static>>
        + Send
        + Sync,
>;
#[derive(Clone)]
pub(crate) struct GatewayWitness {
    pub gateway: Arc<ModelGateway>,
    pub guard: Liveness,
    generation: uuid::Uuid,
}
fn gateway_witnesses() -> &'static Mutex<HashMap<String, GatewayWitness>> {
    static WITNESSES: OnceLock<Mutex<HashMap<String, GatewayWitness>>> = OnceLock::new();
    WITNESSES.get_or_init(|| Mutex::new(HashMap::new()))
}
pub(crate) fn bind_gateway(task: &str, gateway: Arc<ModelGateway>, guard: Liveness) -> bool {
    let Ok(mut map) = gateway_witnesses().lock() else {
        return false;
    };
    if map.len() >= 128 || map.contains_key(task) {
        return false;
    }
    map.insert(
        task.into(),
        GatewayWitness {
            gateway,
            guard,
            generation: uuid::Uuid::new_v4(),
        },
    );
    true
}
pub(crate) fn ensure_gateway(task: &str, gateway: Arc<ModelGateway>, guard: Liveness) -> bool {
    let Ok(mut map) = gateway_witnesses().lock() else {
        return false;
    };
    if let Some(old) = map.get(task) {
        return Arc::ptr_eq(&old.gateway, &gateway);
    }
    if map.len() >= 128 {
        return false;
    }
    map.insert(
        task.into(),
        GatewayWitness {
            gateway,
            guard,
            generation: uuid::Uuid::new_v4(),
        },
    );
    true
}
/// Owns only the identity of a pending selected seed witness, not its gateway
/// or credentials. Every abort/early terminal drops this guard; a newer
/// witness with the same task key cannot be erased by a stale cleanup.
pub(crate) struct SelectedWitnessCleanup {
    task: String,
    generation: uuid::Uuid,
}
impl SelectedWitnessCleanup {
    pub(crate) fn for_task(task: &str) -> Option<Self> {
        crate::local_assistant_selected_seed::seed(task)?;
        let map = gateway_witnesses().lock().ok()?;
        let generation = map.get(task)?.generation;
        Some(Self {
            task: task.to_owned(),
            generation,
        })
    }
}
impl Drop for SelectedWitnessCleanup {
    fn drop(&mut self) {
        if let Ok(mut map) = gateway_witnesses().lock() {
            if map
                .get(&self.task)
                .is_some_and(|entry| entry.generation == self.generation)
            {
                map.remove(&self.task);
            }
        }
    }
}

pub(crate) fn gateway_unchanged(task: &str, current: &Arc<ModelGateway>) -> bool {
    gateway_witnesses()
        .lock()
        .ok()
        .and_then(|map| map.get(task).map(|p| Arc::ptr_eq(&p.gateway, current)))
        .unwrap_or(false)
}
pub(crate) fn gateway_guard(task: &str) -> Option<Liveness> {
    Some(gateway_witnesses().lock().ok()?.get(task)?.guard.clone())
}
pub(crate) fn forget_gateway(task: &str) {
    if let Ok(mut map) = gateway_witnesses().lock() {
        map.remove(task);
    }
}
pub(crate) fn take_gateway(task: &str) -> Option<GatewayWitness> {
    gateway_witnesses().lock().ok()?.remove(task)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn selected_witness_cleanup_releases_gateway_and_only_its_exact_generation() {
        let task = format!("local-assistant-task-selected-{}", uuid::Uuid::new_v4());
        let gateway = Arc::new(evohime_model_gateway::mock_gateway(vec![]));
        let weak = Arc::downgrade(&gateway);
        let never: Liveness = Arc::new(|| Box::pin(async { false }));
        assert!(bind_gateway(&task, gateway, never.clone()));
        let cleanup = SelectedWitnessCleanup::for_task(&task).unwrap();
        drop(cleanup);
        assert!(gateway_guard(&task).is_none());
        assert!(weak.upgrade().is_none());

        // An early terminal releases a slot. The exact same key can be
        // rebound in this synthetic test; stale cleanup cannot erase it.
        assert!(bind_gateway(
            &task,
            Arc::new(evohime_model_gateway::mock_gateway(vec![])),
            never.clone()
        ));
        let stale = SelectedWitnessCleanup::for_task(&task).unwrap();
        drop(take_gateway(&task).unwrap());
        assert!(bind_gateway(
            &task,
            Arc::new(evohime_model_gateway::mock_gateway(vec![])),
            never
        ));
        let current = SelectedWitnessCleanup::for_task(&task).unwrap();
        drop(stale);
        assert!(gateway_guard(&task).is_some());
        drop(current);
        assert!(gateway_guard(&task).is_none());
    }

    #[test]
    fn exact_ids_bind_chat_and_turn_separately() {
        let seed = "11111111-1111-4111-8111-111111111111";
        let turn = "22222222-2222-4222-8222-222222222222";
        let task = format!("local-assistant-task-followup-{seed}-{turn}");
        let chat = format!("local-assistant-chat-{seed}");
        assert!(matches_chat(&task, &chat));
        assert_eq!(
            message_for(&task),
            Some(format!("local-assistant-message-followup-{seed}-{turn}"))
        );
        assert!(!matches_chat(
            &task,
            &format!("local-assistant-chat-{turn}")
        ));
        assert!(task_ids(&format!("{task}-extra")).is_none());
        assert!(task_ids("local-assistant-task-followup-😀").is_none());
    }
}

#[cfg(test)]
mod lineage_tests {
    use super::*;
    #[test]
    fn selected_membership_requires_the_same_durable_route_for_every_successor() {
        let db = Connection::open_in_memory().unwrap();
        schema(&db).unwrap();
        crate::ordinary_chat_turn_queue::schema(&db).unwrap();
        db.execute_batch("CREATE TABLE conversation_log_task_bindings(task_id TEXT PRIMARY KEY,conversation_id TEXT,client_message_id TEXT)").unwrap();
        let authority = Authority {
            connection_id: "grant".into(),
            operation_id: "op".into(),
            grant_revision: 3,
            origin_task_id: "local-assistant-task-selected-11111111-1111-4111-8111-111111111111"
                .into(),
            route: "additional-rout".into(),
            model: "fixture/other-model".into(),
            route_identity: "digest".into(),
        };
        db.execute(
            "INSERT INTO conversation_log_task_bindings VALUES(?1,'chat','initial')",
            [&authority.origin_task_id],
        )
        .unwrap();
        db.execute("INSERT INTO local_assistant_followup_requests VALUES('grant','op',3,'project','identity',4,?1,'chat','next','next-message','hash','additional-rout','fixture/other-model','digest')",[&authority.origin_task_id]).unwrap();
        db.execute("INSERT INTO ordinary_chat_turn_queue(conversation_id,task_id,client_message_id,intent_json,intent_digest,generation,state) VALUES('chat','next','next-message',X'','hash','generation','dispatched')",[]).unwrap();
        db.execute(
            "INSERT INTO conversation_log_task_bindings VALUES('next','chat','next-message')",
            [],
        )
        .unwrap();
        let allowed =
            || lineage_membership(&db, &authority, "chat", "project", "identity", 4, "initial");
        assert!(allowed());
        db.execute(
            "UPDATE local_assistant_followup_requests SET route='default' WHERE task_id='next'",
            [],
        )
        .unwrap();
        assert!(!allowed());
        db.execute("UPDATE local_assistant_followup_requests SET route='additional-rout',model='qwen/qwen4-35b' WHERE task_id='next'",[]).unwrap();
        assert!(!allowed());
        db.execute("UPDATE local_assistant_followup_requests SET model='fixture/other-model',route_identity='different' WHERE task_id='next'",[]).unwrap();
        assert!(!allowed());
    }
    #[test]
    fn membership_retires_on_foreign_turn_but_preserves_signed_successors() {
        let db = Connection::open_in_memory().unwrap();
        schema(&db).unwrap();
        crate::ordinary_chat_turn_queue::schema(&db).unwrap();
        db.execute_batch("CREATE TABLE conversation_log_task_bindings(task_id TEXT PRIMARY KEY,conversation_id TEXT,client_message_id TEXT)").unwrap();
        let authority = Authority {
            connection_id: "grant".into(),
            operation_id: "op".into(),
            grant_revision: 3,
            origin_task_id: "origin".into(),
            route: "rout".into(),
            model: "qwen/qwen4-35b".into(),
            route_identity: "digest".into(),
        };
        db.execute(
            "INSERT INTO conversation_log_task_bindings VALUES('origin','chat','initial')",
            [],
        )
        .unwrap();
        let allowed =
            || lineage_membership(&db, &authority, "chat", "project", "identity", 4, "initial");
        assert!(allowed());
        db.execute("INSERT INTO local_assistant_followup_requests VALUES('grant','op',3,'project','identity',4,'origin','chat','next','next-message','hash','rout','qwen/qwen4-35b','digest')",[]).unwrap();
        db.execute("INSERT INTO ordinary_chat_turn_queue(conversation_id,task_id,client_message_id,intent_json,intent_digest,generation,state) VALUES('chat','next','next-message',X'','hash','generation','queued')",[]).unwrap();
        // A pending signed intent is not an accepted conversation message.
        assert!(allowed());
        db.execute(
            "INSERT INTO conversation_log_task_bindings VALUES('next','chat','next-message')",
            [],
        )
        .unwrap();
        assert!(!allowed()); // forged premature history must not authorize more turns
        db.execute(
            "UPDATE ordinary_chat_turn_queue SET state='dispatched' WHERE task_id='next'",
            [],
        )
        .unwrap();
        assert!(allowed());
        db.execute(
            "UPDATE local_assistant_followup_requests SET grant_revision=2 WHERE task_id='next'",
            [],
        )
        .unwrap();
        assert!(!allowed());
        db.execute(
            "UPDATE local_assistant_followup_requests SET grant_revision=3 WHERE task_id='next'",
            [],
        )
        .unwrap();
        assert!(allowed());
        db.execute(
            "INSERT INTO conversation_log_task_bindings VALUES('owner-local','chat','new-message')",
            [],
        )
        .unwrap();
        assert!(!allowed());
    }
}
