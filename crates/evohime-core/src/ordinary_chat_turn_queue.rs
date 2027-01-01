//! Durable local-owner FIFO for ordinary project conversations. Queue acceptance
//! is intentionally separate from conversation acceptance: the previous
//! assistant answer must be in history before the next user turn is accepted.
use evohime_local_storage::{domains::audit, LocalDatabase};
use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

const MAX_PENDING_CHAT: i64 = 16;
const MAX_PENDING_TOTAL: i64 = 128;
const MAX_INTENT_BYTES: usize = 512 * 1024;

// Native authority is a separate owner lane. Only Core preflight and the
// verified owner commit can stage a scope. Generic StartTask cannot do so.
// The dispatch receipt is consumed in the FIFO transaction, before launch.
// V2 is reachable only through the verified owner admission operations below.
// It never grants authority to generic StartTask or the V1 protocol.
pub(crate) fn native_owner_v2_available() -> bool {
    cfg!(windows)
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct NativeScope {
    pub(crate) schema_version: u32,
    pub(crate) task_id: String,
    pub(crate) chat_id: String,
    pub(crate) chat_revision: String,
    pub(crate) chat_sequence: i64,
    pub(crate) cli_version: String,
    pub(crate) client_message_id: String,
    pub(crate) project_id: String,
    pub(crate) project_version: i64,
    pub(crate) identity_digest: String,
    pub(crate) prompt_digest: String,
    pub(crate) intent_digest: String,
    pub(crate) executable_path: String,
    pub(crate) executable_sha256: String,
    pub(crate) executable_volume: u32,
    pub(crate) executable_index: String,
    pub(crate) canonical_cwd: String,
    pub(crate) cwd_volume: u32,
    pub(crate) cwd_index: String,
    pub(crate) flat_model: String,
    pub(crate) base_model: String,
    pub(crate) thought_level: Option<String>,
    pub(crate) selected_effort: Option<String>,
    pub(crate) mapping_digest: String,
    pub(crate) native_mode: String,
    pub(crate) authority: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) authority_context_kind: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) authority_context_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) authority_context_revision: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) authority_context_digest: Option<String>,
}

/// Core-owned scope for a native ordinary-chat turn.
///
/// Project turns bind to the registered project record. Project-free turns
/// bind to a stable Core-owned private directory for one chat, without adding
/// that directory to the registered-project catalogue.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum AuthorityContext {
    #[default]
    RegisteredProject,
    PrivateOrdinaryChat {
        chat_id: String,
        revision: i64,
        context_digest: String,
    },
}

const PRIVATE_CHAT_CONTEXT_TTL_MS: i64 = 180 * 24 * 60 * 60 * 1000;

fn private_chat_context_path_under(base: &Path, chat_id: &str) -> Option<PathBuf> {
    if !ordinary_chat_id(chat_id) || !base.is_absolute() {
        return None;
    }
    Some(base.join("ordinary-chat-contexts").join(chat_id))
}

fn registered_authority(context: &AuthorityContext) -> bool {
    matches!(context, AuthorityContext::RegisteredProject)
}

// Windows canonicalize returns a verbatim disk path while Electron uses the
// ordinary spelling. This comparison is only used with derived paths; actual
// directory identity and reparse checks are performed separately.
fn private_path_spelling(path: &Path) -> Option<String> {
    let text = path.to_str()?;
    #[cfg(windows)]
    {
        let plain = text.strip_prefix(r"\\?\").unwrap_or(text);
        Some(plain.replace('/', "\\").to_lowercase())
    }
    #[cfg(not(windows))]
    {
        Some(text.to_owned())
    }
}

fn private_chat_path_matches(base: &Path, chat_id: &str, path: &Path) -> bool {
    private_chat_context_path_under(base, chat_id)
        .and_then(|expected| private_path_spelling(&expected))
        .is_some_and(|expected| Some(expected) == private_path_spelling(path))
}

#[cfg(not(windows))]
fn plain_private_directory(path: &Path) -> bool {
    path.ancestors().all(|part| {
        std::fs::symlink_metadata(part).is_ok_and(|m| m.is_dir() && !m.file_type().is_symlink())
    })
}

// The data directory must already exist. Never create through an unverified
// parent. Windows handles deny rename/delete and reject reparse points.
fn private_chat_directory(base: &Path, chat_id: &str, create: bool) -> Option<(PathBuf, String)> {
    let root = private_chat_context_path_under(base, chat_id)?;
    let parent = root.parent()?;
    #[cfg(windows)]
    let _base_guards = crate::antigravity_acp_probe::pin_private_directory(base)?;
    #[cfg(not(windows))]
    if !plain_private_directory(base) {
        return None;
    }
    let canonical_base = base.canonicalize().ok()?;
    // A trusted Windows data path can use an ordinary alias (case or 8.3
    // spelling). All original names are pinned and reparse points rejected
    // above; compare the pinned directory object, not textual spelling.
    #[cfg(windows)]
    if crate::hive_project_specialists::native_directory_identity(base).ok()?
        != crate::hive_project_specialists::native_directory_identity(&canonical_base).ok()?
    {
        return None;
    }
    #[cfg(not(windows))]
    if private_path_spelling(base)? != private_path_spelling(&canonical_base)? {
        return None;
    }
    if create {
        match std::fs::create_dir(parent) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(_) => return None,
        }
    }
    #[cfg(windows)]
    let _parent_guards = crate::antigravity_acp_probe::pin_private_directory(parent)?;
    #[cfg(not(windows))]
    if !plain_private_directory(parent) {
        return None;
    }
    if private_path_spelling(&parent.canonicalize().ok()?)?
        != private_path_spelling(&canonical_base.join("ordinary-chat-contexts"))?
    {
        return None;
    }
    if create {
        match std::fs::create_dir(&root) {
            Ok(()) => {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).ok()?;
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(_) => return None,
        }
    }
    #[cfg(windows)]
    let _root_guards = crate::antigravity_acp_probe::pin_private_directory(&root)?;
    #[cfg(not(windows))]
    if !plain_private_directory(&root) {
        return None;
    }
    let canonical = root.canonicalize().ok()?;
    if private_path_spelling(&canonical)?
        != private_path_spelling(&canonical_base.join("ordinary-chat-contexts").join(chat_id))?
    {
        return None;
    }
    let identity = crate::hive_project_specialists::native_directory_identity(&root).ok()?;
    if root.canonicalize().ok()? != canonical
        || crate::hive_project_specialists::native_directory_identity(&root).ok()? != identity
    {
        return None;
    }
    let digest = crate::sha256_hex(
        format!(
            "private-ordinary-chat\0{chat_id}\0{}\0{identity}\0v1",
            private_path_spelling(&canonical)?
        )
        .as_bytes(),
    );
    Some((canonical, digest))
}

fn ensure_private_chat_context(
    db: &Connection,
    chat_id: &str,
) -> Result<AuthorityContext, &'static str> {
    ensure_private_chat_context_under(db, &crate::get_data_directory(), chat_id, current_time())
}

fn ensure_private_chat_context_under(
    db: &Connection,
    base: &Path,
    chat_id: &str,
    now: i64,
) -> Result<AuthorityContext, &'static str> {
    let (canonical, digest) =
        private_chat_directory(base, chat_id, true).ok_or("workspace_unavailable")?;
    let canonical_text = canonical.to_str().ok_or("workspace_unavailable")?;
    let rows = table_exists(db, "ordinary_native_chat_contexts")?;
    if !rows {
        err(db.execute_batch(
            "CREATE TABLE IF NOT EXISTS ordinary_native_chat_contexts (
                chat_id TEXT PRIMARY KEY NOT NULL,
                root_path TEXT NOT NULL,
                revision INTEGER NOT NULL,
                context_digest TEXT NOT NULL,
                created_at INTEGER NOT NULL,
                expires_at INTEGER NOT NULL,
                state TEXT NOT NULL CHECK(state IN ('active','reconciliation_required'))
            );",
        ))?;
    }
    let existing: Option<(String, i64, String, String, i64)> = err(db
        .query_row(
            "SELECT root_path,revision,context_digest,state,expires_at FROM ordinary_native_chat_contexts WHERE chat_id=?1",
            [chat_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?)),
        )
        .optional())?;
    let (revision, prior_digest) = match existing {
        Some((path, revision, prior_digest, state, expires_at))
            if path == canonical_text && state == "active" && revision > 0 && expires_at > now =>
        {
            (revision, prior_digest)
        }
        Some(_) => return Err("workspace_unavailable"),
        None => {
            err(db.execute(
                "INSERT INTO ordinary_native_chat_contexts(chat_id,root_path,revision,context_digest,created_at,expires_at,state)
                 VALUES(?1,?2,1,?3,?4,?5,'active')",
                rusqlite::params![chat_id, canonical_text, digest, now, now.saturating_add(PRIVATE_CHAT_CONTEXT_TTL_MS)],
            ))?;
            (1, digest.clone())
        }
    };
    if prior_digest != digest {
        return Err("workspace_unavailable");
    }
    err(db.execute(
        "UPDATE ordinary_native_chat_contexts SET expires_at=?2 WHERE chat_id=?1 AND state='active'",
        rusqlite::params![chat_id, now.saturating_add(PRIVATE_CHAT_CONTEXT_TTL_MS)],
    ))?;
    Ok(AuthorityContext::PrivateOrdinaryChat {
        chat_id: chat_id.to_owned(),
        revision,
        context_digest: digest,
    })
}

fn table_exists(db: &Connection, name: &str) -> Result<bool, &'static str> {
    err(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1)",
        [name],
        |row| row.get(0),
    ))
}
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct NativeConsent {
    scope_digest: String,
    confirmation_id: String,
}
#[derive(Debug)]
struct NativeDispatchTicket {
    scope: NativeScope,
    confirmation_id: String,
}

/// Private launch witness: only this FIFO module can construct it after the
/// durable consent, accepted message and launch_unknown transaction commits.
#[cfg(windows)]
pub(crate) struct NativeCommittedTurn {
    turn: Turn,
    ticket: NativeDispatchTicket,
    scope_digest: String,
    owner_session: String,
    lease: String,
    deadline: std::time::Instant,
}
#[cfg(windows)]
impl NativeCommittedTurn {
    pub(crate) fn scope(&self) -> &NativeScope {
        &self.ticket.scope
    }
    pub(crate) fn confirmation_id(&self) -> &str {
        &self.ticket.confirmation_id
    }
    pub(crate) fn scope_digest(&self) -> &str {
        &self.scope_digest
    }
    pub(crate) fn prompt(&self) -> &str {
        &self.turn.prompt
    }
    pub(crate) fn deadline(&self) -> std::time::Instant {
        self.deadline
    }
}
fn native_route(turn: &Turn) -> bool {
    turn.preferred_route_hint.as_deref().is_some_and(|route| {
        ["antigravity", "antigravity_native", "antigravity-native"]
            .iter()
            .any(|value| route.trim().eq_ignore_ascii_case(value))
    })
}
fn native_scope_schema(db: &Connection) -> Result<(), &'static str> {
    err(db.execute_batch("CREATE TABLE IF NOT EXISTS ordinary_native_scope (
        task_id TEXT PRIMARY KEY NOT NULL,
        scope_json BLOB NOT NULL,
        scope_digest TEXT NOT NULL UNIQUE,
        intent_digest TEXT NOT NULL,
        state TEXT NOT NULL CHECK(state IN ('prepared','consumed')),
        owner_session TEXT,
        lease TEXT,
        confirmation_id TEXT UNIQUE,
        consumed_at INTEGER
    );
    CREATE TABLE IF NOT EXISTS ordinary_native_effect (
       task_id TEXT PRIMARY KEY NOT NULL, scope_digest TEXT NOT NULL, confirmation_id TEXT NOT NULL UNIQUE,
       owner_session TEXT NOT NULL, lease TEXT NOT NULL, generation TEXT NOT NULL,
       state TEXT NOT NULL CHECK(state IN ('launch_unknown','prompt_unknown','terminal','unknown')),
       process_generation TEXT, acp_session TEXT, rpc_id INTEGER, terminal_code TEXT
    );"))
}

/// V2 preparation is private to the authenticated owner Shell. It does not
/// enqueue or authorize a process. The commit consumes this exact snapshot.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct NativePrepareV2 {
    peer_token: String,
    pub(crate) chat_id: String,
    pub(crate) chat_revision: String,
    pub(crate) task_id: String,
    pub(crate) client_message_id: String,
    pub(crate) workspace_path: String,
    pub(crate) project_id: String,
    pub(crate) project_version: i64,
    pub(crate) identity_digest: String,
    #[serde(default)]
    pub(crate) private_chat_context_id: Option<String>,
    pub(crate) prompt: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct NativeCommitV2 {
    prepare_id: String,
    scope_digest: String,
    confirmation_id: String,
    chat_revision: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct NativeCancelV2 {
    prepare_id: String,
    scope_digest: String,
}

const NATIVE_V2_TTL_MS: i64 = 120_000;

fn native_v2_schema(db: &Connection) -> Result<(), &'static str> {
    native_scope_schema(db)?;
    err(db.execute_batch(
        "CREATE TABLE IF NOT EXISTS ordinary_native_admission_v2 (
      prepare_id TEXT PRIMARY KEY NOT NULL, task_id TEXT NOT NULL UNIQUE,
      owner_session TEXT NOT NULL, generation TEXT NOT NULL, expires_at INTEGER NOT NULL,
      turn_json BLOB NOT NULL, scope_json BLOB NOT NULL, scope_digest TEXT NOT NULL,
      state TEXT NOT NULL CHECK(state IN ('prepared','consumed','cancelled')),
      confirmation_id TEXT UNIQUE
    );
    CREATE TABLE IF NOT EXISTS ordinary_native_peer_v2 (
      owner_session TEXT PRIMARY KEY NOT NULL, generation TEXT NOT NULL,
      peer_token TEXT NOT NULL UNIQUE, expires_at INTEGER NOT NULL
    );",
    ))
}

fn native_chat_head_matches(
    db: &Connection,
    turn: &Turn,
    scope: &NativeScope,
    queued: bool,
) -> Result<bool, &'static str> {
    let workspace = crate::task_memory::project_scope_id(&turn.workspace_path);
    let head = audit::conversation_head(db, &turn.conversation_id).map_err(|_| "storage_failed")?;
    let expected = scope
        .chat_sequence
        .checked_add(if queued { 1 } else { 0 })
        .ok_or("storage_failed")?;
    if head
        .as_ref()
        .is_none_or(|(id, sequence)| id != &workspace || *sequence != expected)
    {
        return Ok(false);
    }
    if queued {
        return err(db.query_row(
            "SELECT EXISTS(SELECT 1 FROM conversation_log_events WHERE conversation_id=?1
              AND sequence=?2 AND kind='task_queued' AND task_id=?3)",
            params![turn.conversation_id, expected, turn.task_id],
            |r| r.get(0),
        ));
    }
    Ok(true)
}

fn native_v2_current(
    db: &Connection,
    task: &str,
    session: &str,
    confirmation: Option<&str>,
    digest: &str,
) -> Result<bool, &'static str> {
    err(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM ordinary_native_admission_v2
         WHERE task_id=?1 AND owner_session=?2 AND generation=?3 AND state='consumed'
         AND expires_at>?4 AND (?5 IS NULL OR confirmation_id=?5)
         AND (?6='' OR scope_digest=?6))",
        params![
            task,
            session,
            generation(),
            current_time(),
            confirmation,
            digest
        ],
        |r| r.get(0),
    ))
}

/// Negotiate only with the live verified Main connection. Tokens are scoped to
/// this Core generation and cannot be used by another client or as consent.
pub(crate) async fn native_hello_v2(
    journal: &crate::EventJournal,
    session: &str,
) -> Result<serde_json::Value, &'static str> {
    if !native_owner_v2_available() || !journal.owner_shell_is_live(session) {
        return Err("permission_denied");
    }
    let db = journal.database().lock().await;
    native_v2_schema(db.connection())?;
    let tx = err(Transaction::new_unchecked(
        db.connection(),
        TransactionBehavior::Immediate,
    ))?;
    let now = current_time();
    let existing: Option<(String, i64)> = err(tx
        .query_row(
            "SELECT peer_token,expires_at FROM ordinary_native_peer_v2
         WHERE owner_session=?1 AND generation=?2 AND expires_at>?3",
            params![session, generation(), now],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional())?;
    let (token, expires) = match existing {
        Some(peer) => peer,
        None => {
            let token = uuid::Uuid::new_v4().to_string();
            let expires = now.saturating_add(300_000);
            err(tx.execute(
              "INSERT INTO ordinary_native_peer_v2(owner_session,generation,peer_token,expires_at)
               VALUES(?1,?2,?3,?4) ON CONFLICT(owner_session) DO UPDATE SET
               generation=excluded.generation,peer_token=excluded.peer_token,expires_at=excluded.expires_at",
              params![session,generation(),token,expires]
            ))?;
            (token, expires)
        }
    };
    if !journal.owner_shell_is_live(session) {
        return Err("permission_denied");
    }
    err(tx.commit())?;
    Ok(serde_json::json!({"schema_version":2,"peer_token":token,"expires_at_ms":expires}))
}

