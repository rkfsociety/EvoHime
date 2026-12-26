//! App-private, bounded technical attempt summaries, independent of chat history.
//! Never accepts prompts, results, paths, credentials, conversation identifiers or tool arguments.
//! The existing numeric system log and chat exports remain separate.

use serde_json::{json, Value};
use std::collections::{BTreeMap, HashSet, VecDeque};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};
use std::time::Instant;

const MAX_RECORDS: usize = 64;
const MAX_RECORD_BYTES: u64 = 16 * 1024;
const MAX_TOOLS: usize = 48;
const MAX_MODEL_SLUGS: usize = 512;
const RETENTION_MS: u64 = 30 * 24 * 60 * 60 * 1000;
const DIRECTORY: &str = "developer-report-v1";
static STORE: Mutex<()> = Mutex::new(());
static ACTIVE: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());
static CATALOG: LazyLock<Mutex<BTreeMap<String, HashSet<String>>>> =
    LazyLock::new(|| Mutex::new(BTreeMap::new()));

fn now() -> u64 {
    evohime_core::task_memory::now_millis()
}
fn provider_known(s: &str) -> bool {
    matches!(s, "literouter" | "routmy" | "unorouter" | "deepseek")
}
fn effort_known(s: &str) -> bool {
    matches!(s, "auto" | "off" | "low" | "medium" | "high" | "max")
}
fn route_kind(s: &str) -> &str {
    // These are built-in model gateway adapter identifiers, never endpoints.
    evohime_model_gateway::providers::ProviderKind::parse(s).map_or("unknown", |kind| kind.as_str())
}
fn safe_slug(s: &str) -> bool {
    if s.is_empty()
        || s.len() > 120
        || !s.is_ascii()
        || s.starts_with('/')
        || s.contains("..")
        || s.contains("://")
        || !s.bytes().all(|b| {
            b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'/' | b':' | b'@' | b'+')
        })
    {
        return false;
    }
    let lower = s.to_ascii_lowercase();
    if lower.contains("bearer")
        || lower.contains("api_key")
        || lower.contains("apikey")
        || lower.contains("secret")
        || lower.contains("token")
        || lower.contains("private")
        || lower.contains("fine-tun")
        || lower.starts_with("ft:")
        || lower.contains("custom")
        || ["sk-", "ghp_", "gho_", "ghu_", "ghs_", "ghr_", "github_pat_"]
            .iter()
            .any(|prefix| lower.starts_with(*prefix))
    {
        return false;
    }
    if s.contains('@') && !s.ends_with("@free") {
        return false;
    }
    // Opaque credential-like segments are not model slugs.
    !s.split(['/', ':', '@'])
        .any(|segment| segment.len() >= 32 && segment.bytes().all(|b| b.is_ascii_alphanumeric()))
}

/// Observes only the provider-owned catalog already fetched by Android.
/// No additional network call, account identifier or credential is retained.
pub(super) fn observe_catalog(provider: &str, entries: &[evohime_model_gateway::ModelCatalogItem]) {
    if !provider_known(provider) {
        return;
    }
    let slugs = entries
        .iter()
        .map(|item| item.entry.id.as_str())
        .filter(|id| safe_slug(id))
        .take(MAX_MODEL_SLUGS)
        .map(str::to_owned)
        .collect();
    if let Ok(mut catalog) = CATALOG.lock() {
        catalog.insert(provider.to_owned(), slugs);
    }
}
fn catalog_model(provider: &str, model: &str) -> Option<String> {
    if !safe_slug(model) {
        return None;
    }
    CATALOG.lock().ok().and_then(|catalog| {
        catalog
            .get(provider)
            .filter(|slugs| slugs.contains(model))
            .map(|_| model.to_owned())
    })
}

