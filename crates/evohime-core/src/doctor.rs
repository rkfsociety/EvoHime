// Bounded Core Doctor contract.
//
// The contract deliberately does not perform I/O. Core adapters can collect
// safe probe facts and turn them into a bounded, actionable report without
// exposing provider credentials, tokens, or raw error payloads.

use serde::{Deserialize, Serialize};

/// Maximum checks accepted in one doctor report.
pub const MAX_CHECKS: usize = 16;
/// Maximum characters for a check id, summary, or action.
pub const MAX_TEXT_CHARS: usize = 256;
/// Maximum characters for the optional bounded check details field.
pub const MAX_DETAILS_CHARS: usize = 1_024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
/// Severity of one doctor check outcome.
pub enum CheckStatus {
    /// The probe is healthy; no action is needed.
    Ok,
    /// The probe works, but with a limitation worth attention.
    Warn,
    /// The probe failed and likely needs user action.
    Fail,
    /// The probe could not run or is intentionally unavailable.
    Blocked,
}

/// One bounded, actionable diagnostic entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DoctorCheck {
    /// Stable check id (`storage`, `pipe`, `provider`, ...).
    pub id: String,
    /// Severity of this check outcome.
    pub status: CheckStatus,
    /// Short user-facing description of the observed state.
    pub summary: String,
    /// Short user-facing remediation hint.
    pub action: String,
    /// Optional bounded and already-redacted diagnostic detail.
    pub details: Option<String>,
}

/// Bounded doctor report assembled from probe facts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DoctorReport {
    /// Version of the report contract emitted by this build.
    pub contract_version: u16,
    /// Always `true`: every field is bounded and redacted before assembly.
    pub bounded: bool,
    /// Ordered checks, at most [`MAX_CHECKS`] entries.
    pub checks: Vec<DoctorCheck>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
/// Bounded contract violations rejected while assembling a report.
pub enum DoctorError {
    /// More checks were supplied than the report allows.
    TooManyChecks,
    /// A text field exceeded its documented character bound.
    TextTooLong(&'static str),
    /// A probe value violated its documented invariant.
    InvalidProbe(&'static str),
}

/// User-configurable verbosity. Both levels apply the same redaction; the
/// only difference is whether the bounded, already-redacted `details` field
/// is included. `Detailed` never exposes anything `Summary` would not have
/// been allowed to expose too.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum DetailLevel {
    /// Include only id, status, summary, and action per check.
    #[default]
    Summary,
    /// Also include the bounded, already-redacted `details` field.
    Detailed,
}

/// Raw probe facts collected by a Core adapter before report assembly.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DoctorSnapshot {
    /// SQLite data-directory facts.
    pub storage: StorageProbe,
    /// Named-pipe and protocol negotiation facts.
    pub pipe: PipeProbe,
    /// Provider metadata facts (never a credential).
    pub provider: ProviderProbe,
    /// Supervisor recovery facts.
    pub recovery: RecoveryProbe,
    /// Workspace permission facts.
    pub permissions: PermissionsProbe,
    /// Tool registry facts.
    pub tools: ToolsProbe,
    /// Scheduler heartbeat facts.
    pub scheduler: SchedulerProbe,
    /// Static source and index invariants.
    pub codebase: CodebaseProbe,
}

/// SQLite data-directory health facts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StorageProbe {
    /// Redacted label of the data directory.
    pub path_label: String,
    /// Whether the data directory exists.
    pub exists: bool,
    /// Whether the data directory accepts writes.
    pub writable: bool,
    /// Schema version reported by SQLite, if it could be read.
    pub schema_version: Option<u32>,
    /// Schema version this Core build expects.
    pub expected_schema_version: u32,
}

/// Named-pipe reachability and protocol negotiation facts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PipeProbe {
    /// Redacted label of the pipe endpoint.
    pub pipe_label: String,
    /// Whether the pipe accepted a connection.
    pub reachable: bool,
    /// Protocol major reported during negotiation.
    pub protocol_major: Option<u32>,
    /// Protocol major this Core build expects.
    pub expected_protocol_major: u32,
}

