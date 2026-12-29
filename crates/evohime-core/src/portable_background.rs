//! Portable, explicitly authorized scheduled agents on the existing durable workflow store.
//! Platform hosts supply wake-ups and execution; Core owns admission and fenced outcomes.
use crate::{durable_background_execution as contract, EventJournal};
use evohime_local_storage::{
    automation_store as runs, durable_background_execution_store as schedules,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

const SCOPE: &str = "android-hive";
const MIN_INTERVAL: i64 = 15 * 60 * 1000;
const MAX_INTERVAL: i64 = 7 * 24 * 60 * 60 * 1000;

/// An explicit, credential-free authorization for a recurring read-only agent.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentDefinition {
    /// Android logical project identifier.
    pub project: String,
    /// Explicit provider profile.
    pub provider: String,
    /// Exact model identifier.
    pub model: String,
    /// User-authored task.
    pub task: String,
    /// Whether public network tools may be used.
    pub network: bool,
    /// Optional GitHub account session identifier, never a token.
    pub github_session: String,
    /// Bound repository, empty when GitHub is disabled.
    pub repository: String,
    /// Bound branch, empty when GitHub is disabled.
    pub branch: String,
    /// Explicit permission to publish to the bound GitHub branch.
    #[serde(default)]
    pub publish: bool,
    /// Recurrence interval in milliseconds.
    pub interval_ms: i64,
}

impl AgentDefinition {
    fn valid(&self) -> bool {
        let project_ok = self.project == "local"
            || (self.project.len() == 36 && uuid::Uuid::parse_str(&self.project).is_ok());
        let github_ok = if self.github_session.is_empty() {
            self.repository.is_empty() && self.branch.is_empty()
        } else {
            uuid::Uuid::parse_str(&self.github_session).is_ok()
                && self.repository.len() <= 200
                && self.repository.split('/').count() == 2
                && self
                    .repository
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"/._-".contains(&b))
                && !self.branch.is_empty()
                && self.branch.len() <= 200
                && !self.branch.chars().any(char::is_control)
        };
        project_ok
            && github_ok
            && matches!(
                self.provider.as_str(),
                "literouter" | "routmy" | "unorouter" | "deepseek"
            )
            && !self.model.trim().is_empty()
            && self.model.len() <= 200
            && !self.model.chars().any(char::is_control)
            && !self.task.trim().is_empty()
            && self.task.len() <= 8000
            && (!self.publish || !self.github_session.is_empty())
            && (MIN_INTERVAL..=MAX_INTERVAL).contains(&self.interval_ms)
    }
}

fn now() -> i64 {
    crate::task_memory::now_millis() as i64
}
fn failure<E: std::fmt::Display>(_: E) -> String {
    "Хранилище фоновых задач недоступно".into()
}
fn id_valid(id: &str) -> bool {
    id.strip_prefix("android-hive-")
        .is_some_and(|s| uuid::Uuid::parse_str(s).is_ok())
}

/// Creates an immutable definition and a durable recurring schedule.
pub async fn create(journal: &EventJournal, definition: AgentDefinition) -> Result<String, String> {
    create_with_chat_mode(journal, definition, "new_per_run").await
}

/// Creates a schedule with presentation-only chat mode, without changing its
/// immutable authorization or preflight fingerprint.
pub async fn create_with_chat_mode(
    journal: &EventJournal,
    definition: AgentDefinition,
    mode: &str,
) -> Result<String, String> {
    if !matches!(mode, "new_per_run" | "shared") || !definition.valid() {
        return Err("Неверные параметры команды".into());
    }
    {
        let db = journal.database.lock().await;
        if schedules::list_background_schedules(db.connection(), SCOPE, 256)
            .map_err(failure)?
            .len()
            >= 32
        {
            return Err("Достигнут лимит расписаний".into());
        }
    }
    let id = format!("android-hive-{}", uuid::Uuid::new_v4());
    let body = serde_json::to_string(&definition).map_err(failure)?;
    let hash = hex::encode(Sha256::digest(body.as_bytes()));
    {
        let db = journal.database.lock().await;
        runs::insert_definition(
            db.connection(),
            &runs::AutomationDefinitionRecord {
                definition_id: id.clone(),
                revision: 1,
                owner_scope: SCOPE.into(),
                definition_json: body,
                definition_hash: hash,
            },
            now(),
        )
        .map_err(failure)?;
        if !runs::initialize_android_chat_mode(db.connection(), &id, 1, mode).map_err(failure)? {
            return Err("Не удалось сохранить режим чата".into());
        }
    }
    let request = json!({
        "schedule_id":id, "definition_id":id, "revision":1, "owner_scope":SCOPE,
        "spec":contract::ScheduleSpec::Interval { every_ms:definition.interval_ms, first_at_ms:now() },
        "enabled":true, "missed_fire_policy":"coalesce", "overlap_policy":"skip_if_running",
        "workspace_path":""
    });
    let bytes = serde_json::to_vec(&request).map_err(failure)?;
    let response = journal
        .durable_background_command("create_schedule", &id, SCOPE, &bytes, 1, "")
        .await?;
    let value: Value = serde_json::from_slice(&response).map_err(failure)?;
    if value["saved"] != true {
        return Err("Не удалось создать расписание".into());
    }
    Ok(id)
}

/// Change only the presentation mode for future claims; no new revision,
/// authority, retry boundary or preflight fingerprint is created.
pub async fn set_chat_mode(journal: &EventJournal, id: &str, mode: &str) -> Result<(), String> {
    if !id_valid(id) || !matches!(mode, "new_per_run" | "shared") {
        return Err("Неверный режим чата".into());
    }
    let db = journal.database.lock().await;
    let schedule = schedules::list_background_schedules(db.connection(), SCOPE, 256)
        .map_err(failure)?
        .into_iter()
        .find(|row| row.schedule_id == id && row.definition_id == id)
        .ok_or("Расписание недоступно")?;
    if !runs::set_android_chat_mode(db.connection(), id, schedule.revision, mode)
        .map_err(failure)?
    {
        return Err("Не удалось сохранить режим чата".into());
    }
    Ok(())
}

fn stable_chat_uuid(namespace: &str, id: &str) -> String {
    let mut hash = Sha256::new();
    hash.update(b"evohime:android-scheduled-chat:v1\0");
    hash.update(namespace.as_bytes());
    hash.update(b"\0");
    hash.update(id.as_bytes());
    let digest = hash.finalize();
    let mut bytes = [0u8; 16];
    bytes.copy_from_slice(&digest[..16]);
    bytes[6] = (bytes[6] & 0x0f) | 0x50;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    uuid::Uuid::from_bytes(bytes).to_string()
}

/// Enables or disables a schedule. Disabling also cancels its pending or running occurrence.
pub async fn enable(
    journal: &EventJournal,
    id: &str,
    enabled: bool,
    confirmed_publication: bool,
) -> Result<Vec<String>, String> {
    if !id_valid(id) {
        return Err("Неверный ID команды".into());
    }
    let mut explicitly_resumed = false;
    if enabled {
        let db = journal.database.lock().await;
        let schedule = schedules::list_background_schedules(db.connection(), SCOPE, 256)
            .map_err(failure)?
            .into_iter()
            .find(|schedule| schedule.schedule_id == id)
            .ok_or("Расписание недоступно")?;
        explicitly_resumed = !schedule.enabled;
        let record = runs::get_definition(
            db.connection(),
            &schedule.definition_id,
            schedule.revision,
            SCOPE,
        )
        .map_err(failure)?
        .ok_or("Определение не найдено")?;
        if hex::encode(Sha256::digest(record.definition_json.as_bytes())) != record.definition_hash
            || !serde_json::from_str::<AgentDefinition>(&record.definition_json)
                .is_ok_and(|definition| definition.valid())
        {
            return Err("Определение повреждено".into());
        }
    }
    if enabled && !confirmed_publication {
        let db = journal.database.lock().await;
        let boundary = latest_publication_boundary(db.connection(), id)?;
        if !retry_after_intent(&boundary) && publication_uncertain(&boundary) {
            return Err(
                "Проверьте исход предыдущей публикации в GitHub и подтвердите возобновление в Улье"
                    .into(),
            );
        }
    }
    if explicitly_resumed {
        // Preserve the last terminal result and record a new explicit owner
        // retry boundary before enabling the schedule. A later wake never
        // interprets a periodic scheduler tick as an owner retry.
        let mut db = journal.database.lock().await;
        if let Some(prior) = runs::list_runs_by_creation(db.connection(), SCOPE, id, 256)
            .map_err(failure)?
            .into_iter()
            .find(|run| {
                matches!(
                    run.state.as_str(),
                    "completed" | "blocked" | "failed" | "cancelled"
                )
            })
        {
            if !runs::transition_run(
                db.connection_mut(),
                runs::RunTransition {
                    run_id: &prior.run_id,
                    from_state: &prior.state,
                    to_state: &prior.state,
                    generation: prior.generation,
                    event_type: "android_hive.retry_requested",
                    payload_json: "{}",
                    now_ms: now(),
                },
            )
            .map_err(failure)?
            {
                return Err("Не удалось сохранить повторный запуск".into());
            }
        }
    }
    let bytes = serde_json::to_vec(&json!({"enabled":enabled})).map_err(failure)?;
    let response = journal
        .durable_background_command("set_schedule_enabled", id, SCOPE, &bytes, 1, "")
        .await?;
    let value: Value = serde_json::from_slice(&response).map_err(failure)?;
    if value["status"] != "ok" {
        return Err("Расписание недоступно".into());
    }
    let mut cancelled = Vec::new();
    if !enabled {
        let mut db = journal.database.lock().await;
        for run in runs::list_runs(db.connection(), SCOPE, id, 256).map_err(failure)? {
            if matches!(run.state.as_str(), "queued" | "running" | "starting")
                && runs::cancel_run(db.connection_mut(), &run.run_id, now()).map_err(failure)?
            {
                // A cancelled actual run owns a real chat; queued ones do not.
                // Projection failure must not prevent cancellation/stop from reaching the actual worker.
                let _ = project_terminal_chat_locked(db.connection_mut(), &run.run_id);
                cancelled.push(run.run_id);
            }
        }
    }
    Ok(cancelled)
}

/// Removes a disabled schedule while retaining its execution history.
pub async fn delete(journal: &EventJournal, id: &str) -> Result<(), String> {
    if !id_valid(id) {
        return Err("Неверный ID команды".into());
    }
    let db = journal.database.lock().await;
    let found = schedules::list_background_schedules(db.connection(), SCOPE, 256)
        .map_err(failure)?
        .into_iter()
        .any(|s| s.schedule_id == id && !s.enabled);
    if !found || !runs::delete_schedule(db.connection(), id).map_err(failure)? {
        return Err("Сначала остановите расписание".into());
    }
    Ok(())
}

/// Polls the shared scheduler and returns queued occurrences for this platform.
pub async fn due(journal: &EventJournal) -> Result<Vec<String>, String> {
    journal
        .poll_durable_background_execution(now())
        .await
        .map_err(failure)?;
    let mut db = journal.database.lock().await;
    let enabled: std::collections::HashSet<String> =
        schedules::list_background_schedules(db.connection(), SCOPE, 256)
            .map_err(failure)?
            .into_iter()
            .filter(|schedule| schedule.enabled)
            .map(|schedule| schedule.definition_id)
            .collect();
    let mut ready = Vec::new();
    for run in runs::list_runs(db.connection(), SCOPE, "", 256).map_err(failure)? {
        if run.state != "queued" {
            continue;
        }
        if enabled.contains(&run.definition_id) {
            ready.push(run.run_id);
        } else {
            // A poll may have raced a disable from another journal. Never
            // leave such a run queued or offer it on a later wake.
            let _ = runs::cancel_run(db.connection_mut(), &run.run_id, now()).map_err(failure)?;
        }
    }
    ready.reverse(); // oldest queued occurrence first
    Ok(ready)
}

/// Reads the credential-free authorization for a queued occurrence.
pub async fn peek(journal: &EventJournal, run_id: &str) -> Result<AgentDefinition, String> {
    let db = journal.database.lock().await;
    let run = runs::get_run(db.connection(), run_id)
        .map_err(failure)?
        .ok_or("Задача не найдена")?;
    if run.owner_scope != SCOPE || run.state != "queued" || !id_valid(&run.definition_id) {
        return Err("Задача недоступна".into());
    }
    let record = runs::get_definition(db.connection(), &run.definition_id, run.revision, SCOPE)
        .map_err(failure)?
        .ok_or("Определение не найдено")?;
    let definition: AgentDefinition =
        serde_json::from_str(&record.definition_json).map_err(failure)?;
    if !definition.valid()
        || hex::encode(Sha256::digest(record.definition_json.as_bytes())) != record.definition_hash
    {
        return Err("Определение повреждено".into());
    }
    Ok(definition)
}

/// Claims one occurrence with fenced transitions and returns its immutable authorization.
pub async fn claim(journal: &EventJournal, run_id: &str) -> Result<AgentDefinition, String> {
    let mut db = journal.database.lock().await;
    let run = runs::get_run(db.connection(), run_id)
        .map_err(failure)?
        .ok_or("Задача не найдена")?;
    if run.owner_scope != SCOPE || run.state != "queued" || !id_valid(&run.definition_id) {
        return Err("Задача уже занята или остановлена".into());
    }
    let enabled = schedules::list_background_schedules(db.connection(), SCOPE, 256)
        .map_err(failure)?
        .iter()
        .any(|s| s.definition_id == run.definition_id && s.enabled);
    if !enabled {
        return Err("Расписание выключено".into());
    }
    let record = runs::get_definition(db.connection(), &run.definition_id, run.revision, SCOPE)
        .map_err(failure)?
        .ok_or("Определение не найдено")?;
    let definition: AgentDefinition =
        serde_json::from_str(&record.definition_json).map_err(failure)?;
    if !definition.valid()
        || hex::encode(Sha256::digest(record.definition_json.as_bytes())) != record.definition_hash
    {
        return Err("Определение повреждено".into());
    }
    if !contract::transition_allowed(contract::RunState::Queued, contract::RunState::Dispatching)
        || !contract::transition_allowed(
            contract::RunState::Dispatching,
            contract::RunState::Running,
        )
    {
        return Err("Неверный переход задачи".into());
    }
    let draft =
        crate::conversation_event_log::user_message_draft(&definition.task).map_err(failure)?;
    let digest = hex::encode(Sha256::digest(definition.task.as_bytes()));
    let shared = format!(
        "android-chat-{}",
        stable_chat_uuid("shared", &run.definition_id)
    );
    let per_run = format!("android-chat-{}", stable_chat_uuid("run", run_id));
    let turn = format!("hive-run-{}", stable_chat_uuid("turn", run_id));
    let saved = runs::transition_android_hive_claim(
        db.connection_mut(),
        runs::RunTransition {
            run_id,
            from_state: "queued",
            to_state: "running",
            generation: run.generation,
            event_type: "android_hive.transition",
            payload_json: "{}",
            now_ms: now(),
        },
        runs::AndroidHiveChatClaim {
            project: &definition.project,
            shared_chat_id: &shared,
            run_chat_id: &per_run,
            turn_id: &turn,
            authoritative_payload: &draft.authoritative_payload,
            renderer_payload: &draft.renderer_payload,
            content_hash: &digest,
        },
    );
    if !matches!(&saved, Ok(true)) {
        // Both actual claim transitions, link and accepted text were in one
        // transaction. On rejection there is no orphan starting run or chat.
        // Fence the still-queued exact occurrence as blocked when storage
        // permits; never overwrite a concurrent cancellation or other owner.
        if contract::transition_allowed(contract::RunState::Queued, contract::RunState::Blocked) {
            let reason = if saved.is_err() {
                "scheduled_chat_storage_failed"
            } else {
                "scheduled_chat_admission_rejected"
            };
            let payload = json!({"error":reason}).to_string();
            let _ = runs::transition_run(
                db.connection_mut(),
                runs::RunTransition {
                    run_id,
                    from_state: "queued",
                    to_state: "blocked",
                    generation: run.generation,
                    event_type: "android_hive.result",
                    payload_json: &payload,
                    now_ms: now(),
                },
            );
        }
        return Err("Не удалось создать чат запуска".into());
    }
    Ok(definition)
}

/// A complete, exact-HEAD CI observation used only for preflight admission.
/// Observed success is not a publication receipt or proof all required checks ran.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PreflightCi {
    /// All observed, complete exact-HEAD runs succeeded.
    ObservedSuccess,
    /// Terminal observed failure, with no active runs.
    Failed,
    /// Actual active exact-HEAD runs.
    Pending,
    /// Workflow files exist but no exact-HEAD runs were observed.
    Untriggered,
    /// Terminal skipped/neutral/other non-success checks; not active and not green.
    Inconclusive,
    /// Complete tree proves absence of workflow files and runs.
    NoWorkflows,
    /// Incomplete, malformed or unavailable observations.
    Unknown,
}

impl PreflightCi {
    fn eligible(self) -> bool {
        matches!(
            self,
            Self::ObservedSuccess | Self::Failed | Self::NoWorkflows
        )
    }
}

/// Bounded CI evidence projected before any model request.
#[derive(Clone, Debug)]
pub struct PreflightObservation {
    /// Classified exact observation, never publication success proof.
    pub ci: PreflightCi,
    /// Canonical hash of bounded run metadata (not raw text).
    pub digest: String,
    /// Exact failed run IDs only; no logs, secrets or names in the digest.
    pub failed_runs: Vec<u64>,
}

fn preflight_observation(
    ci: PreflightCi,
    rows: &Value,
    failed_runs: Vec<u64>,
) -> PreflightObservation {
    let bytes = serde_json::to_vec(&(ci, rows)).unwrap_or_default();
    PreflightObservation {
        ci,
        digest: hex::encode(Sha256::digest(bytes)),
        failed_runs,
    }
}

