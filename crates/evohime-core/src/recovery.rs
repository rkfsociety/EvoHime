use evohime_tool_runtime::{ToolError, ToolResult};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

/// Source that denied a tool call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DenialSource {
    /// The core tool policy denied the call.
    Policy,
    /// A path escaped the selected workspace; no filesystem effect ran.
    WorkspaceBoundary,
    /// The user explicitly denied approval.
    User,
    /// The runtime escalation guard denied the call.
    Escalation,
    /// An explicit project instruction prohibited the operation.
    ProjectRule,
    /// The operating system refused access.
    OperatingSystem,
}

/// Normalized failure category used to choose recovery guidance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolFailureKind {
    /// The requested file, path, or tool could not be found.
    NotFound,
    /// The tool rejected its input or arguments.
    InvalidInput,
    /// The call was denied by the indicated authority.
    Denied(DenialSource),
    /// The call exceeded its execution deadline.
    Timeout,
    /// A command returned a non-zero process exit code.
    NonZeroExit,
    /// The tool failed for another execution reason.
    Execution,
}

/// Returns the stable serialized label for a normalized tool failure.
pub fn failure_kind_name(kind: ToolFailureKind) -> &'static str {
    match kind {
        ToolFailureKind::NotFound => "not_found",
        ToolFailureKind::InvalidInput => "invalid_input",
        ToolFailureKind::Denied(DenialSource::Policy) => "denied_policy",
        ToolFailureKind::Denied(DenialSource::WorkspaceBoundary) => "denied_workspace_boundary",
        ToolFailureKind::Denied(DenialSource::User) => "denied_user",
        ToolFailureKind::Denied(DenialSource::Escalation) => "denied_escalation",
        ToolFailureKind::Denied(DenialSource::ProjectRule) => "denied_project_rule",
        ToolFailureKind::Denied(DenialSource::OperatingSystem) => "insufficient_rights",
        ToolFailureKind::Timeout => "timeout",
        ToolFailureKind::NonZeroExit => "non_zero_exit",
        ToolFailureKind::Execution => "execution",
    }
}

/// Normalized outcome of a tool call, including its structured result when present.
#[derive(Debug, Clone)]
pub struct ToolOutcome {
    /// Whether the call succeeded.
    pub ok: bool,
    /// Failure category, or `None` on success.
    pub kind: Option<ToolFailureKind>,
    /// Human-readable tool output or error message.
    pub output: String,
    /// Structured output returned by the tool.
    pub structured: Value,
}

/// Builds recovery guidance from tool identity, failure category, result schema, and description.
pub fn recovery_hint(
    tool_name: &str,
    kind: ToolFailureKind,
    structured: &Value,
    schema: &Value,
    description: &str,
) -> String {
    match kind {
        ToolFailureKind::NotFound => format!(
            "{tool_name}: путь не найден. Не повторяй угаданное имя; сначала проверь корень через list_dir с {{\"path\":\".\"}}, затем используй glob по имени файла или grep по содержимому. Пути должны быть workspace-relative."
        ),
        ToolFailureKind::InvalidInput => {
            if tool_name == crate::TOOL_BASH {
                use evohime_tool_runtime::shell::{DIRECT_PROGRAM_REQUIRED_CODE, INVOCATION_REQUIRED_CODE, LEGACY_COMMAND_INVALID_CODE};
                let correction = match structured.get("error_code").and_then(Value::as_str) {
                    Some(DIRECT_PROGRAM_REQUIRED_CODE) =>
                        "bash отклонил пустое имя, интерпретатор или путь к executable до запуска. Не повторяй тот же вызов и не меняй оболочку для обхода ограничения.",
                    Some(LEGACY_COMMAND_INVALID_CODE) =>
                        "bash отклонил неоднозначную legacy-команду до запуска. Передай program отдельной строкой и args массивом точных аргументов (например сообщение коммита — один элемент, без дополнительных кавычек). Не передавай конвейер, перенаправление или вложенную оболочку.",
                    Some(INVOCATION_REQUIRED_CODE) =>
                        "bash не получил program или command. Если нужна разрешённая прямая команда, передай program (строка) и необязательный args (массив), либо command (строка); args/timeout_ms без program или command недостаточно.",
                    _ =>
                        "bash принимает разрешённый прямой executable: program с необязательным args либо command. Исправь конкретную ошибку, не повторяй прежние аргументы и не передавай env.",
                };
                format!(
                    "{correction} Для существующего разрешённого скрипта или теста внутри workspace используй run_script с поддерживаемым interpreter и workspace-relative script, только если инструмент доступен и правила проекта/ScriptExecute разрешают действие. Если инструмент не в списке, обнаружь его только через разрешённый tool_search; при отсутствии доступа сообщи ограничение. Не запускай inline-код, не создавай скрипт-обёртку и не используй shell для обхода отказа. Для изменения файлов используй edit или write."
                )
            } else if schema.get("additionalProperties") == Some(&Value::Bool(true)) {
                format!("Проверь обязательные поля инструмента {tool_name}: {description}")
            } else if schema.get("additionalProperties") == Some(&Value::Bool(false))
                && schema
                    .get("properties")
                    .and_then(Value::as_object)
                    .is_none_or(|properties| properties.is_empty())
            {
                // A no-argument tool rejected the call because the model wrapped
                // its arguments (`{"input":{}}`) or invented fields. Repeating the
                // bare schema `{"type":"object"}` explains nothing.
                format!(
                    "{tool_name} не принимает аргументов: передай ровно пустой JSON-объект {{}} без обёртки `input` и без дополнительных полей."
                )
            } else {
                format!("Повтори вызов {tool_name} с JSON по схеме: {schema}")
            }
        }
        ToolFailureKind::Denied(DenialSource::Policy) => {
            "Вызов запрещён политикой; не повторяй тот же вызов, выбери разрешённый путь или сообщи хозяину о требуемом permission.".into()
        }
        ToolFailureKind::Denied(DenialSource::WorkspaceBoundary) => {
            "Запрошенный путь вышел за выбранный workspace и не был прочитан или изменён. Продолжай только внутри выбранного workspace: используй workspace-relative путь, при необходимости начни с list_dir с {\"path\":\".\"}; не используй абсолютный путь или `..` и не пытайся обходить границу.".into()
        }
        ToolFailureKind::Denied(DenialSource::User) => {
            "Хозяин отклонил этот вызов; не повторяй его без изменения способа или явного нового разрешения.".into()
        }
        ToolFailureKind::Denied(DenialSource::Escalation) => {
            "Инструмент временно заблокирован после повторных ошибок на 2 шага; используй другой способ, затем вернись к нему.".into()
        }
        ToolFailureKind::Denied(DenialSource::ProjectRule) => structured
            .get("allowed")
            .and_then(Value::as_str)
            .unwrap_or("Соблюдай правило проекта и выбери разрешённый способ.")
            .to_owned(),
        ToolFailureKind::Denied(DenialSource::OperatingSystem) => {
            "ОС отказала в доступе. Сообщи хозяину, какие права требуются, и дождись разрешения.".into()
        }
        ToolFailureKind::Timeout => {
            "Вызов превысил таймаут; сузь объём: укажи конкретный путь вместо `.`, используй меньшую цель вроде `--lib`.".into()
        }
        ToolFailureKind::NonZeroExit => {
            let stderr = structured
                .get("stderr")
                .and_then(Value::as_str)
                .unwrap_or("<stderr отсутствует>");
            if tool_name == crate::TOOL_BASH
                && stderr.contains("could not find `Cargo.toml`")
            {
                return "Cargo не нашёл Cargo.toml в выбранном workspace. Не повторяй cargo с теми же аргументами: сначала вызови list_dir с {\"path\":\".\"}, прочитай подходящие файлы и создай Cargo.toml через write, если это должен быть новый Rust-проект; затем повтори проверку из workspace-relative cwd.".into();
            }
            format!("Команда завершилась с ошибкой. Первые строки stderr: {}", stderr.lines().take(5).collect::<Vec<_>>().join("\n"))
        }
        ToolFailureKind::Execution => {
            "Инструмент завершился с ошибкой. Исправь аргументы или выбери другой подтверждённый способ и повтори один раз.".into()
        }
    }
}