/// Provider facts are intentionally metadata-only. A key value or token is
/// not accepted by this contract at all.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderProbe {
    /// Selected provider id.
    pub provider_id: String,
    /// Selected model id.
    pub model_id: String,
    /// Whether a credential is stored for the provider.
    pub configured: bool,
    /// Whether a key value exists (the value itself is never carried).
    pub key_present: bool,
    /// Whether the model catalogue entry is complete.
    pub metadata_valid: bool,
}

/// Supervisor recovery state facts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecoveryProbe {
    /// Supervisor recovery state label.
    pub state: String,
    /// Number of runs with unknown external effects.
    pub unknown_effects: u32,
    /// Whether the run lease has expired.
    pub lease_expired: bool,
    /// Number of blocked runs, separate from resumable runs.
    pub blocked_runs: u32,
    /// Number of runs that can be resumed.
    pub resumable_runs: u32,
}

/// Workspace permission and protected-path facts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PermissionsProbe {
    /// Whether the workspace can be read.
    pub workspace_readable: bool,
    /// Whether the workspace can be written.
    pub workspace_writable: bool,
    /// Whether protected paths still match their snapshot.
    pub protected_paths_intact: bool,
    /// Whether dangerous operations require explicit approval.
    pub approval_required: bool,
}

/// Tool registry health. The probe separates registered ids from tools that
/// can actually run, tools with a documented limitation, retired ids kept for
/// legacy refusal, missing external programs, and manifest inconsistencies.
/// No arguments, secrets, or raw error payloads are carried here.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ToolsProbe {
    /// Number of tools registered in this Core process, including retired ids.
    pub registered_tools: u32,
    /// Number of tools the bundled catalogue expects.
    pub expected_tools: u32,
    /// Number of active (non-retired) registered ids.
    pub active_tools: u32,
    /// Active tools available in the current environment.
    pub available_tools: u32,
    /// Active tools that work with a documented limitation.
    pub degraded_tools: u32,
    /// Canonical identifiers of active tools with limited availability.
    pub degraded_tool_names: Vec<String>,
    /// Names of active tools that cannot run in the current environment.
    pub unavailable_tools: Vec<String>,
    /// Number of retired ids kept only for legacy refusal.
    pub retired_tools: u32,
    /// Required external programs that were not found, deduplicated.
    pub missing_dependencies: Vec<String>,
    /// Bounded manifest consistency issues (`tool: reason`).
    pub manifest_issues: Vec<String>,
}

/// Scheduler liveness, derived from the Core heartbeat file the supervisor
/// watches. `heartbeat_age_ms` is `None` when the heartbeat file has never
/// been observed (e.g. Core just started or supervisor is not attached).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SchedulerProbe {
    /// Redacted label of the watched heartbeat file.
    pub heartbeat_label: String,
    /// Age of the last heartbeat, if one was ever observed.
    pub heartbeat_age_ms: Option<u64>,
    /// Age above which the heartbeat counts as stale.
    pub stale_threshold_ms: u64,
}

/// Статические DX-инварианты исходников и SQLite. Сбор этих фактов выполняет
/// Core adapter, а Doctor только валидирует и формирует bounded report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodebaseProbe {
    /// Whether the static checks could be collected at all.
    pub available: bool,
    /// Largest tracked Rust source file, in lines.
    pub largest_source_file_lines: u32,
    /// Allowed maximum for one Rust source file, in lines.
    pub max_source_file_lines: u32,
    /// Number of `include!` sites in tracked sources.
    pub include_count: u32,
    /// Allowed number of `include!` sites.
    pub allowed_include_count: u32,
    /// Required SQLite indexes that are absent.
    pub missing_indexes: Vec<String>,
}

impl Default for CodebaseProbe {
    fn default() -> Self {
        Self {
            available: false,
            largest_source_file_lines: 0,
            max_source_file_lines: 2_000,
            include_count: 0,
            allowed_include_count: 3,
            missing_indexes: Vec::new(),
        }
    }
}

impl DoctorReport {
    /// Builds a detailed report from collected probe facts.
    pub fn from_snapshot(snapshot: &DoctorSnapshot) -> Result<Self, DoctorError> {
        Self::from_snapshot_with_detail(snapshot, DetailLevel::Detailed)
    }