fn native_peer_expiry(db: &Connection, session: &str, token: &str) -> Result<i64, &'static str> {
    if !ordinary_chat_id(token) {
        return Err("permission_denied");
    }
    err(db
        .query_row(
            "SELECT expires_at FROM ordinary_native_peer_v2 WHERE owner_session=?1
       AND generation=?2 AND peer_token=?3 AND expires_at>?4",
            params![session, generation(), token, current_time()],
            |r| r.get(0),
        )
        .optional())?
    .ok_or("permission_denied")
}

pub(crate) async fn native_prepare_v2(
    journal: &crate::EventJournal,
    session: &str,
    input: NativePrepareV2,
) -> Result<serde_json::Value, &'static str> {
    if !native_owner_v2_available()
        || !journal.owner_shell_is_live(session)
        || !ordinary_chat_id(&input.chat_id)
        || !ordinary_chat_id(&input.task_id)
        || !ordinary_chat_id(&input.client_message_id)
        || input.workspace_path.is_empty()
        || input.workspace_path.len() > 4096
        || (input.private_chat_context_id.is_none() && input.project_version < 1)
        || input.prompt.is_empty()
        || input.prompt.trim() != input.prompt
        || input.prompt.len() > 8192
        || input.prompt.contains('\0')
        || input.chat_revision.len() != 64
        || !input
            .chat_revision
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        || input
            .private_chat_context_id
            .as_ref()
            .is_some_and(|context_id| {
                context_id != &input.chat_id
                    || !private_chat_path_matches(
                        &crate::get_data_directory(),
                        context_id,
                        Path::new(&input.workspace_path),
                    )
                    || !input.project_id.is_empty()
                    || input.project_version != 0
                    || !input.identity_digest.is_empty()
            })
        || input.private_chat_context_id.is_none()
            && input.project_id
                != format!(
                    "shell-project-{}",
                    crate::task_memory::project_scope_id(&input.workspace_path)
                )
    {
        return Err("invalid_request");
    }
    let (turn, peer_expires) = {
        let db = journal.database().lock().await;
        native_v2_schema(db.connection())?;
        let peer_expires = native_peer_expiry(db.connection(), session, &input.peer_token)?;
        let private_context = if let Some(context_id) = &input.private_chat_context_id {
            Some(ensure_private_chat_context(db.connection(), context_id)?)
        } else {
            None
        };
        let (project_id, project_version, identity_digest, canonical_workspace, authority_context) =
            if let Some(context) = private_context {
                let (chat_id, revision, context_digest) = match context {
                    AuthorityContext::PrivateOrdinaryChat {
                        chat_id,
                        revision,
                        context_digest,
                    } => (chat_id, revision, context_digest),
                    AuthorityContext::RegisteredProject => return Err("invalid_request"),
                };
                let (canonical, _) =
                    private_chat_directory(&crate::get_data_directory(), &chat_id, false)
                        .ok_or("workspace_unavailable")?;
                let canonical = canonical
                    .to_str()
                    .ok_or("workspace_unavailable")?
                    .to_owned();
                (
                    format!("private-ordinary-chat-{chat_id}"),
                    revision,
                    context_digest.clone(),
                    canonical,
                    AuthorityContext::PrivateOrdinaryChat {
                        chat_id,
                        revision,
                        context_digest,
                    },
                )
            } else {
                let record = db
                    .get_project(&input.project_id)
                    .map_err(|_| "storage_failed")?
                    .ok_or("project_not_available")?;
                let identity =
                    crate::typed_agent_handoff_contract::resolve_project_identity(&record)
                        .map_err(|_| "project_not_available")?;
                if record.workspace_path != input.workspace_path
                    || identity.project_version != input.project_version
                    || identity.identity_digest != input.identity_digest
                {
                    return Err("project_not_available");
                }
                (
                    input.project_id.clone(),
                    identity.project_version,
                    identity.identity_digest,
                    identity.canonical_workspace,
                    AuthorityContext::RegisteredProject,
                )
            };
        let turn = Turn {
            conversation_id: input.chat_id,
            task_id: input.task_id,
            client_message_id: input.client_message_id,
            prompt: input.prompt,
            workspace_path: input.workspace_path,
            canonical_workspace,
            project_id,
            project_version,
            identity_digest,
            authority_context,
            preferred_route_hint: Some("antigravity_native".into()),
            goal_id: None,
            workspace_selection_version: None,
            signed_authority: None,
            session_binding: Some(crate::SessionBinding {
                provider: None,
                profile_id: None,
                model: Some("gemini-4-carbon-medium".into()),
                permission_mode: Some(evohime_permissions::PermissionMode::Allow),
                isolation_mode: crate::IsolationMode::SharedWorkspace,
                reasoning_effort: evohime_model_gateway::ReasoningEffort::from_str_opt("medium"),
                pinned_workspace: None,
            }),
        };
        if !same_project(&db, &turn) {
            return Err("project_not_available");
        }
        (turn, peer_expires)
    };
    // Metadata only. The executable and directory identities are checked again
    // by the native process owner immediately before launch.
    let (flat, effort) = native_selection(&turn)?;
    let evidence = crate::antigravity_acp_probe::native_preflight(
        &turn.canonical_workspace,
        &flat,
        effort.as_deref(),
    )
    .await
    .map_err(|_| "native_preflight_unavailable")?;
    let expires = current_time()
        .saturating_add(NATIVE_V2_TTL_MS)
        .min(peer_expires);
    let db = journal.database().lock().await;
    persist_native_preparation(
        &db,
        &turn,
        evidence,
        &input.chat_revision,
        session,
        expires,
        || journal.owner_shell_is_live(session),
    )
}

// Shared by the real prepare path and storage regression tests. No process is
// launched here. Registration and preparation commit together.
fn persist_native_preparation(
    db: &LocalDatabase,
    turn: &Turn,
    evidence: crate::antigravity_acp_probe::NativePreflightEvidence,
    revision: &str,
    session: &str,
    expires: i64,
    live: impl Fn() -> bool,
) -> Result<serde_json::Value, &'static str> {
    if !live() || !same_project(db, turn) || expires <= current_time() {
        return Err("native_consent_changed");
    }
    let turn_bytes = serde_json::to_vec(turn).map_err(|_| "storage_failed")?;
    let prepare_id = uuid::Uuid::new_v4().to_string();
    native_v2_schema(db.connection())?;
    err(schema(db.connection()))?;
    let tx = err(Transaction::new_unchecked(
        db.connection(),
        TransactionBehavior::Immediate,
    ))?;
    let workspace = crate::task_memory::project_scope_id(&turn.workspace_path);
    // Register new chats with the canonical storage ownership check.
    let sequence = audit::register_conversation_in_transaction(
        &tx,
        &turn.conversation_id,
        &workspace,
        current_time(),
    )
    .map_err(|_| "native_chat_changed")?;
    let scope = native_scope_from_preflight(turn, evidence, revision, sequence)?;
    let scope_bytes = serde_json::to_vec(&scope).map_err(|_| "storage_failed")?;
    let scope_digest = crate::sha256_hex(&scope_bytes);
    // Consumed rows remain as durable replay fences across restarts.
    err(tx.execute(
        "DELETE FROM ordinary_native_admission_v2 WHERE state='prepared' AND expires_at<=?1",
        [current_time()],
    ))?;
    let count: i64 = err(tx.query_row(
        "SELECT COUNT(*) FROM ordinary_native_admission_v2 WHERE state='prepared'",
        [],
        |r| r.get(0),
    ))?;
    if count >= 32 {
        return Err("native_preflight_busy");
    }
    let inserted = err(tx.execute(
      "INSERT OR IGNORE INTO ordinary_native_admission_v2
       (prepare_id,task_id,owner_session,generation,expires_at,turn_json,scope_json,scope_digest,state)
       SELECT ?1,?2,?3,?4,?5,?6,?7,?8,'prepared'
       WHERE NOT EXISTS(SELECT 1 FROM ordinary_chat_turn_queue WHERE task_id=?2)",
      params![prepare_id,turn.task_id,session,generation(),expires,turn_bytes,scope_bytes,scope_digest]
    ))?;
    if inserted != 1 {
        return Err("native_consent_changed");
    }
    if !live() || expires <= current_time() {
        return Err("native_consent_changed");
    }
    err(tx.commit())?;
    Ok(
        serde_json::json!({"prepare_id":prepare_id,"scope":scope,"scope_digest":scope_digest,"expires_at_ms":expires}),
    )
}

pub(crate) async fn native_cancel_v2(
    journal: &crate::EventJournal,
    session: &str,
    input: NativeCancelV2,
) -> Result<serde_json::Value, &'static str> {
    if !journal.owner_shell_is_live(session) {
        return Err("permission_denied");
    }
    let db = journal.database().lock().await;
    cancel_native_preparation(&db, session, input)?;
    Ok(serde_json::json!({"state":"cancelled"}))
}

fn cancel_native_preparation(
    db: &LocalDatabase,
    session: &str,
    input: NativeCancelV2,
) -> Result<(), &'static str> {
    if !ordinary_chat_id(&input.prepare_id) || input.scope_digest.len() != 64 {
        return Err("invalid_request");
    }
    native_v2_schema(db.connection())?;
    let changed = err(db.connection().execute(
      "UPDATE ordinary_native_admission_v2 SET state='cancelled',turn_json=X''
       WHERE prepare_id=?1 AND owner_session=?2 AND generation=?3 AND scope_digest=?4 AND state='prepared'",
      params![input.prepare_id,session,generation(),input.scope_digest]
    ))?;
    if changed != 1 {
        return Err("native_consent_changed");
    }
    Ok(())
}

pub(crate) async fn native_commit_v2(
    journal: &crate::EventJournal,
    coordinator: &crate::TaskCoordinator,
    session: &str,
    input: NativeCommitV2,
) -> Result<serde_json::Value, &'static str> {
    if !native_owner_v2_available() || !journal.owner_shell_is_live(session) {
        return Err("permission_denied");
    }
    let db = journal.database().lock().await;
    let (result, sequence) =
        native_commit_transaction(&db, session, input, || journal.owner_shell_is_live(session))?;
    if let Some(sequence) = sequence {
        coordinator.notify_journalled(sequence);
    }
    Ok(result)
}

// The production commit and tests share this exact CAS and FIFO transaction.
fn native_commit_transaction(
    db: &LocalDatabase,
    session: &str,
    input: NativeCommitV2,
    live: impl Fn() -> bool,
) -> Result<(serde_json::Value, Option<u64>), &'static str> {
    if !live()
        || !ordinary_chat_id(&input.prepare_id)
        || !ordinary_chat_id(&input.confirmation_id)
        || input.scope_digest.len() != 64
        || input.chat_revision.len() != 64
    {
        return Err("permission_denied");
    }
    native_v2_schema(db.connection())?;
    err(schema(db.connection()))?;
    let tx = err(Transaction::new_unchecked(
        db.connection(),
        TransactionBehavior::Immediate,
    ))?;
    let row: Option<(Vec<u8>, Vec<u8>)> = err(tx
        .query_row(
            "SELECT turn_json,scope_json FROM ordinary_native_admission_v2
       WHERE prepare_id=?1 AND owner_session=?2 AND generation=?3 AND scope_digest=?4
       AND state='prepared' AND expires_at>?5",
            params![
                input.prepare_id,
                session,
                generation(),
                input.scope_digest,
                current_time()
            ],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional())?;
    let (turn_bytes, scope_bytes) = row.ok_or("native_consent_changed")?;
    let turn: Turn = serde_json::from_slice(&turn_bytes).map_err(|_| "storage_failed")?;
    let scope: NativeScope = serde_json::from_slice(&scope_bytes).map_err(|_| "storage_failed")?;
    if crate::sha256_hex(&scope_bytes) != input.scope_digest
        || scope.task_id != turn.task_id
        || scope.intent_digest != crate::sha256_hex(&turn_bytes)
        || scope.prompt_digest != crate::sha256_hex(turn.prompt.as_bytes())
        || !native_scope_context_matches(&scope, &turn)
        || scope.chat_revision != input.chat_revision
        || !same_project(db, &turn)
        || !native_chat_head_matches(&tx, &turn, &scope, false)?
        || native_selection(&turn).is_err()
    {
        return Err("native_consent_changed");
    }
    // CAS, FIFO insertion, and scope insertion share one transaction.
    let changed = err(tx.execute(
        "UPDATE ordinary_native_admission_v2 SET state='consumed',confirmation_id=?1,turn_json=X''
       WHERE prepare_id=?2 AND owner_session=?3 AND generation=?4 AND scope_digest=?5
       AND state='prepared' AND expires_at>?6
       AND EXISTS(SELECT 1 FROM conversation_log_metadata m WHERE m.conversation_id=?7
          AND m.workspace_id=?8 AND m.next_sequence=?9)",
        params![
            input.confirmation_id,
            input.prepare_id,
            session,
            generation(),
            input.scope_digest,
            current_time(),
            turn.conversation_id,
            crate::task_memory::project_scope_id(&turn.workspace_path),
            scope.chat_sequence
        ],
    ))?;
    if changed != 1 {
        return Err("native_consent_changed");
    }
    let admission = enqueue_inner(&tx, &turn, generation())?;
    if admission.state != "queued" || admission.sequence.is_none() {
        return Err("queue_conflict");
    }
    let inserted = err(tx.execute(
        "INSERT INTO ordinary_native_scope(task_id,scope_json,scope_digest,intent_digest,state)
       VALUES(?1,?2,?3,?4,'prepared')",
        params![
            turn.task_id,
            scope_bytes,
            input.scope_digest,
            scope.intent_digest
        ],
    ))?;
    if inserted != 1 || !live() {
        return Err("native_consent_changed");
    }
    err(tx.commit())?;
    Ok((
        serde_json::json!({"state":"queued","task_id":turn.task_id}),
        admission.sequence,
    ))
}

fn native_scope_context_matches(scope: &NativeScope, turn: &Turn) -> bool {
    let (kind, id, revision, digest) = match &turn.authority_context {
        AuthorityContext::RegisteredProject => (
            "registered_project",
            turn.project_id.as_str(),
            turn.project_version,
            turn.identity_digest.as_str(),
        ),
        AuthorityContext::PrivateOrdinaryChat {
            chat_id,
            revision,
            context_digest,
        } => (
            "private_ordinary_chat",
            chat_id.as_str(),
            *revision,
            context_digest.as_str(),
        ),
    };
    match &turn.authority_context {
        AuthorityContext::RegisteredProject => {
            scope.schema_version == 2
                && scope.authority_context_kind.is_none()
                && scope.authority_context_id.is_none()
                && scope.authority_context_revision.is_none()
                && scope.authority_context_digest.is_none()
        }
        AuthorityContext::PrivateOrdinaryChat { .. } => {
            scope.schema_version == 3
                && scope.authority_context_kind.as_deref() == Some(kind)
                && scope.authority_context_id.as_deref() == Some(id)
                && scope.authority_context_revision == Some(revision)
                && scope.authority_context_digest.as_deref() == Some(digest)
        }
    }
}

fn native_selection(turn: &Turn) -> Result<(String, Option<String>), &'static str> {
    let binding = turn
        .session_binding
        .as_ref()
        .ok_or("native_scope_changed")?;
    let flat = binding.model.clone().ok_or("native_scope_changed")?;
    let effort: Option<String> = serde_json::from_value(
        serde_json::to_value(binding.reasoning_effort).map_err(|_| "native_scope_changed")?,
    )
    .map_err(|_| "native_scope_changed")?;
    if !native_route(turn)
        || turn.signed_authority.is_some()
        || turn.workspace_selection_version.is_some()
        || binding.permission_mode != Some(evohime_permissions::PermissionMode::Allow)
        || binding.profile_id.is_some()
        || binding.provider.is_some()
        || binding.isolation_mode != crate::IsolationMode::SharedWorkspace
        || turn.goal_id.is_some()
        || turn.prompt.is_empty()
        || turn.prompt.len() > 8192
        || !crate::antigravity_acp_probe::exact_native_mapping(&flat, effort.as_deref())
    {
        return Err("native_scope_changed");
    }
    Ok((flat, effort))
}