/// Produces a stable tool-call signature by sorting JSON object keys recursively.
pub fn canonical_call_signature(name: &str, arguments: &str) -> String {
    let value = match serde_json::from_str::<Value>(arguments) {
        Ok(value) => value,
        Err(error) => {
            tracing::debug!(tool = name, %error, "non-JSON tool arguments canonicalized as text");
            Value::String(arguments.into())
        }
    };
    format!("{name}:{}", canonical_json(&value))
}

fn canonical_json(value: &Value) -> String {
    match value {
        Value::Object(object) => {
            let sorted = object
                .iter()
                .map(|(key, value)| (key, canonical_json(value)))
                .collect::<BTreeMap<_, _>>();
            serde_json::to_string(&sorted).unwrap_or_default()
        }
        _ => serde_json::to_string(value).unwrap_or_default(),
    }
}

/// Signature prefixes of read-only tools whose results a mutation invalidates.
///
/// The prefix is the tool id plus the `:` that `canonical_call_signature`
/// inserts, so a tool named `git_status` is matched exactly and never
/// shadowed by a longer id.
const READ_ONLY_SIGNATURE_PREFIXES: &[&str] = &[
    "read:",
    "list_dir:",
    "glob:",
    "grep:",
    "file_stat:",
    "git_status:",
    "git_diff:",
    "git_log:",
    "git_show:",
    "git_blame:",
    "git_list_changed_files:",
];

// Tracks the cost of requests since the last new observation. Missing provider
// usage never becomes a synthetic token count.
#[derive(Default)]
pub(crate) struct ProgressCost {
    last_request: Option<u32>,
    productive_request: Option<u32>,
    unproductive_tokens: u64,
    observations: std::collections::HashSet<(String, String)>,
}

impl ProgressCost {
    pub(crate) fn request(&mut self, tokens: Option<u32>) {
        self.last_request = tokens;
        if let Some(tokens) = tokens {
            self.unproductive_tokens = self.unproductive_tokens.saturating_add(u64::from(tokens));
        }
    }

    pub(crate) fn progress(&mut self) {
        self.productive_request = self.last_request.filter(|tokens| *tokens > 0);
        self.unproductive_tokens = 0;
    }

    // Compare repeated input cost with the cost of a productive request.
    pub(crate) fn pressured(&self) -> bool {
        self.productive_request.is_some_and(|baseline| {
            self.unproductive_tokens >= u64::from(baseline).saturating_mul(2)
        })
    }

    // Only use for successful read-only observations, never to authorize effects.
    pub(crate) fn observe_read(&mut self, tool: &str, content: &str) -> bool {
        let digest = crate::sha256_hex(content.trim().as_bytes());
        let novel = self.observations.insert((tool.to_owned(), digest));
        if novel {
            self.progress();
        }
        novel
    }

    pub(crate) fn invalidate_reads(&mut self) {
        self.observations.clear();
    }
}

pub(crate) fn is_observation_tool(name: &str) -> bool {
    READ_ONLY_SIGNATURE_PREFIXES
        .iter()
        .any(|prefix| prefix.strip_suffix(':') == Some(name))
}

#[cfg(test)]
mod progress_cost_tests {
    use super::ProgressCost;

    #[test]
    fn repeated_evidence_spends_tokens_without_earning_progress() {
        let mut cost = ProgressCost::default();
        cost.request(Some(100));
        assert!(cost.observe_read("grep", "same result"));
        cost.request(Some(100));
        assert!(!cost.observe_read("grep", "same result"));
        assert!(!cost.pressured());
        cost.request(Some(120));
        assert!(!cost.observe_read("grep", "same result"));
        assert!(cost.pressured());
        assert!(cost.observe_read("grep", "new result"));
        assert!(!cost.pressured());
        cost.invalidate_reads();
        assert!(cost.observe_read("grep", "same result"));
    }

    #[test]
    fn missing_usage_does_not_invent_token_pressure() {
        let mut cost = ProgressCost::default();
        cost.request(None);
        assert!(cost.observe_read("read", "a"));
        cost.request(Some(1000));
        cost.request(None);
        assert!(!cost.pressured());
    }
}

/// Bounded window of recent tool-call signatures used to suppress duplicate work.
pub struct RecentToolCalls {
    capacity: usize,
    max_occurrences: usize,
    order: VecDeque<String>,
    counts: HashMap<String, usize>,
}

impl RecentToolCalls {
    /// Creates a recent-call window that blocks the first repeat (`max_occurrences = 1`).
    pub fn new(capacity: usize) -> Self {
        Self::with_max_occurrences(capacity, 1)
    }

    /// Creates a recent-call window allowing up to `max_occurrences` identical calls.
    pub fn with_max_occurrences(capacity: usize, max_occurrences: usize) -> Self {
        Self {
            capacity,
            max_occurrences: max_occurrences.max(1),
            order: VecDeque::new(),
            counts: HashMap::new(),
        }
    }

    /// Remembers a signature unless it already reached `max_occurrences` in the window.
    pub fn remember(&mut self, signature: String) -> bool {
        let count = self.counts.get(&signature).copied().unwrap_or(0);
        if count >= self.max_occurrences {
            return false;
        }
        *self.counts.entry(signature.clone()).or_insert(0) += 1;
        self.order.push_back(signature);
        while self.order.len() > self.capacity {
            if let Some(old) = self.order.pop_front() {
                if let Some(existing) = self.counts.get_mut(&old) {
                    if *existing <= 1 {
                        self.counts.remove(&old);
                    } else {
                        *existing -= 1;
                    }
                }
            }
        }
        true
    }