/// Classify one complete, scoped Actions observation. An empty list requires
/// independent full-tree workflow presence evidence; no checks is never green.
pub fn observe_preflight_ci(
    report: &Value,
    head: &str,
    branch: &str,
    workflows_configured: Option<bool>,
) -> PreflightObservation {
    let unknown = || preflight_observation(PreflightCi::Unknown, &Value::Null, Vec::new());
    if !valid_digest(head, 40)
        || branch.is_empty()
        || report["sha"] != head
        || report["truncated"] != false
    {
        return unknown();
    }
    let Some(items) = report["items"].as_array() else {
        return unknown();
    };
    if items.len() > 256 || report["total_count"].as_u64() != Some(items.len() as u64) {
        return unknown();
    }
    if items.is_empty() {
        return preflight_observation(
            match workflows_configured {
                Some(false) => PreflightCi::NoWorkflows,
                Some(true) => PreflightCi::Untriggered,
                None => PreflightCi::Unknown,
            },
            &json!([]),
            Vec::new(),
        );
    }
    let mut rows = Vec::new();
    let mut ids = std::collections::BTreeSet::new();
    let mut failures = Vec::new();
    let mut active = false;
    let mut unknown_conclusion = false;
    for row in items {
        if row["head_sha"] != head || row["head_branch"] != branch {
            return unknown();
        }
        let Some(id) = row["id"].as_u64().filter(|n| *n > 0) else {
            return unknown();
        };
        let Some(attempt) = row["run_attempt"].as_u64().filter(|n| *n > 0) else {
            return unknown();
        };
        let Some(workflow) = row["workflow_id"].as_u64().filter(|n| *n > 0) else {
            return unknown();
        };
        let Some(status) = row["status"].as_str() else {
            return unknown();
        };
        let conclusion = row["conclusion"].as_str().unwrap_or("");
        if !ids.insert(id) {
            return unknown();
        }
        if matches!(
            status,
            "queued" | "in_progress" | "requested" | "waiting" | "pending"
        ) {
            if !conclusion.is_empty() {
                return unknown();
            }
            active = true;
        } else if status == "completed" {
            if matches!(
                conclusion,
                "failure" | "startup_failure" | "timed_out" | "action_required" | "cancelled"
            ) {
                failures.push(id);
            } else if conclusion != "success" {
                unknown_conclusion = true;
            }
        } else {
            return unknown();
        }
        rows.push((id, attempt, workflow, status, conclusion));
    }
    rows.sort_unstable_by_key(|row| row.0);
    failures.sort_unstable();
    let ci = if active {
        PreflightCi::Pending
    } else if !failures.is_empty() {
        PreflightCi::Failed
    } else if unknown_conclusion {
        PreflightCi::Inconclusive
    } else {
        PreflightCi::ObservedSuccess
    };
    preflight_observation(ci, &json!(rows), failures)
}

/// Caller-supplied observation from the authenticated GitHub adapter. Core
/// validates target and derives the fingerprint from its durable definition.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScheduledPreflightBasis {
    /// Authenticated GitHub account numeric identity.
    pub account_id: u64,
    /// Bound repository name.
    pub repository: String,
    /// Bound branch name.
    pub branch: String,
    /// Immutable branch head observed before model admission.
    pub head_sha: String,
    /// Canonical exact CI basis digest.
    pub ci_digest: String,
    /// Observed CI state.
    pub ci: PreflightCi,
}

const MAX_UNCHANGED_ATTEMPTS: usize = 2;

/// Outcome of evaluating the durable scheduled preflight before model admission.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PreflightAdmission {
    /// Model may perform one bounded occurrence.
    Proceed,
    /// CI not settled; no model call.
    CiPending,
    /// CI evidence unavailable; no model call.
    CiUnknown,
    /// Configured but untriggered exact revision, not known applicable.
    CiUntriggered,
    /// Terminal checks cannot prove success or required applicability.
    CiInconclusive,
    /// Provider cooldown; no model call.
    ProviderCooldown,
    /// Two unchanged unsuccessful attempts; no model call.
    UnchangedBlocked,
    /// Previous publication evidence incomplete; no model call.
    PreviousPublicationUnverified,
}