fn native_scope_from_preflight(
    turn: &Turn,
    evidence: crate::antigravity_acp_probe::NativePreflightEvidence,
    chat_revision: &str,
    chat_sequence: i64,
) -> Result<NativeScope, &'static str> {
    let (flat, effort) = native_selection(turn)?;
    if !crate::antigravity_acp_probe::supported_native_cli_version(&evidence.cli_version)
        || chat_revision.len() != 64
        || !chat_revision
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        || chat_sequence < 0
        || evidence.canonical_cwd != turn.canonical_workspace
        || evidence.flat_model != flat
        || evidence.base_model != "gemini-4-carbon"
        || evidence.thought_level != "medium"
        || evidence.executable_volume == 0
        || evidence.executable_index == 0
        || evidence.cwd_volume == 0
        || evidence.cwd_index == 0
    {
        return Err("native_scope_changed");
    }
    let valid_digest = |v: &str| {
        v.len() == 64
            && v.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    };
    if !valid_digest(&evidence.executable_sha256) || !valid_digest(&evidence.mapping_digest) {
        return Err("native_scope_changed");
    }
    Ok(NativeScope {
        schema_version: if matches!(
            &turn.authority_context,
            AuthorityContext::PrivateOrdinaryChat { .. }
        ) {
            3
        } else {
            2
        },
        task_id: turn.task_id.clone(),
        chat_id: turn.conversation_id.clone(),
        chat_revision: chat_revision.to_owned(),
        chat_sequence,
        cli_version: evidence.cli_version,
        client_message_id: turn.client_message_id.clone(),
        project_id: turn.project_id.clone(),
        project_version: turn.project_version,
        identity_digest: turn.identity_digest.clone(),
        prompt_digest: crate::sha256_hex(turn.prompt.as_bytes()),
        intent_digest: crate::sha256_hex(&serde_json::to_vec(turn).map_err(|_| "invalid_request")?),
        executable_path: evidence.executable_path,
        executable_sha256: evidence.executable_sha256,
        executable_volume: evidence.executable_volume,
        executable_index: evidence.executable_index.to_string(),
        canonical_cwd: evidence.canonical_cwd,
        cwd_volume: evidence.cwd_volume,
        cwd_index: evidence.cwd_index.to_string(),
        flat_model: flat,
        base_model: evidence.base_model,
        thought_level: Some(evidence.thought_level),
        selected_effort: effort,
        mapping_digest: evidence.mapping_digest,
        native_mode: "default".into(),
        authority: "ambient_windows_user".into(),
        authority_context_kind: match &turn.authority_context {
            AuthorityContext::RegisteredProject => None,
            AuthorityContext::PrivateOrdinaryChat { .. } => Some("private_ordinary_chat".into()),
        },
        authority_context_id: match &turn.authority_context {
            AuthorityContext::RegisteredProject => None,
            AuthorityContext::PrivateOrdinaryChat { chat_id, .. } => Some(chat_id.clone()),
        },
        authority_context_revision: match &turn.authority_context {
            AuthorityContext::RegisteredProject => None,
            AuthorityContext::PrivateOrdinaryChat { revision, .. } => Some(*revision),
        },
        authority_context_digest: match &turn.authority_context {
            AuthorityContext::RegisteredProject => None,
            AuthorityContext::PrivateOrdinaryChat { context_digest, .. } => {
                Some(context_digest.clone())
            }
        },
    })
}

fn stage_native_scope(
    db: &Connection,
    turn: &Turn,
    scope: NativeScope,
) -> Result<(), &'static str> {
    native_scope_schema(db)?;
    let bytes = serde_json::to_vec(&scope).map_err(|_| "storage_failed")?;
    let hash = crate::sha256_hex(&bytes);
    // Exact fresh FIFO head only. Never replace consumed evidence or accept a
    // different scope for an already-staged intent, even on an identical retry.
    let tx = err(Transaction::new_unchecked(
        db,
        TransactionBehavior::Immediate,
    ))?;
    let changed = err(tx.execute(
        "INSERT INTO ordinary_native_scope(task_id,scope_json,scope_digest,intent_digest,state)
         SELECT ?1,?2,?3,?4,'prepared'
         WHERE EXISTS(SELECT 1 FROM ordinary_chat_turn_queue q
          WHERE q.task_id=?1 AND q.intent_digest=?4 AND q.generation=?5 AND q.state='queued'
           AND NOT EXISTS(SELECT 1 FROM ordinary_chat_turn_queue earlier
            WHERE earlier.conversation_id=q.conversation_id AND earlier.ordinal<q.ordinal
              AND earlier.state NOT IN ('settled','rejected')))
         ON CONFLICT(task_id) DO NOTHING",
        params![turn.task_id, bytes, hash, scope.intent_digest, generation()],
    ))?;
    if changed != 1 {
        let (stored, stored_hash) = native_scope(&tx, turn)?;
        if stored != scope || stored_hash != hash {
            return Err("native_scope_changed");
        }
        let current: bool = err(tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM ordinary_chat_turn_queue q
              WHERE q.task_id=?1 AND q.intent_digest=?2 AND q.generation=?3 AND q.state='queued'
                AND NOT EXISTS(SELECT 1 FROM ordinary_chat_turn_queue earlier
                 WHERE earlier.conversation_id=q.conversation_id AND earlier.ordinal<q.ordinal
                   AND earlier.state NOT IN ('settled','rejected')))",
            params![turn.task_id, scope.intent_digest, generation()],
            |r| r.get(0),
        ))?;
        if !current {
            return Err("native_scope_changed");
        }
    }
    // Readback validates the same bytes and Full native selection before commit.
    if native_scope(&tx, turn)?.0 != scope {
        return Err("native_scope_changed");
    }
    err(tx.commit())
}

fn native_scope(db: &Connection, turn: &Turn) -> Result<(NativeScope, String), &'static str> {
    let (bytes, hash, intent): (Vec<u8>, String, String) = err(db.query_row(
        "SELECT scope_json,scope_digest,intent_digest FROM ordinary_native_scope WHERE task_id=?1 AND state='prepared'",
        [&turn.task_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))
    ).optional())?.ok_or("native_scope_unavailable")?;
    let scope: NativeScope =
        serde_json::from_slice(&bytes).map_err(|_| "native_scope_unavailable")?;
    let current = crate::sha256_hex(&serde_json::to_vec(turn).map_err(|_| "invalid_request")?);
    let digest_ok = |v: &str| {
        v.len() == 64
            && v.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    };
    if !native_scope_context_matches(&scope, turn)
        || !digest_ok(&scope.chat_revision)
        || scope.chat_sequence < 0
        || !crate::antigravity_acp_probe::supported_native_cli_version(&scope.cli_version)
        || scope.task_id != turn.task_id
        || scope.chat_id != turn.conversation_id
        || scope.client_message_id != turn.client_message_id
        || scope.project_id != turn.project_id
        || scope.project_version != turn.project_version
        || scope.identity_digest != turn.identity_digest
        || scope.prompt_digest != crate::sha256_hex(turn.prompt.as_bytes())
        || scope.intent_digest != current
        || intent != current
        || scope.canonical_cwd != turn.canonical_workspace
        || scope.authority != "ambient_windows_user"
        || scope.native_mode != "default"
        || scope.base_model != "gemini-4-carbon"
        || scope.thought_level.as_deref() != Some("medium")
        || native_selection(turn).is_err()
        || turn.signed_authority.is_some()
        || !native_route(turn)
        || turn.workspace_selection_version.is_some()
        || !turn.session_binding.as_ref().is_some_and(|binding| {
            binding.permission_mode == Some(evohime_permissions::PermissionMode::Allow)
                && binding.model.as_deref() == Some(scope.flat_model.as_str())
                && binding.profile_id.is_none()
                && serde_json::to_value(binding.reasoning_effort).ok()
                    == serde_json::to_value(&scope.selected_effort).ok()
        })
        || !digest_ok(&scope.executable_sha256)
        || !digest_ok(&scope.mapping_digest)
        || !std::path::Path::new(&scope.executable_path).is_absolute()
        || scope
            .executable_index
            .parse::<u64>()
            .ok()
            .filter(|n| *n > 0)
            .is_none()
        || scope
            .cwd_index
            .parse::<u64>()
            .ok()
            .filter(|n| *n > 0)
            .is_none()
        || scope.executable_volume == 0
        || scope.cwd_volume == 0
        || turn.prompt.len() > 8192
        || hash != crate::sha256_hex(&bytes)
    {
        return Err("native_scope_changed");
    }
    Ok((scope, hash))
}
fn consume_native_confirmation(
    tx: &Transaction<'_>,
    turn: &Turn,
    session: &str,
    lease: &str,
    confirmation: &NativeConsent,
) -> Result<NativeDispatchTicket, &'static str> {
    let (scope, hash) = native_scope(tx, turn)?;
    if confirmation.scope_digest != hash
        || !ordinary_chat_id(&confirmation.confirmation_id)
        || !native_v2_current(
            tx,
            &turn.task_id,
            session,
            Some(&confirmation.confirmation_id),
            &hash,
        )?
    {
        return Err("native_consent_changed");
    }
    // Must run in the same IMMEDIATE transaction which claims the exact
    // FIFO head and marks dispatch_unknown. A failed CAS must roll back both.
    let changed = err(tx.execute(
        "UPDATE ordinary_native_scope SET state='consumed',owner_session=?2,lease=?3,confirmation_id=?4,consumed_at=?5
         WHERE task_id=?1 AND state='prepared' AND scope_digest=?6 AND EXISTS(
          SELECT 1 FROM ordinary_chat_turn_queue q WHERE q.task_id=?1 AND q.state='claimed'
          AND q.owner_session=?2 AND q.lease=?3 AND q.lease_expires>?5 AND q.generation=?7 AND q.intent_digest=ordinary_native_scope.intent_digest)",
        params![turn.task_id,session,lease,confirmation.confirmation_id,current_time(),hash,generation()]
    ))?;
    if changed != 1 {
        return Err("native_consent_changed");
    }
    Ok(NativeDispatchTicket {
        scope,
        confirmation_id: confirmation.confirmation_id.clone(),
    })
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct Turn {
    pub conversation_id: String,
    pub task_id: String,
    pub client_message_id: String,
    pub prompt: String,
    pub workspace_path: String,
    pub canonical_workspace: String,
    pub project_id: String,
    pub project_version: i64,
    pub identity_digest: String,
    #[serde(default, skip_serializing_if = "registered_authority")]
    pub authority_context: AuthorityContext,
    pub preferred_route_hint: Option<String>,
    pub goal_id: Option<String>,
    pub session_binding: Option<crate::SessionBinding>,
    pub workspace_selection_version: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signed_authority: Option<crate::local_assistant_followup::Authority>,
}

pub(crate) fn generation() -> &'static str {
    static GENERATION: OnceLock<String> = OnceLock::new();
    GENERATION.get_or_init(|| uuid::Uuid::new_v4().to_string())
}

pub(crate) fn ordinary_chat_id(value: &str) -> bool {
    uuid::Uuid::parse_str(value)
        .is_ok_and(|id| id.get_version_num() == 4 && id.to_string() == value)
}

pub(crate) fn schema(db: &Connection) -> Result<(), rusqlite::Error> {
    db.execute_batch("CREATE TABLE IF NOT EXISTS ordinary_chat_turn_queue (
        ordinal INTEGER PRIMARY KEY AUTOINCREMENT,
        conversation_id TEXT NOT NULL, task_id TEXT NOT NULL UNIQUE,
        client_message_id TEXT NOT NULL, intent_json BLOB NOT NULL,
        intent_digest TEXT NOT NULL, generation TEXT NOT NULL,
        state TEXT NOT NULL CHECK(state IN ('queued','leased','paused','claimed','dispatch_unknown','dispatched','settled','rejected')),
        lease TEXT, owner_session TEXT, lease_expires INTEGER,
        UNIQUE(conversation_id,client_message_id)
    );
    CREATE INDEX IF NOT EXISTS idx_ordinary_chat_queue_head
    ON ordinary_chat_turn_queue(conversation_id,state,ordinal);")
}

/// Legacy direct conversation acceptance must not race an existing durable FIFO.
pub(crate) fn has_unsettled(db: &Connection, conversation_id: &str) -> rusqlite::Result<bool> {
    let exists:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='ordinary_chat_turn_queue')",[],|r|r.get(0))?;
    if !exists {
        return Ok(false);
    }
    db.query_row("SELECT EXISTS(SELECT 1 FROM ordinary_chat_turn_queue WHERE conversation_id=?1 AND state NOT IN ('settled','rejected'))",[conversation_id],|r|r.get(0))
}

fn err<T>(result: Result<T, rusqlite::Error>) -> Result<T, &'static str> {
    result.map_err(|_| "storage_failed")
}
fn current_time() -> i64 {
    crate::task_memory::now_millis() as i64
}

fn event_tx(
    tx: &Transaction<'_>,
    turn: &Turn,
    kind: &str,
    code: &str,
) -> Result<u64, &'static str> {
    let payload =
        serde_json::to_vec(&serde_json::json!({"state":if kind=="task_queue_paused"{"paused"}else{code},"reason_code":if kind=="task_queue_paused"{Some(code)}else{None}})).map_err(|_| "storage_failed")?;
    let workspace_id = crate::task_memory::project_scope_id(&turn.workspace_path);
    // No accepted user message or prompt is exposed at queue admission.
    // The local Shell owns the queued text; the Core acceptance comes later.
    let stored = audit::append_event_in_transaction(
        tx,
        audit::NewConversationEvent {
            conversation_id: &turn.conversation_id,
            workspace_id: &workspace_id,
            kind,
            category: "task",
            authoritative_payload: &payload,
            renderer_payload: &payload,
            correlation_id: Some(&turn.task_id),
            causation_id: None,
            task_id: Some(&turn.task_id),
            run_id: None,
            turn_id: None,
            client_message_id: None,
            persistence_class: "durable",
            sensitivity: "metadata",
            timestamp_ms: current_time(),
        },
    )
    .map_err(|_| "conversation_accept_failed")?;
    let renderer =
        crate::conversation_event_log::renderer_event(&stored).map_err(|_| "storage_failed")?;
    let bytes = serde_json::to_vec(&renderer).map_err(|_| "storage_failed")?;
    let sequence =
        LocalDatabase::append_event_in_transaction(tx, &turn.task_id, "conversation.event", &bytes)
            .map_err(|_| "storage_failed")?;
    Ok(sequence.max(0) as u64)
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Admission {
    pub state: String,
    pub sequence: Option<u64>,
}

fn enqueue(
    db: &Connection,
    turn: &Turn,
    owner_generation: &str,
) -> Result<Admission, &'static str> {
    err(schema(db))?;
    let tx = err(Transaction::new_unchecked(
        db,
        TransactionBehavior::Immediate,
    ))?;
    let result = enqueue_in_transaction(&tx, turn, owner_generation)?;
    err(tx.commit())?;
    Ok(result)
}
pub(crate) fn enqueue_in_transaction(
    tx: &Transaction<'_>,
    turn: &Turn,
    owner_generation: &str,
) -> Result<Admission, &'static str> {
    if native_route(turn) {
        return Err("native_owner_admission_required");
    }
    enqueue_inner(tx, turn, owner_generation)
}

