use super::*;
use crate::persistent_agent_registry::{
    self, LifecycleStatus, OrganizationScope, OrganizationScopeKind, PersistentAgent,
    ResponsibilityKind, ResponsibilityScope, RoleProfileRef,
};
use evohime_local_storage::hive_project_specialist_store as specialist_storage;
use evohime_tool_runtime::{ToolContext, ToolError, ToolResult};
use std::collections::{HashMap, HashSet};
use std::sync::{LazyLock, Mutex};

#[path = "hive_delegation/direct_admission.rs"]
mod direct_admission;
#[path = "hive_delegation/manual_specialists.rs"]
mod manual_specialists;
pub(super) use direct_admission::{Capacity, DirectPermit};

/// Tools of delegated Hive child agents that emit best-effort visual pulses.
/// Presentation events never authorize or delay workspace operations.
pub(crate) const HIVE_FILE_GATE_TOOLS: &[&str] = &[
    "read",
    "write",
    "edit",
    "list_dir",
    "glob",
    "grep",
    "file_delete",
    "file_move",
    "file_copy",
    "file_stat",
    "sqlite_inspect",
    "sqlite_schema",
    "sqlite_query",
    "archive_list",
    "archive_read",
    "git_status",
    "git_diff",
    "git_log",
    "bash",
    "shell",
    "run_script",
];

const HIVE_CHILD_OUTPUT_BYTES: usize = 24 * 1024;
const HIVE_CHILD_DEFAULT_STEPS: usize = 16;
const HIVE_ARCHITECT_MIN_STEPS: usize = 8;
const HIVE_IMPLEMENTER_MIN_STEPS: usize = 8;
const MAX_AGENT_DISPLAY_NAME_CHARS: usize = 128;
static ACTIVE_AGENT_DISPLAY_NAMES: LazyLock<Mutex<HashSet<String>>> =
    LazyLock::new(|| Mutex::new(HashSet::new()));

struct AgentDisplayNameReservation {
    normalized_name: String,
}

impl AgentDisplayNameReservation {
    fn reserve(name: &str) -> Option<Self> {
        let normalized_name = name.to_lowercase();
        let mut active_names = ACTIVE_AGENT_DISPLAY_NAMES
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !active_names.insert(normalized_name.clone()) {
            return None;
        }
        Some(Self { normalized_name })
    }
}

impl Drop for AgentDisplayNameReservation {
    fn drop(&mut self) {
        let mut active_names = ACTIVE_AGENT_DISPLAY_NAMES
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        active_names.remove(&self.normalized_name);
    }
}

fn git_head(workspace_root: &std::path::Path) -> Option<String> {
    let output = std::process::Command::new("git")
        .arg("-C")
        .arg(workspace_root)
        .args(["rev-parse", "HEAD"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let head = String::from_utf8(output.stdout).ok()?;
    let head = head.trim();
    (!head.is_empty()).then(|| head.to_owned())
}

fn specialist_terminal_for_child(
    runtime_returned: bool,
    cancelled: bool,
    terminal_status: Option<&str>,
    result_persisted: bool,
) -> Option<specialist_storage::AssignmentTerminal> {
    use specialist_storage::AssignmentTerminal;

    if runtime_returned && !result_persisted {
        return None;
    }
    if runtime_returned && terminal_status.is_none_or(|status| status == "completed") {
        Some(AssignmentTerminal::Completed)
    } else if cancelled {
        Some(AssignmentTerminal::Cancelled)
    } else {
        Some(AssignmentTerminal::Failed)
    }
}

async fn finish_specialist_assignment(
    journal: &crate::EventJournal,
    parent_task_id: &str,
    assignment: &evohime_hive_contract::project_specialists::SpecialistAssignmentPin,
    ledger: &specialist_storage::AssignmentReservation,
    terminal: specialist_storage::AssignmentTerminal,
    runtime_returned: bool,
    terminal_status: Option<&str>,
) -> Result<(), ToolError> {
    {
        let mut database = journal.database().lock().await;
        if specialist_storage::finish_assignment(
            database.connection_mut(),
            ledger,
            terminal,
            crate::task_memory::now_millis() as i64,
        )
        .is_err()
        {
            // A failed terminal write must not make this specialist reusable.
            let _ = specialist_storage::mark_assignment_unknown(
                database.connection_mut(),
                ledger,
                crate::task_memory::now_millis() as i64,
            );
            return Err(ToolError::Execution(
                "hive_specialist_receipt_unavailable".into(),
            ));
        }
    }
    let payload = serde_json::json!({
        "assignment_id": assignment.assignment_id,
        "specialist_id": assignment.specialist_id,
        "child_id": assignment.child_id,
        "project_id": assignment.project_id,
        "runtime_returned": runtime_returned,
        "terminal_status": terminal_status,
    });
    if let Err(error) = journal
        .record_audit(
            parent_task_id,
            "hive.specialist.terminal",
            payload.to_string().as_bytes(),
        )
        .await
    {
        // The assignment transition and (for successful children) the saved
        // result are already durable. A secondary audit write must not turn
        // that confirmed result into a retry-shaped tool failure.
        tracing::warn!(
            assignment_id = %assignment.assignment_id,
            error = %error,
            "Hive specialist terminal audit could not be stored"
        );
    }
    Ok(())
}

async fn mark_specialist_result_unverified(
    journal: &crate::EventJournal,
    parent_task_id: &str,
    assignment: &evohime_hive_contract::project_specialists::SpecialistAssignmentPin,
    ledger: &specialist_storage::AssignmentReservation,
) {
    let marked_unknown = {
        let mut database = journal.database().lock().await;
        specialist_storage::mark_assignment_unknown(
            database.connection_mut(),
            ledger,
            crate::task_memory::now_millis() as i64,
        )
        .is_ok()
    };
    if !marked_unknown {
        tracing::warn!(
            assignment_id = %assignment.assignment_id,
            "Hive specialist result persistence failed and assignment could not be marked unknown"
        );
        return;
    }
    let payload = serde_json::json!({
        "assignment_id": assignment.assignment_id,
        "specialist_id": assignment.specialist_id,
        "child_id": assignment.child_id,
        "project_id": assignment.project_id,
        "reason_code": "hive_child_result_persist_failed",
    });
    if let Err(error) = journal
        .record_audit(
            parent_task_id,
            "hive.specialist.unknown_outcome",
            payload.to_string().as_bytes(),
        )
        .await
    {
        tracing::warn!(
            assignment_id = %assignment.assignment_id,
            error = %error,
            "Hive specialist unknown outcome audit could not be stored"
        );
    }
}

fn effective_hive_child_max_steps(role: &str, requested: Option<usize>) -> usize {
    let requested = requested.unwrap_or(HIVE_CHILD_DEFAULT_STEPS).max(1);
    match role {
        "architect" => requested.max(HIVE_ARCHITECT_MIN_STEPS),
        // A Queen-generated tiny budget must still leave a bounded worker
        // room to inspect, edit and recover from one rejected operation.
        "implementer" => requested.max(HIVE_IMPLEMENTER_MIN_STEPS),
        _ => requested,
    }
}

fn effective_scoped_implementer_steps(requested: Option<usize>) -> usize {
    requested
        .unwrap_or(HIVE_IMPLEMENTER_MIN_STEPS)
        .clamp(HIVE_IMPLEMENTER_MIN_STEPS, 12)
}

/// Returns `true` when `tool_name` is a direct tool that the Hive Queen must
/// not call herself; the Queen only orchestrates and delegates to child agents.
pub(crate) fn queen_excluded_direct_tool(tool_name: &str, survey: bool) -> bool {
    if survey {
        return tool_name != evohime_tool_runtime::agent::HIVE_DELEGATE_NAME;
    }
    !matches!(
        tool_name,
        evohime_tool_runtime::agent::HIVE_DELEGATE_NAME
            | evohime_tool_runtime::agent::HIVE_REGISTER_ROLE_NAME
            | "goal_create"
            | "goal_verify"
    )
}

/// Returns the default tool allowlist for a built-in Hive role, if recognized.
pub(crate) fn builtin_role_allowed_tools(role: &str) -> Option<Vec<String>> {
    let tools: &[&str] = match role {
        "researcher" => &[
            "list_dir",
            "glob",
            "read",
            "grep",
            "sqlite_inspect",
            "sqlite_schema",
            "sqlite_query",
            "archive_list",
            "archive_read",
            "git_status",
            "git_diff",
            "git_log",
        ],
        "planner" | "architect" => &[
            "list_dir",
            "glob",
            "read",
            "grep",
            "sqlite_inspect",
            "sqlite_schema",
            "sqlite_query",
            "archive_list",
            "archive_read",
            "git_status",
            "git_log",
        ],
        "reviewer" => &[
            "list_dir",
            "glob",
            "read",
            "grep",
            "sqlite_inspect",
            "sqlite_schema",
            "sqlite_query",
            "archive_list",
            "archive_read",
            "git_status",
            "git_diff",
            "git_log",
        ],
        "implementer" => &[
            "list_dir",
            "glob",
            "read",
            "grep",
            "sqlite_inspect",
            "sqlite_schema",
            "sqlite_query",
            "archive_list",
            "archive_read",
            "write",
            "edit",
            "file_delete",
            "git_status",
            "git_diff",
            "bash",
            "shell",
            "run_script",
        ],
        "tester" => &[
            "list_dir",
            "glob",
            "read",
            "grep",
            "sqlite_inspect",
            "sqlite_schema",
            "sqlite_query",
            "archive_list",
            "archive_read",
            "git_status",
            "git_diff",
            "bash",
            "shell",
            "run_script",
        ],
        "releaser" => &[
            "list_dir",
            "glob",
            "read",
            "sqlite_inspect",
            "sqlite_schema",
            "sqlite_query",
            "archive_list",
            "archive_read",
            "git_status",
            "git_diff",
            "git_log",
            "git_commit",
            "bash",
            "shell",
            "run_script",
        ],
        _ => return None,
    };
    Some(tools.iter().map(|name| (*name).to_owned()).collect())
}

fn push_unique_tool(sanitized: &mut Vec<String>, tool: &str) {
    if !sanitized.iter().any(|existing| existing == tool) {
        sanitized.push(tool.to_owned());
    }
}

fn sanitize_custom_role_tools(tools: &[String]) -> Vec<String> {
    let mut sanitized = Vec::new();
    for tool in tools {
        let trimmed = tool.trim();
        if trimmed.is_empty()
            || trimmed == evohime_tool_runtime::agent::NAME
            || trimmed == evohime_tool_runtime::agent::HIVE_DELEGATE_NAME
            || trimmed == evohime_tool_runtime::agent::HIVE_REGISTER_ROLE_NAME
            || trimmed == "git_push"
            || trimmed.starts_with(evohime_tool_runtime::self_development::TOOL_PREFIX)
        {
            continue;
        }
        match trimmed {
            "workspace.read" => {
                push_unique_tool(&mut sanitized, "list_dir");
                push_unique_tool(&mut sanitized, "glob");
                push_unique_tool(&mut sanitized, "read");
            }
            "workspace.search" => {
                push_unique_tool(&mut sanitized, "grep");
            }
            "workspace.write" => {
                push_unique_tool(&mut sanitized, "write");
                push_unique_tool(&mut sanitized, "edit");
                push_unique_tool(&mut sanitized, "file_delete");
            }
            "test.execute" => {
                push_unique_tool(&mut sanitized, "bash");
            }
            other => {
                push_unique_tool(&mut sanitized, other);
            }
        }
    }
    if sanitized.is_empty() {
        vec![
            "list_dir".to_owned(),
            "glob".to_owned(),
            "read".to_owned(),
            "grep".to_owned(),
        ]
    } else {
        sanitized
    }
}

fn role_requires_mutation_session(role: &str, allowed_tools: &[String]) -> bool {
    if matches!(role, "implementer" | "tester" | "releaser") {
        return true;
    }
    allowed_tools.iter().any(|tool| {
        matches!(
            tool.as_str(),
            "write"
                | "edit"
                | "mkdir"
                | "file_delete"
                | "file_move"
                | "file_copy"
                | "bash"
                | "shell"
                | "run_script"
                | "git_commit"
        )
    })
}

// The observation daemon is a presentation consumer, not an execution dependency.
// One bounded FIFO per Core preserves notification order across agent runs. Full,
// contended or stale queues shed presentation traffic rather than blocking tools.
const HIVE_VISUAL_QUEUE_CAPACITY: usize = 64;
const HIVE_VISUAL_MAX_QUEUE_AGE: std::time::Duration = std::time::Duration::from_secs(2);

#[derive(Debug)]
enum HiveVisualPulse {
    Dispatch {
        project_id: String,
        task_id: String,
        role: String,
        topic: String,
    },
    FileAccess {
        project_id: String,
        task_id: String,
        role: String,
        file_path: String,
        access_kind: String,
    },
    Return {
        project_id: String,
        task_id: String,
        role: String,
    },
}

struct QueuedHiveVisualPulse {
    pulse: HiveVisualPulse,
    queued_at: std::time::Instant,
}

static HIVE_VISUAL_SENDER: Mutex<Option<tokio::sync::mpsc::Sender<QueuedHiveVisualPulse>>> =
    Mutex::new(None);

fn try_queue_visual_pulse(
    sender: &tokio::sync::mpsc::Sender<QueuedHiveVisualPulse>,
    pulse: HiveVisualPulse,
) -> bool {
    sender
        .try_send(QueuedHiveVisualPulse {
            pulse,
            queued_at: std::time::Instant::now(),
        })
        .is_ok()
}

fn notify_hive_visual_pulse(pulse: HiveVisualPulse) {
    let Ok(mut slot) = HIVE_VISUAL_SENDER.try_lock() else {
        return;
    };
    if slot.as_ref().is_none_or(|sender| sender.is_closed()) {
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let (sender, receiver) = tokio::sync::mpsc::channel(HIVE_VISUAL_QUEUE_CAPACITY);
        drop(runtime.spawn(deliver_hive_visual_pulses(receiver)));
        *slot = Some(sender);
    }
    if let Some(sender) = slot.as_ref() {
        if !try_queue_visual_pulse(sender, pulse) {
            tracing::debug!("Hive visual pulse dropped: observation queue full or closed");
        }
    }
}

async fn deliver_hive_visual_pulses(
    mut receiver: tokio::sync::mpsc::Receiver<QueuedHiveVisualPulse>,
) {
    let proxy = crate::external_pulse::ExternalHiveObservationProxy::new();
    while let Some(queued) = receiver.recv().await {
        if queued.queued_at.elapsed() > HIVE_VISUAL_MAX_QUEUE_AGE {
            tracing::debug!("Hive visual pulse dropped: observation queue stale");
            continue;
        }
        let started_at = std::time::Instant::now();
        // The proxy already bounds IPC. Do not poll trip arrival or retry
        // presentation events: the daemon expires its own dispatches.
        let (kind, result) = match queued.pulse {
            HiveVisualPulse::Dispatch {
                project_id,
                task_id,
                role,
                topic,
            } => (
                "dispatch",
                proxy
                    .dispatch_project_agent_task(&project_id, &task_id, &role, &topic)
                    .await,
            ),
            HiveVisualPulse::FileAccess {
                project_id,
                task_id,
                role,
                file_path,
                access_kind,
            } => (
                "file_access",
                proxy
                    .project_agent_file_access(
                        &project_id,
                        &task_id,
                        &role,
                        &file_path,
                        &access_kind,
                    )
                    .await,
            ),
            HiveVisualPulse::Return {
                project_id,
                task_id,
                role,
            } => (
                "return",
                proxy
                    .complete_project_agent_task(&project_id, &task_id, &role)
                    .await,
            ),
        };
        tracing::debug!(
            kind,
            delivered = result.is_ok(),
            ipc_elapsed_ms = started_at.elapsed().as_millis() as u64,
            "Hive visual pulse delivery"
        );
    }
}

/// Per-child presentation binding. Despite the historical name, this is not
/// an execution gate; the actual tool and approval paths remain in Core.
#[derive(Clone, Debug, Default)]
pub(crate) struct HiveChildPulseGate {
    scope: Arc<std::sync::RwLock<Option<(String, String, String)>>>,
}

impl HiveChildPulseGate {
    /// Creates an empty presentation binding for an ordinary or delegated run.
    pub fn new() -> Self {
        Self::default()
    }

    /// Bind one exact registered project/task/role; missing project sends no
    /// modern visual pulse and never falls back to the primary city.
    pub fn bind(&self, project_id: &str, task_id: &str, role: &str) {
        if !evohime_hive_contract::control::scoped_visual_task_id_fits_projection(task_id) {
            return;
        }
        if let Ok(mut slot) = self.scope.write() {
            *slot = Some((project_id.to_owned(), task_id.to_owned(), role.to_owned()));
        }
    }

    fn bound(&self) -> Option<(String, String, String)> {
        self.scope.read().ok()?.clone()
    }

    /// Enqueues a safe attempted file-operation pulse without waiting for the
    /// daemon or animation. It is not evidence that the actual tool succeeds.
    pub fn notify_file_access(&self, file_path: &str, access_kind: &str) {
        let Some(file_path) = evohime_hive_contract::control::normalized_scoped_visual_file_path(
            file_path,
            access_kind,
        ) else {
            return;
        };
        if let Some((project_id, task_id, role)) = self.bound() {
            notify_hive_visual_pulse(HiveVisualPulse::FileAccess {
                project_id,
                task_id,
                role,
                file_path,
                access_kind: access_kind.to_owned(),
            });
        }
    }
}

fn validate_role_slug(raw: &str) -> Result<String, ToolError> {
    let normalized = raw.trim().to_ascii_lowercase();
    if normalized.len() < 2
        || normalized.len() > 48
        || !normalized.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_' || byte == b'-'
        })
    {
        return Err(ToolError::Execution(
            "role must be 2..48 ASCII characters matching [a-z0-9_-]".into(),
        ));
    }
    Ok(normalized)
}