impl PreflightAdmission {
    /// Stable blocked-publication outcome, or none for an admitted model.
    pub fn incomplete(self) -> Option<IncompletePublication> {
        match self {
            Self::Proceed => None,
            Self::CiPending => Some(IncompletePublication::PreflightPending),
            Self::CiUnknown => Some(IncompletePublication::PreflightUnknown),
            Self::CiUntriggered => Some(IncompletePublication::PreflightUntriggered),
            Self::CiInconclusive => Some(IncompletePublication::PreflightInconclusive),
            Self::ProviderCooldown => Some(IncompletePublication::ProviderCooldown),
            Self::UnchangedBlocked => Some(IncompletePublication::UnchangedBlocked),
            Self::PreviousPublicationUnverified => {
                Some(IncompletePublication::PreviousPublicationUnverified)
            }
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PreflightRecord {
    schema: u32,
    fingerprint: String,
    eligible: bool,
    admission: PreflightAdmission,
}

fn valid_digest(value: &str, chars: usize) -> bool {
    value.len() == chars && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn preflight_fingerprint(
    definition: &AgentDefinition,
    definition_hash: &str,
    basis: &ScheduledPreflightBasis,
) -> Result<String, String> {
    if !definition.valid()
        || !definition.publish
        || basis.account_id == 0
        || basis.repository != definition.repository
        || basis.branch != definition.branch
        || !valid_digest(definition_hash, 64)
        || !valid_digest(&basis.head_sha, 40)
        || !valid_digest(&basis.ci_digest, 64)
    {
        return Err("preflight_scope_mismatch".into());
    }
    let bytes =
        serde_json::to_vec(&(definition_hash, &definition.project, basis)).map_err(failure)?;
    Ok(hex::encode(Sha256::digest(bytes)))
}

const PREFLIGHT_ADMITTED: &str = "android_hive.preflight_admitted";
const PREFLIGHT_DEFERRED: &str = "android_hive.preflight";
const PREFLIGHT_ATTEMPT_RESULT: &str = "android_hive.preflight_attempt_result";

// One latest event of each decisive type, not the first page of the run log.
// This also protects late publication/retry evidence against history length.
fn decisive_run_events(
    connection: &rusqlite::Connection,
    run_id: &str,
) -> Result<Vec<runs::AutomationRunEventRecord>, String> {
    let mut events = Vec::new();
    for kind in [
        "android_hive.publish_intent",
        "android_hive.publish_receipt",
        "android_hive.publish_verification",
        "android_hive.retry_requested",
        PREFLIGHT_ADMITTED,
        PREFLIGHT_DEFERRED,
        PREFLIGHT_ATTEMPT_RESULT,
        "android_hive.result",
        "android_hive.interrupted",
        "android_hive.activity",
    ] {
        if let Some(event) = runs::latest_run_event(connection, run_id, kind).map_err(failure)? {
            events.push(event);
        }
    }
    events.sort_unstable_by_key(|event| event.run_sequence);
    Ok(events)
}

fn retry_after_intent(events: &[runs::AutomationRunEventRecord]) -> bool {
    let retry = events
        .iter()
        .rev()
        .find(|event| event.event_type == "android_hive.retry_requested");
    let intent = events
        .iter()
        .rev()
        .find(|event| event.event_type == "android_hive.publish_intent");
    retry.is_some_and(|retry| intent.is_none_or(|intent| retry.run_sequence > intent.run_sequence))
}

fn latest_publication_boundary(
    connection: &rusqlite::Connection,
    definition_id: &str,
) -> Result<Vec<runs::AutomationRunEventRecord>, String> {
    match runs::list_android_preflight_history(connection, SCOPE, definition_id, None, true, 1)
        .map_err(failure)?
        .into_iter()
        .next()
    {
        Some(prior) => decisive_run_events(connection, &prior.run_id),
        None => Ok(Vec::new()),
    }
}

fn projection_run_events(
    connection: &rusqlite::Connection,
    run_id: &str,
) -> Result<Vec<runs::AutomationRunEventRecord>, String> {
    let mut events = runs::list_run_events(connection, run_id, -1, 256).map_err(failure)?;
    for event in decisive_run_events(connection, run_id)? {
        if !events
            .iter()
            .any(|existing| existing.run_sequence == event.run_sequence)
        {
            events.push(event);
        }
    }
    events.sort_unstable_by_key(|event| event.run_sequence);
    Ok(events)
}

/// Admit at most two unsuccessful model occurrences on an unchanged, known
/// repo/definition/HEAD/CI basis. Scheduled wakeups remain active for cheap
/// metadata rechecks. A new basis or explicit owner retry resets the bound.
/// Unknown/pending observations never erase the preceding actual attempt.
pub async fn admit_preflight(
    journal: &EventJournal,
    run_id: &str,
    basis: &ScheduledPreflightBasis,
    provider_cooling: bool,
) -> Result<PreflightAdmission, String> {
    let mut db = journal.database.lock().await;
    let run = runs::get_run(db.connection(), run_id)
        .map_err(failure)?
        .ok_or("Задача не найдена")?;
    if run.owner_scope != SCOPE || run.state != "running" {
        return Err("Задача остановлена".into());
    }
    if !schedules::list_background_schedules(db.connection(), SCOPE, 256)
        .map_err(failure)?
        .iter()
        .any(|schedule| {
            schedule.definition_id == run.definition_id
                && schedule.revision == run.revision
                && schedule.enabled
        })
    {
        return Err("Расписание выключено".into());
    }
    let own_events = decisive_run_events(db.connection(), run_id)?;
    if own_events.iter().any(|event| {
        matches!(
            event.event_type.as_str(),
            PREFLIGHT_ADMITTED | PREFLIGHT_DEFERRED
        )
    }) {
        return Err("preflight_already_recorded".into());
    }
    let stored = runs::get_definition(db.connection(), &run.definition_id, run.revision, SCOPE)
        .map_err(failure)?
        .ok_or("Определение не найдено")?;
    if hex::encode(Sha256::digest(stored.definition_json.as_bytes())) != stored.definition_hash {
        return Err("Определение повреждено".into());
    }
    let definition: AgentDefinition =
        serde_json::from_str(&stored.definition_json).map_err(failure)?;
    let fingerprint = preflight_fingerprint(&definition, &stored.definition_hash, basis)?;
    let mut unchanged = 0usize;
    // Publication uncertainty stands independently of any bounded attempt scan.
    let boundary = latest_publication_boundary(db.connection(), &run.definition_id)?;
    let prior_unverified = !retry_after_intent(&boundary)
        && (publication_uncertain(&boundary)
            || confirmed_publication(&boundary).is_some_and(|receipt| {
                receipt["sha"] == basis.head_sha
                    && (receipt["readback_verified"] != true
                        || (basis.ci == PreflightCi::NoWorkflows
                            && receipt["ci_state"] != "success"))
            }));
    // Only atomic, countable terminal attempt records and owner/publication
    // boundaries participate. Unlimited cheap deferred wakes do not age out
    // either of the two decisive failed attempts.
    for prior in runs::list_android_preflight_history(
        db.connection(),
        SCOPE,
        &run.definition_id,
        Some(run.revision),
        false,
        256,
    )
    .map_err(failure)?
    {
        if prior.run_id == run_id {
            continue;
        }
        let events = decisive_run_events(db.connection(), &prior.run_id)?;
        if retry_after_intent(&events)
            || events
                .iter()
                .any(|event| event.event_type == "android_hive.publish_intent")
        {
            break;
        }
        let Some(event) = events
            .iter()
            .find(|event| event.event_type == PREFLIGHT_ADMITTED)
        else {
            return Err("preflight_record_invalid".into());
        };
        let observed: PreflightRecord =
            serde_json::from_str(&event.payload_json).map_err(failure)?;
        if observed.schema != 1
            || !valid_digest(&observed.fingerprint, 64)
            || !observed.eligible
            || observed.admission != PreflightAdmission::Proceed
            || !matches!(prior.state.as_str(), "blocked" | "failed")
            || !events
                .iter()
                .any(|event| event.event_type == PREFLIGHT_ATTEMPT_RESULT)
        {
            return Err("preflight_record_invalid".into());
        }
        if observed.fingerprint != fingerprint {
            break;
        }
        unchanged = unchanged.saturating_add(1);
        if unchanged >= MAX_UNCHANGED_ATTEMPTS {
            break;
        }
    }
    let admission = if prior_unverified {
        PreflightAdmission::PreviousPublicationUnverified
    } else if basis.ci == PreflightCi::Pending {
        PreflightAdmission::CiPending
    } else if basis.ci == PreflightCi::Unknown {
        PreflightAdmission::CiUnknown
    } else if basis.ci == PreflightCi::Untriggered {
        PreflightAdmission::CiUntriggered
    } else if basis.ci == PreflightCi::Inconclusive {
        PreflightAdmission::CiInconclusive
    } else if unchanged >= MAX_UNCHANGED_ATTEMPTS {
        PreflightAdmission::UnchangedBlocked
    } else if provider_cooling {
        PreflightAdmission::ProviderCooldown
    } else {
        PreflightAdmission::Proceed
    };
    let record = PreflightRecord {
        schema: 1,
        fingerprint,
        eligible: basis.ci.eligible(),
        admission,
    };
    if !runs::transition_run(
        db.connection_mut(),
        runs::RunTransition {
            run_id,
            from_state: "running",
            to_state: "running",
            generation: run.generation,
            event_type: if admission == PreflightAdmission::Proceed {
                PREFLIGHT_ADMITTED
            } else {
                PREFLIGHT_DEFERRED
            },
            payload_json: &serde_json::to_string(&record).map_err(failure)?,
            now_ms: now(),
        },
    )
    .map_err(failure)?
    {
        return Err("Задача остановлена".into());
    }
    Ok(admission)
}

/// Persists a publication intent before any remote mutation. A missing outcome
/// after a restart requires manual remote verification and is never replayed.
pub async fn publication_intent(
    journal: &EventJournal,
    run_id: &str,
    plan: &Value,
) -> Result<(), String> {
    let encoded = serde_json::to_string(plan).map_err(failure)?;
    if encoded.len() > 512 * 1024 || plan["ready"] != true {
        return Err("Неверный план".into());
    }
    let mut db = journal.database.lock().await;
    let run = runs::get_run(db.connection(), run_id)
        .map_err(failure)?
        .ok_or("Задача не найдена")?;
    if run.owner_scope != SCOPE || run.state != "running" {
        return Err("Задача остановлена".into());
    }
    let record = runs::get_definition(db.connection(), &run.definition_id, run.revision, SCOPE)
        .map_err(failure)?
        .ok_or("Определение не найдено")?;
    let def: AgentDefinition = serde_json::from_str(&record.definition_json).map_err(failure)?;
    let enabled = schedules::list_background_schedules(db.connection(), SCOPE, 256)
        .map_err(failure)?
        .iter()
        .any(|s| s.definition_id == run.definition_id && s.enabled);
    if !def.valid()
        || !def.publish
        || !enabled
        || hex::encode(Sha256::digest(record.definition_json.as_bytes())) != record.definition_hash
        || plan["repository"].as_str() != Some(def.repository.as_str())
        || plan["branch"].as_str() != Some(def.branch.as_str())
    {
        return Err("Публикация не разрешена".into());
    }
    let events = decisive_run_events(db.connection(), run_id)?;
    if events
        .iter()
        .any(|e| e.event_type == "android_hive.publish_intent")
    {
        return Err("Публикация уже запрашивалась".into());
    }
    let payload =
        json!({"plan":plan,"hash":hex::encode(Sha256::digest(encoded.as_bytes()))}).to_string();
    if !runs::transition_run(
        db.connection_mut(),
        runs::RunTransition {
            run_id,
            from_state: "running",
            to_state: "running",
            generation: run.generation,
            event_type: "android_hive.publish_intent",
            payload_json: &payload,
            now_ms: now(),
        },
    )
    .map_err(failure)?
    {
        return Err("Задача остановлена".into());
    }
    Ok(())
}

/// Persists a verified remote receipt before waiting for CI.
pub async fn publication_receipt(
    journal: &EventJournal,
    run_id: &str,
    receipt: &Value,
) -> Result<(), String> {
    let sha = receipt["sha"]
        .as_str()
        .filter(|s| s.len() == 40 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or("Некорректный результат публикации")?;
    let mut db = journal.database.lock().await;
    let run = runs::get_run(db.connection(), run_id)
        .map_err(failure)?
        .ok_or("Задача не найдена")?;
    if run.owner_scope != SCOPE || run.state != "running" {
        return Err("Задача остановлена".into());
    }
    let events = decisive_run_events(db.connection(), run_id)?;
    if !events
        .iter()
        .any(|e| e.event_type == "android_hive.publish_intent")
        || events
            .iter()
            .any(|e| e.event_type == "android_hive.publish_receipt")
    {
        return Err("Некорректное состояние публикации".into());
    }
    let payload = json!({"sha":sha,"branch":receipt["branch"],"url":receipt["url"]}).to_string();
    if !runs::transition_run(
        db.connection_mut(),
        runs::RunTransition {
            run_id,
            from_state: "running",
            to_state: "running",
            generation: run.generation,
            event_type: "android_hive.publish_receipt",
            payload_json: &payload,
            now_ms: now(),
        },
    )
    .map_err(failure)?
    {
        return Err("Задача остановлена".into());
    }
    Ok(())
}

fn publication_evidence(events: &[runs::AutomationRunEventRecord], sha: &str) -> Option<Value> {
    events
        .iter()
        .rev()
        .filter(|event| event.event_type == "android_hive.publish_verification")
        .filter_map(|event| serde_json::from_str::<Value>(&event.payload_json).ok())
        .find(|value| value["sha"].as_str() == Some(sha))
}

/// Records read-only verification against the immutable receipt for this
/// occurrence. A known push is never replayed to obtain verification.
pub async fn publication_verification(
    journal: &EventJournal,
    run_id: &str,
    sha: &str,
    verified_files: Option<usize>,
    ci_state: &str,
) -> Result<(), String> {
    if !matches!(ci_state, "pending" | "failed" | "success")
        || (ci_state != "pending" && verified_files.is_none())
    {
        return Err("publication_verification_invalid".into());
    }
    let mut db = journal.database.lock().await;
    let run = runs::get_run(db.connection(), run_id)
        .map_err(failure)?
        .ok_or("Задача не найдена")?;
    if run.owner_scope != SCOPE || run.state != "running" {
        return Err("Задача остановлена".into());
    }
    let events = decisive_run_events(db.connection(), run_id)?;
    let receipt = events
        .iter()
        .find(|event| event.event_type == "android_hive.publish_receipt")
        .and_then(|event| serde_json::from_str::<Value>(&event.payload_json).ok());
    let expected_count = events
        .iter()
        .find(|event| event.event_type == "android_hive.publish_intent")
        .and_then(|event| serde_json::from_str::<Value>(&event.payload_json).ok())
        .and_then(|value| value["plan"]["files"].as_array().map(Vec::len));
    if receipt.as_ref().and_then(|value| value["sha"].as_str()) != Some(sha)
        || verified_files.is_some_and(|count| count == 0 || Some(count) != expected_count)
        || (verified_files.is_none()
            && publication_evidence(&events, sha)
                .is_some_and(|evidence| evidence["readback_verified"] == true))
    {
        return Err("publication_verification_invalid".into());
    }
    let payload = json!({
        "sha": sha, "readback_verified": verified_files.is_some(),
        "verified_files": verified_files, "ci_state": ci_state
    })
    .to_string();
    if !runs::transition_run(
        db.connection_mut(),
        runs::RunTransition {
            run_id,
            from_state: "running",
            to_state: "running",
            generation: run.generation,
            event_type: "android_hive.publish_verification",
            payload_json: &payload,
            now_ms: now(),
        },
    )
    .map_err(failure)?
    {
        return Err("Задача остановлена".into());
    }
    Ok(())
}

fn confirmed_publication(events: &[runs::AutomationRunEventRecord]) -> Option<Value> {
    let mut receipt = events
        .iter()
        .find(|event| event.event_type == "android_hive.publish_receipt")
        .and_then(|event| serde_json::from_str::<Value>(&event.payload_json).ok())?;
    let sha = receipt["sha"]
        .as_str()
        .filter(|sha| valid_digest(sha, 40))?;
    let evidence = publication_evidence(events, sha);
    receipt["readback_verified"] = json!(evidence
        .as_ref()
        .is_some_and(|value| value["readback_verified"] == true));
    receipt["verified_files"] = evidence
        .as_ref()
        .map_or(Value::Null, |value| value["verified_files"].clone());
    receipt["ci_state"] = evidence
        .as_ref()
        .map_or(json!("pending"), |value| value["ci_state"].clone());
    Some(receipt)
}

fn publication_uncertain(events: &[runs::AutomationRunEventRecord]) -> bool {
    events
        .iter()
        .any(|e| e.event_type == "android_hive.publish_intent")
        && confirmed_publication(events).is_none()
}

fn pause_uncertain_schedule(
    connection: &mut rusqlite::Connection,
    definition_id: &str,
) -> Result<(), String> {
    for schedule in schedules::list_background_schedules(connection, SCOPE, 256)
        .map_err(failure)?
        .into_iter()
        .filter(|schedule| schedule.definition_id == definition_id && schedule.enabled)
    {
        let _ = runs::set_schedule_enabled(connection, &schedule.schedule_id, false, now())
            .map_err(failure)?;
    }
    for run in runs::list_runs(connection, SCOPE, definition_id, 256).map_err(failure)? {
        if run.state == "queued" {
            let _ = runs::cancel_run(connection, &run.run_id, now()).map_err(failure)?;
        }
    }
    Ok(())
}

/// The user authorized publication, but the activity ended without a finalized plan.
#[derive(Clone, Copy)]
pub enum IncompletePublication {
    /// No publication was performed before the activity ended.
    NotPerformed,
    /// A publication tool failed without a verified receipt.
    ToolFailed,
    /// The publication proposal was incomplete and could not be finalized.
    PlanIncomplete,
    /// Exact preflight observed active checks.
    PreflightPending,
    /// Workflow files exist but no runs for exact HEAD were observed.
    PreflightUntriggered,
    /// Terminal checks do not prove required success.
    PreflightInconclusive,
    /// Exact-head check configuration or observations were unavailable.
    PreflightUnknown,
    /// Failed CI is known, but a current exact failed job/step could not be established.
    PreflightRepairEvidenceUnavailable,
    /// No new model work while provider cooldown is active.
    ProviderCooldown,
    /// Repeated admitted attempts produced no effect on this basis.
    UnchangedBlocked,
    /// Prior write receipt has no independent readback or remains uncertain.
    PreviousPublicationUnverified,
    /// No successful implementation action occurred before the bounded stop.
    NoEffect,
}

impl IncompletePublication {
    fn code(self) -> &'static str {
        match self {
            Self::NotPerformed => "publication_not_performed",
            Self::ToolFailed => "publication_tool_failed",
            Self::PlanIncomplete => "unpublished_incomplete_plan",
            Self::PreflightPending => "preflight_ci_pending",
            Self::PreflightUntriggered => "preflight_ci_untriggered",
            Self::PreflightInconclusive => "preflight_ci_inconclusive",
            Self::PreflightUnknown => "preflight_ci_unknown",
            Self::PreflightRepairEvidenceUnavailable => "preflight_repair_evidence_unavailable",
            Self::ProviderCooldown => "provider_cooldown",
            Self::UnchangedBlocked => "preflight_unchanged_blocked",
            Self::PreviousPublicationUnverified => "previous_publication_unverified",
            Self::NoEffect => "unpublished_no_effect",
        }
    }
}

/// Bounded, non-secret observations from the portable agent. Never accepts
/// reasoning, model text, tool arguments, tool results or provider credentials.
#[derive(Clone, Default, Serialize)]
pub struct RunActivity {
    events: Vec<Value>,
    omitted: usize,
    stop_reason: Option<String>,
    metrics: std::collections::BTreeMap<&'static str, u64>,
}

impl RunActivity {
    /// Record a known progress kind; the platform supplies only advertised tool names.
    pub fn record(&mut self, kind: &str, detail: &str, advertised: &[String]) {
        // usage_start is the actual request boundary (including final tool-free
        // summaries). Do not count the preceding presentation-only model phase.
        let kind = match kind {
            "usage_start" => "model",
            "model" => return,
            _ => kind,
        };
        if !matches!(
            kind,
            "model"
                | "tool_start"
                | "tool_ok"
                | "tool_error"
                | "tool_limited"
                | "tool_restored"
                | "tool_skipped"
                | "budget"
                | "budget_expanded"
                | "partial"
        ) {
            return;
        }
        if kind == "budget"
            && matches!(
                detail,
                "stalled" | "no_effect" | "rounds" | "calls" | "output"
            )
        {
            self.stop_reason = Some(detail.to_owned());
        }
        let mut event = json!({"at_ms":now(),"kind":kind});
        if kind.starts_with("tool_") && advertised.iter().any(|name| name == detail) {
            event["tool"] = json!(detail);
        }
        if matches!(kind, "budget" | "partial")
            && matches!(
                detail,
                "change_not_staged"
                    | "unresolved_tool_error"
                    | "stalled"
                    | "no_effect"
                    | "rounds"
                    | "calls"
                    | "output"
            )
        {
            event["reason"] = json!(detail);
        }
        self.push(event);
    }

    /// Exact Core stop reason, not a guessed tool count.
    pub fn no_effect(&self) -> bool {
        self.stop_reason.as_deref() == Some("no_effect")
    }

    /// Retain static Core diagnostic codes and numeric metrics only.
    pub fn diagnostic(&mut self, code: &'static str, number: u64) {
        if matches!(
            code,
            "task_metric_model_requests"
                | "task_metric_tool_calls"
                | "task_metric_read_cache_hits"
                | "task_metric_input_tokens"
                | "task_metric_output_tokens"
                | "task_metric_cached_tokens"
                | "task_metric_usage_reports"
                | "task_metric_cache_reports"
                | "task_metric_elapsed_ms"
        ) {
            self.metrics.insert(code, number);
        } else if matches!(
            code,
            "provider_api"
                | "provider_timeout"
                | "provider_unreachable"
                | "provider_transport"
                | "provider_stream"
                | "provider_configuration"
                | "provider_context_length_exceeded"
                | "provider_quota_exhausted"
                | "provider_rate_limited"
                | "provider_model_not_found"
                | "provider_auth_rejected"
                | "provider_unavailable"
                | "provider_request_rejected"
        ) {
            let mut event = json!({"at_ms":now(),"kind":"diagnostic","reason":code});
            if (100..=599).contains(&number) {
                event["http_status"] = json!(number);
            }
            self.push(event);
        } else if code == "provider_rate_retry_wait_s" && (60..=120).contains(&number) {
            self.push(
                json!({"at_ms":now(),"kind":"diagnostic","reason":code,"wait_seconds":number}),
            );
        } else if code == "provider_rate_retry_attempt" && number == 1 {
            // Count explicit adapter retries separately from logical rounds.
            // Provider compatibility fallbacks may perform other HTTP sends.
            let count = self.metrics.entry(code).or_default();
            *count = count.saturating_add(1);
            self.push(json!({"at_ms":now(),"kind":"diagnostic","reason":code}));
        } else if matches!(
            code,
            "team_reserved_specialist_requests" | "team_admitted_specialists"
        ) && (1..=2).contains(&number)
        {
            self.metrics.insert(code, number);
            self.push(json!({"at_ms":now(),"kind":"diagnostic","reason":code,"count":number}));
        } else if matches!(
            code,
            "team_scoped_read_attempts"
                | "team_specialist_logical_requests"
                | "team_specialist_completed"
                | "team_specialist_incomplete"
        ) && number == 1
        {
            let count = self.metrics.entry(code).or_default();
            *count = count.saturating_add(1);
            self.push(json!({"at_ms":now(),"kind":"diagnostic","reason":code}));
        } else if matches!(
            code,
            "team_budget_exhausted"
                | "team_scope_unavailable"
                | "team_invalid_scope"
                | "team_duplicate_evidence"
                | "team_invalid_input"
                | "team_invalid_role"
                | "team_invalid_task"
                | "team_duplicate_role"
                | "team_input_too_large"
                | "team_unavailable"
                | "auxiliary_budget_exhausted"
                | "github_invalid_path"
                | "github_invalid_query"
                | "github_invalid_range"
                | "github_invalid_plan"
                | "github_base_required"
                | "github_head_changed"
                | "github_stage_changed"
                | "github_no_staged_plan"
                | "github_patch_not_found"
                | "tool_not_allowed"
                | "task_strategy_changed"
                | "task_action_strategy_changed"
                | "task_no_effect_stop"
                | "task_stalled_stop"
                | "task_premature_final"
                | "task_implementation_reminder"
                | "provider_unstructured_tool_markup"
                | "unresolved_tool_error"
        ) {
            self.push(json!({"at_ms":now(),"kind":"diagnostic","reason":code}));
        }
    }

    fn push(&mut self, event: Value) {
        if self.events.len() >= 96 {
            self.omitted = self.omitted.saturating_add(1);
            return;
        }
        self.events.push(event);
    }
}

/// Persist one bounded activity record, not one durable run event per tool.
/// This keeps the publication-intent/receipt window bounded and unambiguous.
pub async fn record_activity(
    journal: &EventJournal,
    run_id: &str,
    activity: &RunActivity,
) -> Result<(), String> {
    let mut db = journal.database.lock().await;
    let run = runs::get_run(db.connection(), run_id)
        .map_err(failure)?
        .ok_or("Задача не найдена")?;
    if run.owner_scope != SCOPE {
        return Err("Задача остановлена".into());
    }
    if run.state == "cancelled" {
        let payload = serde_json::to_string(activity).map_err(failure)?;
        if !runs::append_cancelled_android_activity(
            db.connection_mut(),
            run_id,
            run.generation,
            &payload,
            now(),
        )
        .map_err(failure)?
        {
            return Err("История уже сохранена или задача недоступна".into());
        }
        let _ = project_terminal_chat_locked(db.connection_mut(), run_id);
        return Ok(());
    }
    if run.state != "running" {
        return Err("Задача остановлена".into());
    }
    let events = decisive_run_events(db.connection(), run_id)?;
    if events
        .iter()
        .any(|e| e.event_type == "android_hive.activity")
    {
        return Err("История уже сохранена".into());
    }
    let payload = serde_json::to_string(activity).map_err(failure)?;
    if !runs::transition_run(
        db.connection_mut(),
        runs::RunTransition {
            run_id,
            from_state: "running",
            to_state: "running",
            generation: run.generation,
            event_type: "android_hive.activity",
            payload_json: &payload,
            now_ms: now(),
        },
    )
    .map_err(failure)?
    {
        return Err("Задача остановлена".into());
    }
    Ok(())
}

/// Records a bounded result or a stable failure without replaying a model request.
pub async fn finish(
    journal: &EventJournal,
    run_id: &str,
    result: Result<&str, &str>,
) -> Result<(), String> {
    finish_with_partial(journal, run_id, result, false, None).await
}

/// Records an incomplete result without claiming that the scheduled task succeeded.
pub async fn finish_partial(
    journal: &EventJournal,
    run_id: &str,
    text: &str,
) -> Result<(), String> {
    finish_with_partial(journal, run_id, Ok(text), true, None).await
}

/// Retains the actual final report from an unpublished run without claiming
/// that a requested mutation or publication succeeded.
pub async fn finish_incomplete_publication(
    journal: &EventJournal,
    run_id: &str,
    text: &str,
    reason: IncompletePublication,
) -> Result<(), String> {
    finish_with_partial(journal, run_id, Ok(text), true, Some(reason)).await
}

async fn finish_with_partial(
    journal: &EventJournal,
    run_id: &str,
    result: Result<&str, &str>,
    partial: bool,
    publication_issue: Option<IncompletePublication>,
) -> Result<(), String> {
    let mut db = journal.database.lock().await;
    let run = runs::get_run(db.connection(), run_id)
        .map_err(failure)?
        .ok_or("Задача не найдена")?;
    if run.owner_scope != SCOPE || run.state != "running" {
        return Err("Задача остановлена".into());
    }
    let events = decisive_run_events(db.connection(), run_id)?;
    let uncertain = publication_uncertain(&events);
    if uncertain {
        // Never start another automatic publication until the user has
        // checked the remote outcome of the interrupted write.
        pause_uncertain_schedule(db.connection_mut(), &run.definition_id)?;
    }
    // A publication grant is not evidence of publication. In particular,
    // a final prose report after read-only investigation is never a completed
    // publication cycle, even if the caller omits its incomplete marker.
    let definition = runs::get_definition(db.connection(), &run.definition_id, run.revision, SCOPE)
        .map_err(failure)?
        .ok_or("Определение не найдено")?;
    let definition: AgentDefinition =
        serde_json::from_str(&definition.definition_json).map_err(failure)?;
    let intent = events
        .iter()
        .any(|e| e.event_type == "android_hive.publish_intent");
    let unpublished = definition.publish && !intent;
    let issue = if unpublished {
        Some(publication_issue.unwrap_or(IncompletePublication::NotPerformed))
    } else {
        None
    };
    let partial = partial
        || unpublished
        || (intent
            && !confirmed_publication(&events).is_some_and(|receipt| {
                receipt["readback_verified"] == true && receipt["ci_state"] == "success"
            }));
    let (state, next, payload) = match result {
        Ok(text) if partial => (
            "blocked",
            contract::RunState::Blocked,
            json!({"result":text.chars().take(8000).collect::<String>(), "error":issue.map_or("partial_result", IncompletePublication::code)}),
        ),
        Ok(text) => (
            "completed",
            contract::RunState::Completed,
            json!({"result":text.chars().take(8000).collect::<String>()}),
        ),
        Err(code) => (
            "failed",
            contract::RunState::Failed,
            json!({"error":if uncertain {"publication_uncertain_check_github".into()} else {code.chars().take(80).collect::<String>()}}),
        ),
    };
    if !contract::transition_allowed(contract::RunState::Running, next) {
        return Err("Неверный переход".into());
    }
    let counted_attempt = unpublished
        && matches!(state, "blocked" | "failed")
        && events
            .iter()
            .any(|event| event.event_type == PREFLIGHT_ADMITTED)
        && !matches!(
            payload["error"].as_str(),
            Some("cancelled_by_system" | "unknown_after_restart")
        );
    let saved = runs::transition_run(
        db.connection_mut(),
        runs::RunTransition {
            run_id,
            from_state: "running",
            to_state: state,
            generation: run.generation,
            event_type: if counted_attempt {
                PREFLIGHT_ATTEMPT_RESULT
            } else {
                "android_hive.result"
            },
            payload_json: &payload.to_string(),
            now_ms: now(),
        },
    )
    .map_err(failure)?;
    if !saved {
        return Err("Задача остановлена".into());
    }
    // Durable terminal state is already committed. A failed view projection
    // is retried by catalog/recovery, never by running the model again.
    let _ = project_terminal_chat_locked(db.connection_mut(), run_id);
    Ok(())
}

/// Marks interrupted executions as blocked; they require a future scheduled occurrence.
pub async fn recover(journal: &EventJournal) -> Result<(), String> {
    let mut db = journal.database.lock().await;
    for run in runs::list_runs(db.connection(), SCOPE, "", 256).map_err(failure)? {
        if matches!(run.state.as_str(), "starting" | "running") {
            let events = decisive_run_events(db.connection(), &run.run_id)?;
            let uncertain = publication_uncertain(&events);
            if uncertain {
                pause_uncertain_schedule(db.connection_mut(), &run.definition_id)?;
            }
            let _ = runs::transition_run(
                db.connection_mut(),
                runs::RunTransition {
                    run_id: &run.run_id,
                    from_state: &run.state,
                    to_state: "blocked",
                    generation: run.generation,
                    event_type: "android_hive.interrupted",
                    payload_json: if uncertain {
                        r#"{"error":"publication_uncertain_check_github"}"#
                    } else {
                        r#"{"error":"unknown_after_restart"}"#
                    },
                    now_ms: now(),
                },
            )
            .map_err(failure)?;
            let _ = project_terminal_chat_locked(db.connection_mut(), &run.run_id);
        }
    }
    let _ = reconcile_terminal_chats_locked(db.connection_mut());
    Ok(())
}

fn definition_view(definition: &AgentDefinition) -> Value {
    // The local UI needs the immutable task context, not account/session grants.
    json!({
        "project":definition.project,"provider":definition.provider,"model":definition.model,
        "task":definition.task,"repository":definition.repository,"branch":definition.branch,
        "publish":definition.publish,"interval_ms":definition.interval_ms
    })
}

fn project_run(
    run: &runs::AutomationRunRecord,
    events: &[runs::AutomationRunEventRecord],
    definition: Option<&AgentDefinition>,
) -> Value {
    let intent = events
        .iter()
        .any(|e| e.event_type == "android_hive.publish_intent");
    let mut payload = events
        .iter()
        .rev()
        .find(|e| {
            matches!(
                e.event_type.as_str(),
                "android_hive.result" | "android_hive.interrupted" | PREFLIGHT_ATTEMPT_RESULT
            )
        })
        .and_then(|e| serde_json::from_str::<Value>(&e.payload_json).ok());
    if let Some(receipt) = confirmed_publication(events) {
        let value = payload.get_or_insert_with(|| json!({}));
        if run.state != "completed" {
            if let Some(error) = value["error"].as_str().map(str::to_owned) {
                value["execution_error"] = json!(error);
            }
            value["error"] = json!(if receipt["readback_verified"] != true {
                "publication_confirmed_readback_pending"
            } else if receipt["ci_state"] == "failed" {
                "publication_confirmed_ci_failed"
            } else if receipt["ci_state"] != "success" {
                "publication_confirmed_ci_pending"
            } else {
                "publication_verified_cycle_incomplete"
            });
        }
        value["publication"] = receipt;
    } else if intent && run.state != "completed" {
        let value = payload.get_or_insert_with(|| json!({}));
        value["error"] = json!(if run.state == "running" {
            "publication_in_progress"
        } else {
            "publication_uncertain_check_github"
        });
    }
    let started_at_ms = events
        .iter()
        .find(|e| e.event_type == "android_hive.transition")
        .map(|e| e.created_at_ms);
    let last_event_at_ms = events.last().map(|e| e.created_at_ms);
    let preflight=events.iter().find(|event|matches!(event.event_type.as_str(),PREFLIGHT_ADMITTED|PREFLIGHT_DEFERRED))
        .and_then(|event|serde_json::from_str::<PreflightRecord>(&event.payload_json).ok())
        .filter(|record|record.schema==1 && valid_digest(&record.fingerprint,64))
        .map(|record|json!({"admission":record.admission,"model_admitted":record.admission==PreflightAdmission::Proceed}));
    json!({
        "id":run.run_id,"schedule":run.definition_id,"state":run.state,"outcome":payload,
        "preflight":preflight,
        "definition":definition.map(definition_view),
        "started_at_ms":started_at_ms,"last_event_at_ms":last_event_at_ms
    })
}

fn set_run_chat_projection(value: &mut Value, link: Option<runs::AndroidHiveChatLink>) {
    value["chat_id"] = json!(link.as_ref().map(|l| &l.chat_id));
    value["chat_turn_id"] = json!(link.as_ref().map(|l| &l.turn_id));
    value["chat_mode"] = json!(link.as_ref().map(|l| &l.chat_mode));
    value["chat_mode_epoch"] = json!(link.as_ref().map(|l| l.chat_mode_epoch));
    if value["definition"].is_object() {
        value["definition"]["chat_mode"] = value["chat_mode"].clone();
        value["definition"]["chat_mode_epoch"] = value["chat_mode_epoch"].clone();
    }
}

fn scheduled_chats_locked(connection: &rusqlite::Connection, after: &str) -> Result<Value, String> {
    if !after.is_empty()
        && !after
            .strip_prefix("android-chat-")
            .is_some_and(|id| uuid::Uuid::parse_str(id).is_ok())
    {
        return Err("Неверная страница чатов".into());
    }
    let mut links = runs::list_android_chats(connection, after, 201).map_err(failure)?;
    let more = links.len() > 200;
    links.truncate(200);
    let next = if more {
        links.last().map(|l| l.chat_id.clone())
    } else {
        None
    };
    let rows: Vec<_> = links
        .into_iter()
        .map(|l| {
            let running = runs::android_chat_running(connection, &l.chat_id).map_err(failure)?;
            Ok::<_, String>(json!({
                "chat_id":l.chat_id,"project":l.project,
                "title":if l.chat_mode=="shared"{"Улей · задача"}else{"Улей · запуск"},
                "updated_at_ms":l.updated_at_ms,"latest_turn_id":l.turn_id,
                "chat_mode":l.chat_mode,"chat_mode_epoch":l.chat_mode_epoch,"running":running,
            }))
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(json!({"scheduled_chats":rows,"scheduled_chats_next":next}))
}

/// Lists real scheduled chats independently of the recent-run history limit.
pub async fn scheduled_chats(journal: &EventJournal, after: &str) -> Result<Value, String> {
    let mut db = journal.database.lock().await;
    let pending = reconcile_terminal_chats_locked(db.connection_mut()).ok();
    let mut view = scheduled_chats_locked(db.connection(), after)?;
    view["scheduled_chat_projection_failed_this_page"] = json!(pending);
    Ok(view)
}

fn safe_chat_code(value: &Value) -> Option<&str> {
    value.as_str().filter(|s| {
        !s.is_empty()
            && s.len() <= 80
            && s.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
    })
}

fn known_provider_chat_error(code: &str) -> bool {
    matches!(
        code,
        "provider_api"
            | "provider_timeout"
            | "provider_unreachable"
            | "provider_transport"
            | "provider_stream"
            | "provider_configuration"
            | "provider_context_length_exceeded"
            | "provider_quota_exhausted"
            | "provider_rate_limited"
            | "provider_model_not_found"
            | "provider_auth_rejected"
            | "provider_unavailable"
            | "provider_request_rejected"
    )
}

fn safe_terminal_chat_error(value: &Value) -> Option<&str> {
    if let Some(code) = safe_chat_code(value) {
        return (known_provider_chat_error(code)
            || matches!(
                code,
                "provider_cooldown"
                    | "provider_mismatch"
                    | "task_timeout"
                    | "cancelled_by_system"
                    | "unknown_after_restart"
                    | "partial_result"
                    | "publication_not_performed"
                    | "publication_tool_failed"
                    | "unpublished_incomplete_plan"
                    | "unpublished_no_effect"
                    | "preflight_ci_pending"
                    | "preflight_ci_untriggered"
                    | "preflight_ci_inconclusive"
                    | "preflight_ci_unknown"
                    | "preflight_unchanged_blocked"
                    | "previous_publication_unverified"
                    | "preflight_scope_mismatch"
                    | "preflight_unavailable"
                    | "preflight_required"
                    | "preflight_head_changed"
                    | "publication_busy"
                    | "publication_preflight_failed"
                    | "publication_receipt_invalid"
                    | "publication_uncertain_check_github"
                    | "publication_in_progress"
                    | "publication_confirmed_readback_pending"
                    | "publication_confirmed_ci_failed"
                    | "publication_confirmed_ci_pending"
                    | "publication_verified_cycle_incomplete"
                    | "scheduled_chat_storage_failed"
                    | "scheduled_chat_admission_rejected"
                    | "github_repair_basis_changed"
                    | "github_repair_basis_unavailable"
                    | "github_scope_mismatch"
                    | "github_invalid_path"
                    | "github_invalid_repository"
                    | "github_invalid_scope"
                    | "github_invalid_input"
                    | "github_invalid_account"
                    | "github_repository_required"
                    | "github_invalid_url"
                    | "github_network_error"
                    | "network_dns_timeout"
                    | "network_dns_failed"
                    | "github_peer_denied"
                    | "github_auth_failed"
                    | "github_not_found"
                    | "github_rate_limit"
                    | "github_http_error"
                    | "github_response_too_large"
                    | "github_non_text"
                    | "github_workflow_permission"
                    | "github_permission_or_rate_limit"
                    | "github_conflict_or_validation"
                    | "github_invalid_response"
                    | "github_head_changed"
                    | "github_account_changed"
                    | "github_invalid_page"
                    | "github_create_unconfirmed"
                    | "github_invalid_number"
                    | "github_invalid_operation"
                    | "github_invalid_ref"
                    | "github_use_pull"
                    | "github_cli_command_denied"
                    | "github_invalid_commit_message"
                    | "github_plan_too_large"
                    | "github_invalid_range"
                    | "github_list_failed"
                    | "github_branch_list_failed"
                    | "github_invalid_plan"
                    | "github_no_staged_plan"
                    | "tool_not_allowed"
                    | "github_file_missing"
                    | "github_scope_changed"
                    | "github_stage_changed"
                    | "github_project_binding_required"
                    | "github_project_target_mismatch"
                    | "github_plan_not_finalized"
                    | "github_review_too_large"
                    | "github_invalid_patch"
                    | "github_patch_not_found"
                    | "github_patch_ambiguous"
                    | "github_patch_overlap"
                    | "github_no_changes"
                    | "github_tree_truncated"
                    | "github_base_required"
                    | "github_invalid_query"
                    | "github_invalid_kind"
                    | "github_patch_base_required"
                    | "github_patch_message_required"
                    | "github_patch_path_required"
                    | "github_patch_edits_required"
                    | "github_patch_old_required"
                    | "github_patch_new_required"
                    | "github_publication_scope_mismatch"
                    | "github_publication_content_mismatch"
                    | "github_unsupported_file_type"
                    | "github_path_conflict"
            ))
        .then_some(code);
    }
    let code = value.as_str()?.strip_prefix("Ошибка провайдера: ")?;
    // Portable agent's explicit translated prefix, with only known static
    // provider failure codes. Never project arbitrary provider error text.
    known_provider_chat_error(code).then_some(code)
}

fn scheduled_terminal_content(state: &str, view: &Value, activity: &Value) -> (String, Value) {
    let state_text = match state {
        "completed" => "Завершено",
        "blocked" => "Не завершено",
        "cancelled" => "Остановлено владельцем",
        "failed" => "Ошибка",
        _ => "Не подтверждено",
    };
    let mut text = format!("**Результат запуска Улья: {state_text}.**");
    if let Some(result) = view["outcome"]["result"].as_str().filter(|s| !s.is_empty()) {
        text.push_str("\n\n");
        text.push_str(result);
    }
    let error = safe_terminal_chat_error(&view["outcome"]["error"]);
    if let Some(reason) = error {
        text.push_str(&format!("\n\nПричина: `{reason}`."));
    } else if view["outcome"]["error"].is_string() {
        text.push_str("\n\nТочная причина недоступна в безопасном диагностическом формате.");
    }
    let stop = safe_chat_code(&activity["stop_reason"]);
    if let Some(reason) = stop {
        let label = match reason {
            "no_effect" => "нет подтверждённых изменений",
            "stalled" => "нет новых подтверждённых сведений",
            "rounds" => "предел раундов модели",
            "calls" => "предел вызовов инструментов",
            "output" => "предел объёма наблюдений",
            _ => "ограничение выполнения",
        };
        text.push_str(&format!("\nОстановка: {label} (`{reason}`)."));
    }
    if view["preflight"]["model_admitted"] == false {
        text.push_str("\nМодель не была допущена предварительной проверкой.");
    }
    let receipt = &view["outcome"]["publication"];
    let publication = if let Some(sha) = receipt["sha"].as_str().filter(|s| valid_digest(s, 40)) {
        let readback = receipt["readback_verified"].as_bool();
        let ci = receipt["ci_state"].as_str().filter(|s| {
            matches!(
                *s,
                "pending" | "success" | "failed" | "not_checked" | "no_workflows"
            )
        });
        text.push_str(&format!("\nПубликация подтверждена: `{sha}`."));
        text.push_str(match readback {
            Some(true) => " Состав и содержимое проверены независимо.",
            _ => " Независимая проверка содержимого не подтверждена.",
        });
        text.push_str(match ci {
            Some("success") => " Наблюдаемые проверки CI успешны.",
            Some("failed") => " Есть ошибки CI.",
            _ => " Результат CI не подтверждён.",
        });
        json!({"sha":sha,"readback_verified":readback,"ci_state":ci})
    } else if matches!(
        error,
        Some("publication_uncertain_check_github" | "publication_in_progress")
    ) {
        text.push_str("\nИсход публикации не подтверждён: перед повтором проверьте GitHub.");
        json!({"state":"uncertain"})
    } else {
        Value::Null
    };
    let mut metrics = serde_json::Map::new();
    for key in [
        "task_metric_model_requests",
        "task_metric_tool_calls",
        "task_metric_read_cache_hits",
        "task_metric_input_tokens",
        "task_metric_output_tokens",
        "task_metric_cached_tokens",
        "task_metric_usage_reports",
        "task_metric_cache_reports",
        "task_metric_elapsed_ms",
        "provider_rate_retry_attempt",
        "team_reserved_specialist_requests",
        "team_admitted_specialists",
        "team_scoped_read_attempts",
        "team_specialist_logical_requests",
        "team_specialist_completed",
        "team_specialist_incomplete",
    ] {
        if let Some(n) = activity["metrics"][key].as_u64() {
            metrics.insert(key.to_owned(), json!(n));
        }
    }
    if let Some(count) = metrics
        .get("task_metric_model_requests")
        .and_then(Value::as_u64)
    {
        text.push_str(&format!("\nЛогические запросы Queen: {count}."));
    }
    if let Some(count) = metrics
        .get("team_specialist_logical_requests")
        .and_then(Value::as_u64)
    {
        text.push_str(&format!("\nЛогические запросы специалистов: {count}."));
    }
    if let Some(count) = metrics
        .get("task_metric_tool_calls")
        .and_then(Value::as_u64)
    {
        text.push_str(&format!(
            "\nВыполненные вызовы инструментов Queen: {count}."
        ));
    }
    if let (Some(input), Some(output), Some(reported)) = (
        metrics
            .get("task_metric_input_tokens")
            .and_then(Value::as_u64),
        metrics
            .get("task_metric_output_tokens")
            .and_then(Value::as_u64),
        metrics
            .get("task_metric_usage_reports")
            .and_then(Value::as_u64),
    ) {
        if reported > 0 {
            text.push_str(&format!("\nПодтверждённое использование Queen: вход {input}, выход {output} токенов ({reported} отчётов)."));
        }
    }
    if metrics.is_empty() && view["preflight"]["model_admitted"] != false {
        text.push_str("\nПолные метрики не сохранены; неизвестные значения не восстановлены.");
    }
    let mut steps = Vec::new();
    let mut projection_omitted = 0u64;
    if let Some(events) = activity["events"].as_array() {
        for event in events.iter().take(96) {
            let Some(kind) = safe_chat_code(&event["kind"]).filter(|k| {
                matches!(
                    *k,
                    "model"
                        | "tool_start"
                        | "tool_ok"
                        | "tool_error"
                        | "tool_limited"
                        | "tool_restored"
                        | "tool_skipped"
                        | "budget"
                        | "budget_expanded"
                        | "partial"
                        | "diagnostic"
                )
            }) else {
                continue;
            };
            let detail = safe_chat_code(&event["tool"])
                .or_else(|| safe_chat_code(&event["reason"]))
                .unwrap_or("");
            let mut step = json!({"kind":kind,"detail":detail});
            if let Some(at) = event["at_ms"].as_u64() {
                step["at_ms"] = json!(at);
            }
            for key in ["wait_seconds", "http_status", "count"] {
                if let Some(n) = event[key].as_u64() {
                    step[key] = json!(n);
                }
            }
            steps.push(step);
        }
        projection_omitted = (events.len().saturating_sub(steps.len())) as u64;
    }
    let omitted = activity["omitted"]
        .as_u64()
        .map(|n| n.saturating_add(projection_omitted));
    if omitted.is_some_and(|n| n > 0) {
        text.push_str(&format!(
            "\nНе показаны более ранние или отброшенные события: {}.",
            omitted.unwrap_or_default()
        ));
    }
    let mut projection = json!({ "state":state,"seconds":null,"calls":null,"steps":steps,"timeline_omitted":omitted,
         "scheduled_run":{"state":state,"error":error,"stop_reason":stop,"preflight":view["preflight"],
            "publication":publication,"metrics":metrics,"omitted":omitted,
            "projection_omitted":projection_omitted,"omitted_unknown":omitted.is_none()}});
    if let Some(elapsed) = projection["scheduled_run"]["metrics"]["task_metric_elapsed_ms"].as_u64()
    {
        projection["seconds"] = json!(elapsed / 1000);
    }
    if let Some(calls) = projection["scheduled_run"]["metrics"]["task_metric_tool_calls"].as_u64() {
        projection["calls"] = json!(calls);
    }
    (text, projection)
}

/// Renderer-safe live projection of the exact active scheduled run. It is
/// transient, never a terminal or usage receipt.
pub fn scheduled_live_chat_activity(
    activity: &Value,
    claimed_at_ms: i64,
    observed_at_ms: i64,
) -> Value {
    let (_, mut result) = scheduled_terminal_content("running", &Value::Null, activity);
    result["seconds"] = json!(observed_at_ms.saturating_sub(claimed_at_ms).max(0) / 1000);
    result["scheduled_run"]["live"] = json!(true);
    result
}

// Terminal projection is a derived copy into the actual conversation journal.
// It can be recovered after interruption without new model requests, without
// changing the authoritative run outcome, and without duplicate assistant rows.
fn project_terminal_chat_locked(
    connection: &mut rusqlite::Connection,
    run_id: &str,
) -> Result<(), String> {
    let tx = connection
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(failure)?;
    let Some(link) = runs::android_chat_link(&tx, run_id).map_err(failure)? else {
        return Ok(());
    };
    let Some(run) = runs::get_run(&tx, run_id).map_err(failure)? else {
        return Ok(());
    };
    if run.owner_scope != SCOPE
        || run.definition_id != link.schedule_id
        || !matches!(
            run.state.as_str(),
            "completed" | "blocked" | "failed" | "cancelled"
        )
    {
        return Ok(());
    }
    let finished: bool = tx
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM conversation_log_events WHERE conversation_id=?1
        AND turn_id=?2 AND kind='assistant_message_finalized')",
            [&link.chat_id, &link.turn_id],
            |row| row.get(0),
        )
        .map_err(failure)?;
    let events = projection_run_events(&tx, run_id)?;
    let view = project_run(&run, &events, None);
    let activity_event = events
        .iter()
        .rev()
        .find(|e| e.event_type == "android_hive.activity");
    let activity_sequence = activity_event.map_or(-1, |e| e.run_sequence as i64);
    let projected: Option<i64> = tx
        .query_row(
            "SELECT projected_activity_sequence FROM android_hive_chat_links WHERE run_id=?1",
            [run_id],
            |row| row.get(0),
        )
        .map_err(failure)?;
    if finished && projected.is_some_and(|seq| seq >= activity_sequence) {
        return Ok(());
    }
    let activity = activity_event
        .and_then(|e| serde_json::from_str::<Value>(&e.payload_json).ok())
        .unwrap_or(Value::Null);
    let (text, projection) = scheduled_terminal_content(&run.state, &view, &activity);
    let payload = serde_json::to_vec(&json!({"final_message":text})).map_err(failure)?;
    let drafts = crate::conversation_event_log::project_core_event("task.completed", &payload)
        .map_err(failure)?;
    let at = now();
    for draft in drafts.into_iter().filter(|d| {
        !finished && (run.state == "completed" || d.kind == "assistant_message_finalized")
    }) {
        evohime_local_storage::domains::audit::append_scheduled_event_in_transaction(
            &tx,
            evohime_local_storage::domains::audit::NewConversationEvent {
                conversation_id: &link.chat_id,
                workspace_id: "android-local",
                kind: &draft.kind,
                category: &draft.category,
                authoritative_payload: &draft.authoritative_payload,
                renderer_payload: &draft.renderer_payload,
                correlation_id: Some(&link.turn_id),
                causation_id: None,
                task_id: Some(&link.turn_id),
                run_id: Some(run_id),
                turn_id: Some(&link.turn_id),
                client_message_id: None,
                persistence_class: &draft.persistence_class,
                sensitivity: &draft.sensitivity,
                timestamp_ms: at,
            },
        )
        .map_err(failure)?;
    }
    let bytes = serde_json::to_vec(&projection).map_err(failure)?;
    evohime_local_storage::domains::audit::append_scheduled_event_in_transaction(
        &tx,
        evohime_local_storage::domains::audit::NewConversationEvent {
            conversation_id: &link.chat_id,
            workspace_id: "android-local",
            kind: "android_turn_activity",
            category: "android_activity",
            authoritative_payload: &bytes,
            renderer_payload: &bytes,
            correlation_id: Some(&link.turn_id),
            causation_id: None,
            task_id: Some(&link.turn_id),
            run_id: Some(run_id),
            turn_id: Some(&link.turn_id),
            client_message_id: None,
            persistence_class: "durable",
            sensitivity: "user_content",
            timestamp_ms: at,
        },
    )
    .map_err(failure)?;
    if !runs::update_android_chat_timestamp(&tx, run_id, at, activity_sequence).map_err(failure)? {
        return Err("Связь чата недоступна".into());
    }
    tx.commit().map_err(failure)?;
    Ok(())
}

fn reconcile_terminal_chats_locked(connection: &mut rusqlite::Connection) -> Result<usize, String> {
    // Only missing terminal real turns. Bounded page, not the latest 40 runs.
    let ids: Vec<String> = {
        let mut statement=connection.prepare("SELECT l.run_id FROM android_hive_chat_links l
            JOIN automation_runs r ON r.run_id=l.run_id AND r.owner_scope='android-hive' AND r.definition_id=l.schedule_id
            WHERE r.state IN ('completed','blocked','failed','cancelled') AND (
                NOT EXISTS (SELECT 1 FROM conversation_log_events e WHERE e.conversation_id=l.chat_id AND e.turn_id=l.turn_id
                    AND e.kind='assistant_message_finalized')
                OR EXISTS (SELECT 1 FROM automation_run_events a WHERE a.run_id=l.run_id AND a.event_type='android_hive.activity'
                    AND a.run_sequence>COALESCE(l.projected_activity_sequence,-1)))
                ORDER BY l.created_at_ms,l.run_id LIMIT 64").map_err(failure)?;
        let rows = statement.query_map([], |row| row.get(0)).map_err(failure)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(failure)?
    };
    let mut failed = 0;
    for id in ids {
        if project_terminal_chat_locked(connection, &id).is_err() {
            failed += 1;
        }
    }
    Ok(failed)
}

/// Reads one exact locally-owned scheduled occurrence, including an optional
/// activity snapshot and redacted publication proof. Does not expose staged plans.
pub async fn run_history(journal: &EventJournal, run_id: &str) -> Result<Value, String> {
    let db = journal.database.lock().await;
    let run = runs::get_run(db.connection(), run_id)
        .map_err(failure)?
        .ok_or("Задача не найдена")?;
    if run.owner_scope != SCOPE || !id_valid(&run.definition_id) {
        return Err("Задача недоступна".into());
    }
    let record = runs::get_definition(db.connection(), &run.definition_id, run.revision, SCOPE)
        .map_err(failure)?
        .ok_or("Определение не найдено")?;
    let definition: AgentDefinition =
        serde_json::from_str(&record.definition_json).map_err(failure)?;
    if !definition.valid()
        || hex::encode(Sha256::digest(record.definition_json.as_bytes())) != record.definition_hash
    {
        return Err("Определение повреждено".into());
    }
    let events = projection_run_events(db.connection(), run_id)?;
    let mut value = project_run(&run, &events, Some(&definition));
    set_run_chat_projection(
        &mut value,
        runs::android_chat_link(db.connection(), run_id).map_err(failure)?,
    );
    value["activity"] = events
        .iter()
        .find(|e| e.event_type == "android_hive.activity")
        .and_then(|e| serde_json::from_str::<Value>(&e.payload_json).ok())
        .unwrap_or(Value::Null);
    value["publication_intent"] = json!(events
        .iter()
        .any(|e| e.event_type == "android_hive.publish_intent"));
    value["publication"] = confirmed_publication(&events).unwrap_or(Value::Null);
    Ok(value)
}

/// Returns schedules and recent results for the Android management surface.
pub async fn list(journal: &EventJournal) -> Result<Value, String> {
    let mut db = journal.database.lock().await;
    let pending = reconcile_terminal_chats_locked(db.connection_mut()).ok();
    let schedules =
        schedules::list_background_schedules(db.connection(), SCOPE, 256).map_err(failure)?;
    let enabled_schedule_count = schedules.iter().filter(|schedule| schedule.enabled).count();
    let mut definitions = Vec::new();
    for schedule in schedules {
        // A missing or damaged definition must not make its schedule disappear.
        // Preserve the actual ID/enabled state so the owner can pause or remove
        // it, without loading a task or treating the definition as valid.
        let definition = runs::get_definition(
            db.connection(),
            &schedule.definition_id,
            schedule.revision,
            SCOPE,
        )
        .map_err(failure)?
        .and_then(|record| {
            if hex::encode(Sha256::digest(record.definition_json.as_bytes()))
                != record.definition_hash
            {
                return None;
            }
            serde_json::from_str::<AgentDefinition>(&record.definition_json)
                .ok()
                .filter(AgentDefinition::valid)
        });
        let next_cycle_at_ms = if schedule.enabled && definition.is_some() {
            match serde_json::from_str::<contract::ScheduleSpec>(&schedule.spec_json) {
                Ok(contract::ScheduleSpec::Interval {
                    every_ms,
                    first_at_ms,
                }) if every_ms > 0 => Some(
                    schedule
                        .last_slot
                        .as_deref()
                        .and_then(|slot| slot.parse::<i64>().ok())
                        .map_or(first_at_ms, |slot| slot.saturating_add(every_ms)),
                ),
                _ => None,
            }
        } else {
            None
        };
        let mode =
            runs::android_chat_mode(db.connection(), &schedule.definition_id, schedule.revision)
                .map_err(failure)?;
        let shared =
            runs::android_shared_chat(db.connection(), &schedule.schedule_id).map_err(failure)?;
        let mut view = definition.as_ref().map(definition_view);
        let epoch = mode.as_ref().map(|(_, epoch)| *epoch);
        if let Some(view) = view.as_mut() {
            view["chat_mode"] = json!(mode.as_ref().map(|(mode, _)| mode));
            view["chat_mode_epoch"] = json!(epoch);
        }
        definitions.push(json!({"id":schedule.schedule_id,"enabled":schedule.enabled,"definition":view,"next_cycle_at_ms":next_cycle_at_ms,"shared_chat_id":shared,"chat_mode_epoch":epoch}));
    }
    let mut history = Vec::new();
    for run in runs::list_runs(db.connection(), SCOPE, "", 40).map_err(failure)? {
        let events = projection_run_events(db.connection(), &run.run_id)?;
        let definition =
            runs::get_definition(db.connection(), &run.definition_id, run.revision, SCOPE)
                .map_err(failure)?
                .and_then(|record| {
                    if hex::encode(Sha256::digest(record.definition_json.as_bytes()))
                        != record.definition_hash
                    {
                        return None;
                    }
                    serde_json::from_str::<AgentDefinition>(&record.definition_json)
                        .ok()
                        .filter(AgentDefinition::valid)
                });
        let mut row = project_run(&run, &events, definition.as_ref());
        set_run_chat_projection(
            &mut row,
            runs::android_chat_link(db.connection(), &run.run_id).map_err(failure)?,
        );
        history.push(row);
    }
    let mut view = scheduled_chats_locked(db.connection(), "")?;
    view["schedules"] = json!(definitions);
    view["enabled_schedule_count"] = json!(enabled_schedule_count);
    view["runs"] = json!(history);
    view["scheduled_chat_projection_failed_this_page"] = json!(pending);
    Ok(view)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn definition() -> AgentDefinition {
        AgentDefinition {
            project: "local".into(),
            provider: "literouter".into(),
            model: "test".into(),
            task: "Review".into(),
            network: false,
            github_session: String::new(),
            repository: String::new(),
            branch: String::new(),
            publish: false,
            interval_ms: MIN_INTERVAL,
        }
    }
    fn report(head: &str, items: Vec<Value>) -> Value {
        json!({"sha":head,"truncated":false,"total_count":items.len(),"items":items})
    }

    fn run_item(head: &str, id: u64, attempt: u64, status: &str, conclusion: &str) -> Value {
        json!({"head_sha":head,"head_branch":"main","id":id,"run_attempt":attempt,"workflow_id":7,"status":status,"conclusion":conclusion})
    }

    #[test]
    fn preflight_ci_distinguishes_empty_unknown_pending_and_exact_failure() {
        let head = "a".repeat(40);
        let empty = report(&head, vec![]);
        assert_eq!(
            observe_preflight_ci(&empty, &head, "main", None).ci,
            PreflightCi::Unknown
        );
        assert_eq!(
            observe_preflight_ci(&empty, &head, "main", Some(true)).ci,
            PreflightCi::Untriggered
        );
        assert_eq!(
            observe_preflight_ci(
                &report(&head, vec![run_item(&head, 9, 1, "completed", "skipped")]),
                &head,
                "main",
                None
            )
            .ci,
            PreflightCi::Inconclusive
        );
        assert_eq!(
            observe_preflight_ci(
                &report(&head, vec![run_item(&head, 9, 1, "completed", "neutral")]),
                &head,
                "main",
                None
            )
            .ci,
            PreflightCi::Inconclusive
        );
        assert_eq!(
            observe_preflight_ci(&empty, &head, "main", Some(false)).ci,
            PreflightCi::NoWorkflows
        );
        let failed = run_item(&head, 3, 1, "completed", "failure");
        let active = run_item(&head, 4, 1, "in_progress", "");
        assert_eq!(
            observe_preflight_ci(
                &report(&head, vec![failed.clone(), active]),
                &head,
                "main",
                None
            )
            .ci,
            PreflightCi::Pending
        );
        let observation =
            observe_preflight_ci(&report(&head, vec![failed.clone()]), &head, "main", None);
        assert_eq!(observation.ci, PreflightCi::Failed);
        assert_eq!(observation.failed_runs, vec![3]);
        let rerun = observe_preflight_ci(
            &report(&head, vec![run_item(&head, 3, 2, "completed", "failure")]),
            &head,
            "main",
            None,
        );
        assert_ne!(observation.digest, rerun.digest);
        let green = run_item(&head, 5, 1, "completed", "success");
        let one = observe_preflight_ci(
            &report(&head, vec![green.clone(), failed.clone()]),
            &head,
            "main",
            None,
        );
        let two = observe_preflight_ci(
            &report(&head, vec![failed.clone(), green.clone()]),
            &head,
            "main",
            None,
        );
        assert_eq!(one.digest, two.digest);
        assert_eq!(
            observe_preflight_ci(&report(&head, vec![green.clone()]), &head, "main", None).ci,
            PreflightCi::ObservedSuccess
        );
        assert_eq!(
            observe_preflight_ci(
                &report(&head, vec![green.clone(), green]),
                &head,
                "main",
                None
            )
            .ci,
            PreflightCi::Unknown
        );
        assert_eq!(
            observe_preflight_ci(&report(&head, vec![failed.clone()]), &head, "other", None).ci,
            PreflightCi::Unknown
        );
        let mut truncated = report(&head, vec![failed]);
        truncated["truncated"] = json!(true);
        assert_eq!(
            observe_preflight_ci(&truncated, &head, "main", None).ci,
            PreflightCi::Unknown
        );
    }

    fn preflight_test_definition() -> AgentDefinition {
        let mut def = definition();
        def.github_session = uuid::Uuid::new_v4().to_string();
        def.repository = "owner/repo".into();
        def.branch = "main".into();
        def.publish = true;
        def
    }

    fn preflight_test_basis() -> ScheduledPreflightBasis {
        ScheduledPreflightBasis {
            account_id: 1,
            repository: "owner/repo".into(),
            branch: "main".into(),
            head_sha: "a".repeat(40),
            ci_digest: "b".repeat(64),
            ci: PreflightCi::ObservedSuccess,
        }
    }

    async fn next_preflight_occurrence(journal: &EventJournal, at: i64) -> String {
        journal.poll_durable_background_execution(at).await.unwrap();
        let run = due(journal).await.unwrap().remove(0);
        claim(journal, &run).await.unwrap();
        run
    }

    #[tokio::test]
    async fn missing_repair_evidence_is_distinct_and_never_counts_as_admitted_attempt() {
        let dir = tempfile::tempdir().unwrap();
        let journal = EventJournal::open(dir.path().join("db")).unwrap();
        create(&journal, preflight_test_definition()).await.unwrap();
        let first = due(&journal).await.unwrap().remove(0);
        claim(&journal, &first).await.unwrap();
        let time = now();
        let mut basis = preflight_test_basis();
        basis.ci = PreflightCi::Failed;
        finish_incomplete_publication(
            &journal,
            &first,
            "failed step unavailable",
            IncompletePublication::PreflightRepairEvidenceUnavailable,
        )
        .await
        .unwrap();
        let result = run_history(&journal, &first).await.unwrap();
        assert_eq!(result["state"], "blocked");
        assert_eq!(
            result["outcome"]["error"],
            "preflight_repair_evidence_unavailable"
        );
        assert!(result["preflight"].is_null());
        let second = next_preflight_occurrence(&journal, time + MIN_INTERVAL * 2).await;
        assert_eq!(
            admit_preflight(&journal, &second, &basis, false)
                .await
                .unwrap(),
            PreflightAdmission::Proceed
        );
        finish_incomplete_publication(
            &journal,
            &second,
            "no effect",
            IncompletePublication::NoEffect,
        )
        .await
        .unwrap();
        let third = next_preflight_occurrence(&journal, time + MIN_INTERVAL * 3).await;
        finish_incomplete_publication(
            &journal,
            &third,
            "failed step unavailable",
            IncompletePublication::PreflightRepairEvidenceUnavailable,
        )
        .await
        .unwrap();
        let fourth = next_preflight_occurrence(&journal, time + MIN_INTERVAL * 4).await;
        assert_eq!(
            admit_preflight(&journal, &fourth, &basis, false)
                .await
                .unwrap(),
            PreflightAdmission::Proceed
        );
        finish_incomplete_publication(
            &journal,
            &fourth,
            "no effect",
            IncompletePublication::NoEffect,
        )
        .await
        .unwrap();
        let fifth = next_preflight_occurrence(&journal, time + MIN_INTERVAL * 5).await;
        assert_eq!(
            admit_preflight(&journal, &fifth, &basis, false)
                .await
                .unwrap(),
            PreflightAdmission::UnchangedBlocked
        );
    }

    #[tokio::test]
    async fn preflight_defer_persists_and_resets_only_on_changed_basis_or_explicit_resume() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("db");
        let journal = EventJournal::open(&path).unwrap();
        let id = create(&journal, preflight_test_definition()).await.unwrap();
        let first = due(&journal).await.unwrap().remove(0);
        claim(&journal, &first).await.unwrap();
        let basis = preflight_test_basis();
        let time = now();
        assert_eq!(
            admit_preflight(&journal, &first, &basis, false)
                .await
                .unwrap(),
            PreflightAdmission::Proceed
        );
        assert!(admit_preflight(&journal, &first, &basis, false)
            .await
            .is_err());
        finish_incomplete_publication(
            &journal,
            &first,
            "no effect",
            IncompletePublication::NoEffect,
        )
        .await
        .unwrap();
        let second = next_preflight_occurrence(&journal, time + MIN_INTERVAL * 2).await;
        assert_eq!(
            admit_preflight(&journal, &second, &basis, false)
                .await
                .unwrap(),
            PreflightAdmission::Proceed
        );
        finish(&journal, &second, Err("provider_rate_limited"))
            .await
            .unwrap();
        drop(journal);
        let journal = EventJournal::open(&path).unwrap();
        let third = next_preflight_occurrence(&journal, time + MIN_INTERVAL * 3).await;
        assert_eq!(
            admit_preflight(&journal, &third, &basis, false)
                .await
                .unwrap(),
            PreflightAdmission::UnchangedBlocked
        );
        assert_eq!(
            run_history(&journal, &third).await.unwrap()["publication_intent"],
            false
        );
        finish_incomplete_publication(
            &journal,
            &third,
            "deferred",
            IncompletePublication::UnchangedBlocked,
        )
        .await
        .unwrap();
        let fourth = next_preflight_occurrence(&journal, time + MIN_INTERVAL * 4).await;
        let mut waiting = basis.clone();
        waiting.ci = PreflightCi::Pending;
        waiting.ci_digest = "c".repeat(64);
        assert_eq!(
            admit_preflight(&journal, &fourth, &waiting, false)
                .await
                .unwrap(),
            PreflightAdmission::CiPending
        );
        finish_incomplete_publication(
            &journal,
            &fourth,
            "waiting",
            IncompletePublication::PreflightPending,
        )
        .await
        .unwrap();
        let fifth = next_preflight_occurrence(&journal, time + MIN_INTERVAL * 5).await;
        assert_eq!(
            admit_preflight(&journal, &fifth, &basis, false)
                .await
                .unwrap(),
            PreflightAdmission::UnchangedBlocked
        );
        finish_incomplete_publication(
            &journal,
            &fifth,
            "deferred",
            IncompletePublication::UnchangedBlocked,
        )
        .await
        .unwrap();
        enable(&journal, &id, false, false).await.unwrap();
        enable(&journal, &id, true, false).await.unwrap();
        let sixth = next_preflight_occurrence(&journal, time + MIN_INTERVAL * 6).await;
        assert_eq!(
            admit_preflight(&journal, &sixth, &basis, true)
                .await
                .unwrap(),
            PreflightAdmission::ProviderCooldown
        );
        finish_incomplete_publication(
            &journal,
            &sixth,
            "cooldown",
            IncompletePublication::ProviderCooldown,
        )
        .await
        .unwrap();
        let seventh = next_preflight_occurrence(&journal, time + MIN_INTERVAL * 7).await;
        assert_eq!(
            admit_preflight(&journal, &seventh, &basis, false)
                .await
                .unwrap(),
            PreflightAdmission::Proceed
        );
        finish_incomplete_publication(
            &journal,
            &seventh,
            "no effect",
            IncompletePublication::NoEffect,
        )
        .await
        .unwrap();
        let eighth = next_preflight_occurrence(&journal, time + MIN_INTERVAL * 8).await;
        let mut changed = basis.clone();
        changed.head_sha = "d".repeat(40);
        assert_eq!(
            admit_preflight(&journal, &eighth, &changed, false)
                .await
                .unwrap(),
            PreflightAdmission::Proceed
        );
    }

    #[tokio::test]
    async fn preflight_defer_does_not_age_out_after_256_cheap_wakes_or_late_retry_event() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("db");
        let journal = EventJournal::open(&path).unwrap();
        let id = create(&journal, preflight_test_definition()).await.unwrap();
        let time = now();
        let first = due(&journal).await.unwrap().remove(0);
        claim(&journal, &first).await.unwrap();
        let basis = preflight_test_basis();
        assert_eq!(
            admit_preflight(&journal, &first, &basis, false)
                .await
                .unwrap(),
            PreflightAdmission::Proceed
        );
        finish_incomplete_publication(
            &journal,
            &first,
            "no effect",
            IncompletePublication::NoEffect,
        )
        .await
        .unwrap();
        let second = next_preflight_occurrence(&journal, time + MIN_INTERVAL * 2).await;
        assert_eq!(
            admit_preflight(&journal, &second, &basis, false)
                .await
                .unwrap(),
            PreflightAdmission::Proceed
        );
        finish(&journal, &second, Err("provider_rate_limited"))
            .await
            .unwrap();
        let third = next_preflight_occurrence(&journal, time + MIN_INTERVAL * 3).await;
        assert_eq!(
            admit_preflight(&journal, &third, &basis, false)
                .await
                .unwrap(),
            PreflightAdmission::UnchangedBlocked
        );
        finish_incomplete_publication(
            &journal,
            &third,
            "deferred",
            IncompletePublication::UnchangedBlocked,
        )
        .await
        .unwrap();
        {
            // Stable fixture of 260 later metadata-only wakes using the actual
            // deferred receipt, not 260 calls to provider or wall-clock sleeps.
            let mut db = journal.database.lock().await;
            let payload = runs::latest_run_event(db.connection(), &third, PREFLIGHT_DEFERRED)
                .unwrap()
                .unwrap()
                .payload_json;
            for index in 0..260 {
                let key = format!("fixture-cheap-{index}");
                let row = runs::AutomationRunRecord {
                    run_id: key.clone(),
                    definition_id: id.clone(),
                    revision: 1,
                    owner_scope: SCOPE.into(),
                    idempotency_key: key.clone(),
                    payload_hash: "a".repeat(64),
                    state: "blocked".into(),
                    generation: 1,
                    permission_snapshot: "{}".into(),
                    approval_snapshot: "{}".into(),
                };
                let timestamp = time + MIN_INTERVAL * 3 + 1000 + index;
                runs::insert_run(db.connection(), &row, timestamp).unwrap();
                assert!(runs::transition_run(
                    db.connection_mut(),
                    runs::RunTransition {
                        run_id: &key,
                        from_state: "blocked",
                        to_state: "blocked",
                        generation: 1,
                        event_type: PREFLIGHT_DEFERRED,
                        payload_json: &payload,
                        now_ms: timestamp,
                    }
                )
                .unwrap());
            }
            assert_eq!(
                runs::list_android_preflight_history(
                    db.connection(),
                    SCOPE,
                    &id,
                    Some(1),
                    false,
                    256
                )
                .unwrap()
                .len(),
                2
            );
        }
        drop(journal);
        let journal = EventJournal::open(&path).unwrap();
        let fourth = next_preflight_occurrence(&journal, time + MIN_INTERVAL * 4).await;
        assert_eq!(
            admit_preflight(&journal, &fourth, &basis, false)
                .await
                .unwrap(),
            PreflightAdmission::UnchangedBlocked
        );
        finish_incomplete_publication(
            &journal,
            &fourth,
            "deferred",
            IncompletePublication::UnchangedBlocked,
        )
        .await
        .unwrap();
        {
            let mut db = journal.database.lock().await;
            let run = runs::get_run(db.connection(), &fourth).unwrap().unwrap();
            for _ in 0..260 {
                assert!(runs::transition_run(
                    db.connection_mut(),
                    runs::RunTransition {
                        run_id: &fourth,
                        from_state: "blocked",
                        to_state: "blocked",
                        generation: run.generation,
                        event_type: "fixture.noise",
                        payload_json: "{}",
                        now_ms: now(),
                    }
                )
                .unwrap());
            }
        }
        enable(&journal, &id, false, false).await.unwrap();
        enable(&journal, &id, true, false).await.unwrap();
        let fifth = next_preflight_occurrence(&journal, time + MIN_INTERVAL * 5).await;
        assert_eq!(
            admit_preflight(&journal, &fifth, &basis, false)
                .await
                .unwrap(),
            PreflightAdmission::Proceed
        );
    }

    #[tokio::test]
    async fn late_publication_intent_keeps_uncertain_gate_beyond_first_event_page() {
        let dir = tempfile::tempdir().unwrap();
        let journal = EventJournal::open(dir.path().join("db")).unwrap();
        let id = create(&journal, preflight_test_definition()).await.unwrap();
        let first = due(&journal).await.unwrap().remove(0);
        claim(&journal, &first).await.unwrap();
        {
            let mut db = journal.database.lock().await;
            let run = runs::get_run(db.connection(), &first).unwrap().unwrap();
            for _ in 0..260 {
                assert!(runs::transition_run(
                    db.connection_mut(),
                    runs::RunTransition {
                        run_id: &first,
                        from_state: "running",
                        to_state: "running",
                        generation: run.generation,
                        event_type: "fixture.noise",
                        payload_json: "{}",
                        now_ms: now(),
                    }
                )
                .unwrap());
            }
        }
        publication_intent(
            &journal,
            &first,
            &json!({"ready":true,"repository":"owner/repo","branch":"main"}),
        )
        .await
        .unwrap();
        finish(&journal, &first, Err("publication_uncertain_check_github"))
            .await
            .unwrap();
        assert_eq!(
            run_history(&journal, &first).await.unwrap()["publication_intent"],
            true
        );
        assert!(enable(&journal, &id, true, false).await.is_err());
        assert!(enable(&journal, &id, true, true).await.is_ok());
    }

    #[tokio::test]
    async fn configured_untriggered_and_inconclusive_remain_no_model_after_owner_retry() {
        let dir = tempfile::tempdir().unwrap();
        let journal = EventJournal::open(dir.path().join("db")).unwrap();
        let id = create(&journal, preflight_test_definition()).await.unwrap();
        let time = now();
        let first = due(&journal).await.unwrap().remove(0);
        claim(&journal, &first).await.unwrap();
        let mut basis = preflight_test_basis();
        basis.ci = PreflightCi::Untriggered;
        assert_eq!(
            admit_preflight(&journal, &first, &basis, false)
                .await
                .unwrap(),
            PreflightAdmission::CiUntriggered
        );
        finish_incomplete_publication(
            &journal,
            &first,
            "untriggered",
            IncompletePublication::PreflightUntriggered,
        )
        .await
        .unwrap();
        enable(&journal, &id, false, false).await.unwrap();
        enable(&journal, &id, true, false).await.unwrap();
        let second = next_preflight_occurrence(&journal, time + MIN_INTERVAL * 2).await;
        assert_eq!(
            admit_preflight(&journal, &second, &basis, false)
                .await
                .unwrap(),
            PreflightAdmission::CiUntriggered
        );
        finish_incomplete_publication(
            &journal,
            &second,
            "untriggered",
            IncompletePublication::PreflightUntriggered,
        )
        .await
        .unwrap();
        let third = next_preflight_occurrence(&journal, time + MIN_INTERVAL * 3).await;
        basis.ci = PreflightCi::Inconclusive;
        assert_eq!(
            admit_preflight(&journal, &third, &basis, false)
                .await
                .unwrap(),
            PreflightAdmission::CiInconclusive
        );
    }

    #[tokio::test]
    async fn preflight_user_cancellation_does_not_consume_failure_budget() {
        let dir = tempfile::tempdir().unwrap();
        let journal = EventJournal::open(dir.path().join("db")).unwrap();
        create(&journal, preflight_test_definition()).await.unwrap();
        let base = now();
        let first = due(&journal).await.unwrap().remove(0);
        claim(&journal, &first).await.unwrap();
        let basis = preflight_test_basis();
        assert_eq!(
            admit_preflight(&journal, &first, &basis, false)
                .await
                .unwrap(),
            PreflightAdmission::Proceed
        );
        finish(&journal, &first, Err("cancelled_by_system"))
            .await
            .unwrap();
        let second = next_preflight_occurrence(&journal, base + MIN_INTERVAL * 2).await;
        assert_eq!(
            admit_preflight(&journal, &second, &basis, false)
                .await
                .unwrap(),
            PreflightAdmission::Proceed
        );
        finish_incomplete_publication(
            &journal,
            &second,
            "no effect",
            IncompletePublication::NoEffect,
        )
        .await
        .unwrap();
        let third = next_preflight_occurrence(&journal, base + MIN_INTERVAL * 3).await;
        assert_eq!(
            admit_preflight(&journal, &third, &basis, false)
                .await
                .unwrap(),
            PreflightAdmission::Proceed
        );
    }

    #[tokio::test]
    async fn preflight_rejects_foreign_scope_and_fences_prior_unverified_receipt() {
        let dir = tempfile::tempdir().unwrap();
        let journal = EventJournal::open(dir.path().join("db")).unwrap();
        create(&journal, preflight_test_definition()).await.unwrap();
        let first = due(&journal).await.unwrap().remove(0);
        claim(&journal, &first).await.unwrap();
        let basis = preflight_test_basis();
        let mut foreign = basis.clone();
        foreign.branch = "other".into();
        assert!(admit_preflight(&journal, &first, &foreign, false)
            .await
            .is_err());
        assert_eq!(
            admit_preflight(&journal, &first, &basis, false)
                .await
                .unwrap(),
            PreflightAdmission::Proceed
        );
        publication_intent(
            &journal,
            &first,
            &json!({"ready":true,"repository":"owner/repo","branch":"main"}),
        )
        .await
        .unwrap();
        publication_receipt(
            &journal,
            &first,
            &json!({"sha":basis.head_sha,"branch":"main","url":"https://example.invalid/receipt"}),
        )
        .await
        .unwrap();
        finish_partial(&journal, &first, "no readback yet")
            .await
            .unwrap();
        let second = next_preflight_occurrence(&journal, now() + MIN_INTERVAL * 2).await;
        assert_eq!(
            admit_preflight(&journal, &second, &basis, false)
                .await
                .unwrap(),
            PreflightAdmission::PreviousPublicationUnverified
        );
    }

    async fn insert_chat_run(
        journal: &EventJournal,
        schedule: &str,
        index: usize,
        state: &str,
    ) -> String {
        let id = format!("fixture-chat-{schedule}-{index}");
        let db = journal.database.lock().await;
        runs::insert_run(
            db.connection(),
            &runs::AutomationRunRecord {
                run_id: id.clone(),
                definition_id: schedule.into(),
                revision: 1,
                owner_scope: SCOPE.into(),
                idempotency_key: id.clone(),
                payload_hash: "a".repeat(64),
                state: state.into(),
                generation: 1,
                permission_snapshot: "{}".into(),
                approval_snapshot: "{}".into(),
            },
            now() + index as i64,
        )
        .unwrap();
        id
    }

    #[tokio::test]
    async fn real_scheduled_chat_modes_freeze_epoch_and_keep_exact_project_turns() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("db");
        let journal = EventJournal::open(&path).unwrap();
        let mut def = definition();
        def.project = uuid::Uuid::new_v4().to_string();
        let id = create(&journal, def.clone()).await.unwrap();
        // Simulate a pre-upgrade historical run; never fabricate its chat.
        let legacy = insert_chat_run(&journal, &id, 0, "blocked").await;
        assert!(run_history(&journal, &legacy).await.unwrap()["chat_id"].is_null());
        let hash = {
            let db = journal.database.lock().await;
            db.connection().execute("UPDATE automation_definitions SET android_chat_mode=NULL WHERE definition_id=?1",[&id]).unwrap();
            runs::get_definition(db.connection(), &id, 1, SCOPE)
                .unwrap()
                .unwrap()
                .definition_hash
        };
        let row = list(&journal).await.unwrap();
        assert_eq!(
            row["schedules"][0]["definition"]["chat_mode"],
            "new_per_run"
        );
        assert_eq!(row["schedules"][0]["chat_mode_epoch"], 0);
        let first = insert_chat_run(&journal, &id, 1, "queued").await;
        claim(&journal, &first).await.unwrap();
        assert!(claim(&journal, &first).await.is_err());
        let one = run_history(&journal, &first).await.unwrap();
        assert_eq!(one["chat_mode"], "new_per_run");
        assert_eq!(one["chat_mode_epoch"], 0);
        let first_chat = one["chat_id"].as_str().unwrap();
        assert_eq!(
            journal.hive_agent_history(first_chat).await.unwrap()[0].content,
            def.task
        );
        // Scheduled claim won this ordering: ordinary storage acceptance and
        // append must refuse it even if a stale foreground UI had passed precheck.
        let first_turn = one["chat_turn_id"].as_str().unwrap();
        assert!(journal
            .accept_hive_agent_turn(first_chat, "android-local", "ordinary-race", "ordinary")
            .await
            .is_err());
        assert!(journal
            .accept_hive_agent_turn(first_chat, "android-local", first_turn, &def.task)
            .await
            .is_err());
        assert!(journal
            .append_hive_agent_result(first_chat, "android-local", first_turn, "ordinary result")
            .await
            .is_err());
        {
            let db = journal.database.lock().await;
            assert!(
                evohime_local_storage::domains::audit::claim_message_dispatch(
                    db.connection(),
                    first_chat,
                    first_turn
                )
                .is_err()
            );
            // Emulate an adversarial stale dispatch marker in the fixture; the
            // guarded UPDATE must still refuse managed finish/return-to-accepted.
            db.connection()
                .execute(
                    "UPDATE conversation_log_client_messages SET dispatch_state='dispatching'
                WHERE conversation_id=?1 AND client_message_id=?2",
                    [first_chat, first_turn],
                )
                .unwrap();
            assert!(
                evohime_local_storage::domains::audit::finish_message_dispatch(
                    db.connection(),
                    first_chat,
                    first_turn,
                    true
                )
                .is_err()
            );
            assert!(
                evohime_local_storage::domains::audit::finish_message_dispatch(
                    db.connection(),
                    first_chat,
                    first_turn,
                    false
                )
                .is_err()
            );
            let state: String = db
                .connection()
                .query_row(
                    "SELECT dispatch_state FROM conversation_log_client_messages
                WHERE conversation_id=?1 AND client_message_id=?2",
                    [first_chat, first_turn],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(state, "dispatching");
            db.connection()
                .execute(
                    "UPDATE conversation_log_client_messages SET dispatch_state='accepted'
                WHERE conversation_id=?1 AND client_message_id=?2",
                    [first_chat, first_turn],
                )
                .unwrap();
        }
        assert_eq!(
            journal.hive_agent_history(first_chat).await.unwrap().len(),
            1
        );
        // Changing presentation while a running turn exists must not alter that turn.
        set_chat_mode(&journal, &id, "shared").await.unwrap();
        set_chat_mode(&journal, &id, "shared").await.unwrap();
        assert_eq!(
            list(&journal).await.unwrap()["schedules"][0]["chat_mode_epoch"],
            1
        );
        set_chat_mode(&journal, &id, "new_per_run").await.unwrap();
        let view = list(&journal).await.unwrap();
        assert_eq!(view["schedules"][0]["chat_mode_epoch"], 2);
        assert_eq!(
            run_history(&journal, &first).await.unwrap()["chat_mode_epoch"],
            0
        );
        assert_eq!(view["schedules"][0]["definition"]["chat_mode_epoch"], 2);
        {
            let db = journal.database.lock().await;
            assert_eq!(
                runs::get_definition(db.connection(), &id, 1, SCOPE)
                    .unwrap()
                    .unwrap()
                    .definition_hash,
                hash
            );
        }
        finish(&journal, &first, Ok("first actual result"))
            .await
            .unwrap();
        let second = insert_chat_run(&journal, &id, 2, "queued").await;
        claim(&journal, &second).await.unwrap();
        let two = run_history(&journal, &second).await.unwrap();
        assert_ne!(one["chat_id"], two["chat_id"]);
        assert_eq!(two["chat_mode_epoch"], 2);
        finish(&journal, &second, Ok("second result"))
            .await
            .unwrap();

        set_chat_mode(&journal, &id, "shared").await.unwrap();
        let a = insert_chat_run(&journal, &id, 3, "queued").await;
        claim(&journal, &a).await.unwrap();
        let a_view = run_history(&journal, &a).await.unwrap();
        finish(&journal, &a, Ok("shared first")).await.unwrap();
        let b = insert_chat_run(&journal, &id, 4, "queued").await;
        claim(&journal, &b).await.unwrap();
        let b_view = run_history(&journal, &b).await.unwrap();
        assert_eq!(a_view["chat_id"], b_view["chat_id"]);
        assert_ne!(a_view["chat_turn_id"], b_view["chat_turn_id"]);
        assert_eq!(b_view["chat_mode_epoch"], 3);
        finish(&journal, &b, Ok("shared second")).await.unwrap();
        enable(&journal, &id, false, false).await.unwrap();
        delete(&journal, &id).await.unwrap();
        let reopened = EventJournal::open(path).unwrap();
        let catalog = scheduled_chats(&reopened, "").await.unwrap();
        assert_eq!(catalog["scheduled_chats"].as_array().unwrap().len(), 3);
        assert!(catalog["scheduled_chats"]
            .as_array()
            .unwrap()
            .iter()
            .all(|row| row["project"] == def.project));
        let shared = b_view["chat_id"].as_str().unwrap();
        let transcript = reopened.hive_agent_history(shared).await.unwrap();
        assert_eq!(transcript.len(), 4);
        assert!(transcript[1].content.contains("shared first"));
        assert!(transcript[3].content.contains("shared second"));
        assert_eq!(
            run_history(&reopened, &legacy).await.unwrap()["chat_id"],
            Value::Null
        );
    }

    #[tokio::test]
    async fn scheduled_chat_modes_keep_one_project_link_after_redelivery_and_restart() {
        for mode in ["new_per_run", "shared"] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("db");
            let journal = EventJournal::open(&path).unwrap();
            let mut def = definition();
            def.project = uuid::Uuid::new_v4().to_string();
            let schedule = create_with_chat_mode(&journal, def.clone(), mode)
                .await
                .unwrap();
            let run = insert_chat_run(&journal, &schedule, 1, "queued").await;
            claim(&journal, &run).await.unwrap();
            // A repeated delivery cannot admit a second turn or change the link.
            assert!(claim(&journal, &run).await.is_err());
            let initial = run_history(&journal, &run).await.unwrap();
            assert_eq!(initial["chat_mode"], mode);
            assert_eq!(initial["definition"]["project"], def.project);
            let chat_id = initial["chat_id"].as_str().unwrap().to_owned();
            finish(&journal, &run, Ok("stable scheduled result"))
                .await
                .unwrap();

            let reopened = EventJournal::open(path).unwrap();
            scheduled_chats(&reopened, "").await.unwrap();
            scheduled_chats(&reopened, "").await.unwrap();
            let recovered = run_history(&reopened, &run).await.unwrap();
            assert_eq!(recovered["chat_id"], chat_id);
            assert_eq!(recovered["definition"]["project"], def.project);
            assert_eq!(recovered["state"], "completed");
            let transcript = reopened.hive_agent_history(&chat_id).await.unwrap();
            assert_eq!(transcript.len(), 2);
            assert_eq!(transcript[0].content, def.task);
            assert!(transcript[1].content.contains("stable scheduled result"));
        }
    }

    #[tokio::test]
    async fn scheduled_chat_terminal_projection_recovers_exactly_once_and_keeps_real_reason() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("db");
        let journal = EventJournal::open(&path).unwrap();
        create(&journal, definition()).await.unwrap();
        let run = due(&journal).await.unwrap().remove(0);
        claim(&journal, &run).await.unwrap();
        let linked = run_history(&journal, &run).await.unwrap();
        let chat = linked["chat_id"].as_str().unwrap();
        let turn = linked["chat_turn_id"].as_str().unwrap();
        let mut activity = RunActivity::default();
        activity.record("budget", "no_effect", &[]);
        activity.diagnostic("task_metric_model_requests", 15);
        activity.diagnostic("task_metric_tool_calls", 16);
        record_activity(&journal, &run, &activity).await.unwrap();
        // Actual durable terminal transition, simulate interruption before the chat projection.
        {
            let mut db = journal.database.lock().await;
            let stored = runs::get_run(db.connection(), &run).unwrap().unwrap();
            assert!(runs::transition_run(
                db.connection_mut(),
                runs::RunTransition {
                    run_id: &run,
                    from_state: "running",
                    to_state: "blocked",
                    generation: stored.generation,
                    event_type: "android_hive.result",
                    payload_json: r#"{"result":"actual incomplete","error":"partial_result"}"#,
                    now_ms: now(),
                }
            )
            .unwrap());
        }
        let reopened = EventJournal::open(path).unwrap();
        scheduled_chats(&reopened, "").await.unwrap();
        scheduled_chats(&reopened, "").await.unwrap();
        let transcript = reopened.hive_agent_history(chat).await.unwrap();
        assert_eq!(transcript.len(), 2);
        assert!(transcript[1].content.contains("actual incomplete"));
        assert!(transcript[1].content.contains("no_effect"));
        assert!(transcript[1].content.contains("15"));
        let activity = reopened
            .portable_turn_payload(chat, "android-local", turn, "android_turn_activity")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(activity["scheduled_run"]["stop_reason"], "no_effect");
        assert_eq!(activity["calls"], 16);
        let db = reopened.database.lock().await;
        let count: i64 = db
            .connection()
            .query_row(
                "SELECT COUNT(*) FROM conversation_log_events
            WHERE conversation_id=?1 AND turn_id=?2 AND kind='assistant_message_finalized'",
                [chat, turn],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(count, 1);
    }

    #[tokio::test]
    async fn scheduled_chat_collision_never_adopts_an_existing_unmanaged_conversation() {
        let dir = tempfile::tempdir().unwrap();
        let journal = EventJournal::open(dir.path().join("db")).unwrap();
        let id = create(&journal, definition()).await.unwrap();
        let run = due(&journal).await.unwrap().remove(0);
        let chat = format!("android-chat-{}", stable_chat_uuid("run", &run));
        journal
            .accept_hive_agent_turn(
                &chat,
                "android-local",
                "ordinary-turn",
                "ordinary user message",
            )
            .await
            .unwrap();
        assert!(claim(&journal, &run).await.is_err());
        let rejected = run_history(&journal, &run).await.unwrap();
        assert!(rejected["chat_id"].is_null());
        assert_eq!(rejected["state"], "blocked");
        assert_eq!(
            rejected["outcome"]["error"],
            "scheduled_chat_admission_rejected"
        );
        recover(&journal).await.unwrap();
        let transcript = journal.hive_agent_history(&chat).await.unwrap();
        assert_eq!(transcript.len(), 1);
        assert_eq!(transcript[0].content, "ordinary user message");
        assert!(
            scheduled_chats(&journal, "").await.unwrap()["scheduled_chats"]
                .as_array()
                .unwrap()
                .is_empty()
        );
        assert!(!id.is_empty());
    }

    #[tokio::test]
    async fn cancelled_real_chat_accepts_one_late_actual_activity_without_new_result_or_attempt() {
        let dir = tempfile::tempdir().unwrap();
        let journal = EventJournal::open(dir.path().join("db")).unwrap();
        let id = create(&journal, definition()).await.unwrap();
        let run = due(&journal).await.unwrap().remove(0);
        claim(&journal, &run).await.unwrap();
        let linked = run_history(&journal, &run).await.unwrap();
        let chat = linked["chat_id"].as_str().unwrap();
        let turn = linked["chat_turn_id"].as_str().unwrap();
        assert_eq!(
            enable(&journal, &id, false, false).await.unwrap(),
            vec![run.clone()]
        );
        let before = run_history(&journal, &run).await.unwrap();
        let transcript = journal.hive_agent_history(chat).await.unwrap();
        assert_eq!(transcript.len(), 2);
        let initial_answer = transcript[1].content.clone();
        let run_timestamp = {
            let db = journal.database.lock().await;
            db.connection()
                .query_row(
                    "SELECT updated_at_ms FROM automation_runs WHERE run_id=?1",
                    [&run],
                    |row| row.get::<_, i64>(0),
                )
                .unwrap()
        };
        let mut partial = RunActivity::default();
        partial.record("usage_start", "", &[]);
        partial.record("tool_start", "", &[]);
        record_activity(&journal, &run, &partial).await.unwrap();
        record_activity(&journal, &run, &partial).await.unwrap();
        let mut conflicting = RunActivity::default();
        conflicting.record("budget", "no_effect", &[]);
        assert!(record_activity(&journal, &run, &conflicting).await.is_err());
        let after = run_history(&journal, &run).await.unwrap();
        assert_eq!(after["state"], "cancelled");
        for key in ["outcome", "preflight", "publication", "publication_intent"] {
            assert_eq!(before[key], after[key]);
        }
        let transcript = journal.hive_agent_history(chat).await.unwrap();
        assert_eq!(transcript.len(), 2);
        assert_eq!(transcript[1].content, initial_answer);
        let activity = journal
            .portable_turn_payload(chat, "android-local", turn, "android_turn_activity")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(activity["state"], "cancelled");
        assert_eq!(activity["steps"].as_array().unwrap().len(), 2);
        assert!(activity["calls"].is_null());
        let db = journal.database.lock().await;
        assert_eq!(
            db.connection()
                .query_row(
                    "SELECT updated_at_ms FROM automation_runs WHERE run_id=?1",
                    [&run],
                    |row| row.get::<_, i64>(0)
                )
                .unwrap(),
            run_timestamp
        );
        assert_eq!(db.connection().query_row("SELECT COUNT(*) FROM automation_run_events WHERE run_id=?1 AND event_type='android_hive.activity'",[&run],|row|row.get::<_,i64>(0)).unwrap(),1);
    }

    #[tokio::test]
    async fn shared_chat_catalog_refreshes_old_late_activity_without_changing_latest_turn() {
        let dir = tempfile::tempdir().unwrap();
        let journal = EventJournal::open(dir.path().join("db")).unwrap();
        let id = create_with_chat_mode(&journal, definition(), "shared")
            .await
            .unwrap();
        let first = insert_chat_run(&journal, &id, 1, "queued").await;
        claim(&journal, &first).await.unwrap();
        enable(&journal, &id, false, false).await.unwrap();
        enable(&journal, &id, true, false).await.unwrap();
        let second = insert_chat_run(&journal, &id, 2, "queued").await;
        claim(&journal, &second).await.unwrap();
        let newest = run_history(&journal, &second).await.unwrap();
        // Deterministic ordering independent of runner wall-clock granularity.
        {
            let db = journal.database.lock().await;
            db.connection().execute("UPDATE android_hive_chat_links SET created_at_ms=1,updated_at_ms=1 WHERE run_id=?1",[&first]).unwrap();
            db.connection().execute("UPDATE android_hive_chat_links SET created_at_ms=2,updated_at_ms=2 WHERE run_id=?1",[&second]).unwrap();
        }
        let before = scheduled_chats(&journal, "").await.unwrap();
        assert_eq!(before["scheduled_chats"][0]["updated_at_ms"], 2);
        assert_eq!(before["scheduled_chats"][0]["running"], true);
        let mut activity = RunActivity::default();
        activity.record("usage_start", "", &[]);
        record_activity(&journal, &first, &activity).await.unwrap();
        let after = scheduled_chats(&journal, "").await.unwrap();
        assert!(
            after["scheduled_chats"][0]["updated_at_ms"]
                .as_i64()
                .unwrap()
                > 2
        );
        assert_eq!(
            after["scheduled_chats"][0]["latest_turn_id"],
            newest["chat_turn_id"]
        );
        assert_eq!(after["scheduled_chats"][0]["running"], true);
        finish(&journal, &second, Ok("second actual result"))
            .await
            .unwrap();
        assert_eq!(
            scheduled_chats(&journal, "").await.unwrap()["scheduled_chats"][0]["running"],
            false
        );
    }

    #[test]
    fn scheduled_chat_projection_keeps_known_provider_error_and_honest_omission() {
        let activity = json!({"events":vec![json!({"kind":"model"});98],"omitted":7});
        let (text, projection) = scheduled_terminal_content(
            "failed",
            &json!({"outcome":{"error":"Ошибка провайдера: provider_rate_limited"}}),
            &activity,
        );
        assert!(text.contains("provider_rate_limited"));
        assert_eq!(
            projection["scheduled_run"]["error"],
            "provider_rate_limited"
        );
        assert_eq!(projection["steps"].as_array().unwrap().len(), 96);
        assert_eq!(projection["scheduled_run"]["omitted"], 9);
        assert_eq!(projection["timeline_omitted"], 9);
        let (text, projection) = scheduled_terminal_content(
            "failed",
            &json!({"outcome":{"error":"Ошибка провайдера: private credentials"}}),
            &json!({"events":vec![json!({"kind":"model"});98]}),
        );
        assert!(!text.contains("private credentials"));
        assert!(projection["scheduled_run"]["error"].is_null());
        assert_eq!(projection["scheduled_run"]["projection_omitted"], 2);
        assert_eq!(projection["scheduled_run"]["omitted_unknown"], true);
        assert!(projection["timeline_omitted"].is_null());
        let (text, projection) = scheduled_terminal_content(
            "failed",
            &json!({"outcome":{"error":"private_secret"}}),
            &Value::Null,
        );
        assert!(!text.contains("private_secret"));
        assert!(projection["scheduled_run"]["error"].is_null());
    }

    #[test]
    fn scheduled_chat_projection_exposes_only_confirmed_publication_and_real_ci() {
        let sha = "a".repeat(40);
        let receipt = json!({"outcome":{"publication":{"sha":sha,"readback_verified":false,"ci_state":"pending","repository":"private/repo","raw":"secret"}}});
        let (text, activity) = scheduled_terminal_content("blocked", &receipt, &Value::Null);
        assert!(text.contains(&sha));
        assert!(text.contains("не подтверждена"));
        assert_eq!(
            activity["scheduled_run"]["publication"]["ci_state"],
            "pending"
        );
        assert_eq!(
            activity["scheduled_run"]["publication"]["readback_verified"],
            false
        );
        assert!(!activity.to_string().contains("private/repo"));
        assert!(!activity.to_string().contains("secret"));
        let (text, activity) = scheduled_terminal_content(
            "blocked",
            &json!({"outcome":{"error":"publication_uncertain_check_github"}}),
            &Value::Null,
        );
        assert!(text.contains("Исход публикации не подтверждён"));
        assert_eq!(
            activity["scheduled_run"]["publication"]["state"],
            "uncertain"
        );
        let (text, activity) = scheduled_terminal_content(
            "blocked",
            &json!({"outcome":{"publication":{"sha":"unverified"}}}),
            &Value::Null,
        );
        assert!(!text.contains("Публикация подтверждена"));
        assert!(activity["scheduled_run"]["publication"].is_null());
    }

    #[tokio::test]
    async fn scheduled_chat_catalog_keyset_reaches_all_real_chats_beyond_recent_runs() {
        let dir = tempfile::tempdir().unwrap();
        let journal = EventJournal::open(dir.path().join("db")).unwrap();
        let id = create(&journal, definition()).await.unwrap();
        for index in 0..202 {
            let run = insert_chat_run(&journal, &id, index, "queued").await;
            claim(&journal, &run).await.unwrap();
            finish(&journal, &run, Ok("actual result")).await.unwrap();
        }
        let view = list(&journal).await.unwrap();
        assert_eq!(view["runs"].as_array().unwrap().len(), 40);
        let first = view["scheduled_chats"].as_array().unwrap();
        assert_eq!(first.len(), 200);
        let cursor = view["scheduled_chats_next"].as_str().unwrap();
        let second = scheduled_chats(&journal, cursor).await.unwrap();
        assert_eq!(second["scheduled_chats"].as_array().unwrap().len(), 2);
        assert!(second["scheduled_chats_next"].is_null());
        assert!(second["scheduled_chats"]
            .as_array()
            .unwrap()
            .iter()
            .all(|row| row["chat_id"].as_str().unwrap() > cursor));
        assert!(scheduled_chats(&journal, "invalid").await.is_err());
    }

    #[tokio::test]
    async fn scheduled_runs_are_claimed_once_and_results_survive_restart() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("db");
        let journal = EventJournal::open(&path).unwrap();
        let id = create(&journal, definition()).await.unwrap();
        let due_runs = due(&journal).await.unwrap();
        let run = &due_runs[0];
        claim(&journal, run).await.unwrap();
        assert!(claim(&journal, run).await.is_err());
        finish(&journal, run, Ok("result")).await.unwrap();
        assert!(finish(&journal, run, Ok("duplicate")).await.is_err());
        let _ = enable(&journal, &id, false, false).await.unwrap();
        let reopened = EventJournal::open(path).unwrap();
        let view = list(&reopened).await.unwrap();
        assert_eq!(view["runs"][0]["outcome"]["result"], "result");
        assert_eq!(view["schedules"][0]["enabled"], false);
    }
    #[tokio::test]
    async fn damaged_definition_does_not_hide_enabled_schedule_or_its_controls() {
        let dir = tempfile::tempdir().unwrap();
        let journal = EventJournal::open(dir.path().join("db")).unwrap();
        let id = create(&journal, definition()).await.unwrap();
        {
            let db = journal.database.lock().await;
            db.connection().execute(
                "UPDATE automation_definitions SET definition_json='{}' WHERE definition_id=?1 AND owner_scope=?2",
                rusqlite::params![id, SCOPE],
            ).unwrap();
        }
        let view = list(&journal).await.unwrap();
        assert_eq!(view["enabled_schedule_count"], 1);
        assert_eq!(view["schedules"][0]["id"], id);
        assert_eq!(view["schedules"][0]["enabled"], true);
        assert!(view["schedules"][0]["definition"].is_null());
        enable(&journal, &id, false, false).await.unwrap();
        let paused = list(&journal).await.unwrap();
        assert_eq!(paused["enabled_schedule_count"], 0);
        assert_eq!(paused["schedules"][0]["enabled"], false);
        assert!(enable(&journal, &id, true, true).await.is_err());
        delete(&journal, &id).await.unwrap();
        assert!(list(&journal).await.unwrap()["schedules"]
            .as_array()
            .unwrap()
            .is_empty());
    }

    #[tokio::test]
    async fn partial_background_result_is_not_completed() {
        let dir = tempfile::tempdir().unwrap();
        let journal = EventJournal::open(dir.path().join("db")).unwrap();
        create(&journal, definition()).await.unwrap();
        let due_runs = due(&journal).await.unwrap();
        let run = &due_runs[0];
        claim(&journal, run).await.unwrap();
        finish_partial(&journal, run, "evidence").await.unwrap();
        let view = list(&journal).await.unwrap();
        assert_eq!(view["runs"][0]["state"], "blocked");
        assert_eq!(view["runs"][0]["outcome"]["result"], "evidence");
    }

    #[test]
    fn run_activity_keeps_only_safe_provider_rate_limit_evidence() {
        let mut activity = RunActivity::default();
        activity.diagnostic("provider_rate_limited", 429);
        activity.diagnostic("provider_timeout", 0);
        activity.diagnostic("provider_rate_retry_wait_s", 60);
        activity.diagnostic("provider_rate_retry_attempt", 1);
        activity.diagnostic("provider_rate_retry_wait_s", 121);
        activity.diagnostic("provider_rate_retry_attempt", 2);
        activity.diagnostic("provider_rate_retry_attempt", 1);
        activity.diagnostic("provider_private_detail", 429);
        let value = serde_json::to_value(&activity).unwrap();
        assert_eq!(value["events"].as_array().unwrap().len(), 5);
        assert_eq!(value["events"][0]["http_status"], 429);
        assert!(value["events"][1]["http_status"].is_null());
        assert_eq!(value["events"][2]["wait_seconds"], 60);
        assert_eq!(value["metrics"]["provider_rate_retry_attempt"], 2);
        assert!(!value.to_string().contains("provider_private_detail"));
    }

    #[test]
    fn run_activity_keeps_reserved_admitted_and_actual_specialist_counts_separate() {
        let mut activity = RunActivity::default();
        activity.diagnostic("team_reserved_specialist_requests", 2);
        activity.diagnostic("team_admitted_specialists", 2);
        activity.diagnostic("team_scoped_read_attempts", 1);
        activity.diagnostic("team_scoped_read_attempts", 1);
        activity.diagnostic("team_specialist_logical_requests", 1);
        activity.diagnostic("team_specialist_completed", 1);
        activity.diagnostic("team_specialist_incomplete", 1);
        activity.diagnostic("team_duplicate_evidence", 0);
        let value = serde_json::to_value(&activity).unwrap();
        assert_eq!(value["metrics"]["team_reserved_specialist_requests"], 2);
        assert_eq!(value["metrics"]["team_admitted_specialists"], 2);
        assert_eq!(value["metrics"]["team_scoped_read_attempts"], 2);
        assert_eq!(value["metrics"]["team_specialist_logical_requests"], 1);
        assert_eq!(value["metrics"]["team_specialist_completed"], 1);
        assert_eq!(value["metrics"]["team_specialist_incomplete"], 1);
        assert!(value["metrics"]["task_metric_model_requests"].is_null());
    }

    #[tokio::test]
    async fn a_prose_only_publication_cycle_retains_evidence_but_never_completes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("db");
        let journal = EventJournal::open(&path).unwrap();
        let mut def = definition();
        def.github_session = uuid::Uuid::new_v4().to_string();
        def.repository = "owner/repo".into();
        def.branch = "main".into();
        def.publish = true;
        let id = create(&journal, def).await.unwrap();
        let run = due(&journal).await.unwrap().remove(0);
        claim(&journal, &run).await.unwrap();
        let mut activity = RunActivity::default();
        let tools = vec!["github_find_files".to_owned()];
        activity.record("usage_start", "private context estimate", &tools);
        activity.record("tool_start", "github_find_files", &tools);
        activity.record("tool_error", "github_find_files", &tools);
        activity.diagnostic("github_invalid_path", 1);
        activity.record("reasoning", "must never be persisted", &tools);
        activity.record("tool_start", "unadvertised secret", &tools);
        activity.record("budget", "stalled", &tools);
        activity.diagnostic("task_metric_model_requests", 1);
        record_activity(&journal, &run, &activity).await.unwrap();
        assert!(record_activity(&journal, &run, &activity).await.is_err());
        let report = "The next change cannot be justified from the observed evidence.";
        // Even a caller incorrectly using the completed path must fail closed.
        finish(&journal, &run, Ok(report)).await.unwrap();
        enable(&journal, &id, false, false).await.unwrap();
        delete(&journal, &id).await.unwrap();

        let reopened = EventJournal::open(&path).unwrap();
        let view = list(&reopened).await.unwrap();
        assert_eq!(view["schedules"].as_array().unwrap().len(), 0);
        assert_eq!(view["runs"][0]["definition"]["task"], "Review");
        assert_eq!(view["runs"][0]["state"], "blocked");
        let history = run_history(&reopened, &run).await.unwrap();
        assert_eq!(history["outcome"]["error"], "publication_not_performed");
        assert_eq!(history["outcome"]["result"], report);
        assert_eq!(history["publication_intent"], false);
        assert!(history["publication"].is_null());
        assert_eq!(history["activity"]["stop_reason"], "stalled");
        assert_eq!(
            history["activity"]["metrics"]["task_metric_model_requests"],
            1
        );
        assert_eq!(
            history["activity"]["events"][1]["tool"],
            "github_find_files"
        );
        assert_eq!(
            history["activity"]["events"][3]["reason"],
            "github_invalid_path"
        );
        let raw = history.to_string();
        assert!(!raw.contains("private context estimate"));
        assert!(!raw.contains("must never be persisted"));
        assert!(!raw.contains("unadvertised secret"));
        assert!(!raw.contains("github_session"));
        assert!(run_history(&reopened, "unknown-run").await.is_err());
    }