    /// Removes read-only signatures so fresh reads can rework changed state.
    ///
    /// Called after a successful mutation: re-reading the same path is the
    /// normal way to verify an edit and must not be treated as a duplicate.
    pub fn forget_reads(&mut self) {
        let counts = &mut self.counts;
        self.order.retain(|signature| {
            let keep = !READ_ONLY_SIGNATURE_PREFIXES
                .iter()
                .any(|prefix| signature.starts_with(prefix));
            if !keep {
                counts.remove(signature);
            }
            keep
        });
    }
}

/// Plan 193.2: per-task read coverage tracking.
///
/// Records which file lines actually reached the model in successful `read`
/// calls, keyed by workspace-relative path and the file revision observed in
/// the structured result (`content_hash` / `revision`). A re-read of an
/// already covered range at the same revision is `no-progress`: the model
/// receives a short pointer to its previous result instead of the file
/// content, and the range is not read again.
#[derive(Debug, Default)]
pub struct ReadCoverage {
    entries: HashMap<String, FileCoverage>,
}

#[derive(Debug, Default)]
struct FileCoverage {
    revision: String,
    ranges: Vec<ReadObservation>,
    cached: HashMap<(u64, u64), ToolOutcome>,
    replayed: HashSet<(u64, u64)>,
}

impl FileCoverage {
    /// Bounds a requested window by the known file length and returns it when
    /// at least its first line exists. A default read window may legitimately
    /// run past EOF; those lines were never part of the file, so they must not
    /// turn an otherwise full re-read into a new range.
    fn clipped_request(&self, start: u64, end: u64) -> Option<(u64, u64)> {
        let (lo, hi) = (start.min(end), start.max(end));
        match self
            .ranges
            .iter()
            .filter_map(|range| range.total_lines)
            .max()
        {
            Some(total) => (lo <= total).then_some((lo, hi.min(total))),
            None => Some((lo, hi)),
        }
    }

    fn known_total_lines(&self) -> Option<u64> {
        self.ranges
            .iter()
            .filter_map(|range| range.total_lines)
            .max()
    }
}

/// One observed `read` window plus the provenance needed to point the model
/// back to its previous result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadObservation {
    /// First line actually returned to the model (1-based).
    pub start_line: u64,
    /// Last line actually returned to the model (inclusive).
    pub end_line: u64,
    /// 1-based model step that produced the result.
    pub step: u64,
    /// Total number of lines in the file at that revision, when known.
    pub total_lines: Option<u64>,
    /// Whether the whole returned window reached the model without being
    /// clipped by the bounded tool preview.
    pub available: bool,
}

/// A previous read result that fully covers a requested window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadCoverageHit {
    /// File revision the previous result belongs to.
    pub revision: String,
    /// First covered line of the requested window.
    pub start_line: u64,
    /// Last covered line of the requested window, clipped to the known EOF.
    pub end_line: u64,
    /// Earliest 1-based model step whose result contributes to the covered
    /// window.
    pub first_step: u64,
    /// Latest 1-based model step whose result contributes to the covered
    /// window.
    pub last_step: u64,
    /// Total number of lines in the file at that revision, when known.
    pub total_lines: Option<u64>,
}

impl ReadCoverage {
    /// Creates an empty coverage map.
    pub fn new() -> Self {
        Self::default()
    }

    /// Records that `path` was read for `revision` over the inclusive range
    /// `[start, end]` without extra provenance.
    ///
    /// Prefer [`ReadCoverage::observe_read`] in the agent loop: this helper
    /// cannot distinguish a window clipped by the model preview and knows no
    /// file length, so EOF-bounded re-reads stay conservative.
    pub fn observe(&mut self, path: &str, revision: &str, start: u64, end: u64) {
        self.observe_read(
            path,
            revision,
            ReadObservation {
                start_line: start,
                end_line: end,
                step: 0,
                total_lines: None,
                available: true,
            },
        );
    }

    /// Records one observed read window. A revision change (mutation) replaces
    /// prior ranges, so stale ranges can never mask a real re-read.
    pub fn observe_read(&mut self, path: &str, revision: &str, mut observation: ReadObservation) {
        if observation.start_line > observation.end_line {
            std::mem::swap(&mut observation.start_line, &mut observation.end_line);
        }
        let entry = self.entries.entry(path.to_string()).or_default();
        if entry.revision != revision {
            entry.revision = revision.to_string();
            entry.ranges.clear();
            entry.cached.clear();
            entry.replayed.clear();
        }
        entry.ranges.push(observation);
        // Per-file provenance is bounded: old observations stop being useful
        // once the task has moved past them.
        const MAX_OBSERVATIONS_PER_FILE: usize = 256;
        if entry.ranges.len() > MAX_OBSERVATIONS_PER_FILE {
            entry.ranges.remove(0);
        }
    }

    /// Returns `true` when `[start, end]` of `path` at `revision` is fully
    /// covered by previously observed reads (overlapping ranges merge).
    pub fn is_covered(&self, path: &str, revision: &str, start: u64, end: u64) -> bool {
        let Some(entry) = self.entries.get(path) else {
            return false;
        };
        if entry.revision != revision {
            return false;
        }
        let Some((lo, hi)) = entry.clipped_request(start, end) else {
            return false;
        };
        let mut ranges = entry
            .ranges
            .iter()
            .map(|range| (range.start_line, range.end_line))
            .collect::<Vec<_>>();
        ranges.sort();
        let mut covered: Option<(u64, u64)> = None;
        for (s, e) in ranges {
            covered = match covered {
                Some((cs, ce)) if s <= ce.saturating_add(1) => Some((cs, ce.max(e))),
                Some(merged) => {
                    if merged.0 <= lo && merged.1 >= hi {
                        return true;
                    }
                    Some((s, e))
                }
                None => Some((s, e)),
            };
        }
        matches!(covered, Some((cs, ce)) if cs <= lo && ce >= hi)
    }

    /// Returns the previous result that covers `[start, end]`, if every line
    /// of the window is covered by an observation that reached the model.
    ///
    /// A window that runs past the known EOF is clipped to the file length.
    /// Any contributing observation clipped by the bounded model preview makes
    /// the previous result unavailable, so the caller must read normally.
    pub fn lookup(
        &self,
        path: &str,
        revision: &str,
        start: u64,
        end: u64,
    ) -> Option<ReadCoverageHit> {
        let entry = self.entries.get(path)?;
        if entry.revision != revision {
            return None;
        }
        let (lo, hi) = entry.clipped_request(start, end)?;
        let mut contributing = entry
            .ranges
            .iter()
            .filter(|range| range.start_line <= hi && range.end_line >= lo)
            .collect::<Vec<_>>();
        contributing.sort_by_key(|range| (range.start_line, range.end_line));
        let mut merged_end: Option<u64> = None;
        let mut first_step = u64::MAX;
        let mut last_step = 0;
        for range in contributing {
            if !range.available {
                return None;
            }
            match merged_end {
                None if range.start_line <= lo => merged_end = Some(range.end_line),
                None => return None,
                Some(end) if range.start_line <= end.saturating_add(1) => {
                    merged_end = Some(end.max(range.end_line));
                }
                Some(_) => return None,
            }
            first_step = first_step.min(range.step);
            last_step = last_step.max(range.step);
        }
        if !merged_end.is_some_and(|end| end >= hi) {
            return None;
        }
        Some(ReadCoverageHit {
            revision: revision.to_string(),
            start_line: lo,
            end_line: hi,
            first_step: if first_step == u64::MAX {
                0
            } else {
                first_step
            },
            last_step,
            total_lines: entry.known_total_lines(),
        })
    }