fn enqueue_inner(
    tx: &Transaction<'_>,
    turn: &Turn,
    owner_generation: &str,
) -> Result<Admission, &'static str> {
    let valid_chat = match &turn.signed_authority {
        None => {
            ordinary_chat_id(&turn.conversation_id)
                && !crate::local_assistant_read_only::is_task(&turn.task_id)
        }
        Some(authority) => {
            crate::local_assistant_followup::matches_chat(&turn.task_id, &turn.conversation_id)
                && crate::local_assistant_followup::message_for(&turn.task_id).as_deref()
                    == Some(&turn.client_message_id)
                && crate::local_assistant_followup::row_matches(tx, authority, turn)
                && followup_lineage_valid(tx, turn)
        }
    };
    if !valid_chat
        || turn.task_id.is_empty()
        || turn.client_message_id.is_empty()
        || turn.workspace_path.is_empty()
        || turn.prompt.trim().is_empty()
        || turn
            .session_binding
            .as_ref()
            .and_then(|b| b.permission_mode)
            .is_none()
    {
        return Err("invalid_request");
    }
    let bytes = serde_json::to_vec(turn).map_err(|_| "invalid_request")?;
    if bytes.len() > MAX_INTENT_BYTES {
        return Err("invalid_request");
    }
    let digest = crate::sha256_hex(&bytes);
    if crate::local_assistant_chat_lifecycle::admission_fenced(
        tx,
        Some(&turn.conversation_id),
        &turn.task_id,
    )
    .map_err(|_| "storage_failed")?
    {
        return Err("chat_lifecycle_fenced");
    }
    let previous:Option<(String,String,String)>=err(tx.query_row(
        "SELECT intent_digest,state,generation FROM ordinary_chat_turn_queue WHERE conversation_id=?1 AND client_message_id=?2",
        params![turn.conversation_id,turn.client_message_id],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))
    ).optional())?;
    if let Some((old, state, owner)) = previous {
        if old != digest {
            return Err("idempotency_conflict");
        }
        // Only explicit identical submission resumes an unclaimed old generation
        // or a paused (not dispatched) row. Never replay a claimed outcome.
        let resume = (state == "queued" && owner != owner_generation) || state == "paused";
        let sequence = if resume {
            err(tx.execute("UPDATE ordinary_chat_turn_queue SET generation=?3,state='queued',lease=NULL,owner_session=NULL,lease_expires=NULL WHERE conversation_id=?1 AND client_message_id=?2 AND state IN ('queued','paused')",params![turn.conversation_id,turn.client_message_id,owner_generation]))?;
            Some(event_tx(tx, turn, "task_queued", "queued")?)
        } else {
            None
        };
        return Ok(Admission {
            state: if resume || state == "leased" {
                "queued".into()
            } else {
                state
            },
            sequence,
        });
    }
    // A replay of a pre-FIFO accepted turn must not create another queue row.
    let old_audit:Option<(String,String)>=err(tx.query_row(
        "SELECT task_id,content_hash FROM conversation_log_client_messages WHERE conversation_id=?1 AND client_message_id=?2",
        params![turn.conversation_id,turn.client_message_id],|r|Ok((r.get(0)?,r.get(1)?))).optional())?;
    if let Some((task, hash)) = old_audit {
        if task != turn.task_id || hash != crate::sha256_hex(turn.prompt.as_bytes()) {
            return Err("idempotency_conflict");
        }
        return Ok(Admission {
            state: "dispatched".into(),
            sequence: None,
        });
    }
    let (own,all):(i64,i64)=err(tx.query_row(
        "SELECT COUNT(CASE WHEN conversation_id=?1 THEN 1 END),COUNT(*) FROM ordinary_chat_turn_queue
         WHERE state IN ('queued','leased','paused','claimed','dispatch_unknown')",
        [&turn.conversation_id],|r|Ok((r.get(0)?,r.get(1)?))))?;
    if own >= MAX_PENDING_CHAT || all >= MAX_PENDING_TOTAL {
        return Err("task_queue_unavailable");
    }
    err(tx.execute("INSERT INTO ordinary_chat_turn_queue(conversation_id,task_id,client_message_id,intent_json,intent_digest,generation,state)
      VALUES(?1,?2,?3,?4,?5,?6,'queued')",params![turn.conversation_id,turn.task_id,turn.client_message_id,bytes,digest,owner_generation]))?;
    let sequence = event_tx(tx, turn, "task_queued", "queued")?;
    Ok(Admission {
        state: "queued".into(),
        sequence: Some(sequence),
    })
}

fn terminal_safe(db: &Connection, conversation: &str, task: &str) -> Result<bool, &'static str> {
    let row:Option<(String,Vec<u8>)>=err(db.query_row(
        "SELECT kind,renderer_payload FROM conversation_log_events WHERE conversation_id=?1 AND task_id=?2
         AND kind IN ('task_completed','task_failed','task_stopped') ORDER BY sequence DESC LIMIT 1",
        params![conversation,task],|r|Ok((r.get(0)?,r.get(1)?))).optional())?;
    Ok(match row {
        Some((kind, bytes)) if kind == "task_completed" => {
            let value: Option<serde_json::Value> = serde_json::from_slice(&bytes).ok();
            match value.as_ref().and_then(|v| v.get("terminal_status")) {
                Some(serde_json::Value::Null) => true,
                Some(serde_json::Value::String(status)) => {
                    matches!(status.as_str(), "success" | "partial" | "budget_exhausted")
                }
                _ => false,
            }
        }
        Some((kind, bytes)) if kind == "task_failed" => {
            let Ok(value) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
                return Ok(false);
            };
            matches!(
                value.get("error_code").and_then(|v| v.as_str()),
                Some(
                    "task_failed"
                        | "agent_runtime_failed"
                        | "permission_denied"
                        | "cancelled"
                        | "tool_iteration_limit"
                        | "tool_repeated_failures"
                        | "sensitive_data_blocked"
                        | "egress_payload_too_large"
                        | "egress_guardrail_unavailable"
                        | "budget_unavailable"
                        | "provider_auth_rejected"
                        | "provider_quota_exhausted"
                        | "provider_model_not_found"
                        | "provider_context_length_exceeded"
                        | "provider_unsupported_parameter"
                        | "provider_rate_limited"
                        | "provider_request_rejected"
                        | "provider_timeout"
                        | "provider_unreachable"
                        | "provider_unavailable"
                        | "provider_configuration"
                        | "provider_stream"
                        | "provider_transport"
                        | "provider_api"
                )
            )
        }
        Some((kind, _)) if kind == "task_stopped" => true,
        _ => false,
    })
}

#[derive(Debug)]
enum Step {
    Stop,
    Wait,
    CheckPredecessor(String),
    CheckLegacy(Vec<String>),
}
fn inspect(db: &Connection, turn: &Turn, owner_generation: &str) -> Result<Step, &'static str> {
    let own: Option<(String, String)> = err(db
        .query_row(
            "SELECT state,generation FROM ordinary_chat_turn_queue WHERE task_id=?1",
            [&turn.task_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional())?;
    if own
        .as_ref()
        .is_none_or(|(state, owner)| state != "queued" || owner != owner_generation)
    {
        return Ok(Step::Stop);
    }
    let head: Option<(String, String)> = err(db
        .query_row(
            "SELECT task_id,state FROM ordinary_chat_turn_queue WHERE conversation_id=?1
         AND state NOT IN ('settled','rejected') ORDER BY ordinal LIMIT 1",
            [&turn.conversation_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional())?;
    let Some((task, state)) = head else {
        return Ok(Step::Stop);
    };
    if task != turn.task_id {
        if matches!(state.as_str(), "dispatch_unknown" | "dispatched")
            && terminal_safe(db, &turn.conversation_id, &task)?
        {
            return Ok(Step::CheckPredecessor(task));
        }
        return Ok(Step::Wait);
    }
    Ok(match legacy_ready(db, turn)? {
        Some(ids) => Step::CheckLegacy(ids),
        None => Step::Wait,
    })
}
fn legacy_ready(db: &Connection, turn: &Turn) -> Result<Option<Vec<String>>, &'static str> {
    // Before introduction of the FIFO the conversation may already have an
    // admitted task. The durable predecessor must be terminal, not merely
    // queued by the IPC transport. Check all existing dispatched IDs.
    let mut statement=err(db.prepare("SELECT task_id FROM conversation_log_client_messages
      WHERE conversation_id=?1 AND dispatch_state IN ('accepted','dispatching','dispatched') ORDER BY event_sequence DESC LIMIT 513"))?;
    let ids = err(statement.query_map([&turn.conversation_id], |r| r.get::<_, String>(0)))?;
    let ids = err(ids.collect::<Result<Vec<_>, _>>())?;
    for id in &ids {
        if !terminal_safe(db, &turn.conversation_id, id)? {
            return Ok(None);
        }
    }
    if ids.len() > 512 {
        return Ok(None);
    }
    Ok(Some(ids))
}

fn settle(db: &Connection, conversation: &str, previous: &str) -> Result<(), &'static str> {
    if terminal_safe(db, conversation, previous)? {
        err(db.execute("UPDATE ordinary_chat_turn_queue SET state='settled' WHERE conversation_id=?1 AND task_id=?2 AND state IN ('dispatch_unknown','dispatched')",
          params![conversation,previous]))?;
    }
    Ok(())
}
fn followup_lineage_valid(db: &Connection, turn: &Turn) -> bool {
    turn.signed_authority.as_ref().is_none_or(|authority| {
        crate::local_assistant_followup::lineage(
            db,
            authority,
            &turn.conversation_id,
            &turn.project_id,
            &turn.identity_digest,
            turn.project_version,
            &crate::task_memory::project_scope_id(&turn.workspace_path),
        )
    })
}
fn same_project(db: &LocalDatabase, turn: &Turn) -> bool {
    same_project_under(db, turn, &crate::get_data_directory())
}

fn same_project_under(db: &LocalDatabase, turn: &Turn, base: &Path) -> bool {
    if let AuthorityContext::PrivateOrdinaryChat {
        chat_id,
        revision,
        context_digest,
    } = &turn.authority_context
    {
        let Some((canonical, observed_digest)) = private_chat_directory(base, chat_id, false)
        else {
            return false;
        };
        let Some(canonical_text) = canonical.to_str() else {
            return false;
        };
        if chat_id != &turn.conversation_id
            || turn.project_id != format!("private-ordinary-chat-{chat_id}")
            || turn.project_version != *revision
            || turn.identity_digest != *context_digest
            || observed_digest != *context_digest
            || !private_chat_path_matches(base, chat_id, Path::new(&turn.workspace_path))
            || turn.canonical_workspace != canonical_text
        {
            return false;
        }
        return db
            .connection()
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM ordinary_native_chat_contexts WHERE chat_id=?1 AND root_path=?2
              AND revision=?3 AND context_digest=?4 AND state='active' AND expires_at>?5)",
                rusqlite::params![
                    chat_id,
                    canonical_text,
                    revision,
                    context_digest,
                    current_time()
                ],
                |row| row.get(0),
            )
            .unwrap_or(false);
    }
    if !crate::ipc_bridge::ipc_bridge_ambient_workflow::local_assistant_project_admitted(
        db.connection(),
        &turn.project_id,
    )
    .unwrap_or(false)
    {
        return false;
    }
    db.get_project(&turn.project_id)
        .ok()
        .flatten()
        .is_some_and(|record| {
            record.workspace_path == turn.workspace_path
                && crate::typed_agent_handoff_contract::resolve_project_identity(&record).is_ok_and(
                    |identity| {
                        identity.identity_digest == turn.identity_digest
                            && identity.project_version == turn.project_version
                            && identity.canonical_workspace == turn.canonical_workspace
                    },
                )
        })
}
pub(crate) async fn accept(
    journal: &crate::EventJournal,
    coordinator: &crate::TaskCoordinator,
    turn: &Turn,
) -> Result<String, &'static str> {
    let db = journal.database().lock().await;
    if !same_project(&db, turn) {
        return Err("project_not_available");
    }
    let admission = enqueue(db.connection(), turn, generation())?;
    if let Some(sequence) = admission.sequence {
        coordinator.notify_journalled(sequence)
    }
    Ok(admission.state)
}
fn pause(
    db: &Connection,
    coordinator: &crate::TaskCoordinator,
    turn: &Turn,
    reason: &str,
) -> Result<(), &'static str> {
    let tx = err(Transaction::new_unchecked(
        db,
        TransactionBehavior::Immediate,
    ))?;
    if err(tx.execute("UPDATE ordinary_chat_turn_queue SET state='paused',lease=NULL,owner_session=NULL,lease_expires=NULL WHERE task_id=?1 AND state IN ('leased','queued')",[&turn.task_id]))?==1{
        let sequence=event_tx(&tx,turn,"task_queue_paused",reason)?;
        err(tx.commit())?;coordinator.notify_journalled(sequence);
    }
    Ok(())
}
fn pending_turns(
    db: &Connection,
    sql: &str,
    parameters: impl rusqlite::Params,
) -> Result<Vec<Turn>, &'static str> {
    let mut statement = err(db.prepare(sql))?;
    let rows = err(statement.query_map(parameters, |row| row.get::<_, Vec<u8>>(0)))?;
    err(rows.collect::<Result<Vec<_>, _>>())?
        .iter()
        .map(|bytes| serde_json::from_slice(bytes).map_err(|_| "storage_failed"))
        .collect()
}
/// Poll in the authenticated owner Main lane. No task-specific background loop,
/// no automatically resumed older process rows, no model call until owner ack.
pub(crate) async fn owner_poll(
    journal: &crate::EventJournal,
    coordinator: &crate::TaskCoordinator,
    session: &str,
    bridge: &crate::IpcBridge,
    supports_signed: bool,
    supports_selected_followup: bool,
    supports_native: bool,
) -> Result<serde_json::Value, &'static str> {
    if session.is_empty() {
        return Err("permission_denied");
    }
    let (terminal, candidates) = {
        let db = journal.database().lock().await;
        err(schema(db.connection()))?;
        if supports_native {
            native_v2_schema(db.connection())?;
        }
        for turn in pending_turns(db.connection(),"SELECT intent_json FROM ordinary_chat_turn_queue WHERE state='queued' AND generation<>?1 ORDER BY ordinal LIMIT 64",[generation()])?{
            pause(db.connection(),coordinator,&turn,"core_restarted")?;
        }
        for turn in pending_turns(db.connection(),"SELECT intent_json FROM ordinary_chat_turn_queue WHERE state='leased' AND (lease_expires<=?1 OR generation<>?2) LIMIT 64",params![current_time(),generation()])?{
            pause(db.connection(),coordinator,&turn,"owner_lease_expired")?;
        }
        let mut statement=err(db.connection().prepare("SELECT conversation_id,task_id FROM ordinary_chat_turn_queue WHERE state IN ('dispatch_unknown','dispatched') AND EXISTS(SELECT 1 FROM conversation_log_events e WHERE e.conversation_id=ordinary_chat_turn_queue.conversation_id AND e.task_id=ordinary_chat_turn_queue.task_id AND kind IN ('task_completed','task_failed','task_stopped')) ORDER BY ordinal LIMIT 128"))?;
        let rows =
            err(statement.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))))?;
        let terminal = err(rows.collect::<Result<Vec<_>, _>>())?;
        let candidates=pending_turns(db.connection(),"SELECT intent_json FROM ordinary_chat_turn_queue WHERE state='queued' AND generation=?1 AND NOT EXISTS(
            SELECT 1 FROM ordinary_chat_turn_queue earlier WHERE earlier.conversation_id=ordinary_chat_turn_queue.conversation_id AND earlier.ordinal<ordinary_chat_turn_queue.ordinal AND earlier.state NOT IN ('settled','rejected')
            ) ORDER BY ordinal LIMIT 32",[generation()])?;
        (terminal, candidates)
    };
    for (chat, task) in terminal {
        let safe = {
            let db = journal.database().lock().await;
            terminal_safe(db.connection(), &chat, &task)?
        };
        if safe && !coordinator.has_active_task(&task).await {
            let db = journal.database().lock().await;
            settle(db.connection(), &chat, &task)?;
        }
    }
    for turn in candidates {
        if native_route(&turn) && (!supports_native || !journal.owner_shell_is_live(session)) {
            continue;
        }
        if native_route(&turn) {
            let db = journal.database().lock().await;
            if !native_v2_current(db.connection(), &turn.task_id, session, None, "")? {
                pause(
                    db.connection(),
                    coordinator,
                    &turn,
                    "native_consent_expired",
                )?;
                continue;
            }
        }
        if turn.signed_authority.as_ref().is_some_and(|authority| {
            !supports_signed
                || (crate::local_assistant_selected_seed::seed(&authority.origin_task_id).is_some()
                    && !supports_selected_followup)
        }) {
            continue;
        }
        let ready = {
            let db = journal.database().lock().await;
            inspect(db.connection(), &turn, generation())?
        };
        let ids = match ready {
            Step::CheckLegacy(ids) => ids,
            Step::CheckPredecessor(previous) => {
                if !coordinator.has_active_task(&previous).await {
                    let db = journal.database().lock().await;
                    settle(db.connection(), &turn.conversation_id, &previous)?;
                }
                continue;
            }
            Step::Stop | Step::Wait => continue,
        };
        let mut active = false;
        for id in &ids {
            if coordinator.has_active_task(id).await {
                active = true;
                break;
            }
        }
        if active {
            continue;
        }
        // Perform authenticated metadata-only refresh outside SQLite lock.
        if let Some(authority) = &turn.signed_authority {
            {
                let db = journal.database().lock().await;
                if !same_project(&db, &turn)
                    || !followup_lineage_valid(db.connection(), &turn)
                    || !crate::local_assistant_followup::row_matches(
                        db.connection(),
                        authority,
                        &turn,
                    )
                {
                    pause(
                        db.connection(),
                        coordinator,
                        &turn,
                        "followup_authority_changed",
                    )?;
                    continue;
                }
            }
            if bridge
                .refresh_signed_followup_gateway(&turn.task_id, authority)
                .await
                .is_err()
            {
                let db = journal.database().lock().await;
                pause(
                    db.connection(),
                    coordinator,
                    &turn,
                    "verified_free_route_unavailable",
                )?;
                continue;
            }
        }
        // Native metadata is obtained only in the authenticated live owner
        // lane, outside the DB lock. Capability remains false until the durable
        // native effect adapter exists; no speculative session/new or prompt.
        let native_preflight = if native_route(&turn) && native_owner_v2_available() {
            if !journal.owner_shell_is_live(session) {
                return Err("permission_denied");
            }
            let (scope, _) = {
                let db = journal.database().lock().await;
                let (scope, digest) = native_scope(db.connection(), &turn)?;
                if !native_chat_head_matches(db.connection(), &turn, &scope, true)?
                    || !native_v2_current(db.connection(), &turn.task_id, session, None, &digest)?
                {
                    pause(db.connection(), coordinator, &turn, "native_chat_changed")?;
                    continue;
                }
                (scope, digest)
            };
            let (flat, effort) = native_selection(&turn)?;
            let evidence = crate::antigravity_acp_probe::native_preflight(
                &turn.canonical_workspace,
                &flat,
                effort.as_deref(),
            )
            .await;
            Some(
                evidence
                    .map_err(|_| "native_preflight_unavailable")
                    .and_then(|e| {
                        native_scope_from_preflight(
                            &turn,
                            e,
                            &scope.chat_revision,
                            scope.chat_sequence,
                        )
                    }),
            )
        } else {
            None
        };
        let db = journal.database().lock().await;
        if !matches!(inspect(db.connection(),&turn,generation())?,Step::CheckLegacy(ref current) if current==&ids)
        {
            continue;
        }
        let pause_reason = if !same_project(&db, &turn) {
            Some("project_changed")
        } else if !followup_lineage_valid(db.connection(), &turn) {
            Some("followup_authority_changed")
        } else if !bridge.signed_followup_gateway_current(&turn) {
            Some("verified_free_route_unavailable")
        } else {
            None
        };
        if let Some(reason) = pause_reason {
            pause(db.connection(), coordinator, &turn, reason)?;
            continue;
        }
        if native_route(&turn) && !journal.owner_shell_is_live(session) {
            continue;
        }
        if let Some(result) = native_preflight {
            if !journal.owner_shell_is_live(session) {
                return Err("permission_denied");
            }
            match result.and_then(|scope| stage_native_scope(db.connection(), &turn, scope)) {
                Ok(()) => {}
                Err(reason) => {
                    pause(db.connection(), coordinator, &turn, reason)?;
                    continue;
                }
            }
        }
        let lease = uuid::Uuid::new_v4().to_string();
        let deadline = current_time().saturating_add(15_000);
        if err(db.connection().execute("UPDATE ordinary_chat_turn_queue SET state='leased',lease=?2,owner_session=?3,lease_expires=?4 WHERE task_id=?1 AND state='queued' AND generation=?5",params![turn.task_id,lease,session,deadline,generation()]))?!=1{continue}
        let binding = turn.session_binding.as_ref().ok_or("invalid_request")?;
        if native_route(&turn) && !native_owner_v2_available() {
            pause(
                db.connection(),
                coordinator,
                &turn,
                "antigravity_native_execution_unavailable",
            )?;
            continue;
        }
        let mut result = serde_json::json!({"request": {
            "chat_id":turn.conversation_id,"task_id":turn.task_id,"client_message_id":turn.client_message_id,
            "prompt_digest":crate::sha256_hex(turn.prompt.as_bytes()),
            "workspace_path":turn.workspace_path,
            "authority_context":turn.authority_context,
            "project_id":turn.project_id,"project_version":turn.project_version,"identity_digest":turn.identity_digest,
            "provider":binding.provider,"profile_id":binding.profile_id,"model":binding.model,
            "permission_mode":binding.permission_mode,"isolation_mode":binding.isolation_mode,
            "reasoning_effort":binding.reasoning_effort,"route_hint":turn.preferred_route_hint,
            "workspace_selection_version":turn.workspace_selection_version,
            "lease":lease,"lease_expires_at_ms":deadline
        }});
        if native_route(&turn) {
            native_scope_schema(db.connection())?;
            let (scope, digest) = native_scope(db.connection(), &turn)?;
            result["request"]["native_scope"] =
                serde_json::to_value(scope).map_err(|_| "storage_failed")?;
            result["request"]["native_scope_digest"] = serde_json::json!(digest);
            let confirmation: String = err(db.connection().query_row(
                "SELECT confirmation_id FROM ordinary_native_admission_v2 WHERE task_id=?1 AND state='consumed' AND owner_session=?2 AND generation=?3 AND scope_digest=?4 AND expires_at>?5",
                params![turn.task_id,session,generation(),digest,current_time()], |r| r.get(0)
            ).optional())?.ok_or("native_consent_expired")?;
            result["request"]["native_confirmation_id"] = serde_json::json!(confirmation);
        }
        if let Some(authority) = &turn.signed_authority {
            let request = &mut result["request"];
            request["authority"] = serde_json::json!("signed_followup");
            request["connection_id"] = serde_json::json!(authority.connection_id);
            request["grant_revision"] = serde_json::json!(authority.grant_revision);
            request["origin_task_id"] = serde_json::json!(authority.origin_task_id);
            request["goal"] = serde_json::json!(turn.prompt);
        }
        return Ok(result);
    }
    Ok(serde_json::json!({"request":null}))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Resume {
    pub conversation_id: String,
    pub task_id: String,
}
pub(crate) async fn owner_resume(
    journal: &crate::EventJournal,
    coordinator: &crate::TaskCoordinator,
    input: Resume,
) -> Result<serde_json::Value, &'static str> {
    if !ordinary_chat_id(&input.conversation_id) {
        return Err("invalid_request");
    }
    let db = journal.database().lock().await;
    err(schema(db.connection()))?;
    let row:Option<Vec<u8>>=err(db.connection().query_row("SELECT intent_json FROM ordinary_chat_turn_queue WHERE conversation_id=?1 AND task_id=?2 AND state IN ('queued','paused')",params![input.conversation_id,input.task_id],|r|r.get(0)).optional())?;
    let turn: Turn =
        serde_json::from_slice(&row.ok_or("queue_not_resumable")?).map_err(|_| "storage_failed")?;
    if !same_project(&db, &turn) {
        return Err("project_not_available");
    }
    let admission = enqueue(db.connection(), &turn, generation())?;
    if admission.state != "queued" {
        return Err("queue_not_resumable");
    }
    if let Some(sequence) = admission.sequence {
        coordinator.notify_journalled(sequence)
    }
    Ok(
        serde_json::json!({"state":"queued","task_id":turn.task_id,"conversation_id":turn.conversation_id}),
    )
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct OwnerAck {
    pub task_id: String,
    pub lease: String,
    pub outcome: String,
    #[serde(default)]
    native_consent: Option<NativeConsent>,
}
impl OwnerAck {
    pub(crate) fn is_native(&self) -> bool {
        self.native_consent.is_some() || self.outcome == "native_status"
    }
}
fn leased_turn(db: &Connection, session: &str, ack: &OwnerAck) -> Result<Turn, &'static str> {
    let row:Option<Vec<u8>>=err(db.query_row("SELECT intent_json FROM ordinary_chat_turn_queue WHERE task_id=?1 AND state='leased' AND lease=?2 AND owner_session=?3 AND lease_expires>?4 AND generation=?5",params![ack.task_id,ack.lease,session,current_time(),generation()],|r|r.get(0)).optional())?;
    serde_json::from_slice(&row.ok_or("queue_lease_stale")?).map_err(|_| "storage_failed")
}
pub(crate) async fn owner_ack(
    journal: &crate::EventJournal,
    coordinator: &crate::TaskCoordinator,
    session: &str,
    ack: OwnerAck,
    bridge: &crate::IpcBridge,
    supports_signed: bool,
    supports_selected_followup: bool,
) -> Result<serde_json::Value, &'static str> {
    if ack.outcome == "native_status" {
        #[cfg(windows)]
        return native_status(journal, session, &ack).await;
        #[cfg(not(windows))]
        return Err("antigravity_native_execution_unavailable");
    }
    if !matches!(ack.outcome.as_str(), "reserved" | "policy_changed") {
        return Err("invalid_request");
    }
    let (turn, ids) = {
        let db = journal.database().lock().await;
        let turn = leased_turn(db.connection(), session, &ack)?;
        let ids = legacy_ready(db.connection(), &turn)?;
        (turn, ids)
    };
    let mut active = false;
    if let Some(ids) = ids.as_ref() {
        for id in ids {
            if coordinator.has_active_task(id).await {
                active = true;
                break;
            }
        }
    }
    let db = journal.database().lock().await;
    if leased_turn(db.connection(), session, &ack)? != turn {
        return Err("queue_lease_stale");
    }
    if turn.signed_authority.as_ref().is_some_and(|authority| {
        !supports_signed
            || (crate::local_assistant_selected_seed::seed(&authority.origin_task_id).is_some()
                && !supports_selected_followup)
    }) {
        return Err("permission_denied");
    }
    if ack.outcome != "reserved"
        || !same_project(&db, &turn)
        || !followup_lineage_valid(db.connection(), &turn)
        || !bridge.signed_followup_gateway_current(&turn)
        || active
        || ids.is_none()
        || legacy_ready(db.connection(), &turn)? != ids
    {
        pause(db.connection(), coordinator, &turn, "owner_policy_changed")?;
        return Ok(serde_json::json!({"state":"paused","task_id":turn.task_id}));
    }
    if native_route(&turn) {
        if !native_owner_v2_available() || !journal.owner_shell_is_live(session) {
            pause(
                db.connection(),
                coordinator,
                &turn,
                "antigravity_native_execution_unavailable",
            )?;
            return Err("antigravity_native_execution_unavailable");
        }
        // No generic coordinator dispatch may accept a native task.
        // The native adapter owns admission, process generation and outcome.
        drop(db);
        #[cfg(windows)]
        return native_owner_dispatch(journal, coordinator, turn, session, ack).await;
        #[cfg(not(windows))]
        return Err("antigravity_native_execution_unavailable");
    }
    if ack.native_consent.is_some() {
        return Err("invalid_request");
    }
    match dispatch(db.connection(), coordinator, &turn, &ack.lease, session) {
        Ok(dispatched) => Ok(
            serde_json::json!({"state":if dispatched{"dispatched"}else{"rejected"},"task_id":turn.task_id}),
        ),
        Err(error) => {
            pause(
                db.connection(),
                coordinator,
                &turn,
                "queue_dispatch_unavailable",
            )?;
            Err(error)
        }
    }
}