    /// Builds a report at the given verbosity. `Summary` strips the bounded
    /// `details` field from every check (the field is already redacted, so
    /// this only controls *how much non-secret detail* is shown, never
    /// whether redaction applies).
    pub fn from_snapshot_with_detail(
        snapshot: &DoctorSnapshot,
        detail_level: DetailLevel,
    ) -> Result<Self, DoctorError> {
        validate_snapshot(snapshot)?;
        let mut checks = vec![
            storage_check(&snapshot.storage),
            pipe_check(&snapshot.pipe),
            provider_check(&snapshot.provider),
            recovery_check(&snapshot.recovery),
            permissions_check(&snapshot.permissions),
            tools_check(&snapshot.tools),
            scheduler_check(&snapshot.scheduler),
            codebase_check(&snapshot.codebase),
        ];
        if detail_level == DetailLevel::Summary {
            for check in &mut checks {
                check.details = None;
            }
        }
        Self::new(checks)
    }

    /// Validates and bounds the supplied checks into a report.
    pub fn new(checks: Vec<DoctorCheck>) -> Result<Self, DoctorError> {
        if checks.len() > MAX_CHECKS {
            return Err(DoctorError::TooManyChecks);
        }
        for check in &checks {
            validate_text("check.id", &check.id, MAX_TEXT_CHARS)?;
            validate_text("check.summary", &check.summary, MAX_TEXT_CHARS)?;
            validate_text("check.action", &check.action, MAX_TEXT_CHARS)?;
            if let Some(details) = &check.details {
                validate_text("check.details", details, MAX_DETAILS_CHARS)?;
            }
        }
        Ok(Self {
            contract_version: 1,
            bounded: true,
            checks,
        })
    }

    /// Reports whether any check needs user attention.
    pub fn is_actionable(&self) -> bool {
        self.checks
            .iter()
            .any(|check| !matches!(check.status, CheckStatus::Ok))
    }

    /// Serializes the report to bounded JSON.
    pub fn to_bounded_json(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string(self)
    }
}

fn storage_check(probe: &StorageProbe) -> DoctorCheck {
    if !probe.exists {
        return check(
            "storage",
            CheckStatus::Fail,
            "Хранилище не найдено",
            "Проверь путь данных и запусти Core повторно",
            Some(&probe.path_label),
        );
    }
    if !probe.writable {
        return check(
            "storage",
            CheckStatus::Blocked,
            "Хранилище доступно только для чтения",
            "Проверь права каталога данных",
            Some(&probe.path_label),
        );
    }
    if probe.schema_version != Some(probe.expected_schema_version) {
        return check(
            "storage",
            CheckStatus::Fail,
            "Версия схемы SQLite не совпадает",
            "Выполни штатную миграцию Core и повтори проверку",
            Some(&format!(
                "schema={:?}, expected={}",
                probe.schema_version, probe.expected_schema_version
            )),
        );
    }
    check(
        "storage",
        CheckStatus::Ok,
        "Хранилище и схема доступны",
        "Действий не требуется",
        None,
    )
}

fn pipe_check(probe: &PipeProbe) -> DoctorCheck {
    if !probe.reachable {
        return check(
            "pipe",
            CheckStatus::Fail,
            "Core pipe недоступен",
            "Перезапусти supervisor и проверь журнал Core",
            Some(&probe.pipe_label),
        );
    }
    if probe.protocol_major != Some(probe.expected_protocol_major) {
        return check(
            "pipe",
            CheckStatus::Blocked,
            "Версия IPC несовместима",
            "Обнови UI и Core до одной major-версии",
            Some(&format!(
                "protocol={:?}, expected={}",
                probe.protocol_major, probe.expected_protocol_major
            )),
        );
    }
    check(
        "pipe",
        CheckStatus::Ok,
        "Core pipe доступен",
        "Действий не требуется",
        None,
    )
}

fn provider_check(probe: &ProviderProbe) -> DoctorCheck {
    if !probe.configured || !probe.key_present {
        return check(
            "provider",
            CheckStatus::Blocked,
            "Провайдер не настроен",
            "Сохрани ключ провайдера в штатных настройках",
            None,
        );
    }
    if !probe.metadata_valid {
        return check(
            "provider",
            CheckStatus::Warn,
            "Метаданные модели неполные",
            "Обнови каталог моделей и повтори проверку",
            None,
        );
    }
    check(
        "provider",
        CheckStatus::Ok,
        "Метаданные провайдера доступны (сеть не проверялась)",
        "Действий не требуется",
        None,
    )
}