fn resolve_agent_display_name(requested: Option<&str>, role: &str) -> String {
    let role_ru = match role {
        "researcher" => "Исследователь",
        "planner" => "Планировщик",
        "architect" => "Архитектор",
        "implementer" => "Разработчик",
        "developer" | "coder" => "Разработчик",
        "tester" => "Тестировщик",
        "reviewer" => "Ревьюер",
        "releaser" => "Релиз-инженер",
        "analyst" => "Аналитик",
        "documenter" => "Документатор",
        "integrator" => "Интегратор",
        "support" => "Поддержка",
        _ => role,
    };
    let fallback = format!("{role_ru} задачи");
    let requested = requested.unwrap_or_default();
    let normalized = requested
        .chars()
        .map(|character| {
            if character.is_control() || matches!(character, '[' | ']') {
                ' '
            } else {
                character
            }
        })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let label = if normalized.is_empty() {
        fallback
    } else {
        normalized
    };
    let label_budget = MAX_AGENT_DISPLAY_NAME_CHARS;
    let mut compact = String::new();
    for word in label.split_whitespace() {
        let separator = usize::from(!compact.is_empty());
        if compact.chars().count() + separator + word.chars().count() > label_budget {
            break;
        }
        if separator > 0 {
            compact.push(' ');
        }
        compact.push_str(word);
    }
    if compact.is_empty() {
        compact.extend(label.chars().take(label_budget));
    }
    let compact = compact.trim_end_matches(['-', '—', ':', ';', ',', '·', ' ']);
    compact.to_owned()
}

/// Derives the stable logical session of one Hive role agent.
///
/// A role agent is project-scoped: every delegation of the same role within a
/// project reuses the same context session and prompt-cache prefix. The
/// returned id is also a valid conversation id and stays below the 128-byte
/// Core contract limit.
fn hive_agent_session_id(project_key: &str, role: &str, scope: Option<&str>) -> String {
    use sha2::{Digest, Sha256};

    let mut hasher = Sha256::new();
    hasher.update(b"hive-agent-session-v1\0");
    hasher.update(project_key.as_bytes());
    hasher.update(b"\0");
    hasher.update(role.as_bytes());
    if let Some(scope) = scope {
        hasher.update(b"\0scoped\0");
        hasher.update(scope.replace('\\', "/").to_ascii_lowercase().as_bytes());
    }
    format!("hive-agent-{}", hex::encode(hasher.finalize()))
}

/// Normalizes the project scope used for a delegated role agent session.
fn hive_agent_project_key(
    project_id: Option<&str>,
    project_root: Option<&std::path::Path>,
    workspace_root: &std::path::Path,
) -> String {
    if let Some(id) = project_id.map(str::trim).filter(|id| !id.is_empty()) {
        return id.to_ascii_lowercase();
    }
    project_root
        .unwrap_or(workspace_root)
        .to_string_lossy()
        .replace('\\', "/")
        .to_ascii_lowercase()
}

/// Workspace id expected by the durable conversation event log.
fn hive_agent_workspace_id(
    project_id: Option<&str>,
    project_root: Option<&std::path::Path>,
    workspace_root: &std::path::Path,
) -> String {
    if let Some(id) = project_id.map(str::trim).filter(|id| !id.is_empty()) {
        return id.to_owned();
    }
    crate::task_memory::project_scope_id(
        &project_root
            .unwrap_or(workspace_root)
            .to_string_lossy()
            .replace('\\', "/"),
    )
}

/// Poll at most the configured number of workers. After cancellation only
/// drain in-flight workers so they can close their workflow projections.
pub(super) async fn run_read_batch<F: std::future::Future>(
    jobs: impl Iterator<Item = F>,
    limit: usize,
    cancellation: &CancellationToken,
) -> Vec<F::Output> {
    use futures_util::StreamExt;
    let cancellation = cancellation.clone();
    let mut jobs = jobs;
    let pending = std::iter::from_fn(move || {
        if cancellation.is_cancelled() {
            None
        } else {
            jobs.next()
        }
    });
    futures_util::stream::iter(pending)
        .buffer_unordered(limit.max(1))
        .collect()
        .await
}

/// Distinguishes a completed assignment from an incomplete child report.
fn hive_report_state(status: Option<Option<&str>>, had_answer: bool) -> &'static str {
    match status {
        None => "failed",
        Some(Some(_)) => "revise_plan",
        Some(None) if !had_answer => "revise_plan",
        Some(None) => "accepted",
    }
}

// A shape-checked artifact is a separate deliverable, not proof that the
// child completed the whole assignment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SurveyArtifactAttestation {
    Partial,
    Complete,
}

impl SurveyArtifactAttestation {
    fn from_child_terminal(status: Option<Option<&str>>, had_answer: bool) -> Option<Self> {
        if !had_answer {
            return None;
        }
        match status {
            Some(None) => Some(Self::Complete),
            Some(Some(crate::core_protocol::TASK_TERMINAL_PARTIAL)) => Some(Self::Partial),
            _ => None,
        }
    }

    pub(super) fn requires_partial(self) -> bool {
        self == Self::Partial
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Partial => "partial_hint",
            Self::Complete => "complete",
        }
    }
}

fn survey_architect_report_state(
    state: &'static str,
    artifact_error: Option<&str>,
) -> &'static str {
    if state == "accepted" && artifact_error.is_some() {
        "revise_plan"
    } else {
        state
    }
}

// A rejected Queen response remains readable, but cannot masquerade as an
// approved durable Survey when the daemon independently parses its final text.
pub(super) fn neutralize_rejected_survey(summary: &str, reason: &str) -> String {
    let summary = summary
        .replace("<hive_city_blueprint>", "[неутверждённая карта]")
        .replace("</hive_city_blueprint>", "[/неутверждённая карта]")
        .replace("<hive_survey_artifact_ref>", "[неутверждённая ссылка]")
        .replace("</hive_survey_artifact_ref>", "[/неутверждённая ссылка]");
    format!("{summary}\n\nCore: структурная карта Survey не подтверждена ({reason}); результат неполный.")
}

fn blueprint_digest(
    blueprint: &evohime_hive_contract::city_blueprint::HiveCityBlueprint,
) -> Result<String, String> {
    serde_json::to_vec(blueprint)
        .map(|encoded| crate::sha256_hex(&encoded))
        .map_err(|_| "blueprint encoding failed".to_owned())
}

#[derive(Debug)]
pub(super) struct StoredSurveyArtifact {
    canonical_block: String,
    attestation: SurveyArtifactAttestation,
}

pub(super) fn survey_architect_artifact(
    survey: bool,
    role: &str,
    summary: &str,
) -> Result<Option<(String, String)>, String> {
    if !survey || role != "architect" {
        return Ok(None);
    }
    // Validate before the bounded tool-output wrapper can shorten an artifact.
    if summary.len() > HIVE_CHILD_OUTPUT_BYTES {
        return Err("blueprint exceeds the bounded child report".to_owned());
    }
    let blueprint = evohime_hive_contract::city_blueprint::checked_survey_architect_artifact(
        summary,
        HIVE_CHILD_OUTPUT_BYTES,
    )?;
    // The parent must receive the exact verified artifact via the ordinary
    // redacted tool output / scoped batch receipt; don't accept hidden bytes.
    if crate::redact_tool_output_text(summary).as_deref().ok() != Some(summary) {
        return Err(
            "blueprint could not be delivered unchanged through the safety guard".to_owned(),
        );
    }
    let digest = blueprint_digest(&blueprint)?;
    let encoded =
        serde_json::to_string(&blueprint).map_err(|_| "blueprint encoding failed".to_owned())?;
    let block = format!("<hive_city_blueprint>{encoded}</hive_city_blueprint>");
    // Canonicalization must neither create ambiguous markers nor expose
    // previously redacted bytes, and must stay within the same child bound.
    if block.len() > HIVE_CHILD_OUTPUT_BYTES
        || block.contains("<hive_survey_artifact_ref")
        || block.contains("</hive_survey_artifact_ref")
        || crate::redact_tool_output_text(&block).as_deref().ok() != Some(block.as_str())
        || evohime_hive_contract::city_blueprint::checked_unique_city_blueprint(&block).is_err()
    {
        return Err("canonical blueprint cannot be delivered safely".to_owned());
    }
    Ok(Some((digest, block)))
}

async fn validate_hive_workspace(root: &std::path::Path) -> Result<(), ToolError> {
    if tokio::fs::metadata(root)
        .await
        .is_ok_and(|metadata| metadata.is_dir())
    {
        Ok(())
    } else {
        Err(ToolError::Execution(
            "hive_workspace_unavailable: selected execution workspace is missing or inaccessible"
                .into(),
        ))
    }
}

// Both the policy preflight and revision-safe file operations must refer to
// the same physical workspace path. Reserved logical namespaces cannot be
// emitted as unprefixed root components by the scoped tool boundary.
fn hive_path_component_valid(part: &str) -> bool {
    !part.is_empty()
        && !matches!(part, "." | "..")
        && !part.ends_with(['.', ' '])
        && !part
            .chars()
            .any(|ch| ch.is_control() || matches!(ch, ':' | '*' | '?' | '"' | '<' | '>' | '|'))
}

/// Validates a workspace-relative implementer scope for controlled fan-out.
fn normalized_implementer_scope(scope: Option<&str>) -> Option<String> {
    use evohime_tool_runtime::revision_safe_workspace_files::{parse_logical_path, Namespace};

    let scope = scope?.trim().replace('\\', "/");
    if scope.contains(';') {
        return None;
    }
    let (namespace, relative) = parse_logical_path(&scope).ok()?;
    let first = relative.split('/').next().unwrap_or_default();
    if namespace != Namespace::Workspace
        || relative.starts_with('/')
        || !relative.split('/').all(hive_path_component_valid)
        || matches!(
            first.to_ascii_lowercase().as_str(),
            "workspace" | "uploads" | "outputs" | "scratch"
        )
    {
        return None;
    }
    Some(relative)
}

fn scopes_overlap(left: &str, right: &str) -> bool {
    let left = left.to_ascii_lowercase();
    let right = right.to_ascii_lowercase();
    left == right
        || left
            .strip_prefix(right.as_str())
            .is_some_and(|suffix| suffix.starts_with('/'))
        || right
            .strip_prefix(left.as_str())
            .is_some_and(|suffix| suffix.starts_with('/'))
}

fn scoped_boundary_error() -> ToolError {
    ToolError::Execution("tool call is outside the scoped implementer file boundary".into())
}

// Inspect the exact path without the sandbox's unique-suffix recovery. A miss
// must not accidentally resolve to another agent's file elsewhere in the
// workspace. Reparse points (including Windows junctions) are not valid
// scoped paths, even when their destinations happen to stay in the workspace.
fn scoped_path_metadata(
    root: &std::path::Path,
    relative: &str,
) -> Result<Option<std::fs::Metadata>, ToolError> {
    let mut path = root.to_path_buf();
    let mut last = None;
    for component in relative.split('/') {
        path.push(component);
        let metadata = match std::fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => {
                return Err(ToolError::Execution(format!(
                    "scoped implementer path cannot be inspected: {error}"
                )))
            }
        };
        if metadata.file_type().is_symlink() {
            return Err(scoped_boundary_error());
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            if metadata.file_attributes() & 0x400 != 0 {
                return Err(scoped_boundary_error());
            }
        }
        last = Some(metadata);
    }
    Ok(last)
}

/// Live project participation check shared by the assignment and iteration gates.
pub(super) fn project_run_paused(
    settings: &crate::hive_settings::HiveSettings,
    project_id: Option<&str>,
    project_root: Option<&std::path::Path>,
    workspace_root: &std::path::Path,
) -> bool {
    project_id.is_some_and(|id| settings.is_project_paused(id))
        || project_root
            .into_iter()
            .chain(std::iter::once(workspace_root))
            .any(|path| {
                settings
                    .project_by_path(&path.to_string_lossy())
                    .is_some_and(|project| settings.is_project_paused(&project.project_id))
            })
}

/// A file or directory boundary fixed for the lifetime of a delegated run.
pub(super) struct HiveChildScope {
    root: std::path::PathBuf,
    pub(super) relative: String,
    directory: bool,
}

impl HiveChildScope {
    pub(super) fn new(root: &std::path::Path, scope: &str) -> Result<Self, ToolError> {
        let relative =
            normalized_implementer_scope(Some(scope)).ok_or_else(scoped_boundary_error)?;
        let root = root.canonicalize().map_err(|_| scoped_boundary_error())?;
        if !root.is_dir() {
            return Err(scoped_boundary_error());
        }
        let metadata = scoped_path_metadata(&root, &relative)?;
        // A missing scope permits creation of exactly that file, not an
        // implicitly expanded directory. Existing folders remain recursive.
        let directory = metadata.as_ref().is_some_and(std::fs::Metadata::is_dir);
        if metadata
            .as_ref()
            .is_some_and(|value| !value.is_file() && !value.is_dir())
        {
            return Err(scoped_boundary_error());
        }
        Ok(Self {
            root,
            relative,
            directory,
        })
    }

    fn invalid_input(tool: &str, message: &str) -> ToolError {
        ToolError::InvalidInput {
            tool: tool.to_owned(),
            message: message.to_owned(),
        }
    }

    fn same_path(left: &str, right: &str) -> bool {
        if cfg!(windows) {
            left.eq_ignore_ascii_case(right)
        } else {
            left == right
        }
    }

    fn workspace_path(requested: &str) -> Result<String, ToolError> {
        use evohime_tool_runtime::revision_safe_workspace_files::{parse_logical_path, Namespace};

        let (namespace, relative) =
            parse_logical_path(requested).map_err(|_| scoped_boundary_error())?;
        if namespace != Namespace::Workspace || relative.starts_with('/') {
            return Err(scoped_boundary_error());
        }
        let relative = relative.replace('\\', "/");
        if relative
            .split('/')
            .any(|part| !part.is_empty() && part != "." && !hive_path_component_valid(part))
        {
            return Err(scoped_boundary_error());
        }
        let target = relative
            .split('/')
            .filter(|part| !part.is_empty() && *part != ".")
            .collect::<Vec<_>>()
            .join("/");
        if target.split('/').next().is_some_and(|part| {
            matches!(
                part.to_ascii_lowercase().as_str(),
                "workspace" | "uploads" | "outputs" | "scratch"
            )
        }) {
            return Err(scoped_boundary_error());
        }
        Ok(target)
    }