#[cfg(windows)]
async fn native_status(
    journal: &crate::EventJournal,
    session: &str,
    ack: &OwnerAck,
) -> Result<serde_json::Value, &'static str> {
    if !native_owner_v2_available() || !journal.owner_shell_is_live(session) {
        return Err("permission_denied");
    }
    let consent = ack
        .native_consent
        .as_ref()
        .ok_or("native_consent_required")?;
    let db = journal.database().lock().await;
    if !journal.owner_shell_is_live(session) {
        return Err("permission_denied");
    }
    let row:Option<(String,Option<String>,String)>=err(db.connection().query_row(
       "SELECT state,terminal_code,generation FROM ordinary_native_effect WHERE task_id=?1 AND scope_digest=?2 AND confirmation_id=?3 AND lease=?4",
        params![ack.task_id,consent.scope_digest,consent.confirmation_id,ack.lease],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional())?;
    let Some((state, code, owner)) = row else {
        let safe:bool=err(db.connection().query_row("SELECT EXISTS(SELECT 1 FROM ordinary_native_scope s JOIN ordinary_chat_turn_queue q USING(task_id)
          WHERE s.task_id=?1 AND s.scope_digest=?2 AND s.state='prepared' AND (q.state IN ('paused','rejected') OR
            (q.state='leased' AND q.lease=?3 AND (q.lease_expires<=?4 OR q.generation<>?5))))",
          params![ack.task_id,consent.scope_digest,ack.lease,current_time(),generation()],|r|r.get(0)))?;
        if safe {
            return Ok(
                serde_json::json!({"state":"not_dispatched","task_id":ack.task_id,"scope_digest":consent.scope_digest,"confirmation_id":consent.confirmation_id,"cleanup_verified":true,"core_restarted":false}),
            );
        }
        return Err("native_effect_unavailable");
    };
    // A Core restart cannot prove an earlier native Job's quiescence.
    // Only persisted terminal/known-cleanup unknown can release the Main lock.
    let cleanup_verified = state == "terminal"
        || (state == "unknown"
            && code.as_deref() == Some("native_cleanup_verified_effect_unknown"));
    Ok(
        serde_json::json!({"state":state,"task_id":ack.task_id,"scope_digest":consent.scope_digest,
        "confirmation_id":consent.confirmation_id,"cleanup_verified":cleanup_verified,"core_restarted":owner!=generation()}),
    )
}

#[cfg(windows)]
async fn native_owner_dispatch(
    journal: &crate::EventJournal,
    coordinator: &crate::TaskCoordinator,
    turn: Turn,
    session: &str,
    ack: OwnerAck,
) -> Result<serde_json::Value, &'static str> {
    if !native_owner_v2_available() {
        return Err("antigravity_native_execution_unavailable");
    }
    let consent = ack
        .native_consent
        .as_ref()
        .ok_or("native_consent_required")?;
    // The global owner-effect gate is held by the native worker through
    // actual process quiescence and durable result. Never wait for it with
    // the SQLite mutex held.
    let gate = tokio::time::timeout(
        std::time::Duration::from_secs(2),
        journal.owner_effect_gate().lock_owned(),
    )
    .await
    .map_err(|_| "effect_busy")?;
    let cancel = coordinator
        .reserve_native_turn(&turn.task_id)
        .await
        .ok_or("effect_busy")?;
    let claim_result = async {
        let db = journal.database().lock().await;
        if cancel.is_cancelled() || !journal.owner_shell_is_live(session) || !same_project(&db, &turn)
            || leased_turn(db.connection(), session, &ack)? != turn
            || legacy_ready(db.connection(), &turn)?.is_none() {
            return Err("native_consent_changed");
        }
        let draft = crate::conversation_event_log::user_message_draft(&turn.prompt).map_err(|_|"invalid_request")?;
        let tx = err(Transaction::new_unchecked(db.connection(), TransactionBehavior::Immediate))?;
        let (scope, _) = native_scope(&tx, &turn)?;
        if !native_chat_head_matches(&tx, &turn, &scope, true)? {
            return Err("native_chat_changed");
        }
        if crate::local_assistant_chat_lifecycle::admission_fenced(&tx,Some(&turn.conversation_id),&turn.task_id).map_err(|_|"storage_failed")? {
            return Err("chat_lifecycle_fenced");
        }
        if err(tx.execute("UPDATE ordinary_chat_turn_queue SET state='claimed' WHERE task_id=?1 AND state='leased' AND generation=?2 AND lease=?3 AND owner_session=?4 AND lease_expires>?5
           AND NOT EXISTS(SELECT 1 FROM ordinary_chat_turn_queue ahead WHERE ahead.conversation_id=?6 AND ahead.ordinal<
           (SELECT ordinal FROM ordinary_chat_turn_queue WHERE task_id=?1) AND ahead.state NOT IN ('settled','rejected'))",
           params![turn.task_id,generation(),ack.lease,session,current_time(),turn.conversation_id]))? != 1 { return Err("queue_conflict"); }
        let ticket = consume_native_confirmation(&tx, &turn, session, &ack.lease, consent)?;
        let workspace_id = crate::task_memory::project_scope_id(&turn.workspace_path);
        let accepted = audit::accept_message_in_transaction(&tx,audit::AcceptMessageInput {
            conversation_id:&turn.conversation_id, workspace_id:&workspace_id,
            task_id:&turn.task_id,client_message_id:&turn.client_message_id,
            authoritative_payload:&draft.authoritative_payload,renderer_payload:&draft.renderer_payload,
            content_hash:&ticket.scope.prompt_digest,timestamp_ms:current_time(),
        }).map_err(|_|"conversation_accept_failed")?;
        if accepted.deduplicated || accepted.task_id != turn.task_id
             || !audit::claim_message_dispatch(&tx,&turn.conversation_id,&turn.client_message_id).map_err(|_|"conversation_accept_failed")? {
            return Err("conversation_accept_failed");
        }
        let renderer=crate::conversation_event_log::renderer_event(&accepted.event).map_err(|_|"storage_failed")?;
        let payload=serde_json::to_vec(&renderer).map_err(|_|"storage_failed")?;
        let sequence=LocalDatabase::append_event_in_transaction(&tx,&turn.task_id,"conversation.event",&payload).map_err(|_|"storage_failed")?;
        err(tx.execute("INSERT INTO ordinary_native_effect(task_id,scope_digest,confirmation_id,owner_session,lease,generation,state) VALUES(?1,?2,?3,?4,?5,?6,'launch_unknown')",
            params![turn.task_id,consent.scope_digest,ticket.confirmation_id,session,ack.lease,generation()]))?;
        if err(tx.execute("UPDATE ordinary_chat_turn_queue SET state='dispatch_unknown',intent_json=X'' WHERE task_id=?1 AND state='claimed'",[&turn.task_id]))? != 1 {
            return Err("queue_conflict");
        }
        if cancel.is_cancelled() || !journal.owner_shell_is_live(session) { return Err("native_consent_changed"); }
        err(tx.commit())?;
        coordinator.notify_journalled(sequence.max(0) as u64);
        Ok(NativeCommittedTurn { turn:turn.clone(), ticket,scope_digest:consent.scope_digest.clone(),owner_session:session.into(),lease:ack.lease.clone(),
            deadline:std::time::Instant::now()+std::time::Duration::from_secs(20) })
    }.await;
    let committed = match claim_result {
        Ok(ticket) => ticket,
        Err(error) => {
            coordinator.release_native_turn(&turn.task_id).await;
            return Err(error);
        }
    };
    let task = turn.task_id.clone();
    let worker_coordinator = coordinator.clone();
    let worker_journal = journal.clone();
    tokio::spawn(async move {
        let _owned_gate = gate;
        let result = crate::antigravity_acp_transport::execute_committed_native(
            &worker_journal,
            &committed,
            &cancel,
        )
        .await;
        let durable =
            finish_native_effect(&worker_journal, &worker_coordinator, &committed, result).await;
        // An unknown cleanup or durable failure retains the coordinator
        // blocker. A caller cannot mistake a failed write for successful drain.
        if durable {
            worker_coordinator
                .release_native_turn(&committed.turn.task_id)
                .await;
        } else {
            std::future::pending::<()>().await;
        }
    });
    Ok(serde_json::json!({"state":"dispatch_unknown","task_id":task}))
}