fn recovery_check(probe: &RecoveryProbe) -> DoctorCheck {
    if probe.unknown_effects > 0 || probe.lease_expired || probe.blocked_runs > 0 {
        return check(
            "recovery",
            CheckStatus::Blocked,
            "Восстановление требует решения",
            "Открой историю запуска и подтверди resume или rollback",
            Some(&format!(
                "state={}, unknown_effects={}, lease_expired={}, blocked_runs={}, resumable_runs={}",
                probe.state, probe.unknown_effects, probe.lease_expired, probe.blocked_runs, probe.resumable_runs
            )),
        );
    }
    if probe.resumable_runs > 0 {
        return check(
            "recovery",
            CheckStatus::Warn,
            "Есть возобновляемые запуски",
            "Проверь историю и продолжи нужный запуск",
            Some(&format!(
                "state={}, resumable={}",
                probe.state, probe.resumable_runs
            )),
        );
    }
    check(
        "recovery",
        CheckStatus::Ok,
        "Состояние восстановления чистое",
        "Действий не требуется",
        Some(&format!("state={}", probe.state)),
    )
}

fn permissions_check(probe: &PermissionsProbe) -> DoctorCheck {
    if !probe.workspace_readable || !probe.workspace_writable {
        return check(
            "permissions",
            CheckStatus::Fail,
            "Workspace недоступен для записи",
            "Проверь права текущего пользователя и путь workspace",
            None,
        );
    }
    if !probe.protected_paths_intact {
        return check(
            "permissions",
            CheckStatus::Blocked,
            "Защищённые пути требуют проверки",
            "Останови Build и восстанови защищённые файлы из snapshot",
            None,
        );
    }
    if probe.approval_required {
        return check(
            "permissions",
            CheckStatus::Warn,
            "Для опасных операций требуется approval",
            "Подтверждай mutation-операции только после просмотра diff",
            None,
        );
    }
    check(
        "permissions",
        CheckStatus::Ok,
        "Права workspace соответствуют политике",
        "Действий не требуется",
        None,
    )
}

fn tools_check(probe: &ToolsProbe) -> DoctorCheck {
    if probe.registered_tools == 0 {
        return check(
            "tools",
            CheckStatus::Fail,
            "Реестр инструментов пуст",
            "Перезапусти Core: bootstrap реестра инструментов не выполнился",
            None,
        );
    }
    if !probe.manifest_issues.is_empty() {
        return check(
            "tools",
            CheckStatus::Warn,
            "Манифесты инструментов требуют проверки",
            "Проверь несовместимые декларации в журнале Core",
            Some(&join_bounded(&probe.manifest_issues, 8)),
        );
    }
    if probe.active_tools > 0 && probe.available_tools == 0 {
        return check(
            "tools",
            CheckStatus::Fail,
            "Ни один активный инструмент недоступен",
            "Проверь платформу, PATH и настройки Core",
            Some(&format!(
                "active={}, degraded={}, unavailable={}, retired={}",
                probe.active_tools,
                probe.degraded_tools,
                probe.unavailable_tools.len(),
                probe.retired_tools
            )),
        );
    }
    if !probe.unavailable_tools.is_empty() {
        return check(
            "tools",
            CheckStatus::Warn,
            "Часть инструментов недоступна в текущем окружении",
            "Проверь зависимости и настройки платформенных backend'ов",
            Some(&format!(
                "unavailable={}, missing_programs={}",
                join_bounded(&probe.unavailable_tools, 8),
                join_bounded(&probe.missing_dependencies, 8)
            )),
        );
    }
    if probe.degraded_tools > 0 {
        return check(
            "tools",
            CheckStatus::Warn,
            "Часть инструментов работает с ограничениями",
            "Проверь причину недоступности опциональных возможностей",
            Some(&format!(
                "degraded={}, missing_programs={}",
                probe.degraded_tools,
                join_bounded(&probe.missing_dependencies, 8)
            )),
        );
    }
    if probe.registered_tools < probe.expected_tools {
        return check(
            "tools",
            CheckStatus::Warn,
            "Зарегистрировано меньше инструментов, чем ожидалось",
            "Проверь версию Core и журнал регистрации инструментов",
            Some(&format!(
                "registered={}, expected={}, available={}, retired={}",
                probe.registered_tools,
                probe.expected_tools,
                probe.available_tools,
                probe.retired_tools
            )),
        );
    }
    check(
        "tools",
        CheckStatus::Ok,
        "Все активные инструменты доступны",
        "Действий не требуется",
        Some(&format!(
            "registered={}, active={}, available={}, retired={}",
            probe.registered_tools, probe.active_tools, probe.available_tools, probe.retired_tools
        )),
    )
}