    fn read_target(&self, requested: &str) -> Result<String, ToolError> {
        let target = Self::workspace_path(requested)?;
        if target.is_empty() {
            return Ok(".".into());
        }
        // Prefer a real workspace-relative dependency. Preserve support for
        // short scoped paths, but never perform global suffix recovery.
        if scoped_path_metadata(&self.root, &target)?.is_some() {
            return Ok(target);
        }
        if let Ok(scoped) = self.target(requested) {
            if scoped_path_metadata(&self.root, &scoped)?.is_some() {
                return Ok(scoped);
            }
        }
        Ok(target)
    }

    fn target(&self, requested: &str) -> Result<String, ToolError> {
        let target = Self::workspace_path(requested)?;
        if Self::same_path(&target, &self.relative) {
            return Ok(self.relative.clone());
        }
        if !self.directory {
            let name = self.relative.rsplit('/').next().unwrap_or_default();
            if !target.contains('/')
                && Self::same_path(name, &target)
                && scoped_path_metadata(&self.root, &target)?.is_none()
            {
                return Ok(self.relative.clone());
            }
            return Err(Self::invalid_input(
                "scoped_file",
                &format!(
                    "Assigned write scope is exactly one file: {}. Use that exact workspace-relative path in write/edit/file_delete; other files are not permitted. If the task needs another file, report its path to the Queen for a separate assignment instead of retrying unauthorized paths.",
                    self.relative
                ),
            ));
        }
        if target.is_empty() {
            return Ok(self.relative.clone());
        }
        // Keep the original scope spelling and only take a descendant suffix
        // after a component-boundary comparison.
        if let Some((prefix, suffix)) = target
            .get(..self.relative.len())
            .zip(target.get(self.relative.len()..))
        {
            if Self::same_path(prefix, &self.relative) && suffix.starts_with('/') {
                return Ok(format!("{}{suffix}", self.relative));
            }
        }
        // An existing workspace-relative path outside the assigned scope is
        // an explicit dependency, not an instruction to create a shadow file.
        if scoped_path_metadata(&self.root, &target)?.is_some() {
            return Err(Self::invalid_input(
                "scoped_file",
                &format!(
                    "Assigned write scope is directory {}. Existing dependencies outside the directory may be read, not changed. Report other required paths to the Queen for a separate assignment.",
                    self.relative
                ),
            ));
        }
        Ok(format!("{}/{target}", self.relative))
    }
}

pub(super) fn apply_hive_child_scope(
    tool_name: &str,
    input: &mut serde_json::Value,
    scope: &HiveChildScope,
) -> Result<(), ToolError> {
    const SCOPED_TOOLS: &[&str] = &[
        "read",
        "write",
        "edit",
        "file_delete",
        "file_stat",
        "list_dir",
        "glob",
        "grep",
        "read_many",
    ];
    if matches!(tool_name, "tool_search" | "tool_describe") {
        return Ok(());
    }
    if tool_name == "read_many" {
        let Some(files) = input.get("files").and_then(serde_json::Value::as_array) else {
            return Err(scoped_boundary_error());
        };
        if files.is_empty() || files.len() > 16 {
            return Err(HiveChildScope::invalid_input(
                tool_name,
                "read_many requires between 1 and 16 file paths",
            ));
        }
        let mut rewritten = Vec::with_capacity(files.len());
        for file in files {
            let Some(path) = file.get("path").and_then(serde_json::Value::as_str) else {
                return Err(scoped_boundary_error());
            };
            let mut one = serde_json::json!({"path": path});
            apply_hive_child_scope("read", &mut one, scope)?;
            let mut file = file.clone();
            file["path"] = one["path"].clone();
            rewritten.push(file);
        }
        input["files"] = serde_json::Value::Array(rewritten);
        return Ok(());
    }
    if !SCOPED_TOOLS.contains(&tool_name) {
        return Err(scoped_boundary_error());
    }
    let directory_tool = matches!(tool_name, "list_dir" | "glob" | "grep");
    let read_only = matches!(
        tool_name,
        "read" | "file_stat" | "list_dir" | "glob" | "grep"
    );
    let requested = match input.get("path") {
        Some(value) => value.as_str().ok_or_else(scoped_boundary_error)?,
        None if directory_tool => ".",
        None => {
            return Err(HiveChildScope::invalid_input(tool_name, "path is required"));
        }
    };
    let target = if read_only {
        scope.read_target(requested)?
    } else {
        scope.target(requested)?
    };
    let scope_metadata = scoped_path_metadata(&scope.root, &scope.relative)?;
    let scope_valid = if scope.directory {
        scope_metadata
            .as_ref()
            .is_some_and(std::fs::Metadata::is_dir)
    } else {
        scope_metadata
            .as_ref()
            .is_none_or(std::fs::Metadata::is_file)
    };
    if !read_only && !scope_valid {
        return Err(scoped_boundary_error());
    }
    let metadata = scoped_path_metadata(&scope.root, &target)?;
    match metadata {
        Some(metadata) if directory_tool && !metadata.is_dir() => {
            return Err(HiveChildScope::invalid_input(
                tool_name,
                "path must be a directory inside the workspace",
            ));
        }
        Some(metadata) if matches!(tool_name, "read" | "write" | "edit") && !metadata.is_file() => {
            return Err(HiveChildScope::invalid_input(
                tool_name,
                "path must be a file",
            ));
        }
        None if tool_name != "write" => {
            return Err(ToolError::NotFound {
                tool: tool_name.to_owned(),
                path: target,
                hint: "; exact path does not exist inside the workspace or assigned scope".into(),
            });
        }
        _ => {}
    }
    let Some(object) = input.as_object_mut() else {
        return Err(scoped_boundary_error());
    };
    // Important: policy preflight expects an ordinary workspace-relative
    // path. Adding "workspace/" here made it look for a nonexistent folder.
    object.insert("path".to_owned(), serde_json::Value::String(target));
    Ok(())
}

/// Accepts a batch of independent read-only jobs or disjoint scoped implementers.
pub(super) fn parallel_batch_allowed(inputs: &[serde_json::Value]) -> bool {
    if inputs.is_empty() {
        return false;
    }
    let parsed = inputs
        .iter()
        .map(evohime_tool_runtime::agent::parse_hive_delegate_input)
        .collect::<Result<Vec<_>, _>>();
    let Ok(parsed) = parsed else {
        return false;
    };
    if parsed.iter().all(|item| {
        builtin_role_allowed_tools(&item.role)
            .is_some_and(|tools| !role_requires_mutation_session(&item.role, &tools))
    }) && inputs.iter().all(|input| {
        evohime_tool_runtime::agent::parse_hive_delegate_input(input)
            .ok()
            .is_some_and(|item| item.scope.is_none())
    }) {
        return true;
    }
    if !parsed.iter().all(|item| {
        item.role == "implementer"
            && item
                .scope
                .as_deref()
                .is_some_and(|scope| !scope.trim().is_empty())
    }) {
        return false;
    }
    let Some(scopes) = parsed
        .iter()
        .map(|item| normalized_implementer_scope(item.scope.as_deref()))
        .collect::<Option<Vec<_>>>()
    else {
        return false;
    };
    scopes.iter().enumerate().all(|(index, scope)| {
        scopes
            .iter()
            .skip(index + 1)
            .all(|other| !scopes_overlap(scope, other))
    })
}

/// Recognizes the read-only Pulse survey independently of parallel capacity.
pub(super) fn is_pulse_survey(task_id: &str, prompt: &str) -> bool {
    use evohime_hive_contract::pulse_boundary::{EVA_PULSE_TASK_PREFIX, SURVEY_PROMPT_HEADER};
    task_id.starts_with(EVA_PULSE_TASK_PREFIX) && prompt.starts_with(SURVEY_PROMPT_HEADER)
}

/// Split only a first broad survey with capacity for two workers.
pub(super) fn survey_pair_enabled(task_id: &str, prompt: &str, limit: usize) -> bool {
    limit >= 2 && is_pulse_survey(task_id, prompt)
}

fn split_survey(input: &serde_json::Value) -> Option<[serde_json::Value; 2]> {
    let parsed = evohime_tool_runtime::agent::parse_hive_delegate_input(input).ok()?;
    if parsed.role != "researcher" {
        return None;
    }
    Some([
        ("Структура проекта", "структура, ключевые файлы, манифесты и границы модулей"),
        ("История проекта", "правила проекта, планы и последние изменения Git"),
    ].map(|(name, scope)| {
        let mut part = input.clone();
        part["agent_name"] = name.into();
        part["prompt"] = format!(
            "Общее задание для двух исследователей:\n{}\n\nТвоя часть — только {scope}. Соблюдай ограничения задания, не повторяй работу второго исследователя. Верни краткие факты для архитектора.",
            parsed.prompt
        ).into();
        part
    }))
}

// Role sessions are durable and shared by agents of the same specialty.
// Only recent, complete exchanges with this named worker belong in its prompt.
fn worker_history(history: &[ChatMessage], name: &str) -> Vec<ChatMessage> {
    let prefix = format!("[Hive Agent: {name}]\n");
    let mut pairs = history
        .windows(2)
        .rev()
        .filter(|pair| {
            pair[0].role == ChatRole::User
                && pair[0].content.starts_with(&prefix)
                && pair[1].role == ChatRole::Assistant
        })
        .take(2)
        .collect::<Vec<_>>();
    pairs.reverse();
    pairs
        .into_iter()
        .flatten()
        .map(|message| {
            ChatMessage::text(
                message.role,
                super::execution::bounded_tool_output(&message.content, 3072),
            )
        })
        .collect()
}

fn required_worker_history<E: std::fmt::Display>(
    history: Result<Vec<ChatMessage>, E>,
    name: &str,
    session_id: &str,
) -> Result<Vec<ChatMessage>, ToolError> {
    history
        .map(|history| worker_history(&history, name))
        .map_err(|error| {
            tracing::warn!(error = %error, agent_session_id = session_id, "Hive agent history could not be loaded");
            ToolError::Execution(
                "hive_child_history_unavailable: cannot safely continue the existing agent session; retry after journal access is restored".into(),
            )
        })
}

/// Scoped to one Queen run. Only successful tool outcomes supply evidence.
#[derive(Debug, Default)]
pub(super) struct HiveDelivery {
    pub(super) state: tokio::sync::Mutex<HiveEvidence>,
    pub(super) codex: Option<crate::hive_codex_session::CodexSelection>,
    // Set by the owning Pulse Queen before any delegation, not from child input.
    pub(super) survey: bool,
    // Digests of intact architect artifacts from this exact Queen run, with
    // the best independently observed child terminal status for each digest.
    pub(super) accepted_survey_blueprints:
        tokio::sync::Mutex<HashMap<String, StoredSurveyArtifact>>,
    pub(super) direct_admission: Arc<direct_admission::DirectRunAdmission>,
}

#[derive(Debug, Default)]
pub(super) struct HiveEvidence {
    pub(super) observations: usize,
    pub(super) overview: bool,
    pub(super) content: bool,
    pub(super) search: bool,
    pub(super) mutated_by: Option<String>,
    pub(super) revision: Option<String>,
    pub(super) verified: bool,
    pub(super) diff_checked: bool,
    pub(super) committed_checks: Option<(bool, bool)>,
}

impl HiveEvidence {
    // A targeted search already supplies matching content. Require actual
    // content and a locator, regardless of how many calls produced them.
    pub(super) fn research_satisfied(content: bool, overview: bool, search: bool) -> bool {
        content && (overview || search)
    }

    pub(super) fn observe(&mut self, tool: &str) {
        match tool {
            "list_dir" | "glob" => self.overview = true,
            "grep" => {
                self.search = true;
                self.content = true;
            }
            "read" | "read_many" | "sqlite_inspect" | "sqlite_schema" | "sqlite_query"
            | "archive_read" => self.content = true,
            _ => return,
        }
        self.observations += 1;
    }

    pub(super) fn record_check(
        &mut self,
        before: Option<String>,
        after: Option<String>,
        test: Option<bool>,
        diff: Option<bool>,
    ) {
        self.reconcile(after);
        if self.revision.is_none() || self.revision != before {
            self.invalidate();
            return;
        }
        if let Some(ok) = test {
            self.verified = ok;
        }
        if let Some(ok) = diff {
            self.diff_checked = ok;
        }
    }

    pub(super) fn invalidate(&mut self) {
        self.verified = false;
        self.diff_checked = false;
        self.revision = None;
        self.committed_checks = None;
    }

    pub(super) fn reconcile(&mut self, revision: Option<String>) {
        if revision.is_none() || revision != self.revision {
            self.invalidate();
        }
        self.revision = revision;
    }
}

impl HiveDelivery {
    async fn remember_survey_blueprint(
        &self,
        artifact: (String, String),
        attestation: SurveyArtifactAttestation,
    ) -> Result<(), String> {
        const MAX_ACCEPTED_SURVEY_BLUEPRINTS: usize = 16;
        let (digest, canonical_block) = artifact;
        let mut accepted = self.accepted_survey_blueprints.lock().await;
        if accepted.len() >= MAX_ACCEPTED_SURVEY_BLUEPRINTS && !accepted.contains_key(&digest) {
            return Err("too many distinct architect artifacts in one Survey".to_owned());
        }
        // A later partial report cannot downgrade a previously completed
        // attestation for the same exact typed map.
        if let Some(previous) = accepted.get_mut(&digest) {
            if previous.canonical_block != canonical_block {
                return Err("conflicting verified Survey artifact payload".to_owned());
            }
            if attestation == SurveyArtifactAttestation::Complete {
                previous.attestation = attestation;
            }
        } else {
            accepted.insert(
                digest,
                StoredSurveyArtifact {
                    canonical_block,
                    attestation,
                },
            );
        }
        Ok(())
    }

    pub(super) async fn validate_survey_final(
        &self,
        summary: &str,
    ) -> Result<SurveyArtifactAttestation, String> {
        let map = evohime_hive_contract::city_blueprint::checked_unique_city_blueprint(summary)?;
        let digest = blueprint_digest(&map)?;
        self.accepted_survey_blueprints
            .lock()
            .await
            .get(&digest)
            .map(|artifact| artifact.attestation)
            .ok_or_else(|| {
                "final blueprint does not match a usable architect artifact from this Survey"
                    .to_owned()
            })
    }

    /// A Queen explicitly approves an exact previously attested artifact by
    /// short reference, rather than recopying its entire JSON. Existing tagged
    /// replies remain supported, but a reference and an embedded map cannot mix.
    pub(super) async fn resolve_survey_final(
        &self,
        summary: &str,
    ) -> Result<(SurveyArtifactAttestation, Option<String>), String> {
        const OPEN: &str = "<hive_survey_artifact_ref>";
        const CLOSE: &str = "</hive_survey_artifact_ref>";
        let has_ref = summary.contains("<hive_survey_artifact_ref")
            || summary.contains("</hive_survey_artifact_ref");
        if !has_ref {
            return self
                .validate_survey_final(summary)
                .await
                .map(|status| (status, None));
        }
        if summary.contains("<hive_city_blueprint")
            || summary.contains("</hive_city_blueprint")
            || summary.matches("<hive_survey_artifact_ref").count() != 1
            || summary.matches("</hive_survey_artifact_ref").count() != 1
        {
            return Err("multiple or conflicting Survey artifact references".to_owned());
        }
        // Selection is a standalone exact line, not a quoted example embedded
        // in prose, a malformed marker, or an arbitrary model-authored ID.
        let line = summary
            .trim_end()
            .lines()
            .last()
            .ok_or("missing standalone Survey artifact reference")?;
        if summary.lines().any(|line| {
            let line = line.trim_start();
            line.starts_with("```") || line.starts_with("~~~")
        }) {
            return Err("quoted Survey artifact reference".to_owned());
        }
        let digest = line
            .strip_prefix(OPEN)
            .and_then(|line| line.strip_suffix(CLOSE))
            .ok_or("malformed Survey artifact reference")?;
        if digest.len() != 64
            || !digest
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        {
            return Err("invalid Survey artifact reference".to_owned());
        }
        let accepted = self.accepted_survey_blueprints.lock().await;
        let artifact = accepted
            .get(digest)
            .ok_or("unknown or unapproved Survey artifact reference")?;
        let resolved = summary.replacen(line, &artifact.canonical_block, 1);
        // Keep the existing durable daemon contract; reject ambiguous output.
        evohime_hive_contract::city_blueprint::checked_unique_city_blueprint(&resolved)?;
        Ok((artifact.attestation, Some(resolved)))
    }