#[derive(Default)]
struct ToolCounts {
    started: u64,
    ok: u64,
    error: u64,
    skipped: u64,
    restored: u64,
    limited: u64,
    measured: u64,
    duration_ms: u64,
}
impl ToolCounts {
    fn value(&self) -> Value {
        json!({"started":self.started,"ok":self.ok,"error":self.error,"skipped":self.skipped,
        "restored":self.restored,"limited":self.limited,"measured":self.measured,"duration_ms":self.duration_ms})
    }
}
#[derive(Default)]
struct Counters {
    model_attempts: u64,
    usage_reports: u64,
    cache_reports: u64,
    input: u64,
    output: u64,
    cached: u64,
    model_measured: u64,
    model_duration_ms: u64,
    omitted_tool_events: u64,
    tools: BTreeMap<String, ToolCounts>,
}
struct Record {
    started_at_ms: u64,
    core_version: String,
    provider: String,
    route: String,
    model: Option<String>,
    effort: String,
    state: &'static str,
    reason: &'static str,
    budget: Option<&'static str>,
    duration_ms: u64,
    counters: Counters,
}
impl Record {
    fn value(&self) -> Value {
        let c = &self.counters;
        let tools: serde_json::Map<String, Value> = c
            .tools
            .iter()
            .map(|(name, stats)| (name.clone(), stats.value()))
            .collect();
        json!({"started_at_ms":self.started_at_ms,"core_version":self.core_version,"duration_ms":self.duration_ms,"provider":self.provider,
            "route_adapter":self.route,"model":self.model,"model_source":if self.model.is_some(){"observed_catalog"}else{"withheld"},
            "requested_effort":self.effort,"state":self.state,"reason":self.reason,"budget_stop":self.budget,
            "model_attempts":c.model_attempts,"usage_reports":c.usage_reports,"usage_unknown":c.model_attempts.saturating_sub(c.usage_reports),
            "input_tokens":if c.usage_reports>0{Some(c.input)}else{None},"output_tokens":if c.usage_reports>0{Some(c.output)}else{None},
            "cache_reports":c.cache_reports,"cached_tokens":if c.cache_reports>0{Some(c.cached)}else{None},
            "model_measured":c.model_measured,"model_duration_ms":if c.model_measured>0{Some(c.model_duration_ms)}else{None},
            "omitted_tool_events":c.omitted_tool_events,"tools":tools})
    }
}
/// An attempt is not associated with a conversation in this store. The random
/// local filename is for concurrent atomic updates only; it is never exported.
pub(super) struct Recorder {
    path: PathBuf,
    record: Record,
    started: Instant,
    model_started: Option<Instant>,
    tool_started: VecDeque<(String, Instant)>,
    finished: bool,
}