// This marker is a private durable one-use launch reservation, not an actual
// process generation or evidence that CreateProcess succeeded. It must be
// replaced only by the exact process/session prompt claim.
const NATIVE_LAUNCH_CLAIMED: &str = "native_launch_claimed";

fn claim_native_launch_tx(
    tx: &Transaction<'_>,
    task_id: &str,
    scope_digest: &str,
    confirmation_id: &str,
    owner_session: &str,
    lease: &str,
) -> Result<bool, &'static str> {
    let changed = err(tx.execute(
        "UPDATE ordinary_native_effect SET process_generation=?7
         WHERE task_id=?1 AND scope_digest=?2 AND confirmation_id=?3
          AND owner_session=?4 AND lease=?5 AND generation=?6
          AND state='launch_unknown' AND process_generation IS NULL AND acp_session IS NULL AND rpc_id IS NULL
          AND EXISTS(SELECT 1 FROM ordinary_native_scope s JOIN ordinary_chat_turn_queue q USING(task_id)
            WHERE s.task_id=?1 AND s.scope_digest=?2 AND s.confirmation_id=?3
              AND s.owner_session=?4 AND s.lease=?5 AND s.state='consumed'
              AND q.state='dispatch_unknown' AND q.generation=?6
              AND q.owner_session=?4 AND q.lease=?5 AND q.intent_digest=s.intent_digest)",
        params![task_id, scope_digest, confirmation_id, owner_session, lease, generation(), NATIVE_LAUNCH_CLAIMED],
    ))?;
    Ok(changed == 1)
}

#[cfg(windows)]
impl NativeCommittedTurn {
    pub(crate) async fn claim_launch(&self, journal: &crate::EventJournal) -> bool {
        if std::time::Instant::now() >= self.deadline
            || !journal.owner_shell_is_live(&self.owner_session)
        {
            return false;
        }
        let db = journal.database().lock().await;
        if std::time::Instant::now() >= self.deadline
            || !journal.owner_shell_is_live(&self.owner_session)
            || !same_project(&db, &self.turn)
        {
            return false;
        }
        let Ok(tx) = Transaction::new_unchecked(db.connection(), TransactionBehavior::Immediate)
        else {
            return false;
        };
        if crate::local_assistant_chat_lifecycle::admission_fenced(
            &tx,
            Some(&self.turn.conversation_id),
            &self.turn.task_id,
        )
        .unwrap_or(true)
        {
            return false;
        }
        matches!(
            claim_native_launch_tx(
                &tx,
                &self.turn.task_id,
                &self.scope_digest,
                &self.ticket.confirmation_id,
                &self.owner_session,
                &self.lease,
            ),
            Ok(true)
        ) && journal.owner_shell_is_live(&self.owner_session)
            && std::time::Instant::now() < self.deadline
            && tx.commit().is_ok()
    }

    pub(crate) async fn live(&self, journal: &crate::EventJournal) -> bool {
        if !journal.owner_shell_is_live(&self.owner_session) {
            return false;
        }
        let db = journal.database().lock().await;
        same_project(&db,&self.turn) && journal.owner_shell_is_live(&self.owner_session)
        && !crate::local_assistant_chat_lifecycle::admission_fenced(db.connection(),Some(&self.turn.conversation_id),&self.turn.task_id).unwrap_or(true)
        && db.connection().query_row("SELECT EXISTS(SELECT 1 FROM ordinary_native_effect e JOIN ordinary_native_scope s USING(task_id)
          JOIN ordinary_chat_turn_queue q USING(task_id)
          WHERE e.task_id=?1 AND e.scope_digest=?2 AND e.confirmation_id=?3 AND e.owner_session=?4 AND e.lease=?5 AND e.generation=?6
            AND e.state IN ('launch_unknown','prompt_unknown') AND s.state='consumed' AND s.scope_digest=e.scope_digest AND s.confirmation_id=e.confirmation_id
            AND s.owner_session=e.owner_session AND s.lease=e.lease AND s.intent_digest=q.intent_digest
            AND q.state='dispatch_unknown' AND q.generation=e.generation AND q.owner_session=e.owner_session AND q.lease=e.lease)",
            params![self.turn.task_id,self.scope_digest,self.ticket.confirmation_id,self.owner_session,self.lease,generation()],|r|r.get::<_,bool>(0)).unwrap_or(false)
    }

    pub(crate) async fn claim_prompt(
        &self,
        journal: &crate::EventJournal,
        process: &str,
        acp: &str,
        rpc: u64,
    ) -> bool {
        if rpc != 5
            || process == NATIVE_LAUNCH_CLAIMED
            || process.is_empty()
            || process.len() > 128
            || acp.is_empty()
            || acp.len() > 128
            || process.chars().any(char::is_control)
            || acp.chars().any(char::is_control)
            || !self.live(journal).await
        {
            return false;
        }
        let db = journal.database().lock().await;
        if !journal.owner_shell_is_live(&self.owner_session) || !same_project(&db, &self.turn) {
            return false;
        }
        let Ok(tx) = Transaction::new_unchecked(db.connection(), TransactionBehavior::Immediate)
        else {
            return false;
        };
        if crate::local_assistant_chat_lifecycle::admission_fenced(
            &tx,
            Some(&self.turn.conversation_id),
            &self.turn.task_id,
        )
        .unwrap_or(true)
        {
            return false;
        }
        let changed=tx.execute("UPDATE ordinary_native_effect SET state='prompt_unknown',process_generation=?7,acp_session=?8,rpc_id=5
          WHERE task_id=?1 AND scope_digest=?2 AND confirmation_id=?3 AND owner_session=?4 AND lease=?5 AND generation=?6 AND state='launch_unknown'
          AND process_generation=?9 AND acp_session IS NULL AND rpc_id IS NULL
          AND EXISTS(SELECT 1 FROM ordinary_native_scope s JOIN ordinary_chat_turn_queue q USING(task_id)
            WHERE s.task_id=?1 AND s.scope_digest=?2 AND s.confirmation_id=?3 AND s.state='consumed'
              AND s.owner_session=?4 AND s.lease=?5 AND s.intent_digest=q.intent_digest
              AND q.state='dispatch_unknown' AND q.owner_session=?4 AND q.lease=?5 AND q.generation=?6)",
            params![self.turn.task_id,self.scope_digest,self.ticket.confirmation_id,self.owner_session,self.lease,generation(),process,acp,NATIVE_LAUNCH_CLAIMED]);
        matches!(changed, Ok(1))
            && journal.owner_shell_is_live(&self.owner_session)
            && tx.commit().is_ok()
    }
}

#[cfg(windows)]
async fn finish_native_effect(
    journal: &crate::EventJournal,
    coordinator: &crate::TaskCoordinator,
    ticket: &NativeCommittedTurn,
    result: crate::antigravity_acp_transport::NativeTurnResult,
) -> bool {
    use crate::antigravity_acp_transport::NativeTurnResult;
    let (state, code, text, known, prompt_dispatched, cleanup_unknown) = match result {
        NativeTurnResult::Terminal { text, code } => {
            ("terminal", code, Some(text), true, true, false)
        }
        NativeTurnResult::Refused(code) => ("terminal", code, None, true, false, false),
        // Persist an explicit cleanup outcome, not the absence of a particular
        // failure code. No unknown path may imply cleanup success by default.
        NativeTurnResult::Unknown {
            cleanup_unconfirmed,
            ..
        } => (
            "unknown",
            if cleanup_unconfirmed {
                "native_cleanup_unconfirmed"
            } else {
                "native_cleanup_verified_effect_unknown"
            },
            None,
            false,
            false,
            cleanup_unconfirmed,
        ),
    };
    let db = journal.database().lock().await;
    let result = (|| -> Result<u64, &'static str> {
        let tx = err(Transaction::new_unchecked(
            db.connection(),
            TransactionBehavior::Immediate,
        ))?;
        let source_state: String=err(tx.query_row("SELECT state FROM ordinary_native_effect WHERE task_id=?1 AND scope_digest=?2 AND confirmation_id=?3 AND owner_session=?4 AND lease=?5 AND generation=?6",
            params![ticket.turn.task_id,ticket.scope_digest,ticket.ticket.confirmation_id,ticket.owner_session,ticket.lease,generation()],|r|r.get(0)))?;
        if (prompt_dispatched && source_state != "prompt_unknown")
            || (!prompt_dispatched && known && source_state != "launch_unknown")
            || !matches!(source_state.as_str(), "prompt_unknown" | "launch_unknown")
        {
            return Err("native_effect_changed");
        }
        if err(tx.execute("UPDATE ordinary_native_effect SET state=?7,terminal_code=?8 WHERE task_id=?1 AND scope_digest=?2 AND confirmation_id=?3 AND owner_session=?4 AND lease=?5 AND generation=?6 AND state=?9",
            params![ticket.turn.task_id,ticket.scope_digest,ticket.ticket.confirmation_id,ticket.owner_session,ticket.lease,generation(),state,code,source_state]))?!=1{
            return Err("native_effect_changed");
        }
        let mut sequence = 0;
        if known {
            audit::finish_message_dispatch(
                &tx,
                &ticket.turn.conversation_id,
                &ticket.turn.client_message_id,
                prompt_dispatched,
            )
            .map_err(|_| "storage_failed")?;
            if err(tx.execute("UPDATE ordinary_chat_turn_queue SET state=?2 WHERE task_id=?1 AND state='dispatch_unknown' AND generation=?3",
               params![ticket.turn.task_id,if prompt_dispatched{"settled"}else{"rejected"},generation()]))?!=1 {
                return Err("queue_conflict");
            }
        }
        if let Some(text) = text {
            let payload=serde_json::to_vec(&serde_json::json!({"final_message":text,"terminal_status":if code=="native_completed"{"success"}else{"partial"}})).map_err(|_|"storage_failed")?;
            let mut drafts =
                crate::conversation_event_log::project_core_event("task.completed", &payload)
                    .map_err(|_| "storage_failed")?;
            if code == "native_cancelled" {
                drafts.retain(|draft| draft.kind == "assistant_message_finalized");
                drafts.extend(
                    crate::conversation_event_log::project_core_event("task.stopped", &payload)
                        .map_err(|_| "storage_failed")?,
                );
            }
            let workspace_id = crate::task_memory::project_scope_id(&ticket.turn.workspace_path);
            for draft in drafts {
                let event = audit::append_event_in_transaction(
                    &tx,
                    audit::NewConversationEvent {
                        conversation_id: &ticket.turn.conversation_id,
                        workspace_id: &workspace_id,
                        kind: &draft.kind,
                        category: &draft.category,
                        authoritative_payload: &draft.authoritative_payload,
                        renderer_payload: &draft.renderer_payload,
                        correlation_id: Some(&ticket.turn.task_id),
                        causation_id: None,
                        task_id: Some(&ticket.turn.task_id),
                        run_id: None,
                        turn_id: None,
                        client_message_id: None,
                        persistence_class: &draft.persistence_class,
                        sensitivity: &draft.sensitivity,
                        timestamp_ms: current_time(),
                    },
                )
                .map_err(|_| "storage_failed")?;
                let renderer = crate::conversation_event_log::renderer_event(&event)
                    .map_err(|_| "storage_failed")?;
                let bytes = serde_json::to_vec(&renderer).map_err(|_| "storage_failed")?;
                sequence = sequence.max(
                    LocalDatabase::append_event_in_transaction(
                        &tx,
                        &ticket.turn.task_id,
                        "conversation.event",
                        &bytes,
                    )
                    .map_err(|_| "storage_failed")?
                    .max(0) as u64,
                );
            }
        } else {
            // Unknown failure code is not in terminal_safe's retry/settlement
            // whitelist. Reconciliation is required even if the tree drained.
            sequence = event_tx(&tx, &ticket.turn, "task_failed", code)?;
        }
        err(tx.commit())?;
        Ok(sequence)
    })();
    match result {
        Ok(sequence) => {
            coordinator.notify_journalled(sequence);
            !cleanup_unknown
        }
        Err(_) => false,
    }
}

