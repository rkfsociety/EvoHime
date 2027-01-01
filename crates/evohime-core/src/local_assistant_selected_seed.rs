//! Immutable signed ordinary seed configuration. The public route handle is
//! process-generation metadata; only an admitted row plus a live guarded
//! gateway witness can authorize a model dispatch.
use evohime_local_storage::{domains::audit, LocalDatabase};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// Permission level requested for an ordinary owner-authorized chat.
/// Read-only is the legacy default and is omitted from signed JSON so old
/// clients retain their original canonical intent digest.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum PermissionSelection {
    #[default]
    ReadOnly,
    Ask,
    Full,
}

impl PermissionSelection {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::ReadOnly => "read_only",
            Self::Ask => "ask",
            Self::Full => "full",
        }
    }

    pub(crate) fn core_mode(self) -> evohime_permissions::PermissionMode {
        match self {
            Self::ReadOnly => evohime_permissions::PermissionMode::Deny,
            Self::Ask => evohime_permissions::PermissionMode::Ask,
            Self::Full => evohime_permissions::PermissionMode::Allow,
        }
    }

    pub(crate) fn grant_allows(self, selected: bool, ask: bool, full: bool) -> bool {
        match self {
            Self::ReadOnly => selected,
            Self::Ask => ask,
            Self::Full => full,
        }
    }
}

fn is_read_only(value: &PermissionSelection) -> bool {
    *value == PermissionSelection::ReadOnly
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Settings {
    pub route_id: String,
    pub revision: String,
    pub provider: String,
    pub profile_id: String,
    pub model: String,
    pub reasoning_selection: String,
    #[serde(default, skip_serializing_if = "is_read_only")]
    pub permission_mode: PermissionSelection,
}

fn uuid(value: &str) -> bool {
    value.len() == 36
        && uuid::Uuid::parse_str(value).is_ok_and(|id| {
            id.get_version_num() == 4
                && id.get_variant() == uuid::Variant::RFC4122
                && id.to_string() == value
        })
}

/// Distinct reserved namespace prevents a downgraded Core or Shell from
/// interpreting a selected pending task as an unpinned legacy seed.
pub(crate) fn seed(task: &str) -> Option<&str> {
    let seed = task.strip_prefix("local-assistant-task-selected-")?;
    uuid(seed).then_some(seed)
}

pub(crate) fn matches_chat(task: &str, chat: &str) -> bool {
    seed(task).is_some_and(|id| crate::local_assistant_followup::chat_seed(chat) == Some(id))
}

pub(crate) fn message_for(task: &str) -> Option<String> {
    Some(format!("local-assistant-message-selected-{}", seed(task)?))
}

// A fresh authenticated modern Shell poll is required to advertise and admit
// new selections. Never lease selected requests to legacy Shell clients.
fn owner_heartbeat(
) -> &'static std::sync::Mutex<std::collections::HashMap<String, std::time::Instant>> {
    static LAST: std::sync::OnceLock<
        std::sync::Mutex<std::collections::HashMap<String, std::time::Instant>>,
    > = std::sync::OnceLock::new();
    LAST.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
}

pub(crate) fn owner_seen(core: &str) {
    if let Ok(mut last) = owner_heartbeat().lock() {
        last.retain(|_, time| time.elapsed() <= std::time::Duration::from_secs(30));
        if last.len() < 32 || last.contains_key(core) {
            last.insert(core.to_owned(), std::time::Instant::now());
        }
    }
}

pub(crate) fn owner_ready(core: &str) -> bool {
    owner_heartbeat().lock().ok().is_some_and(|last| {
        last.get(core)
            .is_some_and(|time| time.elapsed() <= std::time::Duration::from_secs(30))
    })
}

fn owner_mode_heartbeat(
) -> &'static std::sync::Mutex<std::collections::HashMap<String, std::time::Instant>> {
    static LAST: std::sync::OnceLock<
        std::sync::Mutex<std::collections::HashMap<String, std::time::Instant>>,
    > = std::sync::OnceLock::new();
    LAST.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
}