    pub(super) async fn survey_artifact_references(&self) -> Vec<String> {
        let mut refs: Vec<_> = self
            .accepted_survey_blueprints
            .lock()
            .await
            .keys()
            .cloned()
            .collect();
        refs.sort_unstable();
        refs
    }

    pub(super) async fn current(&self, root: &std::path::Path) -> (bool, bool) {
        if self.state.lock().await.revision.is_none() {
            return (false, false);
        }
        let revision = crate::agent_git_change_sets::verification_revision(root).await;
        let mut state = self.state.lock().await;
        state.reconcile(revision);
        (state.verified, state.diff_checked)
    }
}

/// True only if the actual child future returned within the cancellation
/// grace period; timeout is not proof of worker or effect quiescence.
async fn bounded_specialist_drain<F: std::future::Future>(
    run: F,
    grace: std::time::Duration,
) -> bool {
    tokio::time::timeout(grace, run).await.is_ok()
}

/// Parameters for [`ToolAgent::execute_hive_delegate_agent`].
#[derive(Clone)]
pub(super) struct HiveDelegateRequest<'a> {
    pub context: &'a ToolContext,
    pub delivery: &'a Arc<HiveDelivery>,
    pub parent_task_id: &'a str,
    pub project_root: Option<&'a std::path::Path>,
    pub project_id: Option<&'a str>,
    pub parent_binding: Option<&'a crate::SessionBinding>,
    pub hive_world: bool,
    /// Core-owned route that selected the parent Queen's Hive task.
    pub inherited_route: Option<&'a str>,
    pub traffic_scope: evohime_local_storage::domains::receipts::DispatchTrafficScope,
    pub events: &'a EventSink,
    pub input: serde_json::Value,
    pub cancellation: &'a CancellationToken,
}

impl ToolAgent {
    // Resolve the same exact registered project used by the direct Queen.
    // Unknown legacy folders retain only singleton admission.
    async fn direct_hive_limits(
        &self,
        delivery: &HiveDelivery,
        project_id: Option<&str>,
        project_root: Option<&std::path::Path>,
        workspace_root: &std::path::Path,
    ) -> Result<direct_admission::DirectLimits, ToolError> {
        use crate::hive_settings::{HiveExecutionBackend, HiveSettings};
        use direct_admission::ProjectKey;
        let settings = match self.journal.as_ref() {
            Some(journal) => journal.hive_settings().await.map_err(|_| {
                ToolError::Execution("hive_direct_admission_settings_unavailable".into())
            })?,
            None => HiveSettings::default(),
        };
        let root = project_root.unwrap_or(workspace_root).to_string_lossy();
        let by_path = settings.project_by_path(&root);
        let project = match project_id {
            Some(id) if self.journal.is_some() => {
                let exact = settings
                    .project_by_id(id)
                    .filter(|project| {
                        by_path.is_some_and(|resolved| resolved.project_id == project.project_id)
                    })
                    .ok_or_else(|| {
                        ToolError::Execution("hive_direct_project_binding_mismatch".into())
                    })?;
                Some(exact)
            }
            _ => by_path,
        };
        let key = if let Some(project) = project {
            if settings.is_project_paused(&project.project_id) {
                return Err(ToolError::Execution("hive_project_paused".into()));
            }
            ProjectKey::Registered(project.project_id.clone())
        } else {
            ProjectKey::Unregistered
        };
        let backend = if delivery.codex.is_some() {
            HiveExecutionBackend::CodexCli
        } else {
            HiveExecutionBackend::ModelGateway
        };
        Ok(direct_admission::DirectLimits::from_settings(
            &settings, backend, key,
        ))
    }

    /// One authoritative snapshot from the same resolver used by reservations.
    pub(super) async fn hive_direct_capacity_snapshot(
        &self,
        delivery: &HiveDelivery,
        project_id: Option<&str>,
        project_root: Option<&std::path::Path>,
        workspace_root: &std::path::Path,
    ) -> Option<Capacity> {
        let limits = self
            .direct_hive_limits(delivery, project_id, project_root, workspace_root)
            .await
            .ok()?;
        delivery.direct_admission.available(&limits)
    }

    pub(super) async fn hive_direct_capacity(
        &self,
        delivery: &HiveDelivery,
        project_id: Option<&str>,
        project_root: Option<&std::path::Path>,
        workspace_root: &std::path::Path,
    ) -> usize {
        self.hive_direct_capacity_snapshot(delivery, project_id, project_root, workspace_root)
            .await
            .map_or(0, |capacity| capacity.available)
    }

    pub(super) async fn reserve_hive_direct_batch(
        &self,
        delivery: &HiveDelivery,
        project_id: Option<&str>,
        project_root: Option<&std::path::Path>,
        workspace_root: &std::path::Path,
        count: usize,
    ) -> Result<Vec<DirectPermit>, ToolError> {
        let limits = self
            .direct_hive_limits(delivery, project_id, project_root, workspace_root)
            .await?;
        let permits = delivery
            .direct_admission
            .reserve(&limits, count)
            .map_err(|reason| ToolError::Execution(reason.into()));
        if let Some(cap) = delivery.direct_admission.available(&limits) {
            write_model_trace(
                "hive.direct_admission",
                serde_json::json!({
                    "project_id": project_id,
                    "requested": count,
                    "accepted": permits.is_ok(),
                    "project_active": cap.project_active,
                    "project_limit": cap.project_limit,
                    "global_active": cap.global_active,
                    "global_direct_hard_limit": cap.global_limit,
                    "run_remaining": cap.run_remaining,
                    "backend_batch_ceiling": cap.backend_limit,
                    "static_batch_ceiling": cap.static_batch_limit,
                    "available_now": cap.available,
                }),
            );
        }
        permits
    }

    async fn resolve_custom_role_tools(
        &self,
        role: &str,
        project_id: Option<&str>,
    ) -> Option<Vec<String>> {
        let journal = self.journal.as_ref()?;
        let database = journal.database().lock().await;
        let agents =
            evohime_local_storage::domains::agents::load_agents(database.connection(), 256).ok()?;
        let scoped_prefix = project_id
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .map(|id| format!("hive-role-{id}-"));
        for bytes in agents {
            let Ok(agent) = serde_json::from_slice::<PersistentAgent>(&bytes) else {
                continue;
            };
            if agent.status != LifecycleStatus::Active {
                continue;
            }
            if let Some(ref prefix) = scoped_prefix {
                if !agent.id.starts_with(prefix) {
                    continue;
                }
            } else if agent.id.starts_with("hive-role-")
                && agent.id != format!("hive-role-{}", agent.role_profile_ref.id)
            {
                continue;
            }
            if agent.role_profile_ref.id.eq_ignore_ascii_case(role) {
                return Some(sanitize_custom_role_tools(&agent.execution_policy_refs));
            }
        }
        None
    }

    async fn record_child_workflow_projection(
        &self,
        parent_task_id: &str,
        child_task_id: &str,
        project_id: Option<&str>,
        role: &str,
        display_name: &str,
        timing: (&str, std::time::Instant, Option<serde_json::Value>),
    ) {
        let (state, started_at, failure) = timing;
        let duration_ms = started_at.elapsed().as_millis() as u64;
        write_model_trace(
            "hive.child_lifecycle",
            serde_json::json!({
                "task_id": parent_task_id,
                "parent_task_id": parent_task_id,
                "child_task_id": child_task_id,
                "project_id": project_id,
                "role": role,
                "state": state,
                "duration_ms": duration_ms,
            }),
        );
        let Some(journal) = self.journal.as_ref() else {
            return;
        };
        let payload = serde_json::json!({
            "receipt_source": "core.hive_delegate.v1",
            "child_task_id": child_task_id,
            "parent_task_id": parent_task_id,
            "project_id": project_id,
            "role": role,
            "display_name": display_name,
            "state": state,
            "duration_ms": duration_ms,
            "dead_letter": false,
            "depth": 1,
            "spawned_subagents": 0,
            "planned_ceiling": 1,
            "failure": failure.map(|value| serde_json::json!({
                "error_code": value.get("error_code"),
                "source": value.get("source"),
                "operation": value.get("operation"),
                "http_status": value.get("http_status"),
            })),
        });
        if let Ok(bytes) = serde_json::to_vec(&payload) {
            let _ = journal
                .record_audit(parent_task_id, "child.workflow", bytes.as_slice())
                .await;
        }
    }

    /// Keep a single tool response for the model while both workers have their
    /// own child task, cancellation token, file gate and workflow events.
    pub(super) async fn execute_survey_pair(
        &self,
        request: HiveDelegateRequest<'_>,
    ) -> Result<ToolResult, ToolError> {
        let Some([structure, history]) = split_survey(&request.input) else {
            return self.execute_hive_delegate_agent(request).await;
        };
        // The implicit survey split is optional, but never dispatch half
        // of a parallel set because the other slot was unavailable.
        let mut permits = match self
            .reserve_hive_direct_batch(
                request.delivery,
                request.project_id,
                request.project_root,
                &request.context.workspace_root,
                2,
            )
            .await
        {
            Ok(permits) => permits,
            Err(_) => return self.execute_hive_delegate_agent(request).await,
        };
        let (Some(first), Some(second)) = (permits.pop(), permits.pop()) else {
            return Err(ToolError::Execution(
                "hive_direct_admission_unavailable".into(),
            ));
        };
        let (structure, history) = tokio::join!(
            self.execute_hive_delegate_agent_reserved(
                HiveDelegateRequest {
                    input: structure,
                    ..request.clone()
                },
                Some(first)
            ),
            self.execute_hive_delegate_agent_reserved(
                HiveDelegateRequest {
                    input: history,
                    ..request
                },
                Some(second)
            ),
        );
        let mut result = structure?;
        let other = history?;
        result.output.push_str("\n\n");
        result.output.push_str(&other.output);
        result.structured["history_report"] = other.structured;
        Ok(result)
    }

    /// Executes a specialized Hive child agent delegated by the Queen (`agent_depth == 0`).
    pub(super) async fn execute_hive_delegate_agent(
        &self,
        request: HiveDelegateRequest<'_>,
    ) -> Result<ToolResult, ToolError> {
        self.execute_hive_delegate_agent_reserved(request, None)
            .await
    }