fn dispatch(
    db: &Connection,
    coordinator: &crate::TaskCoordinator,
    turn: &Turn,
    lease: &str,
    session: &str,
) -> Result<bool, &'static str> {
    if native_route(turn) {
        return Err("antigravity_native_execution_unavailable");
    }
    let path = std::path::PathBuf::from(&turn.workspace_path);
    let canonical = path.canonicalize().map_err(|_| "workspace_unavailable")?;
    if canonical.to_str() != Some(&turn.canonical_workspace) || !canonical.is_dir() {
        return Err("workspace_unavailable");
    }
    let draft = crate::conversation_event_log::user_message_draft(&turn.prompt)
        .map_err(|_| "invalid_request")?;
    let tx = err(Transaction::new_unchecked(
        db,
        TransactionBehavior::Immediate,
    ))?;
    if crate::local_assistant_chat_lifecycle::admission_fenced(
        &tx,
        Some(&turn.conversation_id),
        &turn.task_id,
    )
    .map_err(|_| "storage_failed")?
    {
        return Err("chat_lifecycle_fenced");
    }
    if !followup_lineage_valid(&tx, turn)
        || turn.signed_authority.as_ref().is_some_and(|authority| {
            !crate::local_assistant_followup::row_matches(&tx, authority, turn)
        })
    {
        return Err("followup_authority_changed");
    }
    // An actual transaction fence: no duplicate or stale head can dispatch.
    if err(tx.execute("UPDATE ordinary_chat_turn_queue SET state='claimed' WHERE task_id=?1 AND state='leased' AND generation=?2 AND lease=?4 AND owner_session=?5 AND lease_expires>?6
        AND NOT EXISTS(SELECT 1 FROM ordinary_chat_turn_queue ahead WHERE ahead.conversation_id=?3 AND ahead.ordinal<
        (SELECT ordinal FROM ordinary_chat_turn_queue WHERE task_id=?1) AND ahead.state NOT IN ('settled','rejected'))",
        params![turn.task_id,generation(),turn.conversation_id,lease,session,current_time()]))?!=1{return Err("queue_conflict")}
    let workspace_id = crate::task_memory::project_scope_id(&turn.workspace_path);
    let digest = crate::sha256_hex(turn.prompt.as_bytes());
    let accepted = audit::accept_message_in_transaction(
        &tx,
        audit::AcceptMessageInput {
            conversation_id: &turn.conversation_id,
            workspace_id: &workspace_id,
            task_id: &turn.task_id,
            client_message_id: &turn.client_message_id,
            authoritative_payload: &draft.authoritative_payload,
            renderer_payload: &draft.renderer_payload,
            content_hash: &digest,
            timestamp_ms: current_time(),
        },
    )
    .map_err(|_| "conversation_accept_failed")?;
    if accepted.deduplicated
        || accepted.task_id != turn.task_id
        || !audit::claim_message_dispatch(&tx, &turn.conversation_id, &turn.client_message_id)
            .map_err(|_| "conversation_accept_failed")?
    {
        return Err("conversation_accept_failed");
    }
    if let Some(receipt) = turn
        .session_binding
        .as_ref()
        .and_then(|b| b.pinned_workspace.as_ref())
    {
        let bytes = serde_json::to_vec(receipt).map_err(|_| "invalid_workspace_binding")?;
        evohime_local_storage::workspace_sets_store::bind_run(
            &tx,
            &turn.task_id,
            receipt.set_id(),
            turn.workspace_selection_version
                .ok_or("invalid_workspace_binding")?,
            &bytes,
            current_time(),
        )
        .map_err(|_| "invalid_workspace_binding")?;
    }
    let event = crate::conversation_event_log::renderer_event(&accepted.event)
        .map_err(|_| "storage_failed")?;
    let payload = serde_json::to_vec(&event).map_err(|_| "storage_failed")?;
    let sequence = LocalDatabase::append_event_in_transaction(
        &tx,
        &turn.task_id,
        "conversation.event",
        &payload,
    )
    .map_err(|_| "storage_failed")?;
    err(tx.execute("UPDATE ordinary_chat_turn_queue SET state='dispatch_unknown',intent_json=X'' WHERE task_id=?1 AND state='claimed'",[&turn.task_id]))?;
    err(tx.commit())?;
    let result = coordinator.try_dispatch(crate::CoreCommand::StartTask {
        task_id: turn.task_id.clone(),
        prompt: turn.prompt.clone(),
        workspace_root: Some(path),
        hive_project_root: None,
        hive_project_id: None,
        preferred_route_hint: turn.preferred_route_hint.clone(),
        conversation: Some(crate::ConversationTaskContext {
            conversation_id: turn.conversation_id.clone(),
            before_sequence: accepted.event.sequence,
        }),
        goal_id: turn.goal_id.clone(),
        session_binding: turn.session_binding.clone(),
    });
    let tx = err(Transaction::new_unchecked(
        db,
        TransactionBehavior::Immediate,
    ))?;
    audit::finish_message_dispatch(
        &tx,
        &turn.conversation_id,
        &turn.client_message_id,
        result.is_ok(),
    )
    .map_err(|_| "storage_failed")?;
    err(tx.execute("UPDATE ordinary_chat_turn_queue SET state=?2 WHERE task_id=?1 AND state='dispatch_unknown'",
        params![turn.task_id,if result.is_ok(){"dispatched"}else{"rejected"}]))?;
    let failure_sequence = if result.is_err() {
        if turn.signed_authority.is_some() {
            crate::local_assistant_followup::forget_gateway(&turn.task_id);
        }
        Some(event_tx(
            &tx,
            turn,
            "task_failed",
            "queue_dispatch_unavailable",
        )?)
    } else {
        None
    };
    err(tx.commit())?;
    coordinator.notify_journalled(sequence.max(0) as u64);
    if let Some(sequence) = failure_sequence {
        coordinator.notify_journalled(sequence)
    }
    Ok(result.is_ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_chat_context_expiry_is_durable_and_cannot_be_renewed_after_expiration() {
        let dir = tempfile::tempdir().unwrap();
        let db = Connection::open_in_memory().unwrap();
        let canonical_base = dir.path().canonicalize().unwrap();
        let base = canonical_base.as_path();
        let chat_id = "11111111-1111-4111-8111-111111111111";
        let first = ensure_private_chat_context_under(&db, base, chat_id, 10).unwrap();
        let (expires_at, revision, digest): (i64, i64, String) = db
            .query_row(
                "SELECT expires_at,revision,context_digest FROM ordinary_native_chat_contexts WHERE chat_id=?1",
                [chat_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(expires_at, 10 + PRIVATE_CHAT_CONTEXT_TTL_MS);
        assert_eq!(revision, 1);
        assert!(matches!(
            first,
            AuthorityContext::PrivateOrdinaryChat { .. }
        ));

        db.execute(
            "UPDATE ordinary_native_chat_contexts SET expires_at=20 WHERE chat_id=?1",
            [chat_id],
        )
        .unwrap();
        assert_eq!(
            ensure_private_chat_context_under(&db, base, chat_id, 21),
            Err("workspace_unavailable")
        );
        let (still_expired, unchanged_digest): (i64, String) = db
            .query_row(
                "SELECT expires_at,context_digest FROM ordinary_native_chat_contexts WHERE chat_id=?1",
                [chat_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(still_expired, 20);
        assert_eq!(unchanged_digest, digest);
    }

    #[test]
    fn registered_turn_keeps_v2_canonical_bytes() {
        let mut legacy = turn("legacy");
        legacy.session_binding = None;
        let bytes = serde_json::to_string(&legacy).unwrap();
        assert_eq!(
            bytes,
            r#"{"conversation_id":"11111111-1111-4111-8111-111111111111","task_id":"task-legacy","client_message_id":"message-legacy","prompt":"prompt-legacy","workspace_path":"workspace","canonical_workspace":"workspace","project_id":"project","project_version":1,"identity_digest":"digest","preferred_route_hint":"cloud","goal_id":null,"session_binding":null,"workspace_selection_version":null}"#
        );
        legacy.authority_context = AuthorityContext::PrivateOrdinaryChat {
            chat_id: legacy.conversation_id.clone(),
            revision: 1,
            context_digest: "a".repeat(64),
        };
        let private = serde_json::to_string(&legacy).unwrap();
        assert!(private.contains(r#""authority_context":{"kind":"private_ordinary_chat""#));
        assert_ne!(
            crate::sha256_hex(bytes.as_bytes()),
            crate::sha256_hex(private.as_bytes())
        );
    }

    #[test]
    fn private_chat_replacement_cannot_reuse_the_old_authority() {
        let dir = tempfile::tempdir().unwrap();
        let db = LocalDatabase::open(dir.path().join("journal.db")).unwrap();
        let chat_id = "11111111-1111-4111-8111-111111111111";
        let canonical_base = dir.path().canonicalize().unwrap();
        let context = ensure_private_chat_context_under(
            db.connection(),
            &canonical_base,
            chat_id,
            current_time(),
        )
        .unwrap();
        let AuthorityContext::PrivateOrdinaryChat {
            revision,
            context_digest,
            ..
        } = &context
        else {
            panic!("private context expected");
        };
        let root = private_chat_context_path_under(&canonical_base, chat_id).unwrap();
        let mut t = turn("replacement");
        t.conversation_id = chat_id.into();
        t.workspace_path = root.to_str().unwrap().into();
        t.canonical_workspace = root.canonicalize().unwrap().to_str().unwrap().into();
        t.project_id = format!("private-ordinary-chat-{chat_id}");
        t.project_version = *revision;
        t.identity_digest = context_digest.clone();
        t.authority_context = context.clone();
        assert!(same_project_under(&db, &t, &canonical_base));
        std::fs::rename(&root, root.with_extension("old")).unwrap();
        std::fs::create_dir(&root).unwrap();
        assert!(!same_project_under(&db, &t, &canonical_base));
        assert!(ensure_private_chat_context_under(
            db.connection(),
            &canonical_base,
            chat_id,
            current_time()
        )
        .is_err());
    }

    #[test]
    fn private_chat_context_path_is_derived_only_from_a_valid_chat_id() {
        let base = std::env::temp_dir().join("evohime-private-context-test");
        assert_eq!(
            private_chat_context_path_under(&base, "11111111-1111-4111-8111-111111111111"),
            Some(base.join("ordinary-chat-contexts/11111111-1111-4111-8111-111111111111"))
        );
        assert!(private_chat_context_path_under(&base, "../../registered-project").is_none());
        assert!(private_chat_context_path_under(
            Path::new("relative"),
            "11111111-1111-4111-8111-111111111111"
        )
        .is_none());
    }

    #[test]
    fn private_chat_authority_recovers_only_for_its_exact_active_context() {
        let dir = tempfile::tempdir().unwrap();
        let db = LocalDatabase::open(dir.path().join("journal.db")).unwrap();
        let context_root = dir.path().canonicalize().unwrap().join("private-contexts");
        std::fs::create_dir(&context_root).unwrap();
        let chat_id = "11111111-1111-4111-8111-111111111111";
        let context = ensure_private_chat_context_under(
            db.connection(),
            &context_root,
            chat_id,
            current_time(),
        )
        .unwrap();
        let AuthorityContext::PrivateOrdinaryChat {
            revision,
            context_digest,
            ..
        } = &context
        else {
            panic!("private context expected");
        };
        let path = private_chat_context_path_under(&context_root, chat_id)
            .unwrap()
            .to_str()
            .unwrap()
            .to_owned();
        let mut turn = turn("private-context");
        turn.conversation_id = chat_id.into();
        turn.workspace_path = path.clone();
        turn.canonical_workspace = private_chat_directory(&context_root, chat_id, false)
            .unwrap()
            .0
            .to_str()
            .unwrap()
            .to_owned();
        turn.project_id = format!("private-ordinary-chat-{chat_id}");
        turn.project_version = *revision;
        turn.identity_digest = context_digest.clone();
        turn.authority_context = context.clone();
        assert!(same_project_under(&db, &turn, &context_root));

        let mut wrong_chat = turn.clone();
        wrong_chat.conversation_id = "22222222-2222-4222-8222-222222222222".into();
        assert!(!same_project_under(&db, &wrong_chat, &context_root));
        let mut wrong_path = turn.clone();
        wrong_path.workspace_path.push_str("-elsewhere");
        assert!(!same_project_under(&db, &wrong_path, &context_root));

        db.connection()
            .execute(
                "UPDATE ordinary_native_chat_contexts SET expires_at=?2 WHERE chat_id=?1",
                rusqlite::params![chat_id, current_time() - 1],
            )
            .unwrap();
        assert!(!same_project_under(&db, &turn, &context_root));
    }

    fn enqueue_native_fixture(db: &Connection, turn: &Turn) {
        assert!(enqueue(db, turn, generation()).is_err());
        schema(db).unwrap();
        let tx = Transaction::new_unchecked(db, TransactionBehavior::Immediate).unwrap();
        enqueue_inner(&tx, turn, generation()).unwrap();
        tx.commit().unwrap();
    }

    fn turn(n: &str) -> Turn {
        Turn {
            conversation_id: "11111111-1111-4111-8111-111111111111".into(),
            task_id: format!("task-{n}"),
            client_message_id: format!("message-{n}"),
            prompt: format!("prompt-{n}"),
            workspace_path: "workspace".into(),
            canonical_workspace: "workspace".into(),
            project_id: "project".into(),
            project_version: 1,
            identity_digest: "digest".into(),
            authority_context: AuthorityContext::RegisteredProject,
            preferred_route_hint: Some("cloud".into()),
            goal_id: None,
            session_binding: Some(crate::SessionBinding {
                permission_mode: Some(evohime_permissions::PermissionMode::Deny),
                ..Default::default()
            }),
            workspace_selection_version: None,
            signed_authority: None,
        }
    }
    #[cfg(windows)]
    #[test]
    fn native_preflight_scope_changes_reject_and_cannot_replace_staged_evidence() {
        use crate::antigravity_acp_probe::NativePreflightEvidence;
        let dir = tempfile::tempdir().unwrap();
        let db = LocalDatabase::open(dir.path().join("journal.db")).unwrap();
        let c = db.connection();
        let mut turn = turn("native");
        turn.preferred_route_hint = Some("antigravity_native".into());
        turn.canonical_workspace = dir.path().to_str().unwrap().to_owned();
        let binding = turn.session_binding.as_mut().unwrap();
        binding.permission_mode = Some(evohime_permissions::PermissionMode::Allow);
        binding.model = Some("gemini-4-carbon-medium".into());
        let evidence = || NativePreflightEvidence {
            cli_version: "1.6.5".into(),
            executable_path: dir.path().join("agy.exe").to_str().unwrap().to_owned(),
            executable_sha256: "a".repeat(64),
            executable_volume: 1,
            executable_index: 2,
            canonical_cwd: turn.canonical_workspace.clone(),
            cwd_volume: 1,
            cwd_index: 3,
            flat_model: "gemini-4-carbon-medium".into(),
            base_model: "gemini-4-carbon".into(),
            thought_level: "medium".into(),
            mapping_digest: "b".repeat(64),
        };
        let mut wrong = evidence();
        wrong.canonical_cwd.push_str("-other");
        assert!(native_scope_from_preflight(&turn, wrong, &"a".repeat(64), 0).is_err());
        let mut wrong = evidence();
        wrong.flat_model = "gemini-4-neon-medium".into();
        assert!(native_scope_from_preflight(&turn, wrong, &"a".repeat(64), 0).is_err());
        let mut wrong = evidence();
        wrong.thought_level = "high".into();
        assert!(native_scope_from_preflight(&turn, wrong, &"a".repeat(64), 0).is_err());
        let mut wrong = evidence();
        wrong.executable_index = 0;
        assert!(native_scope_from_preflight(&turn, wrong, &"a".repeat(64), 0).is_err());
        enqueue_native_fixture(c, &turn);
        let scope = native_scope_from_preflight(&turn, evidence(), &"a".repeat(64), 0).unwrap();
        stage_native_scope(c, &turn, scope.clone()).unwrap();
        stage_native_scope(c, &turn, scope.clone()).unwrap();
        let mut wrong = scope.clone();
        wrong.executable_sha256 = "c".repeat(64);
        assert!(stage_native_scope(c, &turn, wrong).is_err());
        let mut wrong = scope.clone();
        wrong.cwd_index = "4".into();
        assert!(stage_native_scope(c, &turn, wrong).is_err());
        assert_eq!(native_scope(c, &turn).unwrap().0, scope);
    }

    #[test]
    fn native_v2_real_commit_fences_chat_owner_expiry_and_replay() {
        use crate::antigravity_acp_probe::NativePreflightEvidence;
        let dir = tempfile::tempdir().unwrap();
        let workspace_dir = dir.path().join("project");
        std::fs::create_dir(&workspace_dir).unwrap();
        let workspace = workspace_dir.to_str().unwrap();
        let db = LocalDatabase::open(dir.path().join("journal.db")).unwrap();
        let project_id = format!(
            "shell-project-{}",
            crate::task_memory::project_scope_id(workspace)
        );
        crate::typed_agent_handoff_contract::register_shell_project(
            &db,
            &project_id,
            0,
            serde_json::from_value(serde_json::json!({"title":"Test","workspace_path":workspace}))
                .unwrap(),
        )
        .unwrap();
        let identity = crate::typed_agent_handoff_contract::resolve_project_identity(
            &db.get_project(&project_id).unwrap().unwrap(),
        )
        .unwrap();
        let revision = "a".repeat(64);
        let new_turn = || {
            let mut t = turn("fixture");
            t.conversation_id = uuid::Uuid::new_v4().to_string();
            t.task_id = uuid::Uuid::new_v4().to_string();
            t.client_message_id = uuid::Uuid::new_v4().to_string();
            t.workspace_path = workspace.to_owned();
            t.canonical_workspace = identity.canonical_workspace.clone();
            t.project_id = project_id.clone();
            t.project_version = identity.project_version;
            t.identity_digest = identity.identity_digest.clone();
            t.preferred_route_hint = Some("antigravity_native".into());
            t.session_binding = Some(crate::SessionBinding {
                provider: None,
                profile_id: None,
                model: Some("gemini-4-carbon-medium".into()),
                permission_mode: Some(evohime_permissions::PermissionMode::Allow),
                isolation_mode: crate::IsolationMode::SharedWorkspace,
                reasoning_effort: evohime_model_gateway::ReasoningEffort::from_str_opt("medium"),
                pinned_workspace: None,
            });
            t
        };
        let prepare = |t: &Turn| {
            let evidence = NativePreflightEvidence {
                cli_version: "1.6.7".into(),
                executable_path: dir.path().join("agy.exe").to_str().unwrap().to_owned(),
                executable_sha256: "b".repeat(64),
                executable_volume: 1,
                executable_index: 2,
                canonical_cwd: t.canonical_workspace.clone(),
                cwd_volume: 1,
                cwd_index: 3,
                flat_model: "gemini-4-carbon-medium".into(),
                base_model: "gemini-4-carbon".into(),
                thought_level: "medium".into(),
                mapping_digest: "c".repeat(64),
            };
            persist_native_preparation(
                &db,
                t,
                evidence,
                &revision,
                "owner",
                current_time() + 60_000,
                || true,
            )
            .unwrap()
        };
        let commit = |prepared: &serde_json::Value, rev: &str, owner: &str, live: bool| {
            let input: NativeCommitV2 = serde_json::from_value(serde_json::json!({
                "prepare_id":prepared["prepare_id"], "scope_digest":prepared["scope_digest"],
                "confirmation_id":uuid::Uuid::new_v4().to_string(), "chat_revision":rev
            }))
            .unwrap();
            native_commit_transaction(&db, owner, input, || live)
        };

        let t = new_turn();
        let prepared = prepare(&t);
        assert!(commit(&prepared, &revision, "other", true).is_err());
        assert!(commit(&prepared, &"d".repeat(64), "owner", true).is_err());
        assert!(commit(&prepared, &revision, "owner", false).is_err());
        assert!(commit(&prepared, &revision, "owner", true).is_ok());
        assert!(commit(&prepared, &revision, "owner", true).is_err());
        assert!(native_v2_current(
            db.connection(),
            &t.task_id,
            "owner",
            None,
            prepared["scope_digest"].as_str().unwrap()
        )
        .unwrap());
        let ack = OwnerAck {
            task_id: t.task_id.clone(),
            lease: "lease".into(),
            outcome: "reserved".into(),
            native_consent: None,
        };
        db.connection().execute(
            "UPDATE ordinary_chat_turn_queue SET state='leased',owner_session='owner',lease='lease',lease_expires=?2 WHERE task_id=?1",
            params![t.task_id,current_time()-1],
        ).unwrap();
        assert!(leased_turn(db.connection(), "owner", &ack).is_err());
        db.connection().execute(
            "UPDATE ordinary_chat_turn_queue SET state='dispatch_unknown',lease_expires=?2 WHERE task_id=?1",
            params![t.task_id,current_time()+15_000],
        ).unwrap();
        assert!(leased_turn(db.connection(), "owner", &ack).is_err());
        assert!(commit(&prepared, &revision, "owner", true).is_err());

        let cancelled = prepare(&new_turn());
        cancel_native_preparation(
            &db,
            "owner",
            NativeCancelV2 {
                prepare_id: cancelled["prepare_id"].as_str().unwrap().to_owned(),
                scope_digest: cancelled["scope_digest"].as_str().unwrap().to_owned(),
            },
        )
        .unwrap();
        assert!(commit(&cancelled, &revision, "owner", true).is_err());

        let expired = prepare(&new_turn());
        db.connection()
            .execute(
                "UPDATE ordinary_native_admission_v2 SET expires_at=0 WHERE prepare_id=?1",
                [expired["prepare_id"].as_str().unwrap()],
            )
            .unwrap();
        assert!(commit(&expired, &revision, "owner", true).is_err());

        let changed_turn = new_turn();
        let changed = prepare(&changed_turn);
        let tx =
            Transaction::new_unchecked(db.connection(), TransactionBehavior::Immediate).unwrap();
        event_tx(&tx, &changed_turn, "task_paused", "synthetic").unwrap();
        tx.commit().unwrap();
        assert!(commit(&changed, &revision, "owner", true).is_err());
        let count: i64 = db
            .connection()
            .query_row("SELECT COUNT(*) FROM ordinary_chat_turn_queue", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(count, 1);
    }

    #[test]
    fn native_v2_expired_and_previous_generation_never_authorize() {
        let dir = tempfile::tempdir().unwrap();
        let db = LocalDatabase::open(dir.path().join("journal.db")).unwrap();
        let c = db.connection();
        native_v2_schema(c).unwrap();
        for (task, owner_generation, expires) in [
            ("expired", generation(), current_time() - 1),
            ("old", "previous-core", current_time() + 15000),
        ] {
            c.execute(
                "INSERT INTO ordinary_native_admission_v2
                 (prepare_id,task_id,owner_session,generation,expires_at,turn_json,scope_json,scope_digest,state,confirmation_id)
                 VALUES(?1,?2,'owner',?3,?4,X'',X'','digest','consumed',?5)",
                params![uuid::Uuid::new_v4().to_string(),task,owner_generation,expires,task],
            ).unwrap();
            assert!(!native_v2_current(c, task, "owner", Some(task), "digest").unwrap());
        }
    }

    #[test]
    fn native_receipt_is_exact_single_use_and_transactional() {
        let dir = tempfile::tempdir().unwrap();
        let db = LocalDatabase::open(dir.path().join("journal.db")).unwrap();
        let c = db.connection();
        let mut turn = turn("native");
        turn.preferred_route_hint = Some("antigravity_native".into());
        turn.canonical_workspace = dir.path().to_str().unwrap().to_owned();
        let binding = turn.session_binding.as_mut().unwrap();
        binding.permission_mode = Some(evohime_permissions::PermissionMode::Allow);
        binding.model = Some("gemini-4-carbon-medium".into());
        enqueue_native_fixture(c, &turn);
        native_scope_schema(c).unwrap();
        let intent_digest = crate::sha256_hex(&serde_json::to_vec(&turn).unwrap());
        let scope = NativeScope {
            schema_version: 2,
            task_id: turn.task_id.clone(),
            chat_id: turn.conversation_id.clone(),
            chat_revision: "a".repeat(64),
            chat_sequence: 0,
            cli_version: "1.6.5".into(),
            client_message_id: turn.client_message_id.clone(),
            project_id: turn.project_id.clone(),
            project_version: turn.project_version,
            identity_digest: turn.identity_digest.clone(),
            prompt_digest: crate::sha256_hex(turn.prompt.as_bytes()),
            intent_digest: intent_digest.clone(),
            executable_path: dir.path().join("agy.exe").to_str().unwrap().to_owned(),
            executable_sha256: "a".repeat(64),
            executable_volume: 1,
            executable_index: "2".into(),
            canonical_cwd: turn.canonical_workspace.clone(),
            cwd_volume: 1,
            cwd_index: "3".into(),
            flat_model: "gemini-4-carbon-medium".into(),
            base_model: "gemini-4-carbon".into(),
            thought_level: Some("medium".into()),
            selected_effort: None,
            mapping_digest: "b".repeat(64),
            native_mode: "default".into(),
            authority: "ambient_windows_user".into(),
            authority_context_kind: None,
            authority_context_id: None,
            authority_context_revision: None,
            authority_context_digest: None,
        };
        // V3 must survive the same durable scope readback as V2.
        let mut private_turn = turn.clone();
        private_turn.task_id = "task-private-scope".into();
        private_turn.authority_context = AuthorityContext::PrivateOrdinaryChat {
            chat_id: private_turn.conversation_id.clone(),
            revision: private_turn.project_version,
            context_digest: private_turn.identity_digest.clone(),
        };
        let mut private_scope = scope.clone();
        private_scope.schema_version = 3;
        private_scope.task_id = private_turn.task_id.clone();
        private_scope.intent_digest =
            crate::sha256_hex(&serde_json::to_vec(&private_turn).unwrap());
        private_scope.authority_context_kind = Some("private_ordinary_chat".into());
        private_scope.authority_context_id = Some(private_turn.conversation_id.clone());
        private_scope.authority_context_revision = Some(private_turn.project_version);
        private_scope.authority_context_digest = Some(private_turn.identity_digest.clone());
        let private_bytes = serde_json::to_vec(&private_scope).unwrap();
        let private_hash = crate::sha256_hex(&private_bytes);
        c.execute(
            "INSERT INTO ordinary_native_scope(task_id,scope_json,scope_digest,intent_digest,state) VALUES(?1,?2,?3,?4,'prepared')",
            params![private_turn.task_id, private_bytes, private_hash, private_scope.intent_digest],
        ).unwrap();
        assert_eq!(native_scope(c, &private_turn).unwrap().0, private_scope);
        let mut changed = private_turn.clone();
        changed.authority_context = AuthorityContext::RegisteredProject;
        assert!(native_scope(c, &changed).is_err());

        let bytes = serde_json::to_vec(&scope).unwrap();
        let digest = crate::sha256_hex(&bytes);
        c.execute("INSERT INTO ordinary_native_scope(task_id,scope_json,scope_digest,intent_digest,state) VALUES(?1,?2,?3,?4,'prepared')",
            params![turn.task_id,bytes,digest,intent_digest]).unwrap();
        c.execute("UPDATE ordinary_chat_turn_queue SET state='claimed',owner_session='owner',lease='lease',lease_expires=?2 WHERE task_id=?1",
            params![turn.task_id,current_time()+15000]).unwrap();
        let consent = NativeConsent {
            scope_digest: digest,
            confirmation_id: uuid::Uuid::new_v4().to_string(),
        };
        native_v2_schema(c).unwrap();
        c.execute(
            "INSERT INTO ordinary_native_admission_v2
             (prepare_id,task_id,owner_session,generation,expires_at,turn_json,scope_json,scope_digest,state,confirmation_id)
             VALUES(?1,?2,'owner',?3,?4,X'',X'',?5,'consumed',?6)",
            params![uuid::Uuid::new_v4().to_string(),turn.task_id,generation(),current_time()+15000,
                consent.scope_digest,consent.confirmation_id],
        ).unwrap();
        assert!(!native_v2_current(
            c,
            &turn.task_id,
            "other",
            Some(&consent.confirmation_id),
            &consent.scope_digest
        )
        .unwrap());
        assert!(!native_v2_current(
            c,
            &turn.task_id,
            "owner",
            Some("other"),
            &consent.scope_digest
        )
        .unwrap());
        assert!(!native_v2_current(
            c,
            &turn.task_id,
            "owner",
            Some(&consent.confirmation_id),
            "other"
        )
        .unwrap());
        {
            let tx = Transaction::new_unchecked(c, TransactionBehavior::Immediate).unwrap();
            assert!(consume_native_confirmation(&tx, &turn, "other", "lease", &consent).is_err());
            assert!(consume_native_confirmation(&tx, &turn, "owner", "other", &consent).is_err());
            let receipt =
                consume_native_confirmation(&tx, &turn, "owner", "lease", &consent).unwrap();
            assert_eq!(receipt.scope, scope);
            assert!(consume_native_confirmation(&tx, &turn, "owner", "lease", &consent).is_err());
            // Rollback: native adapter cannot mint merely by asserting it launched.
        }
        let tx = Transaction::new_unchecked(c, TransactionBehavior::Immediate).unwrap();
        assert!(consume_native_confirmation(&tx, &turn, "owner", "lease", &consent).is_ok());
        tx.commit().unwrap();
        let tx = Transaction::new_unchecked(c, TransactionBehavior::Immediate).unwrap();
        assert!(consume_native_confirmation(&tx, &turn, "owner", "lease", &consent).is_err());
        drop(tx);
        c.execute(
            "INSERT INTO ordinary_native_effect(task_id,scope_digest,confirmation_id,owner_session,lease,generation,state)
             VALUES(?1,?2,?3,'owner','lease',?4,'launch_unknown')",
            params![turn.task_id,consent.scope_digest,consent.confirmation_id,generation()],
        ).unwrap();
        c.execute(
            "UPDATE ordinary_chat_turn_queue SET state='dispatch_unknown' WHERE task_id=?1",
            [&turn.task_id],
        )
        .unwrap();
        {
            let tx = Transaction::new_unchecked(c, TransactionBehavior::Immediate).unwrap();
            assert!(!claim_native_launch_tx(
                &tx,
                &turn.task_id,
                &consent.scope_digest,
                &consent.confirmation_id,
                "other",
                "lease"
            )
            .unwrap());
            assert!(!claim_native_launch_tx(
                &tx,
                &turn.task_id,
                &consent.scope_digest,
                &consent.confirmation_id,
                "owner",
                "other"
            )
            .unwrap());
            assert!(!claim_native_launch_tx(
                &tx,
                &turn.task_id,
                "wrong",
                &consent.confirmation_id,
                "owner",
                "lease"
            )
            .unwrap());
            assert!(!claim_native_launch_tx(
                &tx,
                &turn.task_id,
                &consent.scope_digest,
                "wrong",
                "owner",
                "lease"
            )
            .unwrap());
            assert!(claim_native_launch_tx(
                &tx,
                &turn.task_id,
                &consent.scope_digest,
                &consent.confirmation_id,
                "owner",
                "lease"
            )
            .unwrap());
            assert!(!claim_native_launch_tx(
                &tx,
                &turn.task_id,
                &consent.scope_digest,
                &consent.confirmation_id,
                "owner",
                "lease"
            )
            .unwrap());
            // Uncommitted/ambiguous reservations cannot mint a permit.
        }
        let tx = Transaction::new_unchecked(c, TransactionBehavior::Immediate).unwrap();
        assert!(claim_native_launch_tx(
            &tx,
            &turn.task_id,
            &consent.scope_digest,
            &consent.confirmation_id,
            "owner",
            "lease"
        )
        .unwrap());
        tx.commit().unwrap();
        let tx = Transaction::new_unchecked(c, TransactionBehavior::Immediate).unwrap();
        assert!(!claim_native_launch_tx(
            &tx,
            &turn.task_id,
            &consent.scope_digest,
            &consent.confirmation_id,
            "owner",
            "lease"
        )
        .unwrap());
        let marker: String = tx
            .query_row(
                "SELECT process_generation FROM ordinary_native_effect WHERE task_id=?1",
                [&turn.task_id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(marker, NATIVE_LAUNCH_CLAIMED);
    }
    #[test]
    fn exact_queue_idempotency_fifo_and_restart_explicit_resume() {
        let dir = tempfile::tempdir().unwrap();
        let db = LocalDatabase::open(dir.path().join("journal.db")).unwrap();
        let c = db.connection();
        let first = turn("one");
        let second = turn("two");
        assert_eq!(enqueue(c, &first, "owner-one").unwrap().state, "queued");
        assert!(enqueue(c, &first, "owner-one").unwrap().sequence.is_none());
        let mut conflict = first.clone();
        conflict.prompt = "different".into();
        assert_eq!(
            enqueue(c, &conflict, "owner-one"),
            Err("idempotency_conflict")
        );
        assert_eq!(enqueue(c, &second, "owner-one").unwrap().state, "queued");
        assert!(matches!(
            inspect(c, &first, "owner-one").unwrap(),
            Step::CheckLegacy(_)
        ));
        assert!(matches!(
            inspect(c, &second, "owner-one").unwrap(),
            Step::Wait
        ));
        // No queued user prompt has entered actual model conversation history.
        let count: i64 = c
            .query_row(
                "SELECT COUNT(*) FROM conversation_log_client_messages",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(count, 0);
        assert!(matches!(
            inspect(c, &first, "owner-two").unwrap(),
            Step::Stop
        ));
        assert!(enqueue(c, &first, "owner-two").unwrap().sequence.is_some());
        assert!(matches!(
            inspect(c, &second, "owner-two").unwrap(),
            Step::Stop
        ));
        c.execute(
            "UPDATE ordinary_chat_turn_queue SET state='dispatch_unknown' WHERE task_id=?1",
            [&first.task_id],
        )
        .unwrap();
        assert_eq!(
            enqueue(c, &first, "owner-two").unwrap().state,
            "dispatch_unknown"
        );
        assert!(enqueue(c, &second, "owner-two").unwrap().sequence.is_some());
        assert!(matches!(
            inspect(c, &second, "owner-two").unwrap(),
            Step::Wait
        ));
    }
    #[test]
    fn only_exact_terminal_outcome_unblocks_next() {
        let dir = tempfile::tempdir().unwrap();
        let db = LocalDatabase::open(dir.path().join("journal.db")).unwrap();
        let c = db.connection();
        let first = turn("one");
        let second = turn("two");
        enqueue(c, &first, "owner").unwrap();
        enqueue(c, &second, "owner").unwrap();
        c.execute(
            "UPDATE ordinary_chat_turn_queue SET state='dispatched' WHERE task_id=?1",
            [&first.task_id],
        )
        .unwrap();
        let tx = c.unchecked_transaction().unwrap();
        let payload = br#"{"terminal_status":"waiting_for_ci"}"#;
        audit::append_event_in_transaction(
            &tx,
            audit::NewConversationEvent {
                conversation_id: &first.conversation_id,
                workspace_id: &crate::task_memory::project_scope_id(&first.workspace_path),
                kind: "task_completed",
                category: "task",
                authoritative_payload: payload,
                renderer_payload: payload,
                correlation_id: None,
                causation_id: None,
                task_id: Some(&first.task_id),
                run_id: None,
                turn_id: None,
                client_message_id: None,
                persistence_class: "durable",
                sensitivity: "internal",
                timestamp_ms: 1,
            },
        )
        .unwrap();
        tx.commit().unwrap();
        assert!(matches!(inspect(c, &second, "owner").unwrap(), Step::Wait));
        let tx = c.unchecked_transaction().unwrap();
        let payload = br#"{"terminal_status":"partial"}"#;
        audit::append_event_in_transaction(
            &tx,
            audit::NewConversationEvent {
                conversation_id: &first.conversation_id,
                workspace_id: &crate::task_memory::project_scope_id(&first.workspace_path),
                kind: "task_completed",
                category: "task",
                authoritative_payload: payload,
                renderer_payload: payload,
                correlation_id: None,
                causation_id: None,
                task_id: Some(&first.task_id),
                run_id: None,
                turn_id: None,
                client_message_id: None,
                persistence_class: "durable",
                sensitivity: "internal",
                timestamp_ms: 2,
            },
        )
        .unwrap();
        tx.commit().unwrap();
        assert!(matches!(
            inspect(c, &second, "owner").unwrap(),
            Step::CheckPredecessor(_)
        ));
        settle(c, &first.conversation_id, &first.task_id).unwrap();
        assert!(matches!(
            inspect(c, &second, "owner").unwrap(),
            Step::CheckLegacy(_)
        ));
    }
}