    #[tokio::test]
    async fn incomplete_plan_retains_report_and_explicit_failure_reason() {
        let dir = tempfile::tempdir().unwrap();
        let journal = EventJournal::open(dir.path().join("db")).unwrap();
        let mut def = definition();
        def.github_session = uuid::Uuid::new_v4().to_string();
        def.repository = "owner/repo".into();
        def.branch = "main".into();
        def.publish = true;
        create(&journal, def).await.unwrap();
        let schedule_view = list(&journal).await.unwrap();
        assert!(!schedule_view["schedules"]
            .to_string()
            .contains("github_session"));
        let run = due(&journal).await.unwrap().remove(0);
        claim(&journal, &run).await.unwrap();
        finish_incomplete_publication(
            &journal,
            &run,
            "A patch was staged but not finalized.",
            IncompletePublication::PlanIncomplete,
        )
        .await
        .unwrap();
        let history = run_history(&journal, &run).await.unwrap();
        assert_eq!(history["state"], "blocked");
        assert_eq!(history["outcome"]["error"], "unpublished_incomplete_plan");
        assert_eq!(
            history["outcome"]["result"],
            "A patch was staged but not finalized."
        );
        assert!(history["activity"].is_null());
        assert!(history["publication"].is_null());
    }

    #[tokio::test]
    async fn activity_does_not_clear_an_uncertain_publication() {
        let dir = tempfile::tempdir().unwrap();
        let journal = EventJournal::open(dir.path().join("db")).unwrap();
        let mut def = definition();
        def.github_session = uuid::Uuid::new_v4().to_string();
        def.repository = "owner/repo".into();
        def.branch = "main".into();
        def.publish = true;
        let id = create(&journal, def).await.unwrap();
        let run = due(&journal).await.unwrap().remove(0);
        claim(&journal, &run).await.unwrap();
        publication_intent(
            &journal,
            &run,
            &json!({"ready":true,"repository":"owner/repo","branch":"main"}),
        )
        .await
        .unwrap();
        let mut activity = RunActivity::default();
        for _ in 0..110 {
            activity.record("usage_start", "", &[]);
        }
        activity.record("budget", "output", &[]);
        record_activity(&journal, &run, &activity).await.unwrap();
        finish(&journal, &run, Err("task_timeout")).await.unwrap();
        let history = run_history(&journal, &run).await.unwrap();
        assert_eq!(history["publication_intent"], true);
        assert!(history["publication"].is_null());
        assert_eq!(
            history["outcome"]["error"],
            "publication_uncertain_check_github"
        );
        assert_eq!(history["activity"]["events"].as_array().unwrap().len(), 96);
        assert_eq!(history["activity"]["omitted"], 15);
        assert_eq!(history["activity"]["stop_reason"], "output");
        assert!(enable(&journal, &id, true, false).await.is_err());
        assert!(due(&journal).await.unwrap().is_empty());
        assert!(record_activity(&journal, &run, &activity).await.is_err());
        assert!(!history.to_string().contains("plan"));
    }