    pub(super) async fn execute_hive_delegate_agent_reserved(
        &self,
        request: HiveDelegateRequest<'_>,
        reservation: Option<DirectPermit>,
    ) -> Result<ToolResult, ToolError> {
        if self.scenario_simulation.is_some() {
            return Err(ToolError::Execution("scenario_subagent_forbidden".into()));
        }
        let HiveDelegateRequest {
            context,
            parent_task_id,
            delivery,
            project_root,
            project_id,
            parent_binding,
            hive_world,
            inherited_route,
            traffic_scope,
            events,
            input,
            cancellation,
        } = request;
        if !hive_world || context.agent_depth != 0 {
            return Err(ToolError::Execution(
                "hive_delegate_agent is only available to the Hive Queen at depth 0".into(),
            ));
        }
        // A running Queen may finish its existing workflow, but cannot create new
        // assignments after the operator has paused its registered project.
        if let Some(journal) = self.journal.as_ref() {
            let settings = journal
                .hive_settings()
                .await
                .map_err(ToolError::Execution)?;
            if project_run_paused(&settings, project_id, project_root, &context.workspace_root) {
                return Err(ToolError::Execution("hive_project_paused".into()));
            }
        }
        validate_hive_workspace(&context.workspace_root).await?;
        let parsed = evohime_tool_runtime::agent::parse_hive_delegate_input(&input)?;
        let role = validate_role_slug(&parsed.role)?;
        let selection = self
            .select_manual_specialist(
                delivery,
                project_id,
                project_root.unwrap_or(&context.workspace_root),
                &role,
                parsed.specialist_id.as_deref(),
                parsed.specialist_binding_revision,
                inherited_route,
            )
            .await;
        let (mut specialist, matching_manual_role) = match selection {
            Ok(selection) => (selection.specialist, selection.matching_role),
            Err(error) => {
                let reason = match &error {
                    ToolError::Execution(code)
                        if matches!(
                            code.as_str(),
                            "hive_specialist_recovery_or_busy" | "hive_specialist_busy"
                        ) =>
                    {
                        Some("busy")
                    }
                    ToolError::Execution(code)
                        if code == "hive_specialist_route_unavailable"
                            || code == "hive_specialist_backend_unavailable" =>
                    {
                        Some("route_rejected")
                    }
                    _ => None,
                };
                if let (Some(project_id), Some(reason)) = (project_id, reason) {
                    self.record_specialist_selection(
                        parent_task_id,
                        project_id,
                        &role,
                        false,
                        true,
                        reason,
                    )
                    .await;
                }
                return Err(error);
            }
        };
        if specialist.as_ref().is_some_and(|manual| {
            input.get("model_route").is_some_and(|route| {
                route.as_str() != Some(manual.selected.route.route_ref.as_str())
            })
        }) {
            if let Some(project_id) = project_id {
                self.record_specialist_selection(
                    parent_task_id,
                    project_id,
                    &role,
                    false,
                    true,
                    "route_rejected",
                )
                .await;
            }
            return Err(ToolError::Execution(
                "hive_specialist_route_override_forbidden".into(),
            ));
        }
        let manual_project_id = specialist
            .as_ref()
            .map(|manual| manual.project_id().to_owned());
        let project_id = manual_project_id.as_deref().or(project_id);
        let allowed_tools = if let Some(manual) = specialist.as_ref() {
            manual.tools.clone()
        } else if let Some(builtin) = builtin_role_allowed_tools(&role) {
            builtin
        } else if let Some(custom) = self.resolve_custom_role_tools(&role, project_id).await {
            custom
        } else {
            if let Some(project_id) = project_id {
                self.record_specialist_selection(
                    parent_task_id,
                    project_id,
                    &role,
                    false,
                    matching_manual_role,
                    "no_matching_role",
                )
                .await;
            }
            return Err(ToolError::Execution(format!(
                "unknown Hive role '{role}'; use a built-in role or register it first via hive_register_role"
            )));
        };
        if specialist.is_none() {
            if let Some(project_id) = project_id {
                self.record_specialist_selection(
                    parent_task_id,
                    project_id,
                    &role,
                    false,
                    matching_manual_role,
                    "generic_fallback",
                )
                .await;
            }
        }
        let scoped_implementer = role
            .eq("implementer")
            .then(|| normalized_implementer_scope(parsed.scope.as_deref()))
            .flatten();
        if role == "implementer" && parsed.scope.is_some() && scoped_implementer.is_none() {
            return Err(ToolError::InvalidInput {
                tool: evohime_tool_runtime::agent::HIVE_DELEGATE_NAME.to_owned(),
                message: "implementer scope must be exactly one valid workspace-relative file or existing directory, without trailing slash, globs, semicolon-separated lists, or `.`/`..` components. Confirm the actual path using list_dir/glob, split independent scopes into separate assignments; correct this assignment, do not omit scope".into(),
            });
        }
        let read_only = !role_requires_mutation_session(&role, &allowed_tools);
        let _plan_summary = parsed.plan_summary.as_deref();

        let max_steps = if scoped_implementer.is_some() {
            effective_scoped_implementer_steps(parsed.max_steps)
        } else {
            effective_hive_child_max_steps(&role, parsed.max_steps)
        };
        let max_steps = specialist
            .as_ref()
            .map_or(max_steps, |manual| max_steps.min(manual.budget_steps()));
        let project_key = hive_agent_project_key(project_id, project_root, &context.workspace_root);
        let mut allowed_tools = allowed_tools;
        let scoped_boundary = scoped_implementer
            .as_deref()
            .map(|scope| HiveChildScope::new(&context.workspace_root, scope))
            .transpose()?;
        if scoped_boundary.is_some() {
            allowed_tools.retain(|tool| {
                matches!(
                    tool.as_str(),
                    "list_dir"
                        | "glob"
                        | "read"
                        | "read_many"
                        | "grep"
                        | "file_stat"
                        | "write"
                        | "edit"
                        | "file_delete"
                )
            });
        }
        let child_task_id = format!("{parent_task_id}:role-{role}-{}", uuid::Uuid::new_v4());
        let agent_session_id = if let Some(manual) = specialist.as_ref() {
            hive_agent_session_id(
                manual.project_id(),
                &manual.session_key(),
                scoped_implementer.as_deref(),
            )
        } else if delivery.codex.is_some() {
            child_task_id.clone()
        } else {
            hive_agent_session_id(&project_key, &role, scoped_implementer.as_deref())
        };
        let workspace_id =
            hive_agent_workspace_id(project_id, project_root, &context.workspace_root);
        let display_name = specialist.as_ref().map_or_else(
            || resolve_agent_display_name(parsed.agent_name.as_deref(), &role),
            |manual| manual.display_name().to_owned(),
        );
        let Some(_display_name_reservation) = AgentDisplayNameReservation::reserve(&display_name)
        else {
            return Err(ToolError::Execution(format!(
                "agent_name '{display_name}' is already used by an active Hive agent; retry with a different name describing this worker's responsibility"
            )));
        };
        let agent_history = if delivery.codex.is_some() {
            Vec::new()
        } else {
            match self.journal.as_ref() {
                Some(journal) => required_worker_history(
                    journal.hive_agent_history(&agent_session_id).await,
                    &display_name,
                    &agent_session_id,
                )?,
                None => Vec::new(),
            }
        };
        if cancellation.is_cancelled() {
            return Err(ToolError::Execution(
                "hive_direct_admission_cancelled".into(),
            ));
        }
        let mut reservation = match reservation {
            Some(reservation) => {
                let current = self
                    .direct_hive_limits(delivery, project_id, project_root, &context.workspace_root)
                    .await?;
                if !reservation.matches_project(&current) {
                    return Err(ToolError::Execution(
                        "hive_direct_project_binding_mismatch".into(),
                    ));
                }
                reservation
            }
            None => self
                .reserve_hive_direct_batch(
                    delivery,
                    project_id,
                    project_root,
                    &context.workspace_root,
                    1,
                )
                .await?
                .pop()
                .ok_or_else(|| ToolError::Execution("hive_direct_admission_unavailable".into()))?,
        };
        let child_file_gate = Arc::new(HiveChildPulseGate::new());
        if let Some(project_id) = project_id.filter(|_| {
            evohime_hive_contract::control::scoped_visual_task_id_fits_projection(&child_task_id)
        }) {
            child_file_gate.bind(project_id, &child_task_id, &role);
        }
        let agent = Self {
            gateway: Arc::clone(&self.gateway),
            gateway_slot: self.gateway_slot.clone(),
            tools: Arc::clone(&self.tools),
            max_iterations: max_steps,
            approvals: self.approvals.clone(),
            routing_approvals: self.routing_approvals.clone(),
            journal: self.journal.clone(),
            selected_model: self.selected_model.clone(),
            selected_codex_model: self.selected_codex_model.clone(),
            receipt_keys: self.receipt_keys.clone(),
            extraction_guard: Arc::clone(&self.extraction_guard),
            extraction_lease: Arc::clone(&self.extraction_lease),
            proactivity: self.proactivity.clone(),
            workflow_registry: Arc::clone(&self.workflow_registry),
            workflow_state: Arc::clone(&self.workflow_state),
            module_registry: self.module_registry.clone(),
            hive_delivery: Some(Arc::clone(delivery)),
            hive_child_file_gate: Arc::clone(&child_file_gate),
            selection_cache: Arc::clone(&self.selection_cache),
            benchmark_attempt: None,
            scenario_simulation: self.scenario_simulation.clone(),
        };
        let completion_status = std::sync::Arc::new(std::sync::OnceLock::new());
        let execution_context = ConversationExecutionContext {
            dispatch_traffic_scope: traffic_scope,
            preferred_route_hint: Some("hive".to_owned()),
            hive_project_root: if specialist.is_some() {
                Some(
                    project_root
                        .unwrap_or(&context.workspace_root)
                        .to_path_buf(),
                )
            } else {
                project_root.map(std::path::Path::to_path_buf)
            },
            hive_project_id: specialist
                .as_ref()
                .map(|manual| manual.project_id().to_owned())
                .or_else(|| project_id.map(str::to_owned)),
            history: agent_history,
            continuation_attempt: None,
            delivery_checkpoint: None,
            research_checkpoint: None,
            defer_completion_event: true,
            // Hive children keep their own lifecycle; no budget handoff.
            defer_budget_exhausted_completion: false,
            completion_status: Some(completion_status.clone()),
            conversation_id: None,
            standalone_chat: false,
            session_binding: parent_binding.cloned(),
            read_only_subagent: read_only,
            agent_depth: 1,
            child_role: Some(role.clone()),
            child_allowed_tools: Some(allowed_tools.clone()),
            child_scope: scoped_implementer.clone(),
            inherited_permission_session_id: if read_only { None } else { context.session_id },
            child_plan_summary: parsed.plan_summary.clone(),
            context_session_id: Some(agent_session_id.clone()),
            stabilized_tool_catalog: true,
            benchmark_attempt: None,
            benchmark_max_steps: None,
            benchmark_max_output_tokens: None,
            hive_specialist_execution: None,
        };
        let execution_context = if let Some(manual) = specialist.as_ref() {
            let journal = self.journal.as_ref().ok_or_else(|| {
                ToolError::Execution("hive_specialist_inventory_unavailable".into())
            })?;
            let (rules, _, _) = self
                .compile_project_instruction_context(&context.workspace_root, &child_task_id)
                .await
                .map_err(|_| {
                    ToolError::Execution("hive_specialist_project_rules_unavailable".into())
                })?;
            let settings = journal
                .hive_settings()
                .await
                .map_err(ToolError::Execution)?;
            let guidance = crate::hive_project_instruction::specialist_guidance_snapshot(
                journal,
                &settings,
                manual.project_id(),
                project_root.unwrap_or(&context.workspace_root),
            )
            .await
            .map_err(|_| {
                ToolError::Execution("hive_specialist_project_rules_unavailable".into())
            })?;
            let digest =
                crate::hive_project_instruction::specialist_rules_digest(&rules, &guidance);
            manual
                .admit(
                    journal,
                    parent_task_id,
                    &child_task_id,
                    &digest,
                    guidance,
                    max_steps,
                    execution_context,
                )
                .await?
        } else {
            execution_context
        };
        let specialist_assignment = execution_context
            .hive_specialist_execution
            .as_ref()
            .and_then(|pin| pin.assignment.as_ref())
            .map(|context| context.assignment.clone());
        if specialist.is_some() {
            if let Some(project_id) = project_id {
                self.record_specialist_selection(
                    parent_task_id,
                    project_id,
                    &role,
                    true,
                    true,
                    "exact_specialist_selected",
                )
                .await;
            }
        }
        let specialist_ledger = execution_context
            .hive_specialist_execution
            .as_ref()
            .and_then(|pin| pin.assignment.as_ref())
            .map(|context| context.reservation.clone());
        write_model_trace(
            "hive.agent_session",
            serde_json::json!({
                "agent_session_id": &agent_session_id,
                "workspace_id": &workspace_id,
                "role": &role,
                "display_name": &display_name,
                "child_task_id": &child_task_id,
                "specialist_id": specialist_assignment.as_ref().map(|pin| &pin.specialist_id),
                "specialist_assignment_id": specialist_assignment.as_ref().map(|pin| &pin.assignment_id),
            }),
        );
        let tool_guidance = if read_only || scoped_boundary.is_some() {
            ""
        } else {
            " Для чтения файлов, поиска и просмотра git-состояния всегда используй встроенные инструменты \
             (list_dir, read, glob, grep, git_status, git_diff, git_log) — не вызывай \
             bash для чтения или осмотра файлов."
        };
        let scope_guidance = match &scoped_boundary {
            Some(boundary) if boundary.directory => format!(
                "Область записи: существующий каталог {}. Читать зависимости можно по workspace-relative путям во всём проекте в пределах разрешений. list_dir(path=.) показывает корень workspace. В write/edit/file_delete передавай точный путь от корня проекта внутри этого каталога. Если нужны изменения вне границы, верни Королеве точные пути и незавершённую часть задания; не повторяй запрещённые вызовы.",
                boundary.relative
            ),
            Some(boundary) => format!(
                "Область записи: ровно один файл {}. Читать и искать зависимости можно во всём workspace в пределах разрешений, но это не даёт права менять найденные файлы. В write/edit/file_delete указывай точный назначенный путь. Если задача требует изменения другого файла, верни Королеве его путь и незавершённую часть задания для отдельного поручения; не повторяй запрещённые вызовы.",
                boundary.relative
            ),
            None => "Если расположение файла неизвестно, начни с list_dir для текущего корня (path=.), затем используй реальные имена из результата.".to_owned(),
        };
        let mut child_prompt = format!(
            "[Hive Agent: {display_name}]\n[Hive Role: {role}]\nТвоё имя — {display_name}. Оно одинаково используется на карте Улья, в списке и журналах. \
             Выполни строго свою часть задачи в рамках назначенной роли ({role}). \
             Не выходи за пределы доступных инструментов. {scope_guidance} Не угадывай абсолютные пути или структуру проекта. Верни краткий фактический отчёт: выводы, конкретные пути и доказательства, выполненные проверки и оставшиеся ошибки. Не копируй целые файлы или большие журналы в ответ.{tool_guidance}\n\n[Hive Task]\n{}",
            parsed.prompt
        );

        if delivery.survey && role == "architect" {
            child_prompt.push_str("\n\n[Обязательный контракт результата Survey]\n");
            child_prompt
                .push_str(evohime_hive_contract::city_blueprint::SURVEY_BLUEPRINT_REQUIREMENTS);
            child_prompt.push_str("\nСначала верни сам полный блок карты, без предисловия и Markdown; пояснения не нужны. Сгруппируй подтверждённые модули в несколько крупных реальных каталогов, не перечисляй каждый файл. Предпочти 4–8 модулей, короткие названия и цели, только доказанные связи. Это рекомендация размера, а не предел схемы. Если ответ не помещается в доступный бюджет, сократи карту до минимального содержательного набора вместо обрыва JSON. Обязательно закончи закрывающим тегом </hive_city_blueprint>.");
        }

        let run_cancel = cancellation.child_token();
        let pre_dispatch_at = std::time::Instant::now();
        if run_cancel.is_cancelled() {
            self.record_child_workflow_projection(
                parent_task_id,
                &child_task_id,
                project_id,
                &role,
                &display_name,
                ("cancelled", pre_dispatch_at, None),
            )
            .await;
            if let (Some(assignment), Some(ledger), Some(journal)) = (
                specialist_assignment.as_ref(),
                specialist_ledger.as_ref(),
                self.journal.as_ref(),
            ) {
                {
                    let mut database = journal.database().lock().await;
                    // No child future was started, so the process claims can
                    // release even if durable terminal storage is unavailable.
                    if let Some(manual) = specialist.as_mut() {
                        manual.release_confirmed();
                    }
                    reservation.release_confirmed();
                    specialist_storage::cancel_reserved_assignment(
                        database.connection_mut(),
                        ledger,
                        crate::task_memory::now_millis() as i64,
                    )
                    .map_err(|_| {
                        ToolError::Execution("hive_specialist_receipt_unavailable".into())
                    })?;
                }
                let payload = serde_json::json!({
                    "assignment_id": assignment.assignment_id,
                    "specialist_id": assignment.specialist_id,
                    "child_id": assignment.child_id,
                    "project_id": assignment.project_id,
                    "runtime_returned": false,
                    "terminal_status": "cancelled",
                });
                journal
                    .record_audit(
                        parent_task_id,
                        "hive.specialist.terminal",
                        payload.to_string().as_bytes(),
                    )
                    .await
                    .map_err(|_| {
                        ToolError::Execution("hive_specialist_receipt_unavailable".into())
                    })?;
            }
            return Err(ToolError::Execution(
                "hive_delegate_agent was cancelled before execution".into(),
            ));
        }

        let commit_head_before = if role == "releaser" {
            git_head(&context.workspace_root)
        } else {
            None
        };

        let session_prompt = child_prompt.clone();
        if let (Some(ledger), Some(journal)) = (specialist_ledger.as_ref(), self.journal.as_ref()) {
            let mut database = journal.database().lock().await;
            if cancellation.is_cancelled() {
                specialist_storage::cancel_reserved_assignment(
                    database.connection_mut(),
                    ledger,
                    crate::task_memory::now_millis() as i64,
                )
                .map_err(|_| ToolError::Execution("hive_specialist_receipt_unavailable".into()))?;
                if let Some(manual) = specialist.as_mut() {
                    manual.release_confirmed();
                }
                reservation.release_confirmed();
                return Err(ToolError::Execution(
                    "hive_direct_admission_cancelled".into(),
                ));
            }
            if specialist_storage::mark_assignment_running(
                database.connection_mut(),
                ledger,
                crate::task_memory::now_millis() as i64,
            )
            .is_err()
            {
                let _ = specialist_storage::fail_reserved_assignment(
                    database.connection_mut(),
                    ledger,
                    crate::task_memory::now_millis() as i64,
                );
                return Err(ToolError::Execution(
                    "hive_specialist_assignment_conflict".into(),
                ));
            }
            // After durable running, an abruptly dropped outer future is
            // unknown, not proof of child quiescence. Release these process
            // claims only on explicit confirmed return/drain below.
            if let Some(manual) = specialist.as_mut() {
                manual.retain_unknown();
            }
            reservation.retain_unknown();
        }
        // The durable transition is the dispatch boundary. Its projection and
        // visual signal follow the commit, while the file gate is already
        // bound before the child future can be polled.
        let child_started_at = std::time::Instant::now();
        self.record_child_workflow_projection(
            parent_task_id,
            &child_task_id,
            project_id,
            &role,
            &display_name,
            ("running", child_started_at, None),
        )
        .await;
        // Each child has its own binding; visualization is best-effort and
        // must never delay admission or grant additional tool permissions.
        if let Some(project_id) = project_id.filter(|_| {
            evohime_hive_contract::control::scoped_visual_task_id_fits_projection(&child_task_id)
        }) {
            notify_hive_visual_pulse(HiveVisualPulse::Dispatch {
                project_id: project_id.to_owned(),
                task_id: child_task_id.clone(),
                role: role.clone(),
                topic: display_name.clone(),
            });
        }
        reservation.mark_started();
        let mut run = Box::pin(agent.run_once_with_cancellation(
            child_task_id.clone(),
            child_prompt,
            context.workspace_root.clone(),
            events,
            run_cancel.clone(),
            execution_context,
        ));
        let mut unknown_after_drain = false;
        let result = if let Some(manual) = specialist.as_ref() {
            let timeout_ms = manual.budget_timeout_ms();
            let interrupted = tokio::select! {
                result = &mut run => Ok(result),
                _ = tokio::time::sleep(std::time::Duration::from_millis(timeout_ms)) =>
                    Err(AgentRunError::Timeout(timeout_ms.div_ceil(1000))),
                _ = cancellation.cancelled() => Err(AgentRunError::Cancelled),
            };
            match interrupted {
                Ok(result) => result,
                Err(reason) => {
                    run_cancel.cancel();
                    // A non-cooperative executor must not hang this Queen
                    // forever or be falsely declared stopped. A retained
                    // durable assignment and both process fences block reuse.
                    unknown_after_drain =
                        !bounded_specialist_drain(&mut run, std::time::Duration::from_secs(5))
                            .await;
                    Err(reason)
                }
            }
        } else {
            (&mut run).await
        };
        drop(run);
        if unknown_after_drain {
            if let Some(manual) = specialist.as_mut() {
                manual.retain_unknown();
            }
            reservation.retain_unknown();
            if let (Some(ledger), Some(journal)) =
                (specialist_ledger.as_ref(), self.journal.as_ref())
            {
                let mut database = journal.database().lock().await;
                // Failure to mark unknown leaves the previously running
                // assignment sticky. Never record a terminal in this path.
                let _ = specialist_storage::mark_assignment_unknown(
                    database.connection_mut(),
                    ledger,
                    crate::task_memory::now_millis() as i64,
                );
                let payload = serde_json::json!({
                    "assignment_id": ledger.assignment_id,
                    "child_id": child_task_id,
                    "reason_code": "hive_specialist_drain_unknown",
                });
                let _ = database.append_event(
                    parent_task_id,
                    "hive.specialist.unknown_outcome",
                    payload.to_string().as_bytes(),
                );
            }
            self.record_child_workflow_projection(
                parent_task_id,
                &child_task_id,
                project_id,
                &role,
                &display_name,
                (
                    "unknown_after_timeout",
                    child_started_at,
                    Some(serde_json::json!({
                        "error_code": "hive_specialist_drain_unknown",
                    })),
                ),
            )
            .await;
            return Err(ToolError::Execution("hive_specialist_drain_unknown".into()));
        }

        if let Some(assignment) = specialist_assignment.as_ref() {
            let journal = self.journal.as_ref().ok_or_else(|| {
                ToolError::Execution("hive_specialist_receipt_unavailable".into())
            })?;
            let ledger = specialist_ledger.as_ref().ok_or_else(|| {
                ToolError::Execution("hive_specialist_receipt_unavailable".into())
            })?;
            let terminal_status = completion_status.get().copied().flatten();
            let terminal = specialist_terminal_for_child(
                result.is_ok(),
                matches!(&result, Err(AgentRunError::Cancelled)),
                terminal_status,
                false,
            );
            {
                // The actual child future has returned or drained. Release
                // process capacity now. Successful assignments remain durably
                // running until their returned result is saved below.
                if let Some(manual) = specialist.as_mut() {
                    manual.release_confirmed();
                }
                reservation.release_confirmed();
            }
            if let Some(terminal) = terminal {
                finish_specialist_assignment(
                    journal,
                    parent_task_id,
                    assignment,
                    ledger,
                    terminal,
                    result.is_ok(),
                    terminal_status,
                )
                .await?;
            }
        }

        match result {
            Ok(summary) => {
                let commit_head_after = if role == "releaser" {
                    git_head(&context.workspace_root)
                } else {
                    None
                };
                let committed = commit_head_before
                    .as_ref()
                    .zip(commit_head_after.as_ref())
                    .is_some_and(|(before, after)| before != after);
                let had_answer = !summary.trim().is_empty();
                let bounded = super::execution::bounded_tool_output(
                    if had_answer {
                        &summary
                    } else {
                        "delegated role finished without a final answer"
                    },
                    specialist
                        .as_ref()
                        .map_or(HIVE_CHILD_OUTPUT_BYTES, |manual| {
                            HIVE_CHILD_OUTPUT_BYTES.min(manual.budget_output_bytes())
                        }),
                );
                if let Some(journal) = self.journal.as_ref().filter(|_| delivery.codex.is_none()) {
                    let turn_id = format!("{agent_session_id}:turn-{}", uuid::Uuid::new_v4());
                    let persisted = match journal
                        .accept_hive_agent_turn(
                            &agent_session_id,
                            &workspace_id,
                            &turn_id,
                            &session_prompt,
                        )
                        .await
                    {
                        Ok(()) => {
                            if let Err(error) = journal
                                .append_hive_agent_result(
                                    &agent_session_id,
                                    &workspace_id,
                                    &turn_id,
                                    &bounded,
                                )
                                .await
                            {
                                tracing::warn!(
                                    error = %error,
                                    agent_session_id = %agent_session_id,
                                    "Hive agent result could not be stored in its session"
                                );
                                false
                            } else {
                                true
                            }
                        }
                        Err(error) => {
                            tracing::warn!(
                                error = %error,
                                agent_session_id = %agent_session_id,
                                "Hive agent turn could not be stored in its session"
                            );
                            false
                        }
                    };
                    if !persisted {
                        if let (Some(assignment), Some(ledger), Some(journal)) = (
                            specialist_assignment.as_ref(),
                            specialist_ledger.as_ref(),
                            self.journal.as_ref(),
                        ) {
                            mark_specialist_result_unverified(
                                journal,
                                parent_task_id,
                                assignment,
                                ledger,
                            )
                            .await;
                        }
                        self.record_child_workflow_projection(
                            parent_task_id,
                            &child_task_id,
                            project_id,
                            &role,
                            &display_name,
                            (
                                "failed", child_started_at,
                                Some(crate::conversation_event_log::failure_projection(
                                    &serde_json::json!({"error": "hive_child_result_persist_failed"}),
                                )),
                            ),
                        )
                        .await;
                        return Err(ToolError::Execution(
                            "hive_child_result_persist_failed: child execution finished but its result was not saved; verify existing workspace changes before any new delegation, do not replay automatically"
                                .into(),
                        ));
                    }
                    if let (Some(assignment), Some(ledger), Some(journal)) = (
                        specialist_assignment.as_ref(),
                        specialist_ledger.as_ref(),
                        self.journal.as_ref(),
                    ) {
                        let terminal_status = completion_status.get().copied().flatten();
                        let terminal =
                            specialist_terminal_for_child(true, false, terminal_status, true)
                                .ok_or_else(|| {
                                    ToolError::Execution(
                                        "hive_specialist_receipt_unavailable".into(),
                                    )
                                })?;
                        finish_specialist_assignment(
                            journal,
                            parent_task_id,
                            assignment,
                            ledger,
                            terminal,
                            true,
                            terminal_status,
                        )
                        .await?;
                    }
                }
                // An execution may return a useful summary without completing
                // its assignment. Preserve that distinction in the Hive state.
                let terminal_status = completion_status.get().copied().flatten();
                let base_state = hive_report_state(completion_status.get().copied(), had_answer);
                let mut blueprint_valid = None;
                let mut blueprint_attestation = None;
                let mut blueprint_reference = None;
                let blueprint_error = match survey_architect_artifact(
                    delivery.survey,
                    &role,
                    &summary,
                ) {
                    Ok(Some(artifact)) => {
                        let digest = artifact.0.clone();
                        blueprint_valid = Some(true);
                        match SurveyArtifactAttestation::from_child_terminal(completion_status.get().copied(), had_answer) {
                            Some(attestation) => match delivery.remember_survey_blueprint(artifact, attestation).await {
                                Ok(()) => {
                                    blueprint_attestation = Some(attestation);
                                    blueprint_reference = Some(digest);
                                    None
                                }
                                Err(error) => Some(error),
                            },
                            None => Some("blueprint has no explicit completed or partial child terminal receipt".to_owned()),
                        }
                    }
                    Ok(None) => None,
                    Err(error) => {
                        blueprint_valid = Some(false);
                        Some(error)
                    }
                };
                let report_state =
                    survey_architect_report_state(base_state, blueprint_error.as_deref());
                let blueprint_repair = match (blueprint_attestation, blueprint_error.as_ref()) {
                    (Some(SurveyArtifactAttestation::Partial), _) =>
                        "\nCore: survey_blueprint_valid=true, survey_blueprint_usable=true, survey_blueprint_attestation=partial_hint. Задание архитектора неполное, но точный проверенный структурный блок можно выбрать в итог как частичную карту. Не повторяй исследование ради завершения статуса.\n".to_owned(),
                    (Some(SurveyArtifactAttestation::Complete), _) =>
                        "\nCore: survey_blueprint_valid=true, survey_blueprint_usable=true, survey_blueprint_attestation=complete. Используй точный проверенный блок, если утверждаешь его.\n".to_owned(),
                    (_, Some(error)) => format!("\nCore: структурная карта не принята: {error}. Исправь только данный артефакт из уже полученных фактов; не повторяй исследование и не добавляй выдуманные связи.\n"),
                    _ => String::new(),
                };
                let reference_notice = blueprint_reference.as_deref().map(|digest| format!(
                    "Core: чтобы выбрать эту проверенную карту, включи в итог последнюю отдельную точную строку <hive_survey_artifact_ref>{digest}</hive_survey_artifact_ref> вместо копирования JSON. Не объединяй ссылку с блоком карты.\n"
                )).unwrap_or_default();
                self.record_child_workflow_projection(
                    parent_task_id,
                    &child_task_id,
                    project_id,
                    &role,
                    &display_name,
                    (
                        report_state,
                        child_started_at,
                        blueprint_error.as_ref().map(|_| {
                            serde_json::json!({
                                "error_code": if blueprint_valid == Some(false) {
                                    "hive_survey_blueprint_invalid"
                                } else {
                                    "hive_survey_blueprint_unusable"
                                },
                                "source": "core",
                                "operation": "hive.survey.architect_delivery",
                            })
                        }),
                    ),
                )
                .await;
                if let Some(project_id) = project_id.filter(|_| {
                    evohime_hive_contract::control::scoped_visual_task_id_fits_projection(
                        &child_task_id,
                    )
                }) {
                    notify_hive_visual_pulse(HiveVisualPulse::Return {
                        project_id: project_id.to_owned(),
                        task_id: child_task_id.clone(),
                        role: role.clone(),
                    });
                }
                let researched = {
                    let state = delivery.state.lock().await;
                    HiveEvidence::research_satisfied(state.content, state.overview, state.search)
                };
                let mutated = delivery.state.lock().await.mutated_by.as_deref()
                    == Some(child_task_id.as_str());
                let (verified, diff_checked) = if committed {
                    delivery
                        .state
                        .lock()
                        .await
                        .committed_checks
                        .unwrap_or_default()
                } else if read_only {
                    (false, false)
                } else {
                    delivery.current(&context.workspace_root).await
                };
                let commit = commit_head_after
                    .as_deref()
                    .filter(|_| committed)
                    .unwrap_or("-");
                let delivery_status = terminal_status.unwrap_or(if report_state == "accepted" {
                    "completed"
                } else {
                    "unknown"
                });
                let evidence = format!("Core: mutated={mutated}, verified={verified}, diff_checked={diff_checked}, commit={commit}, terminal_status={delivery_status}");
                Ok(ToolResult {
                    output: format!(
                        "hive_delegate_agent ({display_name}, role={role}, status={report_state}):\n{evidence}\n{reference_notice}{bounded}{blueprint_repair}"
                    ),
                    structured: serde_json::json!({
                        "role": role,
                        "display_name": display_name,
                        "agent_session_id": agent_session_id,
                        "child_task_id": child_task_id,
                        "specialist_id": specialist_assignment.as_ref().map(|pin| &pin.specialist_id),
                        "specialist_assignment_id": specialist_assignment.as_ref().map(|pin| &pin.assignment_id),
                        "status": report_state,
                        "terminal_status": terminal_status,
                        "survey_blueprint_error": blueprint_error,
                        "survey_blueprint_valid": blueprint_valid,
                        "survey_blueprint_usable": blueprint_valid.map(|_| blueprint_attestation.is_some()),
                        "survey_blueprint_attestation": blueprint_attestation.map(SurveyArtifactAttestation::as_str),
                        "survey_blueprint_ref": blueprint_reference,
                        "summary": bounded,
                        "read_only": read_only,
                        "researched": researched,
                        "mutated": mutated,
                        "verified": verified,
                        "diff_checked": diff_checked,
                        "committed": committed,
                        "commit_head": commit_head_after.filter(|_| committed),
                        "step_budget": max_steps,
                    }),
                })
            }
            Err(error) => {
                let child_state = match &error {
                    AgentRunError::Timeout(_) => "timed_out",
                    AgentRunError::Cancelled => "cancelled",
                    _ => "failed",
                };
                let failure = crate::conversation_event_log::failure_projection(
                    &serde_json::json!({
                        "error": crate::conversation_event_log::terminal_agent_failure_summary(&error),
                    }),
                );
                self.record_child_workflow_projection(
                    parent_task_id,
                    &child_task_id,
                    project_id,
                    &role,
                    &display_name,
                    (child_state, child_started_at, Some(failure.clone())),
                )
                .await;
                write_model_trace(
                    "hive.child_failed",
                    serde_json::json!({
                        "parent_task_id": parent_task_id,
                        "child_task_id": child_task_id,
                        "role": role,
                        "state": child_state,
                        "failure": failure,
                    }),
                );
                Err(match error {
                    AgentRunError::Timeout(seconds) => {
                        ToolError::TimedOut(std::time::Duration::from_secs(seconds))
                    }
                    AgentRunError::Cancelled => {
                        ToolError::Execution("hive_delegate_agent was cancelled".into())
                    }
                    other => ToolError::Execution(super::execution::bounded_tool_output(
                        &format!("hive_delegate_agent ({role}) failed: {other}"),
                        2_048,
                    )),
                })
            }
        }
    }