pub(crate) fn owner_mode_seen(core: &str) {
    if let Ok(mut last) = owner_mode_heartbeat().lock() {
        last.retain(|_, time| time.elapsed() <= std::time::Duration::from_secs(30));
        if last.len() < 32 || last.contains_key(core) {
            last.insert(core.to_owned(), std::time::Instant::now());
        }
    }
}

pub(crate) fn owner_mode_ready(core: &str) -> bool {
    owner_mode_heartbeat().lock().ok().is_some_and(|last| {
        last.get(core)
            .is_some_and(|time| time.elapsed() <= std::time::Duration::from_secs(30))
    })
}

fn digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

/// A configured Rout model must have an exact fully qualified pricing ID.
/// Dynamic aliases cannot identify a signed immutable chat route.
pub(crate) fn valid_selected_model(model: &str) -> bool {
    fn part(value: &str) -> bool {
        !value.is_empty()
            && value
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
    }
    if model.len() > 256 {
        return false;
    }
    let base = match model.split_once('@') {
        Some((base, slug))
            if part(slug)
                && !matches!(
                    slug.to_ascii_lowercase().as_str(),
                    "cheapest" | "stable" | "fastest"
                ) =>
        {
            base
        }
        Some(_) => return false,
        None => model,
    };
    base.split_once('/')
        .is_some_and(|(maker, name)| part(maker) && part(name))
}

impl Settings {
    pub(crate) fn valid(&self) -> bool {
        uuid(&self.route_id)
            && uuid(&self.revision)
            && self.route_id != self.revision
            && self.provider == "openai_compatible"
            && self.profile_id == "rout"
            && valid_selected_model(&self.model)
            && self.reasoning_selection == "core_default"
    }

    pub(crate) fn settings_digest(&self) -> Result<String, &'static str> {
        if !self.valid() {
            return Err("invalid_request");
        }
        let bytes = serde_json::to_vec(self).map_err(|_| "invalid_request")?;
        Ok(crate::sha256_hex(&bytes))
    }

    pub(crate) fn signed_intent_digest(&self, goal: &str) -> Result<String, &'static str> {
        self.intent_digest_from_goal_hash(&crate::sha256_hex(goal.as_bytes()))
    }

    pub(crate) fn intent_digest_from_goal_hash(
        &self,
        goal_sha256: &str,
    ) -> Result<String, &'static str> {
        #[derive(Serialize)]
        struct Intent<'a> {
            goal_sha256: &'a str,
            settings: &'a Settings,
        }
        if !self.valid() || !digest(goal_sha256) {
            return Err("invalid_request");
        }
        let bytes = serde_json::to_vec(&Intent {
            goal_sha256,
            settings: self,
        })
        .map_err(|_| "invalid_request")?;
        Ok(crate::sha256_hex(&bytes))
    }

    pub(crate) fn effective(&self) -> Value {
        json!({
            "permission_mode":self.permission_mode.as_str(),"isolation_mode":"shared_workspace",
            "provider":self.provider,"profile_id":self.profile_id,"model":self.model,
            "reasoning_selection":self.reasoning_selection,"route_policy":"verified_free_only",
            "route_id":self.route_id,"revision":self.revision
        })
    }

    pub(crate) fn binding(&self) -> crate::SessionBinding {
        crate::SessionBinding {
            provider: Some(self.provider.clone()),
            profile_id: Some(self.profile_id.clone()),
            model: Some(self.model.clone()),
            permission_mode: Some(self.permission_mode.core_mode()),
            ..Default::default()
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct OwnerWritePolicyReceipt {
    pub project_id: String,
    pub project_version: i64,
    pub identity_digest: String,
    pub owner_policy_epoch: u64,
    pub owner_policy_lineage: String,
    pub owner_policy_digest: String,
    pub permission_mode: PermissionSelection,
    pub policy_revision: u64,
    pub write_revision: u64,
}

impl OwnerWritePolicyReceipt {
    pub(crate) fn valid(&self) -> bool {
        self.permission_mode == PermissionSelection::Full
            && self
                .project_id
                .strip_prefix("shell-project-")
                .is_some_and(|digest| {
                    digest.len() == 64
                        && digest
                            .bytes()
                            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
                })
            && self.project_version > 0
            && self.project_version as u64 <= 9_007_199_254_740_991
            && self.owner_policy_epoch > 0
            && self.owner_policy_epoch <= 9_007_199_254_740_991
            && self.policy_revision > 0
            && self.policy_revision <= 9_007_199_254_740_991
            && self.write_revision > 0
            && self.write_revision <= 9_007_199_254_740_991
            && [
                self.identity_digest.as_str(),
                self.owner_policy_digest.as_str(),
            ]
            .iter()
            .all(|value| digest(value))
            && uuid(&self.owner_policy_lineage)
    }
}

#[derive(Clone, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Pin {
    pub settings: Settings,
    pub settings_digest: String,
    pub intent_digest: String,
    // Internal only; never included in the public receipt or owner lease.
    pub route: String,
    pub route_identity: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner_write_policy: Option<OwnerWritePolicyReceipt>,
}
impl Pin {
    pub(crate) fn valid(&self) -> bool {
        self.settings.settings_digest().ok().as_deref() == Some(self.settings_digest.as_str())
            && digest(&self.intent_digest)
            && !self.route.is_empty()
            && self.route.len() <= 128
            && digest(&self.route_identity)
            && self.owner_write_policy.as_ref().is_none_or(|receipt| {
                self.settings.permission_mode == PermissionSelection::Full && receipt.valid()
            })
    }
    pub(crate) fn matches_goal(&self, goal_digest: &str) -> bool {
        self.settings
            .intent_digest_from_goal_hash(goal_digest)
            .ok()
            .as_deref()
            == Some(self.intent_digest.as_str())
    }

    pub(crate) fn decode(value: &str) -> Result<Self, &'static str> {
        if value.len() > 2048 {
            return Err("storage_failed");
        }
        let pin: Self = serde_json::from_str(value).map_err(|_| "storage_failed")?;
        if !pin.valid() {
            return Err("storage_failed");
        }
        Ok(pin)
    }
}