    #[tokio::test]
    async fn publication_requires_a_live_explicit_grant() {
        let dir = tempfile::tempdir().unwrap();
        let journal = EventJournal::open(dir.path().join("db")).unwrap();
        let id = create(&journal, definition()).await.unwrap();
        let due_runs = due(&journal).await.unwrap();
        let run = &due_runs[0];
        claim(&journal, run).await.unwrap();
        assert!(publication_intent(&journal, run, &json!({"ready":true}))
            .await
            .is_err());
        let _ = enable(&journal, &id, false, false).await.unwrap();
        assert!(finish(&journal, run, Ok("late")).await.is_err());
        delete(&journal, &id).await.unwrap();
        assert!(list(&journal).await.unwrap()["schedules"]
            .as_array()
            .unwrap()
            .is_empty());
    }
    #[tokio::test]
    async fn pause_returns_cancelled_run_ids_and_no_queued_work() {
        let dir = tempfile::tempdir().unwrap();
        let journal = EventJournal::open(dir.path().join("db")).unwrap();
        let id = create(&journal, definition()).await.unwrap();
        let due_runs = due(&journal).await.unwrap();
        claim(&journal, &due_runs[0]).await.unwrap();
        let cancelled = enable(&journal, &id, false, false).await.unwrap();
        assert_eq!(cancelled, due_runs);
        assert!(due(&journal).await.unwrap().is_empty());
        assert!(finish(&journal, &due_runs[0], Ok("late")).await.is_err());
    }