    /// Registers or updates a persistent dynamic Hive role and its sector metadata in SQLite.
    pub(super) async fn execute_hive_register_role(
        &self,
        context: &ToolContext,
        hive_world: bool,
        project_id: Option<&str>,
        input: serde_json::Value,
    ) -> Result<ToolResult, ToolError> {
        if !hive_world || context.agent_depth != 0 {
            return Err(ToolError::Execution(
                "hive_register_role is only available to the Hive Queen at depth 0".into(),
            ));
        }
        let parsed = evohime_tool_runtime::agent::parse_hive_register_role_input(&input)?;
        let role_id = validate_role_slug(&parsed.role)?;
        if builtin_role_allowed_tools(&role_id).is_some() {
            return Err(ToolError::Execution(format!(
                "role '{role_id}' is a built-in Hive role and does not need registration"
            )));
        }
        let allowed_tools = sanitize_custom_role_tools(&parsed.capabilities);
        let journal = self.journal.as_ref().ok_or_else(|| {
            ToolError::Execution("hive_register_role requires the Core journal".into())
        })?;

        let now_ms = chrono::Utc::now().timestamp_millis();
        let agent_id = match project_id.map(str::trim).filter(|id| !id.is_empty()) {
            Some(id) => format!("hive-role-{id}-{role_id}"),
            None => format!("hive-role-{role_id}"),
        };
        let database = journal.database().lock().await;
        let existing =
            evohime_local_storage::domains::agents::load_agent(database.connection(), &agent_id)
                .map_err(|error| ToolError::Execution(error.to_string()))?
                .and_then(|bytes| serde_json::from_slice::<PersistentAgent>(&bytes).ok());

        let revision = existing
            .as_ref()
            .map(|agent| agent.revision.saturating_add(1))
            .unwrap_or(1);
        let created_at_ms = existing
            .as_ref()
            .map(|agent| agent.created_at_ms)
            .unwrap_or(now_ms);

        let mut agent = build_registered_role_agent(
            &agent_id,
            &role_id,
            revision,
            &parsed,
            &context.workspace_root,
            &allowed_tools,
            created_at_ms,
            now_ms,
        )?;
        let hash = persistent_agent_registry::canonical_hash(&agent)
            .map_err(|error| ToolError::Execution(error.to_string()))?;
        agent.content_hash = hash.clone();
        persistent_agent_registry::validate_agent(&agent)
            .map_err(|error| ToolError::Execution(error.to_string()))?;
        let agent_json =
            serde_json::to_vec(&agent).map_err(|error| ToolError::Execution(error.to_string()))?;

        let saved = evohime_local_storage::domains::agents::save_agent_revision(
            database.connection(),
            evohime_local_storage::domains::agents::SaveAgentRevisionInput {
                id: &agent_id,
                revision,
                status: "active",
                content_hash: &hash,
                agent_json: &agent_json,
                actor: "queen",
                now_ms,
            },
        )
        .map_err(|error| ToolError::Execution(error.to_string()))?;

        if !saved {
            return Err(ToolError::Execution(format!(
                "failed to persist Hive role '{role_id}'"
            )));
        }

        Ok(ToolResult {
            output: format!(
                "Registered dynamic Hive role '{role_id}' ({}) with tools: {}",
                parsed.display_name,
                allowed_tools.join(", ")
            ),
            structured: serde_json::json!({
                "role": role_id,
                "display_name": parsed.display_name,
                "department": parsed.department,
                "objective": parsed.objective,
                "strategy": parsed.strategy,
                "allowed_tools": allowed_tools,
                "revision": revision,
                "status": "active",
            }),
        })
    }
}