fn scoped_name(name: &str) -> bool {
    let Some(token) = name
        .strip_prefix("attempt-")
        .and_then(|s| s.strip_suffix(".json").or_else(|| s.strip_suffix(".tmp")))
    else {
        return false;
    };
    token.len() == 36
        && token.bytes().enumerate().all(|(i, b)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                b == b'-'
            } else {
                b.is_ascii_hexdigit()
            }
        })
}
fn files(root: &Path) -> Result<Vec<PathBuf>, String> {
    let entries = match std::fs::read_dir(root.join(DIRECTORY)) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(_) => return Err("Report unavailable".into()),
    };
    let mut result = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|_| "Report unavailable")?;
        if entry
            .file_type()
            .map_err(|_| "Report unavailable")?
            .is_file()
            && entry.file_name().to_str().is_some_and(scoped_name)
        {
            result.push(entry.path());
        }
    }
    Ok(result)
}
fn read(path: &Path) -> Option<Value> {
    let mut file = std::fs::File::open(path).ok()?.take(MAX_RECORD_BYTES + 1);
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > MAX_RECORD_BYTES {
        return None;
    }
    serde_json::from_slice(&bytes).ok()
}
fn atomic_write(path: &Path, value: &Value) -> std::io::Result<()> {
    let bytes = serde_json::to_vec(value).map_err(std::io::Error::other)?;
    if bytes.len() as u64 > MAX_RECORD_BYTES {
        return Err(std::io::Error::other("report exceeds bound"));
    }
    let temporary = path.with_extension("tmp");
    let result = (|| {
        let mut file = std::fs::File::create(&temporary)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        std::fs::rename(&temporary, path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(temporary);
    }
    result
}
fn trim(root: &Path, reserve_slot: bool) -> Result<(), String> {
    let active = ACTIVE.lock().map_err(|_| "Report unavailable")?;
    let limit = now().saturating_sub(RETENTION_MS);
    let mut retained = Vec::new();
    for path in files(root)? {
        if path.extension().and_then(|s| s.to_str()) == Some("tmp") {
            // A writer holds STORE across the entire atomic rename. No live tmp here.
            let _ = std::fs::remove_file(path);
            continue;
        }
        let started = read(&path)
            .and_then(|row| row["started_at_ms"].as_u64())
            .unwrap_or(0);
        if started < limit && !active.contains(&path) {
            let _ = std::fs::remove_file(path);
        } else {
            retained.push((started, path));
        }
    }
    retained.sort_by_key(|row| row.0);
    let mut remaining = retained.len();
    let capacity = if reserve_slot {
        MAX_RECORDS - 1
    } else {
        MAX_RECORDS
    };
    for (_, path) in retained {
        if remaining <= capacity {
            break;
        }
        if !active.contains(&path) && std::fs::remove_file(path).is_ok() {
            remaining -= 1;
        }
    }
    Ok(())
}

impl Recorder {
    pub(super) fn begin(
        root: &Path,
        provider: &str,
        route: &str,
        model: &str,
        effort: &str,
    ) -> Option<Self> {
        let _lock = STORE.lock().ok()?;
        std::fs::create_dir_all(root.join(DIRECTORY)).ok()?;
        trim(root, true).ok()?;
        if files(root)
            .ok()?
            .iter()
            .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("json"))
            .count()
            >= MAX_RECORDS
        {
            return None;
        }
        let path = root
            .join(DIRECTORY)
            .join(format!("attempt-{}.json", uuid::Uuid::new_v4()));
        let record = Record {
            started_at_ms: now(),
            core_version: evohime_core::CoreVersion::current().to_string(),
            provider: if provider_known(provider) {
                provider.into()
            } else {
                "unknown".into()
            },
            route: route_kind(route).into(),
            model: catalog_model(provider, model),
            effort: if effort_known(effort) {
                effort.into()
            } else {
                "unknown".into()
            },
            state: "running",
            reason: "in_progress",
            budget: None,
            duration_ms: 0,
            counters: Counters::default(),
        };
        atomic_write(&path, &record.value()).ok()?;
        ACTIVE.lock().ok()?.push(path.clone());
        Some(Self {
            path,
            record,
            started: Instant::now(),
            model_started: None,
            tool_started: VecDeque::new(),
            finished: false,
        })
    }
    fn checkpoint(&mut self) {
        self.record.duration_ms =
            u64::try_from(self.started.elapsed().as_millis()).unwrap_or(u64::MAX);
        if let Ok(_lock) = STORE.lock() {
            // Clearing the store revokes existing recorder slots. Never recreate one.
            if self.path.is_file() {
                let _ = atomic_write(&self.path, &self.record.value());
            }
        }
    }
    pub(super) fn progress(&mut self, kind: &str, detail: &str) {
        let c = &mut self.record.counters;
        match kind {
            "usage_start" => {
                c.model_attempts = c.model_attempts.saturating_add(1);
                self.model_started = Some(Instant::now());
            }
            "usage" => {
                // Only numeric provider-reported fields. Missing data stays missing.
                if let Some(start) = self.model_started.take() {
                    c.model_measured = c.model_measured.saturating_add(1);
                    c.model_duration_ms = c.model_duration_ms.saturating_add(
                        u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX),
                    );
                    if let Ok(v) = serde_json::from_str::<Value>(detail) {
                        if let (Some(input), Some(output)) =
                            (v["prompt_tokens"].as_u64(), v["completion_tokens"].as_u64())
                        {
                            c.usage_reports = c.usage_reports.saturating_add(1);
                            c.input = c.input.saturating_add(input);
                            c.output = c.output.saturating_add(output);
                            if let Some(cache) = v["cache_read_input_tokens"]
                                .as_u64()
                                .filter(|n| *n <= input)
                            {
                                c.cache_reports = c.cache_reports.saturating_add(1);
                                c.cached = c.cached.saturating_add(cache);
                            }
                        }
                    }
                }
            }
            "tool_start" | "tool_ok" | "tool_error" | "tool_skipped" | "tool_restored"
            | "tool_limited" => {
                let name = super::mobile_tools::diagnostic_tool_name(detail).unwrap_or("unknown");
                if !c.tools.contains_key(name) && c.tools.len() >= MAX_TOOLS {
                    c.omitted_tool_events = c.omitted_tool_events.saturating_add(1);
                    return;
                }
                let stats = c.tools.entry(name.to_owned()).or_default();
                match kind {
                    "tool_start" => {
                        stats.started = stats.started.saturating_add(1);
                        if self.tool_started.len() < MAX_TOOLS {
                            self.tool_started
                                .push_back((name.to_owned(), Instant::now()));
                        }
                    }
                    "tool_ok" => stats.ok = stats.ok.saturating_add(1),
                    "tool_error" => stats.error = stats.error.saturating_add(1),
                    "tool_skipped" => stats.skipped = stats.skipped.saturating_add(1),
                    "tool_restored" => stats.restored = stats.restored.saturating_add(1),
                    "tool_limited" => stats.limited = stats.limited.saturating_add(1),
                    _ => {}
                }
                if matches!(kind, "tool_ok" | "tool_error" | "tool_limited") {
                    if let Some(i) = self.tool_started.iter().position(|(n, _)| n == name) {
                        if let Some((_, start)) = self.tool_started.remove(i) {
                            stats.measured = stats.measured.saturating_add(1);
                            stats.duration_ms = stats.duration_ms.saturating_add(
                                u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX),
                            );
                        }
                    }
                }
            }
            "budget" => {
                self.record.budget = match detail {
                    "rounds" => Some("rounds"),
                    "calls" => Some("calls"),
                    "output" => Some("output"),
                    "stalled" => Some("stalled"),
                    _ => Some("unknown"),
                };
            }
            _ => return,
        }
        self.checkpoint();
    }
    pub(super) fn finish(&mut self, state: &'static str, reason: &'static str) {
        self.record.state = state;
        self.record.reason = reason;
        self.finished = true;
        self.checkpoint();
    }
}
impl Drop for Recorder {
    fn drop(&mut self) {
        if !self.finished {
            self.finish("failed", "preflight_or_storage_failed");
        }
        if let Ok(mut active) = ACTIVE.lock() {
            active.retain(|p| p != &self.path);
        }
    }
}