    #[tokio::test]
    async fn interrupted_publication_pauses_future_cycles_but_preserves_history() {
        let dir = tempfile::tempdir().unwrap();
        let journal = EventJournal::open(dir.path().join("db")).unwrap();
        let mut def = definition();
        def.github_session = uuid::Uuid::new_v4().to_string();
        def.repository = "owner/repo".into();
        def.branch = "main".into();
        def.publish = true;
        let id = create(&journal, def).await.unwrap();
        let due_runs = due(&journal).await.unwrap();
        let run = &due_runs[0];
        claim(&journal, run).await.unwrap();
        publication_intent(
            &journal,
            run,
            &json!({
                "ready":true, "repository":"owner/repo", "branch":"main"
            }),
        )
        .await
        .unwrap();
        recover(&journal).await.unwrap();
        let view = list(&journal).await.unwrap();
        assert_eq!(view["schedules"][0]["enabled"], false);
        assert_eq!(view["runs"][0]["state"], "blocked");
        assert_eq!(
            view["runs"][0]["outcome"]["error"],
            "publication_uncertain_check_github"
        );
        assert!(due(&journal).await.unwrap().is_empty());
        assert!(enable(&journal, &id, true, false).await.is_err());
        assert!(enable(&journal, &id, true, true).await.is_ok());
    }
    #[tokio::test]
    async fn publication_requires_readback_and_settled_ci_and_preserves_partial_result() {
        let dir = tempfile::tempdir().unwrap();
        let journal = EventJournal::open(dir.path().join("db")).unwrap();
        let mut def = definition();
        def.github_session = uuid::Uuid::new_v4().to_string();
        def.repository = "owner/repo".into();
        def.branch = "main".into();
        def.publish = true;
        create(&journal, def).await.unwrap();
        let run = due(&journal).await.unwrap().remove(0);
        claim(&journal, &run).await.unwrap();
        publication_intent(
            &journal,
            &run,
            &json!({
                "ready": true, "repository": "owner/repo", "branch": "main",
                "files": [{"path":"test.txt","content":"verified"}]
            }),
        )
        .await
        .unwrap();
        let sha = "a".repeat(40);
        publication_receipt(&journal, &run, &json!({"sha":sha, "branch":"main"}))
            .await
            .unwrap();
        assert!(
            publication_verification(&journal, &run, &"b".repeat(40), Some(1), "pending")
                .await
                .is_err()
        );
        assert!(
            publication_verification(&journal, &run, &sha, Some(2), "pending")
                .await
                .is_err()
        );
        assert!(
            publication_verification(&journal, &run, &sha, None, "success")
                .await
                .is_err()
        );
        publication_verification(&journal, &run, &sha, Some(1), "failed")
            .await
            .unwrap();
        assert!(
            publication_verification(&journal, &run, &sha, None, "pending")
                .await
                .is_err()
        );
        finish(&journal, &run, Ok("readback confirmed; CI failed"))
            .await
            .unwrap();
        let view = list(&journal).await.unwrap();
        let latest = &view["runs"][0];
        assert_eq!(latest["state"], "blocked");
        assert_eq!(
            latest["outcome"]["error"],
            "publication_confirmed_ci_failed"
        );
        assert_eq!(latest["outcome"]["result"], "readback confirmed; CI failed");
        assert_eq!(latest["outcome"]["publication"]["sha"], sha);
        assert_eq!(latest["outcome"]["publication"]["verified_files"], 1);
    }