#[allow(clippy::too_many_arguments)]
fn build_registered_role_agent(
    agent_id: &str,
    role_id: &str,
    revision: u64,
    parsed: &evohime_tool_runtime::agent::HiveRegisterRoleInput,
    workspace_root: &std::path::Path,
    allowed_tools: &[String],
    created_at_ms: i64,
    now_ms: i64,
) -> Result<PersistentAgent, ToolError> {
    use sha2::{Digest, Sha256};

    let profile_bytes = serde_json::to_vec(&serde_json::json!({
        "role": role_id,
        "revision": revision,
        "display_name": parsed.display_name,
        "department": parsed.department,
        "objective": parsed.objective,
        "strategy": parsed.strategy,
        "allowed_tools": allowed_tools,
    }))
    .map_err(|error| ToolError::Execution(error.to_string()))?;
    let profile_hash = hex::encode(Sha256::digest(&profile_bytes));

    Ok(PersistentAgent {
        schema_version: persistent_agent_registry::CONTRACT_VERSION,
        id: agent_id.to_owned(),
        revision,
        display_name: parsed.display_name.clone(),
        role_profile_ref: RoleProfileRef {
            id: role_id.to_owned(),
            revision,
            content_hash: profile_hash,
        },
        organization_scope: OrganizationScope {
            kind: OrganizationScopeKind::Workspace,
            id: workspace_root.to_string_lossy().replace('\\', "/"),
        },
        reporting_to_agent_id: Some("queen".to_owned()),
        responsibility_scope: vec![ResponsibilityScope {
            kind: ResponsibilityKind::Subsystem,
            selector: parsed.department.clone(),
        }],
        default_goal_bindings: Vec::new(),
        execution_policy_refs: allowed_tools.to_vec(),
        status: LifecycleStatus::Active,
        created_at_ms,
        updated_at_ms: now_ms,
        content_hash: String::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn specialist_success_is_not_terminal_until_its_result_is_persisted() {
        use specialist_storage::AssignmentTerminal;

        assert_eq!(
            specialist_terminal_for_child(true, false, Some("completed"), false),
            None
        );
        assert_eq!(
            specialist_terminal_for_child(true, false, Some("completed"), true),
            Some(AssignmentTerminal::Completed)
        );
        assert_eq!(
            specialist_terminal_for_child(true, false, Some("partial"), true),
            Some(AssignmentTerminal::Failed)
        );
        assert_eq!(
            specialist_terminal_for_child(true, false, Some("failed"), true),
            Some(AssignmentTerminal::Failed)
        );
        assert_eq!(
            specialist_terminal_for_child(false, true, None, false),
            Some(AssignmentTerminal::Cancelled)
        );
        assert_eq!(
            specialist_terminal_for_child(false, false, None, false),
            Some(AssignmentTerminal::Failed)
        );
    }

    #[test]
    fn targeted_research_requires_content_and_a_locator() {
        assert!(HiveEvidence::research_satisfied(true, false, true));
        assert!(HiveEvidence::research_satisfied(true, true, false));
        assert!(!HiveEvidence::research_satisfied(false, true, true));
        assert!(!HiveEvidence::research_satisfied(true, false, false));
    }

    #[tokio::test]
    async fn only_survey_architect_requires_a_checked_blueprint() {
        let missing_groups = r#"{"schema_version":2,"modules":[{"path":"src","name":"Source","kind":"code","sector_id":"src","language":"Rust"}],"sectors":[{"id":"src","label":"Source","accent_hue":90}],"worker_groups":[],"edges":[]}"#;
        let error =
            survey_architect_artifact(true, "architect", missing_groups).expect_err("invalid map");
        assert!(error.contains("worker_groups"));
        assert_eq!(
            survey_architect_report_state("accepted", Some(&error)),
            "revise_plan"
        );
        assert_eq!(survey_architect_report_state("accepted", None), "accepted");
        assert_eq!(
            survey_architect_report_state("failed", Some(&error)),
            "failed"
        );
        assert!(
            survey_architect_artifact(false, "architect", missing_groups)
                .unwrap()
                .is_none()
        );
        assert!(
            survey_architect_artifact(true, "researcher", missing_groups)
                .unwrap()
                .is_none()
        );
        let mut repaired: serde_json::Value = serde_json::from_str(missing_groups).unwrap();
        repaired["worker_groups"] = serde_json::json!([{"role_id":"source_review","label":"Review","objective":"Inspect current code","module_paths":["src"],"capacity":1}]);
        let tagged = format!("<hive_city_blueprint>{repaired}</hive_city_blueprint>");
        let digest = survey_architect_artifact(true, "architect", &tagged)
            .unwrap()
            .expect("accepted map digest");
        let delivery = HiveDelivery::default();
        assert!(delivery.validate_survey_final(&tagged).await.is_err());
        // Live regression: the architect returned one unique valid map plus
        // a prose suffix, with an explicit partial task terminal receipt.
        let with_prose = format!("{tagged}\nFurther analysis remains.");
        let partial_artifact = survey_architect_artifact(true, "architect", &with_prose)
            .unwrap()
            .unwrap();
        assert_eq!(partial_artifact, digest);
        let partial = SurveyArtifactAttestation::from_child_terminal(
            Some(Some(crate::core_protocol::TASK_TERMINAL_PARTIAL)),
            true,
        )
        .unwrap();
        assert_eq!(partial, SurveyArtifactAttestation::Partial);
        assert_eq!(
            hive_report_state(
                Some(Some(crate::core_protocol::TASK_TERMINAL_PARTIAL)),
                true
            ),
            "revise_plan"
        );
        assert!(SurveyArtifactAttestation::from_child_terminal(None, true).is_none());
        assert!(SurveyArtifactAttestation::from_child_terminal(
            Some(Some(crate::core_protocol::TASK_TERMINAL_BUDGET_EXHAUSTED)),
            true
        )
        .is_none());
        delivery
            .remember_survey_blueprint(partial_artifact, partial)
            .await
            .unwrap();
        assert_eq!(
            delivery
                .validate_survey_final(&format!("report\n{tagged}"))
                .await
                .unwrap(),
            SurveyArtifactAttestation::Partial
        );
        let reference = format!(
            "<hive_survey_artifact_ref>{}</hive_survey_artifact_ref>",
            digest.0
        );
        let report = format!("report\n{reference}");
        let (attestation, resolved) = delivery.resolve_survey_final(&report).await.unwrap();
        assert_eq!(attestation, SurveyArtifactAttestation::Partial);
        let resolved = resolved.unwrap();
        assert_eq!(
            evohime_hive_contract::city_blueprint::checked_unique_city_blueprint(&resolved)
                .unwrap(),
            evohime_hive_contract::city_blueprint::checked_unique_city_blueprint(&tagged).unwrap()
        );
        assert!(resolved.starts_with("report\n"));
        assert!(!resolved.contains("hive_survey_artifact_ref"));
        assert_eq!(
            delivery.resolve_survey_final(&tagged).await.unwrap(),
            (SurveyArtifactAttestation::Partial, None)
        );
        assert!(HiveDelivery::default()
            .resolve_survey_final(&reference)
            .await
            .is_err());
        assert!(delivery
            .resolve_survey_final(&reference.replace(&digest.0, &"a".repeat(64)))
            .await
            .is_err());
        for malformed in [
            format!("{reference}\n{reference}"),
            format!("{tagged}\n{reference}"),
            format!("quoted: {reference}"),
            format!("```\n{reference}\n```"),
            format!("{reference}\nnot an approval"),
            reference.replace("</hive_survey_artifact_ref>", ""),
            reference.replace(&digest.0, "not-a-digest"),
        ] {
            assert!(
                delivery.resolve_survey_final(&malformed).await.is_err(),
                "{malformed}"
            );
        }
        assert!(delivery.resolve_survey_final("No map").await.is_err());
        let complete = SurveyArtifactAttestation::from_child_terminal(Some(None), true).unwrap();
        assert_eq!(complete, SurveyArtifactAttestation::Complete);
        delivery
            .remember_survey_blueprint(digest.clone(), complete)
            .await
            .unwrap();
        delivery
            .remember_survey_blueprint(digest.clone(), partial)
            .await
            .unwrap();
        assert_eq!(
            delivery.validate_survey_final(&tagged).await.unwrap(),
            SurveyArtifactAttestation::Complete
        );
        assert_eq!(
            delivery.resolve_survey_final(&reference).await.unwrap().0,
            SurveyArtifactAttestation::Complete
        );
        assert_eq!(
            delivery.survey_artifact_references().await,
            vec![digest.0.clone()]
        );
        let distinct = tagged.replace("Inspect current code", "Different verified objective");
        let distinct_artifact = survey_architect_artifact(true, "architect", &distinct)
            .unwrap()
            .unwrap();
        let other_ref = format!(
            "<hive_survey_artifact_ref>{}</hive_survey_artifact_ref>",
            distinct_artifact.0
        );
        delivery
            .remember_survey_blueprint(distinct_artifact, partial)
            .await
            .unwrap();
        assert_eq!(
            delivery.resolve_survey_final(&other_ref).await.unwrap().0,
            partial
        );
        assert!(delivery
            .resolve_survey_final(&format!("{reference}\n{other_ref}"))
            .await
            .is_err());
        assert!(delivery
            .resolve_survey_final("No map, even with multiple accepted artifacts")
            .await
            .is_err());
        assert!(HiveDelivery::default()
            .validate_survey_final(&tagged)
            .await
            .is_err());
        let forged = tagged.replace("Inspect current code", "Different objective");
        let reason = delivery.validate_survey_final(&forged).await.unwrap_err();
        let rejected = neutralize_rejected_survey(&forged, &reason);
        assert!(rejected.contains("Different objective"));
        assert!(
            evohime_hive_contract::city_blueprint::checked_unique_city_blueprint(&rejected)
                .is_err()
        );
        assert!(delivery.validate_survey_final("No map").await.is_err());
        assert!(delivery
            .validate_survey_final(&format!("{tagged}{tagged}"))
            .await
            .is_err());
        assert!(survey_architect_artifact(
            true,
            "architect",
            &(tagged + &"x".repeat(HIVE_CHILD_OUTPUT_BYTES))
        )
        .is_err());
    }

    #[test]
    fn incomplete_child_report_is_never_projected_as_accepted() {
        assert_eq!(hive_report_state(None, true), "failed");
        assert_eq!(
            hive_report_state(Some(Some("partial")), true),
            "revise_plan"
        );
        assert_eq!(hive_report_state(Some(None), false), "revise_plan");
        assert_eq!(hive_report_state(Some(None), true), "accepted");
    }

    #[test]
    fn stalled_visual_consumer_cannot_block_or_grow_the_queue() {
        let (sender, mut receiver) = tokio::sync::mpsc::channel(1);
        let dispatch = || HiveVisualPulse::Dispatch {
            project_id: "fixture-project".into(),
            task_id: "fixture-task".into(),
            role: "researcher".into(),
            topic: "fixture".into(),
        };
        assert!(try_queue_visual_pulse(&sender, dispatch()));
        // No consumer has run. A full queue must return immediately.
        assert!(!try_queue_visual_pulse(&sender, dispatch()));
        let queued = receiver.try_recv().unwrap();
        assert!(matches!(queued.pulse, HiveVisualPulse::Dispatch { .. }));
        drop(receiver);
        assert!(!try_queue_visual_pulse(&sender, dispatch()));
    }

    #[test]
    fn unbound_visual_gate_is_a_noop_without_runtime() {
        HiveChildPulseGate::new().notify_file_access("README.md", "read");
    }

    #[tokio::test]
    async fn hive_workspace_requires_an_existing_directory() {
        let directory = tempfile::tempdir().expect("temporary workspace");
        assert!(validate_hive_workspace(directory.path()).await.is_ok());
        let missing = directory.path().join("missing");
        assert!(validate_hive_workspace(&missing).await.is_err());
        let file = directory.path().join("file");
        std::fs::write(&file, "test").expect("write fixture");
        assert!(validate_hive_workspace(&file).await.is_err());
    }

    #[tokio::test]
    async fn read_batch_fills_slots_and_stops_admitting_jobs_on_cancel() {
        use std::cell::Cell;
        let active = Cell::new(0);
        let peak = Cell::new(0);
        let cancel = CancellationToken::new();
        let jobs = (0..6).map(|id| {
            let (active, peak) = (&active, &peak);
            async move {
                active.set(active.get() + 1);
                peak.set(peak.get().max(active.get()));
                tokio::task::yield_now().await;
                active.set(active.get() - 1);
                id
            }
        });
        let mut results = run_read_batch(jobs, 2, &cancel).await;
        results.sort_unstable();
        assert_eq!(results, [0, 1, 2, 3, 4, 5]);
        assert_eq!(peak.get(), 2);

        let jobs = (0..3).map(|_| async { cancel.cancel() });
        assert_eq!(run_read_batch(jobs, 1, &cancel).await.len(), 1);
    }

    #[tokio::test]
    async fn five_independent_read_assignments_reach_the_same_barrier() {
        use std::cell::Cell;
        let inputs = (0..5)
            .map(|index| {
                serde_json::json!({
                    "role": "researcher",
                    "prompt": format!("audit independent component {index}"),
                    "agent_name": format!("Аудит Модуль {index}"),
                    "max_steps": 4,
                })
            })
            .collect::<Vec<_>>();
        assert!(parallel_batch_allowed(&inputs));
        let barrier = tokio::sync::Barrier::new(inputs.len());
        let active = Cell::new(0);
        let peak = Cell::new(0);
        let cancel = CancellationToken::new();
        let jobs = (0..inputs.len()).map(|index| {
            let (barrier, active, peak) = (&barrier, &active, &peak);
            async move {
                active.set(active.get() + 1);
                peak.set(peak.get().max(active.get()));
                // No worker can finish until all five have entered; sequential
                // dispatch therefore fails the bounded timeout below.
                barrier.wait().await;
                active.set(active.get() - 1);
                index
            }
        });
        let mut results = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            run_read_batch(jobs, 5, &cancel),
        )
        .await
        .expect("all five independent workers must overlap");
        results.sort_unstable();
        assert_eq!(results, [0, 1, 2, 3, 4]);
        assert_eq!(peak.get(), 5);
        assert_eq!(active.get(), 0);
    }

    #[test]
    fn only_known_read_only_roles_can_run_together() {
        for role in ["researcher", "architect", "planner", "reviewer"] {
            assert!(parallel_batch_allowed(&[
                serde_json::json!({"role": role, "prompt": "inspect"}),
                serde_json::json!({"role": role, "prompt": "inspect second"}),
            ]));
        }
        for role in ["implementer", "releaser", "tester", "custom"] {
            assert!(!parallel_batch_allowed(&[
                serde_json::json!({"role": role, "prompt": "do"}),
                serde_json::json!({"role": role, "prompt": "do second"}),
            ]));
        }
        assert!(!parallel_batch_allowed(&[
            serde_json::json!({"role": "researcher"})
        ]));
    }

    #[test]
    fn parallel_implementers_require_non_overlapping_safe_scopes() {
        let implementer = |scope: &str| serde_json::json!({"role":"implementer","scope":scope,"prompt":"edit files"});
        assert!(parallel_batch_allowed(&[
            implementer("src/core"),
            implementer("docs/api")
        ]));
        assert!(!parallel_batch_allowed(&[
            implementer("src"),
            implementer("src/core")
        ]));
        assert!(!parallel_batch_allowed(&[
            implementer("src/core"),
            implementer("src/core")
        ]));
        assert!(!parallel_batch_allowed(&[
            implementer("../outside"),
            implementer("docs")
        ]));
        assert!(!parallel_batch_allowed(&[
            implementer("src/core"),
            serde_json::json!({"role":"researcher","prompt":"inspect"}),
        ]));
        for invalid in [
            "Persistence/ ; tools/SelfCheck/",
            "Persistence;tools/SelfCheck",
            "Persistence/",
            "src/*",
        ] {
            assert!(normalized_implementer_scope(Some(invalid)).is_none());
            assert!(!parallel_batch_allowed(&[
                implementer(invalid),
                implementer("docs")
            ]));
        }
    }

    #[test]
    fn child_directory_scope_rewrites_plain_paths_and_denies_other_capabilities() {
        let workspace = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(workspace.path().join("crates/Core/src")).unwrap();
        std::fs::write(workspace.path().join("crates/Core/lib.rs"), "fixture").unwrap();
        std::fs::write(workspace.path().join("crates/Core/src/lib.rs"), "fixture").unwrap();
        let scope = HiveChildScope::new(workspace.path(), "crates/Core").unwrap();
        let mut read = serde_json::json!({"path":"lib.rs"});
        apply_hive_child_scope("read", &mut read, &scope).expect("within scope");
        assert_eq!(read["path"], "crates/Core/lib.rs");

        let mut nested = serde_json::json!({"path":"workspace/crates/Core/src/lib.rs"});
        apply_hive_child_scope("edit", &mut nested, &scope).expect("already scoped path");
        assert_eq!(nested["path"], "crates/Core/src/lib.rs");

        let mut listing = serde_json::json!({"path":"."});
        apply_hive_child_scope("list_dir", &mut listing, &scope).unwrap();
        assert_eq!(listing["path"], ".");
        std::fs::write(workspace.path().join("build.gradle.kts"), "dependency").unwrap();
        let mut dependency = serde_json::json!({"path":"build.gradle.kts"});
        apply_hive_child_scope("read", &mut dependency, &scope).unwrap();
        assert_eq!(dependency["path"], "build.gradle.kts");
        let error = apply_hive_child_scope("write", &mut dependency, &scope).unwrap_err();
        assert!(error.to_string().contains("crates/Core"));
        assert!(error.to_string().contains("separate assignment"));

        let mut escape = serde_json::json!({"path":"../outside.txt"});
        assert!(apply_hive_child_scope("write", &mut escape, &scope).is_err());
        let mut alias = serde_json::json!({"path":"../outside.txt "});
        assert!(apply_hive_child_scope("write", &mut alias, &scope).is_err());
        let mut command = serde_json::json!({"command":"ls"});
        assert!(apply_hive_child_scope("bash", &mut command, &scope).is_err());

        // The global sandbox may recover a unique suffix elsewhere. The
        // scoped gate must reject the miss before that fallback can run.
        std::fs::create_dir_all(workspace.path().join("other/crates/Core")).unwrap();
        std::fs::write(
            workspace.path().join("other/crates/Core/missing.rs"),
            "outside",
        )
        .unwrap();
        let mut missing = serde_json::json!({"path":"missing.rs"});
        assert!(matches!(
            apply_hive_child_scope("read", &mut missing, &scope),
            Err(ToolError::NotFound { .. })
        ));
    }

    #[tokio::test]
    async fn exact_file_scope_allows_dependency_reads_but_blocks_other_writes() {
        let workspace = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(workspace.path().join("docs")).unwrap();
        std::fs::write(workspace.path().join("docs/gdd.md"), "game design").unwrap();
        std::fs::write(workspace.path().join("docs/other.md"), "outside scope").unwrap();
        let scope = HiveChildScope::new(workspace.path(), "docs/gdd.md").unwrap();
        let context = ToolContext {
            workspace_root: workspace.path().to_path_buf(),
            task_id: uuid::Uuid::new_v4(),
            session_id: None,
            progress_tx: None,
            eva_workspace_root: None,
            self_development_profile: None,
            agent_depth: 1,
            self_development_test_gate: Default::default(),
        };
        let registry = evohime_tool_runtime::ToolRegistry::bootstrap();
        for path in ["docs/gdd.md", "workspace/docs/gdd.md", "gdd.md"] {
            let mut input = serde_json::json!({"path":path});
            apply_hive_child_scope("read", &mut input, &scope).unwrap();
            assert_eq!(input["path"], "docs/gdd.md");
            registry.preflight(&context, "read", &input).await.unwrap();
        }
        let mut input = serde_json::json!({"path":"gdd.md"});
        apply_hive_child_scope("read", &mut input, &scope).unwrap();
        let result = registry.execute(&context, "read", input).await.unwrap();
        assert_eq!(result.output, "1: game design");
        registry
            .permissions()
            .set_mode(
                evohime_permissions::Permission::FilesystemWrite,
                evohime_permissions::PermissionMode::Allow,
            )
            .await;
        let mut edit = serde_json::json!({
            "path": "docs/gdd.md",
            "old_text": "game",
            "new_text": "new game",
            "expected_hash": result.structured["content_hash"]
        });
        apply_hive_child_scope("edit", &mut edit, &scope).unwrap();
        assert_eq!(edit["path"], "docs/gdd.md");
        registry.execute(&context, "edit", edit).await.unwrap();
        assert_eq!(
            std::fs::read_to_string(workspace.path().join("docs/gdd.md")).unwrap(),
            "new game design"
        );
        assert_eq!(
            std::fs::read_to_string(workspace.path().join("docs/other.md")).unwrap(),
            "outside scope"
        );
        for tool in ["list_dir", "glob", "grep"] {
            let mut input = serde_json::json!({"path":"."});
            apply_hive_child_scope(tool, &mut input, &scope).unwrap();
            assert_eq!(input["path"], ".");
        }
        let mut outside = serde_json::json!({"path":"docs/other.md"});
        apply_hive_child_scope("read", &mut outside, &scope).unwrap();
        assert_eq!(outside["path"], "docs/other.md");
        let dependency = registry
            .execute(&context, "read", outside.clone())
            .await
            .unwrap();
        assert_eq!(dependency.output, "1: outside scope");
        for path in ["../outside.md", "uploads/other.md", "C:/outside.md"] {
            let mut input = serde_json::json!({"path":path});
            assert!(apply_hive_child_scope("read", &mut input, &scope).is_err());
        }
        for tool in ["write", "edit", "file_delete"] {
            let error = apply_hive_child_scope(tool, &mut outside.clone(), &scope).unwrap_err();
            let message = error.to_string();
            assert!(message.contains("docs/gdd.md"));
            assert!(message.contains("separate assignment"));
        }
        let mut batch = serde_json::json!({"files":[{"path":"gdd.md"},{"path":"docs/other.md"}]});
        apply_hive_child_scope("read_many", &mut batch, &scope).unwrap();
        assert_eq!(batch["files"][0]["path"], "docs/gdd.md");
        assert_eq!(batch["files"][1]["path"], "docs/other.md");
        let new_file = HiveChildScope::new(workspace.path(), "docs/new.md").unwrap();
        let mut write = serde_json::json!({"path":"new.md","content":"new"});
        apply_hive_child_scope("write", &mut write, &new_file).unwrap();
        assert_eq!(write["path"], "docs/new.md");
        let mut nested = serde_json::json!({"path":"docs/new.md/child"});
        assert!(apply_hive_child_scope("write", &mut nested, &new_file).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn scoped_paths_reject_links_to_other_agent_directories() {
        let workspace = tempfile::tempdir().unwrap();
        let root = workspace.path();
        std::fs::create_dir_all(root.join("docs")).unwrap();
        std::fs::create_dir_all(root.join("other")).unwrap();
        std::fs::write(root.join("other/file.md"), "outside").unwrap();
        std::os::unix::fs::symlink(root.join("other"), root.join("docs/alias")).unwrap();
        let scope = HiveChildScope::new(root, "docs").unwrap();
        let mut input = serde_json::json!({"path":"alias/file.md"});
        assert!(apply_hive_child_scope("read", &mut input, &scope).is_err());
        assert!(HiveChildScope::new(root, "docs/alias").is_err());
    }

    #[test]
    fn single_call_survey_splits_only_with_capacity_and_preserves_constraints() {
        let header = evohime_hive_contract::pulse_boundary::SURVEY_PROMPT_HEADER;
        assert!(survey_pair_enabled("eva-pulse-1", header, 2));
        assert!(!survey_pair_enabled("eva-pulse-1", header, 1));
        assert!(!survey_pair_enabled("chat", header, 4));
        assert!(!survey_pair_enabled("eva-pulse-1", "other", 4));
        assert!(is_pulse_survey("eva-pulse-1", header));
        assert!(!is_pulse_survey("chat", header));
        assert!(!is_pulse_survey("eva-pulse-1", "other"));
        for tool in ["goal_create", "goal_verify", "hive_register_role"] {
            assert!(queen_excluded_direct_tool(tool, true));
            assert!(!queen_excluded_direct_tool(tool, false));
        }
        assert!(!queen_excluded_direct_tool("hive_delegate_agent", true));
        assert!(queen_excluded_direct_tool("read", true));
        let input = serde_json::json!({"role":"researcher","prompt":"delta only","max_steps":5});
        let [first, second] = split_survey(&input).unwrap();
        assert_ne!(first["agent_name"], second["agent_name"]);
        assert_ne!(first["prompt"], second["prompt"]);
        for worker in [first, second] {
            assert_eq!(worker["max_steps"], 5);
            assert!(worker["prompt"].as_str().unwrap().contains("delta only"));
            assert!(parallel_batch_allowed(&[worker]));
        }
        assert!(split_survey(&serde_json::json!({"role":"architect","prompt":"map"})).is_none());
    }

    #[test]
    fn hive_checks_require_success_on_a_stable_revision() {
        let mut state = HiveEvidence::default();
        let rev = || Some("snapshot".to_owned());
        state.record_check(rev(), rev(), Some(true), None);
        assert!(state.verified && !state.diff_checked);
        state.record_check(rev(), rev(), None, Some(true));
        assert!(state.verified && state.diff_checked);
        state.record_check(rev(), rev(), Some(false), None);
        assert!(!state.verified && state.diff_checked);
        state.record_check(rev(), Some("changed".into()), Some(true), None);
        assert!(!state.verified && !state.diff_checked);
        state.record_check(None, None, Some(true), Some(true));
        assert!(!state.verified && !state.diff_checked);
        state.observe("git_commit");
        assert_eq!(state.observations, 0);
        for tool in ["list_dir", "grep", "read"] {
            state.observe(tool);
        }
        assert!(state.overview && state.content && state.search);
        assert_eq!(state.observations, 3);
    }

    #[test]
    fn hive_checks_expire_on_change_or_missing_revision() {
        let mut evidence = HiveEvidence::default();
        evidence.reconcile(Some("a".into()));
        evidence.verified = true;
        evidence.diff_checked = true;
        evidence.reconcile(Some("a".into()));
        assert!(evidence.verified && evidence.diff_checked);
        evidence.reconcile(Some("b".into()));
        assert!(!evidence.verified && !evidence.diff_checked);
        evidence.verified = true;
        evidence.reconcile(None);
        assert!(!evidence.verified);
    }

    #[test]
    fn git_head_detects_actual_child_commit_changes() {
        let repo = tempfile::tempdir().expect("temporary repo");
        let run_git = |args: &[&str]| {
            let output = std::process::Command::new("git")
                .arg("-C")
                .arg(repo.path())
                .args(args)
                .output()
                .expect("run git");
            assert!(output.status.success(), "git command failed: {args:?}");
        };
        run_git(&["init", "-q"]);
        run_git(&["config", "user.name", "Hive Test"]);
        run_git(&["config", "user.email", "hive-test@example.invalid"]);
        std::fs::write(repo.path().join("README.md"), "first\n").expect("write test file");
        run_git(&["add", "README.md"]);
        run_git(&["commit", "-m", "initial"]);
        let initial = git_head(repo.path()).expect("initial head");

        std::fs::write(repo.path().join("README.md"), "second\n").expect("update test file");
        run_git(&["commit", "-am", "second"]);

        assert_ne!(git_head(repo.path()).as_deref(), Some(initial.as_str()));
    }

    #[test]
    fn architect_child_gets_enough_steps_to_synthesize_a_map() {
        assert_eq!(effective_hive_child_max_steps("architect", Some(2)), 8);
        assert_eq!(effective_hive_child_max_steps("architect", Some(12)), 12);
        assert_eq!(effective_hive_child_max_steps("researcher", Some(2)), 2);
        assert_eq!(effective_hive_child_max_steps("architect", None), 16);
        assert_eq!(effective_hive_child_max_steps("implementer", Some(1)), 8);
        assert_eq!(effective_hive_child_max_steps("implementer", Some(4)), 8);
        assert_eq!(effective_hive_child_max_steps("implementer", None), 16);
        assert_eq!(effective_hive_child_max_steps("implementer", Some(12)), 12);
        assert_eq!(effective_hive_child_max_steps("reviewer", Some(4)), 4);
        assert_eq!(effective_scoped_implementer_steps(Some(4)), 8);
        assert_eq!(effective_scoped_implementer_steps(None), 8);
        assert_eq!(effective_scoped_implementer_steps(Some(12)), 12);
        assert_eq!(effective_scoped_implementer_steps(Some(32)), 12);
    }

    #[test]
    fn registered_role_agent_passes_registry_validation() {
        let parsed = evohime_tool_runtime::agent::HiveRegisterRoleInput {
            role: "boundary-guard".to_owned(),
            display_name: "Хранитель границ модулей".to_owned(),
            department: "module-integrity".to_owned(),
            objective: "Проверять изоляцию крейтов".to_owned(),
            capabilities: vec!["workspace.read".to_owned()],
            strategy: "Read-only аудит".to_owned(),
        };
        let allowed = sanitize_custom_role_tools(&parsed.capabilities);
        let mut agent = build_registered_role_agent(
            "hive-role-boundary-guard",
            "boundary-guard",
            1,
            &parsed,
            std::path::Path::new("C:\\github\\EvoHime"),
            &allowed,
            1_000,
            1_000,
        )
        .expect("agent record builds");
        agent.content_hash = persistent_agent_registry::canonical_hash(&agent).expect("hash");

        assert_eq!(agent.role_profile_ref.content_hash.len(), 64);
        assert!(persistent_agent_registry::validate_agent(&agent).is_ok());
    }

    #[test]
    fn worker_history_is_bounded_and_excludes_peers_and_unfinished_turns() {
        let mut history = Vec::new();
        for name in ["A", "A", "B", "A"] {
            history.push(ChatMessage::text(
                ChatRole::User,
                format!("[Hive Agent: {name}]\nrequest"),
            ));
            history.push(ChatMessage::text(ChatRole::Assistant, name.repeat(5000)));
        }
        history.push(ChatMessage::text(
            ChatRole::User,
            "[Hive Agent: A]\npending",
        ));
        let selected = worker_history(&history, "A");
        assert_eq!(selected.len(), 4);
        assert!(selected[1].content.starts_with('A'));
        assert!(selected[3].content.len() < 4000);
        assert!(worker_history(&history, "C").is_empty());
    }

    #[test]
    fn unavailable_worker_history_does_not_start_a_fresh_session() {
        let result = required_worker_history(Err("journal unavailable"), "A", "session");
        assert!(
            matches!(result, Err(ToolError::Execution(message)) if message.contains("hive_child_history_unavailable"))
        );
        assert!(
            required_worker_history(Ok::<_, &str>(Vec::new()), "A", "session")
                .is_ok_and(|history| history.is_empty())
        );
    }

    #[test]
    fn hive_agent_session_is_stable_per_project_and_role() {
        let first = hive_agent_session_id("project-a", "researcher", None);
        assert_eq!(
            first,
            hive_agent_session_id("project-a", "researcher", None)
        );
        assert_ne!(first, hive_agent_session_id("project-a", "architect", None));
        assert_ne!(
            first,
            hive_agent_session_id("project-b", "researcher", None)
        );
        assert_ne!(
            hive_agent_session_id("project-a", "implementer", Some("src/one")),
            hive_agent_session_id("project-a", "implementer", Some("src/two"))
        );
        assert!(first.starts_with("hive-agent-"));
        assert!(first.len() <= 128);
    }

    #[test]
    fn hive_agent_project_key_normalizes_paths_and_prefers_project_id() {
        let windows = std::path::Path::new("C:\\GitHub\\TrayCharge");
        let posix = std::path::Path::new("C:/github/TrayCharge");
        assert_eq!(
            hive_agent_project_key(None, Some(windows), posix),
            hive_agent_project_key(None, Some(posix), windows)
        );
        assert_eq!(
            hive_agent_project_key(Some("Project-ID"), Some(windows), posix),
            "project-id"
        );
    }

    #[test]
    fn default_hive_agent_name_is_stable_for_the_session() {
        let agent_name = "Исследователь зависимостей";
        assert_eq!(
            resolve_agent_display_name(Some(agent_name), "researcher"),
            resolve_agent_display_name(Some(agent_name), "researcher")
        );
        assert_ne!(
            resolve_agent_display_name(Some(agent_name), "researcher"),
            resolve_agent_display_name(Some("Исследователь отчётов"), "researcher")
        );
    }
}

#[cfg(test)]
mod specialist_drain_tests {
    use super::*;

    #[tokio::test]
    async fn noncooperative_drain_is_unknown_and_completed_drain_is_known() {
        let grace = std::time::Duration::from_millis(1);
        assert!(bounded_specialist_drain(std::future::ready(()), grace).await);
        assert!(!bounded_specialist_drain(std::future::pending::<()>(), grace).await);
    }
}