const PROVIDER_REASONS: &[&str] = &[
    "provider_configuration",
    "image_preflight_rejected",
    "image_capability_stale",
    "all_models_exhausted",
    "provider_timeout",
    "provider_unreachable",
    "provider_quota_exhausted",
    "provider_rate_limited",
    "provider_model_not_found",
    "provider_auth_rejected",
    "provider_unavailable",
    "provider_request_rejected",
    "provider_stream",
    "provider_transport",
    "provider_api",
    "provider_context_length_exceeded",
];
pub(super) fn execution_reason(error: &str, outer_timeout: bool) -> &'static str {
    if outer_timeout || error == "Достигнут безопасный предел времени задачи"
    {
        return "task_timeout";
    }
    let code = error
        .strip_prefix("Ошибка провайдера: ")
        .or_else(|| error.strip_prefix("Image analysis failed: "));
    PROVIDER_REASONS
        .iter()
        .copied()
        .find(|candidate| Some(*candidate) == code)
        .unwrap_or("execution_failed")
}
fn one_of<'a>(value: &'a Value, choices: &[&str], fallback: &'a str) -> &'a str {
    value
        .as_str()
        .filter(|s| choices.contains(s))
        .unwrap_or(fallback)
}
fn number(value: &Value, key: &str) -> u64 {
    value[key].as_u64().unwrap_or(0)
}
fn sanitize(value: &Value, active: bool) -> Option<Value> {
    let started = value["started_at_ms"].as_u64()?;
    let state = one_of(
        &value["state"],
        &[
            "running",
            "completed",
            "partial",
            "awaiting_publication",
            "cancelled",
            "failed",
            "reused_saved_answer",
        ],
        "unknown",
    );
    let reason = if value["reason"]
        .as_str()
        .is_some_and(|s| PROVIDER_REASONS.contains(&s))
    {
        value["reason"].as_str().unwrap_or("unknown")
    } else {
        one_of(
            &value["reason"],
            &[
                "in_progress",
                "answer_saved",
                "partial_result",
                "publication_pending",
                "user_cancelled",
                "execution_failed",
                "task_timeout",
                "empty_response",
                "preflight_or_storage_failed",
                "saved_answer_reused",
            ],
            "unknown",
        )
    };
    let (state, reason) = if state == "running" && !active {
        ("interrupted", "process_stopped")
    } else {
        (state, reason)
    };
    let model = value["model"]
        .as_str()
        .filter(|s| value["model_source"] == "observed_catalog" && safe_slug(s));
    let provider = value["provider"]
        .as_str()
        .filter(|s| provider_known(s))
        .unwrap_or("unknown");
    let effort = value["requested_effort"]
        .as_str()
        .filter(|s| effort_known(s))
        .unwrap_or("unknown");
    let mut tools = serde_json::Map::new();
    if let Some(rows) = value["tools"].as_object() {
        for (name, row) in rows
            .iter()
            .filter(|(name, _)| {
                name.as_str() == "unknown"
                    || super::mobile_tools::diagnostic_tool_name(name)
                        .is_some_and(|known| known == name.as_str())
            })
            .take(MAX_TOOLS)
        {
            let mut stats = serde_json::Map::new();
            for key in [
                "started",
                "ok",
                "error",
                "skipped",
                "restored",
                "limited",
                "measured",
                "duration_ms",
            ] {
                stats.insert(key.into(), json!(number(row, key)));
            }
            tools.insert(name.clone(), Value::Object(stats));
        }
    }
    let attempts = number(value, "model_attempts");
    let usage = number(value, "usage_reports").min(attempts);
    let cache = number(value, "cache_reports").min(usage);
    let measured = number(value, "model_measured").min(attempts);
    let version = value["core_version"].as_str().filter(|s| {
        !s.is_empty() && s.len() <= 32 && s.bytes().all(|b| b.is_ascii_digit() || b == b'.')
    });
    Some(
        json!({"started_at_ms":started,"core_version":version,"duration_ms":number(value,"duration_ms"),"provider":provider,
        "route_adapter":route_kind(value["route_adapter"].as_str().unwrap_or("")),"model":model,"model_source":if model.is_some(){"observed_catalog"}else{"withheld"},"requested_effort":effort,
        "state":state,"reason":reason,"budget_stop":value["budget_stop"].as_str().filter(|s|matches!(*s,"rounds"|"calls"|"output"|"stalled"|"unknown")),
        "model_attempts":attempts,"usage_reports":usage,"usage_unknown":attempts.saturating_sub(usage),
        "input_tokens":if usage>0{value["input_tokens"].as_u64()}else{None},"output_tokens":if usage>0{value["output_tokens"].as_u64()}else{None},
        "cache_reports":cache,"cached_tokens":if cache>0{value["cached_tokens"].as_u64()}else{None},
        "model_measured":measured,"model_duration_ms":if measured>0{value["model_duration_ms"].as_u64()}else{None},"omitted_tool_events":number(value,"omitted_tool_events"),"tools":tools}),
    )
}
pub(super) fn export(root: &Path, since: u64) -> Result<Value, String> {
    let _lock = STORE.lock().map_err(|_| "Report unavailable")?;
    trim(root, false)?;
    let active = ACTIVE.lock().map_err(|_| "Report unavailable")?;
    let since = since.max(now().saturating_sub(RETENTION_MS));
    let mut records: Vec<_> = files(root)?
        .iter()
        .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("json"))
        .filter_map(|path| read(path).and_then(|row| sanitize(&row, active.contains(path))))
        .filter(|row| number(row, "started_at_ms") >= since)
        .collect();
    records.sort_by_key(|row| number(row, "started_at_ms"));
    if records.len() > MAX_RECORDS {
        records.drain(..records.len() - MAX_RECORDS);
    }
    Ok(
        json!({"schema_version":1,"scope":"foreground_chat_attempts","retention_days":30,"maximum_attempts":MAX_RECORDS,"since_utc_ms":since,"attempts":records}),
    )
}
pub(super) fn clear(root: &Path) -> Result<(), String> {
    let _lock = STORE.lock().map_err(|_| "Report unavailable")?;
    let directory = root.join(DIRECTORY);
    let entries = match std::fs::read_dir(&directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(_) => return Err("Report clear failed".into()),
    };
    for entry in entries {
        let entry = entry.map_err(|_| "Report clear failed")?;
        if entry
            .file_type()
            .map_err(|_| "Report clear failed")?
            .is_file()
            && entry.file_name().to_str().is_some_and(scoped_name)
        {
            std::fs::remove_file(entry.path()).map_err(|_| "Report clear failed")?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reports_ignore_raw_payloads_and_clear_revokes_active_writers() {
        let dir = tempfile::tempdir().expect("root");
        let mut r = Recorder::begin(
            dir.path(),
            "routmy",
            "openai-compatible",
            "sk-private-secret",
            "high",
        )
        .expect("attempt");
        r.progress("usage_start", "private prompt");
        r.progress(
            "usage",
            "{\"prompt_tokens\":10,\"completion_tokens\":4,\"content\":\"private response\"}",
        );
        r.progress("tool_start", "github_read_file_range||private/path");
        r.progress("tool_ok", "github_read_file_range||private/path");
        r.progress("tool_start", "unknown_credential_abc");
        let before = export(dir.path(), 0).expect("report");
        assert_eq!(before["attempts"][0]["model"], Value::Null);
        assert_eq!(before["attempts"][0]["input_tokens"], 10);
        assert_eq!(
            before["attempts"][0]["tools"]["github_read_file_range"]["ok"],
            1
        );
        assert_eq!(before["attempts"][0]["tools"]["unknown"]["started"], 1);
        let encoded = before.to_string();
        for secret in [
            "private prompt",
            "private response",
            "private/path",
            "unknown_credential_abc",
            "sk-private-secret",
        ] {
            assert!(!encoded.contains(secret));
        }
        clear(dir.path()).expect("clear");
        let mut newer =
            Recorder::begin(dir.path(), "routmy", "openai_compatible", "unknown", "auto")
                .expect("new attempt");
        r.finish("completed", "answer_saved");
        drop(r);
        newer.finish("cancelled", "user_cancelled");
        drop(newer);
        let attempts = export(dir.path(), 0).expect("report");
        assert_eq!(attempts["attempts"].as_array().expect("list").len(), 1);
        assert_eq!(attempts["attempts"][0]["state"], "cancelled");
    }
    #[test]
    fn only_observed_safe_catalog_model_is_retained() {
        let catalog = [evohime_model_gateway::ModelCatalogItem {
            entry: evohime_model_gateway::ModelCatalogEntry {
                id: "deepseek-chat".into(),
                context_tokens: None,
                max_output_tokens: None,
            },
            free_hint: false,
            image_input: Default::default(),
        }];
        observe_catalog("deepseek", &catalog);
        assert_eq!(
            catalog_model("deepseek", "deepseek-chat").as_deref(),
            Some("deepseek-chat")
        );
        assert!(catalog_model("routmy", "deepseek-chat").is_none());
        assert!(catalog_model("deepseek", "custom-private-model").is_none());
    }
    #[tokio::test]
    async fn report_survives_real_chat_deletion() {
        let dir = tempfile::tempdir().expect("root");
        let chat = "android-chat-00000000-0000-4000-8000-000000000001";
        let journal =
            evohime_core::EventJournal::open(dir.path().join("evohime.db")).expect("journal");
        journal
            .accept_hive_agent_turn(chat, "android-local", "turn-1", "private prompt")
            .await
            .expect("admit");
        let mut r = Recorder::begin(dir.path(), "routmy", "openai_compatible", "unknown", "auto")
            .expect("report");
        r.progress("usage_start", "private prompt");
        r.finish("completed", "answer_saved");
        drop(r);
        drop(journal);
        crate::delete_android_chat(dir.path(), chat).expect("delete");
        let rows = crate::mobile_history::rows(dir.path(), chat, false).expect("history");
        assert!(rows.is_empty());
        let report = export(dir.path(), 0).expect("report");
        assert_eq!(report["attempts"].as_array().expect("list").len(), 1);
        assert!(!report.to_string().contains(chat));
        assert!(!report.to_string().contains("private prompt"));
    }
    #[test]
    fn user_period_excludes_older_records() {
        let dir = tempfile::tempdir().expect("root");
        let mut r = Recorder::begin(
            dir.path(),
            "deepseek",
            "openai_compatible",
            "deepseek-chat",
            "off",
        )
        .expect("attempt");
        r.record.started_at_ms = now().saturating_sub(2 * 60 * 60 * 1000);
        r.finish("completed", "answer_saved");
        drop(r);
        assert_eq!(
            export(dir.path(), now().saturating_sub(60 * 60 * 1000)).expect("report")["attempts"],
            json!([])
        );
        assert_eq!(
            export(dir.path(), 0).expect("report")["attempts"]
                .as_array()
                .expect("list")
                .len(),
            1
        );
    }
    #[test]
    fn reconstruction_marks_abandoned_and_never_reexports_unknown_fields() {
        let value = json!({"started_at_ms":10,"state":"running","reason":"in_progress","provider":"routmy",
            "model":"private","model_source":"unverified","requested_effort":"auto","tools":{"private_secret":{"started":1}},
            "prompt":"private prompt","response":"private response","chat_id":"private id"});
        let result = sanitize(&value, false).expect("projection");
        assert_eq!(result["state"], "interrupted");
        assert_eq!(result["reason"], "process_stopped");
        assert_eq!(result["model"], Value::Null);
        assert_eq!(result["tools"], json!({}));
        assert!(!result.to_string().contains("private"));
        assert!(!safe_slug("https://example.test/model"));
        assert!(!safe_slug("sk-credential"));
        assert!(safe_slug("qwen/qwen4-35b:free"));
        assert_eq!(
            execution_reason("Ошибка провайдера: provider_rate_limited", false),
            "provider_rate_limited"
        );
        assert_eq!(
            execution_reason("Ошибка провайдера: private data", false),
            "execution_failed"
        );
        assert_eq!(execution_reason("private data", true), "task_timeout");
    }
}