fn join_bounded(values: &[String], limit: usize) -> String {
    let mut rendered = values
        .iter()
        .take(limit)
        .cloned()
        .collect::<Vec<_>>()
        .join(", ");
    if values.len() > limit {
        rendered.push_str(", …");
    }
    if rendered.is_empty() {
        rendered.push('—');
    }
    rendered
}

fn scheduler_check(probe: &SchedulerProbe) -> DoctorCheck {
    match probe.heartbeat_age_ms {
        None => check(
            "scheduler",
            CheckStatus::Warn,
            "Heartbeat планировщика ещё не зафиксирован",
            "Дай Core время на первый heartbeat или проверь supervisor",
            Some(&probe.heartbeat_label),
        ),
        Some(age_ms) if age_ms > probe.stale_threshold_ms => check(
            "scheduler",
            CheckStatus::Blocked,
            "Планировщик не отвечает (устаревший heartbeat)",
            "Перезапусти supervisor и проверь журнал Core",
            Some(&format!(
                "age_ms={}, threshold_ms={}",
                age_ms, probe.stale_threshold_ms
            )),
        ),
        Some(age_ms) => check(
            "scheduler",
            CheckStatus::Ok,
            "Планировщик активен",
            "Действий не требуется",
            Some(&format!("age_ms={age_ms}")),
        ),
    }
}

fn codebase_check(probe: &CodebaseProbe) -> DoctorCheck {
    if !probe.available {
        return check(
            "codebase",
            CheckStatus::Warn,
            "DX-проверки исходников и индексов не собраны",
            "Запусти Doctor из checkout с доступным workspace",
            None,
        );
    }
    if probe.largest_source_file_lines > probe.max_source_file_lines {
        return check(
            "codebase",
            CheckStatus::Fail,
            "Исходный файл превышает лимит размера",
            "Раздели файл по логическим границам модуля",
            Some(&format!(
                "largest_lines={}, limit={}",
                probe.largest_source_file_lines, probe.max_source_file_lines
            )),
        );
    }
    if probe.include_count > probe.allowed_include_count {
        return check(
            "codebase",
            CheckStatus::Warn,
            "В исходниках осталось слишком много include!",
            "Замени крупные include! на обычные модули",
            Some(&format!(
                "include_count={}, allowed={}",
                probe.include_count, probe.allowed_include_count
            )),
        );
    }
    if !probe.missing_indexes.is_empty() {
        return check(
            "codebase",
            CheckStatus::Fail,
            "В SQLite отсутствуют обязательные индексы",
            "Переустанови схему штатной миграцией",
            Some(&probe.missing_indexes.join(", ")),
        );
    }
    check(
        "codebase",
        CheckStatus::Ok,
        "Размеры исходников, include! и индексы соответствуют политике",
        "Действий не требуется",
        Some(&format!(
            "largest_lines={}, includes={}",
            probe.largest_source_file_lines, probe.include_count
        )),
    )
}

fn check(
    id: &str,
    status: CheckStatus,
    summary: &str,
    action: &str,
    details: Option<&str>,
) -> DoctorCheck {
    DoctorCheck {
        id: id.to_owned(),
        status,
        summary: bounded_text(summary, MAX_TEXT_CHARS),
        action: bounded_text(action, MAX_TEXT_CHARS),
        details: details.map(|value| bounded_text(value, MAX_DETAILS_CHARS)),
    }
}