pub(crate) fn has_pin_column(db: &Connection) -> rusqlite::Result<bool> {
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('local_assistant_chat_requests') WHERE name='selected_pin_json')",
        [],
        |row| row.get(0),
    )
}

/// Additive, idempotent migration of the existing lazily installed bridge table.
/// Null is reserved for the legacy contract. A selected request is never
/// reconstructed from current defaults, and a malformed non-null pin fails.
pub(crate) fn install_pin_column(db: &Connection) -> rusqlite::Result<()> {
    if !has_pin_column(db)? {
        db.execute_batch(
            "ALTER TABLE local_assistant_chat_requests ADD COLUMN selected_pin_json TEXT",
        )?;
    }
    Ok(())
}

pub(crate) fn selected_origin(db: &Connection, chat: &str) -> rusqlite::Result<bool> {
    if !has_pin_column(db)? {
        return Ok(false);
    }
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM local_assistant_chat_requests WHERE chat_id=?1 AND selected_pin_json IS NOT NULL)",
        [chat],
        |row| row.get(0),
    )
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Authority {
    pub route: crate::local_assistant_followup::Authority,
    pub route_id: String,
    pub settings_digest: String,
    pub intent_digest: String,
    pub goal_digest: String,
    pub permission_mode: PermissionSelection,
    pub owner_write_policy: Option<OwnerWritePolicyReceipt>,
}