    #[tokio::test]
    async fn verified_publication_can_complete_but_receipt_alone_cannot() {
        for verified in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let journal = EventJournal::open(dir.path().join("db")).unwrap();
            let mut def = definition();
            def.github_session = uuid::Uuid::new_v4().to_string();
            def.repository = "owner/repo".into();
            def.branch = "main".into();
            def.publish = true;
            create(&journal, def).await.unwrap();
            let run = due(&journal).await.unwrap().remove(0);
            claim(&journal, &run).await.unwrap();
            publication_intent(
                &journal,
                &run,
                &json!({
                    "ready": true, "repository":"owner/repo", "branch":"main",
                    "files":[{"path":"test.txt","content":"verified"}]
                }),
            )
            .await
            .unwrap();
            let sha = "a".repeat(40);
            publication_receipt(&journal, &run, &json!({"sha":sha,"branch":"main"}))
                .await
                .unwrap();
            if verified {
                publication_verification(&journal, &run, &sha, Some(1), "pending")
                    .await
                    .unwrap();
                publication_verification(&journal, &run, &sha, Some(1), "success")
                    .await
                    .unwrap();
            }
            finish(&journal, &run, Ok("result")).await.unwrap();
            let view = list(&journal).await.unwrap();
            let latest = &view["runs"][0];
            assert_eq!(
                latest["state"],
                if verified { "completed" } else { "blocked" }
            );
            assert_eq!(latest["outcome"]["result"], "result");
            assert_eq!(
                latest["outcome"]["publication"]["readback_verified"],
                verified
            );
            if !verified {
                assert_eq!(
                    latest["outcome"]["error"],
                    "publication_confirmed_readback_pending"
                );
            }
        }
    }

    #[test]
    fn rejects_invalid_intervals_and_unbound_github() {
        let mut d = definition();
        d.interval_ms = 1;
        assert!(!d.valid());
        d.interval_ms = MIN_INTERVAL;
        d.repository = "owner/repo".into();
        assert!(!d.valid());
    }
}