fn validate_snapshot(snapshot: &DoctorSnapshot) -> Result<(), DoctorError> {
    validate_text(
        "storage.path_label",
        &snapshot.storage.path_label,
        MAX_TEXT_CHARS,
    )?;
    validate_text("pipe.pipe_label", &snapshot.pipe.pipe_label, MAX_TEXT_CHARS)?;
    validate_text(
        "provider.provider_id",
        &snapshot.provider.provider_id,
        MAX_TEXT_CHARS,
    )?;
    validate_text(
        "provider.model_id",
        &snapshot.provider.model_id,
        MAX_TEXT_CHARS,
    )?;
    validate_text("recovery.state", &snapshot.recovery.state, MAX_TEXT_CHARS)?;
    if snapshot.storage.expected_schema_version == 0 {
        return Err(DoctorError::InvalidProbe("expected schema version"));
    }
    if snapshot.pipe.expected_protocol_major == 0 {
        return Err(DoctorError::InvalidProbe("expected protocol major"));
    }
    validate_text(
        "scheduler.heartbeat_label",
        &snapshot.scheduler.heartbeat_label,
        MAX_TEXT_CHARS,
    )?;
    if snapshot.scheduler.stale_threshold_ms == 0 {
        return Err(DoctorError::InvalidProbe("scheduler stale threshold"));
    }
    for name in &snapshot.tools.degraded_tool_names {
        validate_text("tools.degraded_tool_names[]", name, MAX_TEXT_CHARS)?;
    }
    for name in &snapshot.tools.unavailable_tools {
        validate_text("tools.unavailable_tools[]", name, MAX_TEXT_CHARS)?;
    }
    for dependency in &snapshot.tools.missing_dependencies {
        validate_text("tools.missing_dependencies[]", dependency, MAX_TEXT_CHARS)?;
    }
    for issue in &snapshot.tools.manifest_issues {
        validate_text("tools.manifest_issues[]", issue, MAX_TEXT_CHARS)?;
    }
    if snapshot.tools.available_tools
        + snapshot.tools.degraded_tools
        + snapshot.tools.unavailable_tools.len() as u32
        != snapshot.tools.active_tools
    {
        return Err(DoctorError::InvalidProbe("tool availability counts"));
    }
    if snapshot.tools.active_tools + snapshot.tools.retired_tools != snapshot.tools.registered_tools
    {
        return Err(DoctorError::InvalidProbe("tool lifecycle counts"));
    }
    if snapshot.codebase.max_source_file_lines == 0 {
        return Err(DoctorError::InvalidProbe("max source file lines"));
    }
    if snapshot.codebase.include_count > MAX_CHECKS as u32 * 32 {
        return Err(DoctorError::InvalidProbe("include count"));
    }
    for name in &snapshot.codebase.missing_indexes {
        validate_text("codebase.missing_indexes[]", name, MAX_TEXT_CHARS)?;
    }
    Ok(())
}

fn validate_text(field: &'static str, value: &str, max: usize) -> Result<(), DoctorError> {
    if value.chars().count() > max {
        Err(DoctorError::TextTooLong(field))
    } else {
        Ok(())
    }
}