/// Exact durable selected receipt, active selected-task grant, current project
/// identity and accepted dispatch audit. No lineage transfer or new ownership.
pub(crate) fn admitted_authority(
    db: &LocalDatabase,
    task: &str,
    chat: &str,
    workspace: &str,
) -> Option<Authority> {
    let seed = seed(task)?;
    if !matches_chat(task, chat)
        || crate::local_assistant_chat_lifecycle::admission_fenced(
            db.connection(),
            Some(chat),
            task,
        )
        .unwrap_or(true)
    {
        return None;
    }
    let message = format!("local-assistant-message-selected-{seed}");
    let (connection, operation, revision, project, identity_digest, version, goal_digest, raw): (
        String, String, u64, String, String, i64, String, String,
    ) = db
        .connection()
        .query_row(
            "SELECT connection_id,operation_id,grant_revision,project_id,identity_digest,project_version,goal_digest,selected_pin_json
             FROM local_assistant_chat_requests WHERE task_id=?1 AND chat_id=?2 AND message_id=?3 AND state='admitted'
             AND selected_pin_json IS NOT NULL",
            params![task, chat, message],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?)),
        )
        .ok()?;
    let pin = Pin::decode(&raw).ok()?;
    if !pin.matches_goal(&goal_digest)
        || (pin.settings.permission_mode == PermissionSelection::Full
            && pin.owner_write_policy.is_none())
        || (pin.settings.permission_mode != PermissionSelection::Full
            && pin.owner_write_policy.is_some())
        || !crate::IpcBridge::selected_seed_active_grant(
            db.connection(),
            &connection,
            revision,
            pin.settings.permission_mode,
        )
    {
        return None;
    }
    let record = db.get_project(&project).ok().flatten()?;
    let identity = crate::typed_agent_handoff_contract::resolve_project_identity(&record).ok()?;
    if record.workspace_path != workspace
        || identity.identity_digest != identity_digest
        || identity.project_version != version
        || !audit::is_bound_message_dispatched(
            db.connection(),
            task,
            chat,
            &message,
            &crate::task_memory::project_scope_id(workspace),
        )
        .unwrap_or(false)
        || !db.connection().query_row(
            "SELECT EXISTS(SELECT 1 FROM conversation_log_client_messages
              WHERE conversation_id=?1 AND client_message_id=?2 AND task_id=?3 AND content_hash=?4 AND dispatch_state='dispatched')",
            params![chat, message, task, goal_digest], |row| row.get::<_, bool>(0),
        ).unwrap_or(false)
    {
        return None;
    }
    Some(Authority {
        route_id: pin.settings.route_id.clone(),
        route: crate::local_assistant_followup::Authority {
            connection_id: connection,
            operation_id: operation,
            grant_revision: revision,
            origin_task_id: task.to_owned(),
            route: pin.route,
            model: pin.settings.model,
            route_identity: pin.route_identity,
        },
        settings_digest: pin.settings_digest,
        intent_digest: pin.intent_digest,
        goal_digest,
        permission_mode: pin.settings.permission_mode,
        owner_write_policy: pin.owner_write_policy,
    })
}