    /// Stores a bounded, already observed read for restoration after projection.
    pub fn cache_read(
        &mut self,
        path: &str,
        revision: &str,
        offset: u64,
        limit: u64,
        outcome: &ToolOutcome,
    ) {
        if !outcome.ok
            || outcome.output.len() > 32 * 1024
            || outcome.structured.to_string().len() > 32 * 1024
        {
            return;
        }
        if self
            .entries
            .values()
            .map(|entry| entry.cached.len())
            .sum::<usize>()
            >= 128
        {
            return;
        }
        if let Some(entry) = self
            .entries
            .get_mut(path)
            .filter(|entry| entry.revision == revision)
        {
            if entry.cached.len() < 64 {
                entry.cached.insert((offset, limit), outcome.clone());
            }
        }
    }

    /// Returns an exact previous read at the requested revision and window.
    pub fn cached_read(
        &self,
        path: &str,
        revision: &str,
        offset: u64,
        limit: u64,
    ) -> Option<&ToolOutcome> {
        let entry = self
            .entries
            .get(path)
            .filter(|entry| entry.revision == revision)?;
        entry.cached.get(&(offset, limit))
    }

    /// Restores an exact, previously cached window once per file revision.
    /// This is reused evidence, not a new filesystem read or novel progress.
    pub fn replay_cached_read_once(
        &mut self,
        path: &str,
        revision: &str,
        offset: u64,
        limit: u64,
    ) -> Option<ToolOutcome> {
        let entry = self
            .entries
            .get_mut(path)
            .filter(|entry| entry.revision == revision)?;
        let key = (offset, limit);
        if entry.replayed.contains(&key) {
            return None;
        }
        let outcome = entry.cached.get(&key)?.clone();
        entry.replayed.insert(key);
        Some(outcome)
    }

    /// Drops coverage for one path (used after a mutation of that path).
    pub fn forget_path(&mut self, path: &str) {
        self.entries.remove(path);
    }
}

/// Builds the bounded hint that points the model to its previous read result.
pub fn read_coverage_pointer_hint(path: &str, hit: &ReadCoverageHit) -> String {
    let lines = if hit.start_line == hit.end_line {
        format!("строка {}", hit.start_line)
    } else {
        format!("строки {}-{}", hit.start_line, hit.end_line)
    };
    let total = hit
        .total_lines
        .map(|total| format!(" из {total}"))
        .unwrap_or_default();
    let step = if hit.first_step == hit.last_step {
        format!("шаг {}", hit.first_step)
    } else {
        format!("шаги {}-{}", hit.first_step, hit.last_step)
    };
    format!(
        "Этот диапазон файла `{path}` ({lines}{total}) уже прочитан в текущей задаче при неизменной ревизии; предыдущий результат получен на {step}. Повторное чтение не добавляет информации: используй предыдущий результат, grep по нужному фрагменту, переходи к правке или завершай. (ревизия {})",
        hit.revision
    )
}

mod recent_tests {
    use super::*;