fn bounded_text(value: &str, max: usize) -> String {
    value.chars().take(max).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snapshot() -> DoctorSnapshot {
        DoctorSnapshot {
            storage: StorageProbe {
                path_label: "data-dir".into(),
                exists: true,
                writable: true,
                schema_version: Some(5),
                expected_schema_version: 5,
            },
            pipe: PipeProbe {
                pipe_label: "core-v1".into(),
                reachable: true,
                protocol_major: Some(1),
                expected_protocol_major: 1,
            },
            provider: ProviderProbe {
                provider_id: "local-provider".into(),
                model_id: "model-a".into(),
                configured: true,
                key_present: true,
                metadata_valid: true,
            },
            recovery: RecoveryProbe {
                state: "CLEAN".into(),
                unknown_effects: 0,
                lease_expired: false,
                blocked_runs: 0,
                resumable_runs: 0,
            },
            permissions: PermissionsProbe {
                workspace_readable: true,
                workspace_writable: true,
                protected_paths_intact: true,
                approval_required: false,
            },
            tools: ToolsProbe {
                registered_tools: 32,
                expected_tools: 32,
                active_tools: 32,
                available_tools: 32,
                degraded_tools: 0,
                degraded_tool_names: Vec::new(),
                unavailable_tools: Vec::new(),
                retired_tools: 0,
                missing_dependencies: Vec::new(),
                manifest_issues: Vec::new(),
            },
            scheduler: SchedulerProbe {
                heartbeat_label: "core-heartbeat".into(),
                heartbeat_age_ms: Some(1_000),
                stale_threshold_ms: 300_000,
            },
            codebase: CodebaseProbe {
                available: true,
                largest_source_file_lines: 1_900,
                max_source_file_lines: 2_000,
                include_count: 3,
                allowed_include_count: 3,
                missing_indexes: Vec::new(),
            },
        }
    }

    #[test]
    fn healthy_snapshot_is_serializable_and_bounded() {
        let report = DoctorReport::from_snapshot(&snapshot()).unwrap();
        assert_eq!(report.checks.len(), 8);
        assert!(!report.is_actionable());
        let json = report.to_bounded_json().unwrap();
        assert!(json.contains("\"bounded\":true"));
        assert!(!json.contains("secret"));
    }

    #[test]
    fn failures_are_actionable_without_secret_values() {
        let mut value = snapshot();
        value.provider.configured = false;
        value.provider.provider_id = "provider-with-secret-looking-id".into();
        value.recovery.unknown_effects = 1;
        let report = DoctorReport::from_snapshot(&value).unwrap();
        assert!(report.is_actionable());
        assert_eq!(report.checks[2].status, CheckStatus::Blocked);
        assert_eq!(report.checks[3].status, CheckStatus::Blocked);
        assert!(!report
            .to_bounded_json()
            .unwrap()
            .contains("provider-with-secret-looking-id"));
        assert!(report.checks.iter().all(|check| {
            check.details.as_deref().unwrap_or_default().chars().count() <= MAX_DETAILS_CHARS
        }));
    }

    #[test]
    fn report_rejects_unbounded_input_and_check_count() {
        let mut value = snapshot();
        value.storage.path_label = "x".repeat(MAX_TEXT_CHARS + 1);
        assert_eq!(
            DoctorReport::from_snapshot(&value),
            Err(DoctorError::TextTooLong("storage.path_label"))
        );
        let checks = (0..=MAX_CHECKS)
            .map(|_| DoctorCheck {
                id: "id".into(),
                status: CheckStatus::Ok,
                summary: "summary".into(),
                action: "action".into(),
                details: None,
            })
            .collect();
        assert_eq!(DoctorReport::new(checks), Err(DoctorError::TooManyChecks));
    }

    #[test]
    fn tools_probe_reports_unavailable_tools_without_hiding_names() {
        let mut value = snapshot();
        value.tools.unavailable_tools = vec!["bash".into()];
        value.tools.available_tools = 31;
        let report = DoctorReport::from_snapshot(&value).unwrap();
        let tools_check = report
            .checks
            .iter()
            .find(|check| check.id == "tools")
            .unwrap();
        assert_eq!(tools_check.status, CheckStatus::Warn);
        assert!(tools_check.details.as_deref().unwrap().contains("bash"));
    }

    #[test]
    fn tools_probe_warns_on_degraded_tools_and_missing_dependencies() {
        let mut value = snapshot();
        value.tools.available_tools = 30;
        value.tools.degraded_tools = 2;
        value.tools.missing_dependencies = vec!["zip".into()];
        let report = DoctorReport::from_snapshot(&value).unwrap();
        let tools_check = report
            .checks
            .iter()
            .find(|check| check.id == "tools")
            .unwrap();
        assert_eq!(tools_check.status, CheckStatus::Warn);
        assert!(tools_check.details.as_deref().unwrap().contains("zip"));
    }

    #[test]
    fn tools_probe_warns_on_manifest_issues() {
        let mut value = snapshot();
        value.tools.manifest_issues = vec!["read: read-only effect with write permission".into()];
        let report = DoctorReport::from_snapshot(&value).unwrap();
        let tools_check = report
            .checks
            .iter()
            .find(|check| check.id == "tools")
            .unwrap();
        assert_eq!(tools_check.status, CheckStatus::Warn);
        assert!(tools_check
            .details
            .as_deref()
            .unwrap()
            .contains("read-only effect"));
    }

    #[test]
    fn retired_tools_are_counted_without_turning_health_red() {
        let mut value = snapshot();
        value.tools.registered_tools = 38;
        value.tools.active_tools = 32;
        value.tools.retired_tools = 6;
        let report = DoctorReport::from_snapshot(&value).unwrap();
        let tools_check = report
            .checks
            .iter()
            .find(|check| check.id == "tools")
            .unwrap();
        assert_eq!(tools_check.status, CheckStatus::Ok);
        assert!(tools_check
            .details
            .as_deref()
            .unwrap()
            .contains("retired=6"));
    }

    #[test]
    fn tools_probe_fails_when_no_active_tool_can_run() {
        let mut value = snapshot();
        value.tools.available_tools = 0;
        value.tools.unavailable_tools = (0..32).map(|index| format!("tool-{index}")).collect();
        let report = DoctorReport::from_snapshot(&value).unwrap();
        let tools_check = report
            .checks
            .iter()
            .find(|check| check.id == "tools")
            .unwrap();
        assert_eq!(tools_check.status, CheckStatus::Fail);
    }

    #[test]
    fn tools_probe_fails_when_registry_is_empty() {
        let mut value = snapshot();
        value.tools.registered_tools = 0;
        value.tools.active_tools = 0;
        value.tools.available_tools = 0;
        value.tools.degraded_tools = 0;
        value.tools.retired_tools = 0;
        value.tools.unavailable_tools.clear();
        let report = DoctorReport::from_snapshot(&value).unwrap();
        let tools_check = report
            .checks
            .iter()
            .find(|check| check.id == "tools")
            .unwrap();
        assert_eq!(tools_check.status, CheckStatus::Fail);
    }

    #[test]
    fn scheduler_probe_blocks_on_stale_heartbeat() {
        let mut value = snapshot();
        value.scheduler.heartbeat_age_ms = Some(999_999);
        let report = DoctorReport::from_snapshot(&value).unwrap();
        let scheduler_check = report
            .checks
            .iter()
            .find(|check| check.id == "scheduler")
            .unwrap();
        assert_eq!(scheduler_check.status, CheckStatus::Blocked);
    }

    #[test]
    fn scheduler_probe_warns_when_heartbeat_never_observed() {
        let mut value = snapshot();
        value.scheduler.heartbeat_age_ms = None;
        let report = DoctorReport::from_snapshot(&value).unwrap();
        let scheduler_check = report
            .checks
            .iter()
            .find(|check| check.id == "scheduler")
            .unwrap();
        assert_eq!(scheduler_check.status, CheckStatus::Warn);
    }

    #[test]
    fn summary_detail_level_strips_details_but_keeps_status_and_action() {
        let mut value = snapshot();
        value.provider.provider_id = "provider-with-secret-looking-id".into();
        value.recovery.unknown_effects = 1;
        let report = DoctorReport::from_snapshot_with_detail(&value, DetailLevel::Summary).unwrap();
        assert!(report.checks.iter().all(|check| check.details.is_none()));
        assert!(report.checks.iter().all(|check| !check.summary.is_empty()));
        assert!(report.checks.iter().all(|check| !check.action.is_empty()));
        assert!(report.is_actionable());
    }

    #[test]
    fn detailed_level_never_leaks_more_than_summary_would_allow() {
        let mut value = snapshot();
        value.provider.provider_id = "provider-with-secret-looking-id".into();
        let detailed =
            DoctorReport::from_snapshot_with_detail(&value, DetailLevel::Detailed).unwrap();
        assert!(!detailed
            .to_bounded_json()
            .unwrap()
            .contains("provider-with-secret-looking-id"));
    }

    #[test]
    fn every_probe_has_a_specific_actionable_status() {
        let mut value = snapshot();
        value.storage.writable = false;
        value.pipe.reachable = false;
        value.permissions.workspace_writable = false;
        let report = DoctorReport::from_snapshot(&value).unwrap();
        for check in report.checks {
            assert!(!check.id.is_empty());
            assert!(!check.summary.is_empty());
            assert!(!check.action.is_empty());
        }
    }

    #[test]
    fn codebase_probe_reports_size_include_and_index_failures() {
        let mut value = snapshot();
        value.codebase.largest_source_file_lines = 2_001;
        let report = DoctorReport::from_snapshot(&value).unwrap();
        assert_eq!(report.checks.last().unwrap().status, CheckStatus::Fail);

        value.codebase.largest_source_file_lines = 1_000;
        value.codebase.include_count = 4;
        let report = DoctorReport::from_snapshot(&value).unwrap();
        assert_eq!(report.checks.last().unwrap().status, CheckStatus::Warn);

        value.codebase.include_count = 3;
        value.codebase.missing_indexes = vec!["idx_workflow_events_run".into()];
        let report = DoctorReport::from_snapshot(&value).unwrap();
        assert_eq!(report.checks.last().unwrap().status, CheckStatus::Fail);
    }
}