pub(crate) fn pin_for_request(
    db: &Connection,
    connection: &str,
    operation: &str,
) -> Result<Option<Pin>, &'static str> {
    let raw: Option<Option<String>> = db
        .query_row(
            "SELECT selected_pin_json FROM local_assistant_chat_requests WHERE connection_id=?1 AND operation_id=?2",
            params![connection, operation],
            |r| r.get(0),
        )
        .optional()
        .map_err(|_| "storage_failed")?;
    raw.flatten().map(|value| Pin::decode(&value)).transpose()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn settings() -> Settings {
        Settings {
            route_id: "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa".into(),
            revision: "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb".into(),
            provider: "openai_compatible".into(),
            profile_id: "rout".into(),
            model: "qwen/qwen4-35b".into(),
            reasoning_selection: "core_default".into(),
            permission_mode: PermissionSelection::ReadOnly,
        }
    }
    #[test]
    fn owner_write_policy_receipt_requires_full_mode_and_exact_bounded_fields() {
        let mut receipt = OwnerWritePolicyReceipt {
            project_id:
                "shell-project-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
                    .into(),
            project_version: 1,
            identity_digest: "a".repeat(64),
            owner_policy_epoch: 2,
            owner_policy_lineage: "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb".into(),
            owner_policy_digest: "c".repeat(64),
            permission_mode: PermissionSelection::Full,
            policy_revision: 3,
            write_revision: 4,
        };
        assert!(receipt.valid());
        receipt.permission_mode = PermissionSelection::Ask;
        assert!(!receipt.valid());
        receipt.permission_mode = PermissionSelection::Full;
        receipt.owner_policy_lineage = "not-a-uuid".into();
        assert!(!receipt.valid());
    }

    #[test]
    fn selected_model_accepts_exact_ids_but_not_dynamic_routes_or_unbounded_names() {
        let mut candidate = settings();
        for model in ["fixture/other-model", "fixture/model@explicit"] {
            candidate.model = model.into();
            assert!(candidate.valid());
        }
        for model in [
            "alias",
            "fixture/model@cheapest",
            "fixture/model@STABLE",
            "fixture/model/extra",
            "fixture/model\n",
            "fixture/model@a@b",
        ] {
            candidate.model = model.into();
            assert!(!candidate.valid());
        }
    }

    #[test]
    fn selected_seed_namespace_cannot_be_interpreted_as_legacy() {
        let id = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
        let task = format!("local-assistant-task-selected-{id}");
        let chat = format!("local-assistant-chat-{id}");
        assert!(matches_chat(&task, &chat));
        assert!(seed(&format!("local-assistant-task-{id}")).is_none());
        assert!(!matches_chat(
            &task,
            "local-assistant-chat-bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb"
        ));
        assert!(!crate::local_assistant_followup::matches_chat(&task, &chat));
    }

    #[test]
    fn exact_digest_changes_with_intent_and_rejects_unproven_reasoning() {
        let s = settings();
        let same = s.settings_digest().unwrap();
        let expected = crate::sha256_hex(
            br#"{"route_id":"aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa","revision":"bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb","provider":"openai_compatible","profile_id":"rout","model":"qwen/qwen4-35b","reasoning_selection":"core_default"}"#,
        );
        assert_eq!(same, expected);
        let mut ask = s.clone();
        ask.permission_mode = PermissionSelection::Ask;
        assert_ne!(ask.settings_digest().unwrap(), same);
        assert_eq!(ask.effective()["permission_mode"], "ask");
        assert_eq!(
            ask.binding().permission_mode,
            Some(evohime_permissions::PermissionMode::Ask)
        );
        let mut full = s.clone();
        full.permission_mode = PermissionSelection::Full;
        assert_eq!(full.effective()["permission_mode"], "full");
        assert_eq!(
            full.binding().permission_mode,
            Some(evohime_permissions::PermissionMode::Allow)
        );
        assert_ne!(
            s.signed_intent_digest("first").unwrap(),
            s.signed_intent_digest("second").unwrap()
        );
        let mut changed = s.clone();
        changed.revision = "cccccccc-cccc-4ccc-8ccc-cccccccccccc".into();
        assert_ne!(same, changed.settings_digest().unwrap());
        changed.reasoning_selection = "high".into();
        assert!(changed.settings_digest().is_err());
    }

    #[test]
    fn installed_legacy_rows_migrate_once_without_adopting_selection() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch("CREATE TABLE local_assistant_chat_requests(connection_id TEXT, operation_id TEXT, chat_id TEXT); INSERT INTO local_assistant_chat_requests VALUES('c','o','chat')")
            .unwrap();
        assert!(!has_pin_column(&db).unwrap());
        install_pin_column(&db).unwrap();
        install_pin_column(&db).unwrap();
        assert!(!selected_origin(&db, "chat").unwrap());
        assert!(pin_for_request(&db, "c", "o").unwrap().is_none());
        let s = settings();
        let pin = Pin {
            settings_digest: s.settings_digest().unwrap(),
            intent_digest: s.signed_intent_digest("goal").unwrap(),
            settings: s,
            route: "internal-test-route".into(),
            route_identity: "a".repeat(64),
            owner_write_policy: None,
        };
        assert!(pin.matches_goal(&crate::sha256_hex(b"goal")));
        assert!(!pin.matches_goal(&crate::sha256_hex(b"other")));
        let raw = serde_json::to_string(&pin).unwrap();
        db.execute(
            "UPDATE local_assistant_chat_requests SET selected_pin_json=?1",
            [raw],
        )
        .unwrap();
        assert!(selected_origin(&db, "chat").unwrap());
        assert_eq!(
            pin_for_request(&db, "c", "o").unwrap().unwrap().settings,
            pin.settings
        );
        db.execute(
            "UPDATE local_assistant_chat_requests SET selected_pin_json='{}'",
            [],
        )
        .unwrap();
        assert!(selected_origin(&db, "chat").unwrap());
        assert!(pin_for_request(&db, "c", "o").is_err());
    }
}