    #[test]
    fn canonical_signatures_ignore_object_spacing_and_key_order() {
        assert_eq!(
            canonical_call_signature("read", r#"{"path": "a", "line": 1}"#),
            canonical_call_signature("read", r#"{"line":1,"path":"a"}"#)
        );
    }

    #[test]
    fn recent_window_allows_rework_after_eviction_and_forgets_reads() {
        let mut recent = RecentToolCalls::new(2);
        assert!(recent.remember("read:{\"path\":\"a\"}".into()));
        assert!(!recent.remember("read:{\"path\":\"a\"}".into()));
        recent.remember("git_status:null".into());
        recent.forget_reads();
        assert!(recent.remember("read:{\"path\":\"a\"}".into()));
    }

    #[test]
    fn mutation_forgets_git_observation_signatures_and_keeps_mutations_deduped() {
        let mut recent = RecentToolCalls::new(6);
        assert!(recent.remember("git_status:null".into()));
        assert!(recent.remember("git_diff:{\"path\":\"a\"}".into()));
        assert!(recent.remember("git_commit:{\"message\":\"x\"}".into()));

        recent.forget_reads();

        assert!(
            recent.remember("git_status:null".into()),
            "status must be repeatable after a mutation"
        );
        assert!(
            recent.remember("git_diff:{\"path\":\"a\"}".into()),
            "diff must be repeatable after a mutation"
        );
        assert!(
            !recent.remember("git_commit:{\"message\":\"x\"}".into()),
            "a mutation keeps its duplicate window"
        );
    }

    #[test]
    fn with_max_occurrences_allows_configured_repeats_before_blocking() {
        let mut recent = RecentToolCalls::with_max_occurrences(8, 3);
        assert!(recent.remember("git_status:{}".into()));
        assert!(recent.remember("git_status:{}".into()));
        assert!(recent.remember("git_status:{}".into()));
        assert!(
            !recent.remember("git_status:{}".into()),
            "4th identical call inside window must be blocked"
        );
    }

    fn observation(
        start_line: u64,
        end_line: u64,
        step: u64,
        total_lines: Option<u64>,
    ) -> ReadObservation {
        ReadObservation {
            start_line,
            end_line,
            step,
            total_lines,
            available: true,
        }
    }

    #[test]
    fn read_coverage_blocks_same_revision_reread_and_resets_on_revision_change() {
        let mut coverage = ReadCoverage::new();
        coverage.observe("a.rs", "rev1", 1, 100);
        assert!(coverage.is_covered("a.rs", "rev1", 1, 100));
        // The legacy helper knows no file length, so a default window that
        // runs past the observed end is not claimed as fully covered.
        assert!(!coverage.is_covered("a.rs", "rev1", 1, 200));
        assert!(!coverage.is_covered("a.rs", "rev1", 150, 400));
        coverage.observe("a.rs", "rev2", 1, 100);
        assert!(
            !coverage.is_covered("a.rs", "rev1", 1, 100),
            "revision change must invalidate old coverage"
        );
        assert!(
            coverage.is_covered("a.rs", "rev2", 50, 60),
            "the new revision covers its own sub-window"
        );
        coverage.forget_path("a.rs");
        assert!(!coverage.is_covered("a.rs", "rev2", 1, 100));
    }

    #[test]
    fn read_coverage_points_to_the_previous_result_for_a_full_repeat() {
        let mut coverage = ReadCoverage::new();
        coverage.observe_read("src/lib.rs", "rev1", observation(1, 200, 3, Some(500)));
        let hit = coverage
            .lookup("src/lib.rs", "rev1", 1, 200)
            .expect("a full repeat is covered by the previous result");
        assert_eq!(hit.revision, "rev1");
        assert_eq!((hit.start_line, hit.end_line), (1, 200));
        assert_eq!((hit.first_step, hit.last_step), (3, 3));
        assert_eq!(hit.total_lines, Some(500));

        let hint = read_coverage_pointer_hint("src/lib.rs", &hit);
        assert!(hint.contains("уже прочитан в текущей задаче"));
        assert!(hint.contains("строки 1-200"));
        assert!(hint.contains("из 500"));
        assert!(hint.contains("шаг 3"));

        // A changed revision is never pointed at: the model must see the
        // edited file instead of its stale previous result.
        assert!(coverage.lookup("src/lib.rs", "rev2", 1, 200).is_none());
    }

    #[test]
    fn read_coverage_pointer_merges_overlaps_and_rejects_gaps() {
        let mut coverage = ReadCoverage::new();
        coverage.observe_read("big.txt", "rev1", observation(1, 200, 2, Some(600)));

        // Partial overlap: lines 201-400 were never returned.
        assert!(coverage.lookup("big.txt", "rev1", 150, 400).is_none());

        coverage.observe_read("big.txt", "rev1", observation(201, 400, 5, Some(600)));
        let hit = coverage
            .lookup("big.txt", "rev1", 1, 400)
            .expect("adjacent windows cover the requested span");
        assert_eq!((hit.start_line, hit.end_line), (1, 400));
        assert_eq!((hit.first_step, hit.last_step), (2, 5));

        // A gap at the end is still progress, not a pointer.
        assert!(coverage.lookup("big.txt", "rev1", 1, 401).is_none());
    }

    #[test]
    fn read_coverage_pointer_clips_a_default_window_to_known_eof() {
        let mut coverage = ReadCoverage::new();
        coverage.observe_read("small.txt", "rev1", observation(1, 3, 1, Some(3)));

        // The default read window is 200 lines, but the file has only 3. The
        // repeat asks for lines that never existed, so it is still no-progress.
        assert!(coverage.is_covered("small.txt", "rev1", 1, 200));
        let hit = coverage
            .lookup("small.txt", "rev1", 1, 200)
            .expect("the repeat is fully covered after EOF clipping");
        assert_eq!((hit.start_line, hit.end_line), (1, 3));
        assert_eq!(hit.total_lines, Some(3));
        assert!(read_coverage_pointer_hint("small.txt", &hit).contains("строки 1-3"));
    }

    #[test]
    fn read_coverage_pointer_requires_the_previous_result_to_be_available() {
        let mut coverage = ReadCoverage::new();
        coverage.observe_read(
            "huge.txt",
            "rev1",
            ReadObservation {
                available: false,
                ..observation(1, 200, 2, Some(500))
            },
        );

        // The lines are known to have been read, but the model preview was
        // clipped, so the previous result is not fully available: read again.
        assert!(coverage.is_covered("huge.txt", "rev1", 1, 200));
        assert!(coverage.lookup("huge.txt", "rev1", 1, 200).is_none());
    }

    #[test]
    fn lifetime_budget_blocks_identical_calls_regardless_of_interleaving() {
        let mut budget = LifetimeToolCallBudget::new(3);
        let signature = "read:{\"path\":\"a\"}";
        // The loop is smeared across other distinct calls: the sliding window
        // would keep allowing these, the lifetime budget must not.
        for _ in 0..3 {
            assert!(budget.try_execute(signature));
            assert!(budget.try_execute("grep:{\"query\":\"b\"}"));
        }
        assert!(
            !budget.try_execute(signature),
            "4th identical execution must be blocked"
        );
        assert_eq!(budget.executed(signature), 3);
        assert!(
            budget.try_execute("grep:{\"query\":\"c\"}"),
            "distinct calls must not be affected"
        );
    }

    #[test]
    fn lifetime_budget_resets_after_mutation() {
        let mut budget = LifetimeToolCallBudget::new(2);
        let signature = "read:{\"path\":\"a\"}";
        assert!(budget.try_execute(signature));
        assert!(budget.try_execute(signature));
        assert!(!budget.try_execute(signature));
        budget.reset();
        assert!(
            budget.try_execute(signature),
            "re-reading after a mutation must be allowed again"
        );
    }
}

/// Task-lifetime budget for identical tool calls.
///
/// `RecentToolCalls` is a sliding window: a loop smeared across other
/// distinct calls keeps re-qualifying as "new" every time the window slides
/// past the earlier occurrences. That let a model read the same file with the
/// same arguments dozens of times. This budget counts executions of each
/// canonical signature over the whole task and blocks the call once the limit
/// is reached, regardless of what happened in between.
pub struct LifetimeToolCallBudget {
    max_executions: u32,
    counts: HashMap<String, u32>,
}

impl LifetimeToolCallBudget {
    /// Creates a budget allowing at most `max_executions` executions of one call.
    pub fn new(max_executions: u32) -> Self {
        Self {
            max_executions: max_executions.max(1),
            counts: HashMap::new(),
        }
    }

    /// Returns `true` and increments the counter when the call may execute.
    pub fn try_execute(&mut self, signature: &str) -> bool {
        let count = self.counts.get(signature).copied().unwrap_or(0);
        if count >= self.max_executions {
            return false;
        }
        self.counts.insert(signature.to_string(), count + 1);
        true
    }

    /// How many times the call has already been executed.
    pub fn executed(&self, signature: &str) -> u32 {
        self.counts.get(signature).copied().unwrap_or(0)
    }

    /// Clears all counters after a successful mutation.
    ///
    /// Mirrors [`RecentToolCalls::forget_reads`], but wider: after an edit the
    /// model legitimately re-reads changed files and re-runs the same test
    /// command after each new edit, so identical-call counters must not leak
    /// across the mutation boundary.
    pub fn reset(&mut self) {
        self.counts.clear();
    }
}

impl ToolOutcome {
    /// Normalizes a successful tool result and detects semantic failures in its structured output.
    pub fn success(result: ToolResult) -> Self {
        let kind = semantic_failure(&result.structured);
        Self {
            ok: kind.is_none(),
            kind,
            output: result.output,
            structured: result.structured,
        }
    }

    /// Converts a tool result or error into a normalized outcome.
    pub fn from_result(result: Result<ToolResult, ToolError>) -> Self {
        match result {
            Ok(result) => Self::success(result),
            Err(error) => Self::from_error(error),
        }
    }

    /// Converts a runtime tool error into a normalized failure outcome.
    pub fn from_error(error: ToolError) -> Self {
        let kind = match &error {
            ToolError::NotFound { .. } => ToolFailureKind::NotFound,
            ToolError::InvalidInput { .. } => ToolFailureKind::InvalidInput,
            ToolError::PermissionDenied(_) => ToolFailureKind::Denied(DenialSource::Policy),
            ToolError::ProjectRuleDenied { .. } => {
                ToolFailureKind::Denied(DenialSource::ProjectRule)
            }
            ToolError::InsufficientRights(_) => {
                ToolFailureKind::Denied(DenialSource::OperatingSystem)
            }
            ToolError::WorkspaceBoundaryDenied(_) => {
                ToolFailureKind::Denied(DenialSource::WorkspaceBoundary)
            }
            ToolError::NeedsApproval(_) => ToolFailureKind::Denied(DenialSource::Policy),
            ToolError::ApprovalMismatch => ToolFailureKind::Denied(DenialSource::Policy),
            ToolError::ApprovalDenied => ToolFailureKind::Denied(DenialSource::User),
            ToolError::TimedOut(_) => ToolFailureKind::Timeout,
            ToolError::Execution(_) | ToolError::UnknownTool(_) => ToolFailureKind::Execution,
        };
        let structured = match &error {
            ToolError::ProjectRuleDenied {
                rule,
                reason,
                allowed,
            } => serde_json::json!({ "rule": rule, "reason": reason, "allowed": allowed }),
            ToolError::InvalidInput { tool, message } if tool == crate::TOOL_BASH => {
                evohime_tool_runtime::shell::input_recovery_code(message)
                    .map(|code| serde_json::json!({"error_code":code,"retry_identical":false}))
                    .unwrap_or(Value::Null)
            }
            ToolError::Execution(message) if message == "effect_reconciliation_required" => {
                serde_json::json!({"state":"blocked","recovery_code":"unknown","retry_identical":false,"retry_new_call":false,"task_must_stop":true})
            }
            ToolError::Execution(message)
                if message.starts_with("owner_effect_pending_recovery:") =>
            {
                let mut parts = message.splitn(3, ':');
                let _ = parts.next();
                let action_id = parts.next().unwrap_or_default();
                let effect_id = parts.next().unwrap_or_default();
                serde_json::json!({"state":"pending_recovery","recovery_code":"unknown","action_id":action_id,"effect_id":effect_id,"retry_identical":false,"retry_new_call":false,"task_must_stop":true})
            }
            _ => Value::Null,
        };
        Self {
            ok: false,
            kind: Some(kind),
            output: error.to_string(),
            structured,
        }
    }

    /// Creates a denial outcome attributed to an explicit user decision.
    pub fn denied_by_user(output: impl Into<String>) -> Self {
        Self {
            ok: false,
            kind: Some(ToolFailureKind::Denied(DenialSource::User)),
            output: output.into(),
            structured: Value::Null,
        }
    }
}

fn semantic_failure(structured: &Value) -> Option<ToolFailureKind> {
    if structured.get("timed_out").and_then(Value::as_bool) == Some(true) {
        return Some(ToolFailureKind::Timeout);
    }
    if let Some(exit_code) = structured.get("exit_code") {
        if exit_code.as_i64() != Some(0) {
            return Some(ToolFailureKind::NonZeroExit);
        }
    }
    if structured.get("status").and_then(Value::as_str) == Some("nothing_to_commit") {
        return Some(ToolFailureKind::Execution);
    }
    if let Some(ok_flag) = structured.get("ok").and_then(Value::as_bool) {
        if !ok_flag {
            return Some(ToolFailureKind::Execution);
        }
    }
    None
}

/// Классифицирует результат инструмента согласно приоритетной логике.
///
/// Порядок классификации:
/// 1. ToolError::NotFound → ok=false, kind=NotFound
/// 2. ToolError::InvalidInput → ok=false, kind=InvalidInput
/// 3. ToolError::PermissionDenied → ok=false, kind=Denied(Policy)
/// 4. ToolError::TimedOut → ok=false, kind=Timeout
/// 5. exit_code != 0 → ok=false, kind=NonZeroExit
/// 6. structured["ok"] exists → ok = structured["ok"]
/// 7. Иначе → ok=true
pub fn classify_tool_outcome(result: Result<ToolResult, ToolError>, output: String) -> ToolOutcome {
    match result {
        Ok(tool_result) => {
            // Начинаем с успешного результата, затем проверяем семантические ошибки
            let kind = semantic_failure(&tool_result.structured);
            ToolOutcome {
                ok: kind.is_none(),
                kind,
                output,
                structured: tool_result.structured,
            }
        }
        Err(error) => {
            // Приоритетная классификация ошибок
            let mut outcome = ToolOutcome::from_error(error);
            outcome.output = output;
            outcome
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cached_read_is_bound_to_revision_and_window() {
        let mut coverage = ReadCoverage::new();
        coverage.observe("a.rs", "old", 1, 5);
        let outcome = ToolOutcome {
            ok: true,
            kind: None,
            output: "source".into(),
            structured: Value::Null,
        };
        coverage.cache_read("a.rs", "old", 1, 5, &outcome);
        assert!(coverage.cached_read("a.rs", "old", 1, 5).is_some());
        assert!(coverage.cached_read("a.rs", "old", 2, 5).is_none());
        coverage.observe("a.rs", "new", 1, 5);
        assert!(coverage.cached_read("a.rs", "old", 1, 5).is_none());
        assert!(coverage.cached_read("a.rs", "new", 1, 5).is_none());
    }

    #[test]
    fn exact_cached_read_can_be_replayed_once_per_revision() {
        let mut coverage = ReadCoverage::new();
        let outcome = ToolOutcome {
            ok: true,
            kind: None,
            output: "source".into(),
            structured: Value::Null,
        };
        coverage.observe("a.rs", "old", 1, 5);
        coverage.cache_read("a.rs", "old", 1, 5, &outcome);
        assert!(coverage
            .replay_cached_read_once("a.rs", "old", 2, 5)
            .is_none());
        assert_eq!(
            coverage
                .replay_cached_read_once("a.rs", "old", 1, 5)
                .unwrap()
                .output,
            "source"
        );
        assert!(coverage
            .replay_cached_read_once("a.rs", "old", 1, 5)
            .is_none());
        coverage.observe("a.rs", "new", 1, 5);
        coverage.cache_read("a.rs", "new", 1, 5, &outcome);
        assert!(coverage
            .replay_cached_read_once("a.rs", "old", 1, 5)
            .is_none());
        assert!(coverage
            .replay_cached_read_once("a.rs", "new", 1, 5)
            .is_some());
        assert!(coverage
            .replay_cached_read_once("a.rs", "new", 1, 5)
            .is_none());
    }

    #[test]
    fn project_rule_denial_preserves_allowed_actions() {
        let outcome = ToolOutcome::from_error(ToolError::ProjectRuleDenied {
            rule: "local_build".into(),
            reason: "Local builds are prohibited".into(),
            allowed: "Use CI".into(),
        });
        assert_eq!(
            outcome.kind,
            Some(ToolFailureKind::Denied(DenialSource::ProjectRule))
        );
        assert_eq!(outcome.structured["rule"], "local_build");
        assert_eq!(
            recovery_hint(
                "shell",
                ToolFailureKind::Denied(DenialSource::ProjectRule),
                &outcome.structured,
                &Value::Null,
                ""
            ),
            "Use CI"
        );
        assert_eq!(
            ToolOutcome::from_error(ToolError::InsufficientRights("read".into())).kind,
            Some(ToolFailureKind::Denied(DenialSource::OperatingSystem))
        );
    }
    use serde_json::json;
    use std::time::Duration;

    #[test]
    fn text_is_not_used_to_detect_success() {
        let outcome = ToolOutcome::success(ToolResult {
            output: "error: this is valid file content".into(),
            structured: json!({"path":"notes.txt"}),
        });
        assert!(outcome.ok);
        assert_eq!(outcome.kind, None);
    }

    #[test]
    fn shell_exit_and_timeout_are_typed() {
        assert_eq!(
            ToolOutcome::success(ToolResult {
                output: String::new(),
                structured: json!({"exit_code": 1, "timed_out": false}),
            })
            .kind,
            Some(ToolFailureKind::NonZeroExit)
        );
        assert_eq!(
            ToolOutcome::success(ToolResult {
                output: String::new(),
                structured: json!({"exit_code": null, "timed_out": true}),
            })
            .kind,
            Some(ToolFailureKind::Timeout)
        );
    }

    #[test]
    fn errors_keep_their_typed_category() {
        assert_eq!(
            ToolOutcome::from_error(ToolError::NotFound {
                tool: "read".into(),
                path: "missing.txt".into(),
                hint: String::new(),
            })
            .kind,
            Some(ToolFailureKind::NotFound)
        );
        assert_eq!(
            ToolOutcome::from_error(ToolError::TimedOut(Duration::from_secs(1))).kind,
            Some(ToolFailureKind::Timeout)
        );
        assert_eq!(
            ToolOutcome::from_error(ToolError::ApprovalMismatch).kind,
            Some(ToolFailureKind::Denied(DenialSource::Policy))
        );
    }

    #[test]
    fn nothing_to_commit_is_not_a_successful_commit() {
        let outcome = ToolOutcome::success(ToolResult {
            output: "Изменений для коммита нет".into(),
            structured: json!({"status": "nothing_to_commit"}),
        });
        assert!(!outcome.ok);
        assert_eq!(outcome.kind, Some(ToolFailureKind::Execution));
    }

    // === Тесты для classify_tool_outcome ===

    #[test]
    fn classify_toolerror_notfound_priority_1() {
        let outcome = classify_tool_outcome(
            Err(ToolError::NotFound {
                tool: "read".into(),
                path: "missing.txt".into(),
                hint: "файл не найден".into(),
            }),
            "resource not found for read: missing.txt".into(),
        );
        assert!(!outcome.ok);
        assert_eq!(outcome.kind, Some(ToolFailureKind::NotFound));
    }

    #[test]
    fn classify_toolerror_invalidinput_priority_2() {
        let outcome = classify_tool_outcome(
            Err(ToolError::InvalidInput {
                tool: "bash".into(),
                message: "program is required".into(),
            }),
            "invalid input for bash: program is required".into(),
        );
        assert!(!outcome.ok);
        assert_eq!(outcome.kind, Some(ToolFailureKind::InvalidInput));
    }

    #[test]
    fn classify_permissiondenied_priority_3() {
        use evohime_permissions::Permission;
        let outcome = classify_tool_outcome(
            Err(ToolError::PermissionDenied(Permission::ShellExecute)),
            "permission denied: ShellExecute".into(),
        );
        assert!(!outcome.ok);
        assert_eq!(
            outcome.kind,
            Some(ToolFailureKind::Denied(DenialSource::Policy))
        );
    }

    #[test]
    fn classify_shell_timedout_priority_4() {
        let outcome = classify_tool_outcome(
            Err(ToolError::TimedOut(Duration::from_secs(30))),
            "tool timed out after 30s".into(),
        );
        assert!(!outcome.ok);
        assert_eq!(outcome.kind, Some(ToolFailureKind::Timeout));
    }

    #[test]
    fn classify_bash_exit_code_nonzero_priority_5() {
        let outcome = classify_tool_outcome(
            Ok(ToolResult {
                output: "command failed".into(),
                structured: json!({
                    "exit_code": 1,
                    "stdout": "out",
                    "stderr": "compilation error"
                }),
            }),
            "command failed".into(),
        );
        assert!(!outcome.ok);
        assert_eq!(outcome.kind, Some(ToolFailureKind::NonZeroExit));
    }

    #[test]
    fn classify_read_success_ok_true() {
        let outcome = classify_tool_outcome(
            Ok(ToolResult {
                output: "file content here".into(),
                structured: json!({"path": "src/main.rs"}),
            }),
            "file content here".into(),
        );
        assert!(outcome.ok);
        assert_eq!(outcome.kind, None);
    }

    #[test]
    fn classify_git_commit_nothing_to_commit() {
        let outcome = classify_tool_outcome(
            Ok(ToolResult {
                output: "nothing to commit, working tree clean".into(),
                structured: json!({"status": "nothing_to_commit"}),
            }),
            "nothing to commit, working tree clean".into(),
        );
        assert!(!outcome.ok);
        assert_eq!(outcome.kind, Some(ToolFailureKind::Execution));
    }

    #[test]
    fn classify_approval_denied_by_user() {
        let outcome = classify_tool_outcome(
            Err(ToolError::ApprovalDenied),
            "approval was denied for this call".into(),
        );
        assert!(!outcome.ok);
        assert_eq!(
            outcome.kind,
            Some(ToolFailureKind::Denied(DenialSource::User))
        );
    }

    #[test]
    fn classify_structured_ok_flag_false() {
        let outcome = classify_tool_outcome(
            Ok(ToolResult {
                output: "operation did not complete as expected".into(),
                structured: json!({"ok": false, "reason": "validation failed"}),
            }),
            "operation did not complete as expected".into(),
        );
        assert!(!outcome.ok);
        assert_eq!(outcome.kind, Some(ToolFailureKind::Execution));
    }

    #[test]
    fn classify_structured_ok_flag_true() {
        let outcome = classify_tool_outcome(
            Ok(ToolResult {
                output: "success".into(),
                structured: json!({"ok": true}),
            }),
            "success".into(),
        );
        assert!(outcome.ok);
        assert_eq!(outcome.kind, None);
    }

    // === Тесты для recovery_hint ===

    #[test]
    fn recovery_hint_notfound_recommends_search() {
        let hint = recovery_hint(
            "read",
            ToolFailureKind::NotFound,
            &json!({"path": "src/missing.rs"}),
            &json!({"type": "object", "properties": {"path": {"type": "string"}}}),
            "читать файл",
        );
        assert!(hint.contains("grep"));
        assert!(hint.contains("list_dir"));
        assert!(hint.contains("workspace-relative"));
        assert!(!hint.contains("имени `read`"));
    }

    #[test]
    fn recovery_hint_invalidinput_shows_schema() {
        let schema = json!({
            "type": "object",
            "properties": {
                "path": {"type": "string"},
                "content": {"type": "string"}
            },
            "required": ["path", "content"]
        });
        let hint = recovery_hint(
            "write",
            ToolFailureKind::InvalidInput,
            &json!({"path": "test.txt"}),
            &schema,
            "писать файл",
        );
        assert!(hint.contains("schema") || hint.contains("JSON") || hint.contains("обязательные"));
    }

    #[test]
    fn recovery_hint_invalidinput_for_no_argument_tool_names_the_empty_object() {
        // git_status declares `additionalProperties: false` with no properties.
        // Echoing that schema back does not tell a model what to send.
        let hint = recovery_hint(
            "git_status",
            ToolFailureKind::InvalidInput,
            &json!({"input": {}}),
            &json!({"type": "object", "additionalProperties": false}),
            "показать статус",
        );
        assert!(
            hint.contains("{}"),
            "hint must show the empty object: {hint}"
        );
        assert!(
            hint.contains("не принимает аргументов"),
            "hint must state that the tool takes no arguments: {hint}"
        );
        assert!(
            !hint.contains("additionalProperties"),
            "hint must not echo the raw schema: {hint}"
        );
    }

    #[test]
    fn recovery_hint_denied_policy_refuses_retry() {
        let hint = recovery_hint(
            "bash",
            ToolFailureKind::Denied(DenialSource::Policy),
            &json!({}),
            &json!({"type": "object"}),
            "выполнить команду",
        );
        assert!(hint.contains("политик"));
        assert!(hint.contains("не повторяй"));
    }

    #[test]
    fn recovery_hint_denied_user_says_ask_again() {
        let hint = recovery_hint(
            "git_commit",
            ToolFailureKind::Denied(DenialSource::User),
            &json!({}),
            &json!({"type": "object"}),
            "коммитить",
        );
        assert!(hint.contains("хозяин") || hint.contains("отклонил"));
    }

    #[test]
    fn recovery_hint_nonzero_exit_shows_stderr() {
        let hint = recovery_hint(
            "bash",
            ToolFailureKind::NonZeroExit,
            &json!({"stderr": "error: undefined reference\nerror: failed to link\nother"}),
            &json!({"type": "object"}),
            "выполнить",
        );
        assert!(hint.contains("undefined reference"));
    }

    #[test]
    fn recovery_hint_cargo_missing_manifest_requires_setup_before_retry() {
        let hint = recovery_hint(
            "bash",
            ToolFailureKind::NonZeroExit,
            &json!({
                "stderr": "error: could not find `Cargo.toml` in `C:\\workspace` or any parent directory"
            }),
            &json!({"type": "object"}),
            "выполнить cargo test",
        );
        assert!(hint.contains("Не повторяй cargo"));
        assert!(hint.contains("list_dir"));
        assert!(hint.contains("Cargo.toml"));
        assert!(hint.contains("write"));
    }

    #[test]
    fn recovery_hint_timeout_suggests_narrowing() {
        let hint = recovery_hint(
            "bash",
            ToolFailureKind::Timeout,
            &json!({}),
            &json!({"type": "object"}),
            "выполнить",
        );
        assert!(hint.contains("конкретн"));
        assert!(hint.contains("объём") || hint.contains("сузь"));
    }

    #[test]
    fn recovery_hint_denial_escalation_describes_block() {
        let hint = recovery_hint(
            "edit",
            ToolFailureKind::Denied(DenialSource::Escalation),
            &json!({}),
            &json!({"type": "object"}),
            "патчить файл",
        );
        assert!(hint.contains("заблокирован"));
        assert!(hint.contains("2 шаг"));
    }

    #[test]
    fn bash_recovery_distinguishes_direct_rejection_from_missing_invocation() {
        use evohime_tool_runtime::shell::{
            DIRECT_PROGRAM_REQUIRED_CODE, INVOCATION_REQUIRED_CODE, INVOCATION_REQUIRED_MESSAGE,
        };
        let rejected =
            evohime_tool_runtime::execution_policy_profiles::validate_program_name("node")
                .expect_err("interpreter remains denied");
        let direct = ToolOutcome::from_error(ToolError::InvalidInput {
            tool: "bash".into(),
            message: rejected.to_string(),
        });
        assert_eq!(direct.kind, Some(ToolFailureKind::InvalidInput));
        assert_eq!(
            direct.structured["error_code"],
            DIRECT_PROGRAM_REQUIRED_CODE
        );
        assert_eq!(direct.structured["retry_identical"], false);
        let schema = evohime_tool_runtime::builtin_input_schema("bash");
        let hint = recovery_hint(
            "bash",
            ToolFailureKind::InvalidInput,
            &direct.structured,
            &schema,
            "",
        );
        for expected in [
            "Не повторяй",
            "run_script",
            "существующего разрешённого",
            "interpreter",
            "workspace-relative script",
            "ScriptExecute",
            "не используй shell",
        ] {
            assert!(hint.contains(expected), "missing {expected}");
        }
        let missing = ToolOutcome::from_error(ToolError::InvalidInput {
            tool: "bash".into(),
            message: INVOCATION_REQUIRED_MESSAGE.into(),
        });
        assert_eq!(missing.structured["error_code"], INVOCATION_REQUIRED_CODE);
        let hint = recovery_hint(
            "bash",
            ToolFailureKind::InvalidInput,
            &missing.structured,
            &schema,
            "",
        );
        assert!(hint.contains("program или command"));
        assert!(hint.contains("args/timeout_ms"));
        let unrelated = ToolOutcome::from_error(ToolError::InvalidInput {
            tool: "bash".into(),
            message: "other invalid input".into(),
        });
        assert!(unrelated.structured.is_null());
    }

    #[test]
    fn recovery_hint_invalidinput_for_bash_points_to_filesystem_tools() {
        let hint = recovery_hint(
            "bash",
            ToolFailureKind::InvalidInput,
            &Value::Null,
            &json!({"type": "object", "properties": {"command": {"type": "string"}}}),
            "запустить процесс",
        );
        assert!(hint.contains("edit"));
        assert!(hint.contains("write"));
    }
}
