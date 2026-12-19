//! User-started, local-only observation of explicitly selected Windows windows.
use crate::module_registry::ModuleRegistry;
use chrono::{Local, TimeZone};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::{HashMap, HashSet},
    path::{Component, Path, PathBuf},
    sync::OnceLock,
};
use tokio::sync::Mutex;

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Selection {
    scope: String,
    windows: Vec<String>,
    excluded_windows: Vec<String>,
    excluded_apps: Vec<String>,
    profiles: HashMap<String, String>,
    project: Option<PathBuf>,
    project_file: Option<PathBuf>,
    watch_files: bool,
    visual: bool,
}

#[derive(Clone)]
struct Window {
    target: Value,
    app: String,
    profile: String,
}

#[derive(Clone, Serialize, Deserialize)]
struct Entry {
    start: u64,
    end: u64,
    app: String,
    kind: String,
    evidence: String,
    count: u32,
}

#[derive(Default)]
struct State {
    generation: u64,
    cancel: Option<tokio_util::sync::CancellationToken>,
    selection: Option<Selection>,
    windows: Vec<Window>,
    paused: bool,
    status: String,
    entries: Vec<Entry>,
    pending: HashMap<PathBuf, (u64, u64, String)>,
    last_visual: HashMap<String, u64>,
    hooks: bool,
    recovery_attempted: bool,
}

fn state() -> &'static Mutex<State> {
    static STATE: OnceLock<Mutex<State>> = OnceLock::new();
    STATE.get_or_init(|| {
        Mutex::new(State {
            entries: load_history(),
            status: "stopped".into(),
            ..State::default()
        })
    })
}
fn observing(s: &State) -> bool {
    s.selection.is_some() && !s.paused && s.hooks
}

fn now() -> u64 {
    chrono::Utc::now().timestamp_millis().max(0) as u64
}
fn history_path() -> PathBuf {
    crate::export::local_data_dir().join("activity-observation.json")
}
fn load_history() -> Vec<Entry> {
    std::fs::read(history_path())
        .ok()
        .and_then(|b| serde_json::from_slice::<Vec<Entry>>(&b).ok())
        .unwrap_or_default()
}
fn save_history(entries: &[Entry]) -> Result<(), String> {
    let path = history_path();
    std::fs::create_dir_all(path.parent().ok_or("history_unavailable")?)
        .map_err(|_| "history_unavailable")?;
    let tmp = path.with_extension("tmp");
    let bytes = serde_json::to_vec(entries).map_err(|_| "history_unavailable")?;
    std::fs::write(&tmp, bytes).map_err(|_| "history_unavailable")?;
    std::fs::rename(tmp, path).map_err(|_| "history_unavailable".into())
}

fn hwnd(v: &Value) -> &str {
    v["hwnd"].as_str().unwrap_or_default()
}
fn same_window(a: &Value, b: &Value) -> bool {
    !hwnd(a).is_empty()
        && hwnd(a) == hwnd(b)
        && a["pid"] == b["pid"]
        && a["process_start_filetime"] == b["process_start_filetime"]
        && a["thread_id"] == b["thread_id"]
}
fn safe_app(name: &str) -> String {
    let safe: String = name
        .chars()
        .filter(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_' | '.'))
        .take(80)
        .collect();
    if safe.is_empty() {
        "Приложение".into()
    } else {
        safe
    }
}
fn sensitive_title(title: &str) -> bool {
    let text = title.to_lowercase();
    [
        "password",
        "sign in",
        "sign-in",
        "log in",
        "login",
        "authentication",
        "пароль",
        "вход",
        "код подтверждения",
        "двухфактор",
    ]
    .iter()
    .any(|s| text.contains(s))
}
fn destination(root: &Path, file: &Path) -> Result<PathBuf, String> {
    if file.extension().and_then(|s| s.to_str()) != Some("md")
        || file
            .components()
            .any(|c| !matches!(c, Component::Normal(n) if !n.to_string_lossy().starts_with('.')))
    {
        return Err("invalid_destination".into());
    }
    let root = root.canonicalize().map_err(|_| "invalid_destination")?;
    let path = root.join(file);
    if path.is_symlink()
        || !path
            .parent()
            .and_then(|p| p.canonicalize().ok())
            .is_some_and(|p| p.starts_with(&root))
        || (path.exists() && !path.canonicalize().is_ok_and(|p| p.starts_with(&root)))
    {
        return Err("invalid_destination".into());
    }
    Ok(path)
}

fn label(kind: &str, profile: &str) -> &'static str {
    match (kind, profile) {
        ("foreground", _) => "Активировано окно",
        ("shown", _) => "Показан элемент интерфейса",
        ("hidden", _) => "Скрыт элемент интерфейса",
        ("focus", _) => "Изменился фокус элемента",
        ("state", _) => "Изменилось состояние элемента",
        ("save_dialog", _) => "Показано окно сохранения",
        ("open_dialog", _) => "Показано окно открытия",
        ("file", _) => "Запись файла на диск подтверждена",
        ("changed", "browser") => "Изменился интерфейс браузера",
        ("changed", "cad") => "Изменился интерфейс САПР",
        ("changed", "game") => "Изменился интерфейс игры",
        ("changed", _) => "Изменился интерфейс",
        _ => "Нет достаточных данных для подтверждения результата",
    }
}

// Only fixed descriptions and process basenames reach the journal.
fn record(s: &mut State, app: &str, kind: &str, evidence: &str, profile: &str, time: u64) {
    let description = label(kind, profile);
    let app = safe_app(app);
    let mut grouped = false;
    if let Some(last) = s.entries.last_mut() {
        if last.app == app
            && last.evidence == evidence
            && time.saturating_sub(last.end) <= 10_000
            && (last.kind.split(" · ").any(|part| part == description)
                || last.kind.matches(" · ").count() < 2)
        {
            let repeated = last.kind.split(" · ").any(|part| part == description);
            if !repeated {
                last.kind.push_str(" · ");
                last.kind.push_str(description);
            }
            last.end = time;
            last.count = last.count.saturating_add(1);
            if repeated {
                if save_history(&s.entries).is_err() {
                    s.status = "history_unavailable".into();
                }
                return;
            }
            grouped = true;
        }
    }
    if !grouped {
        s.entries.push(Entry {
            start: time,
            end: time,
            app,
            kind: description.into(),
            evidence: evidence.into(),
            count: 1,
        });
    }
    if s.entries.len() > 2000 {
        s.entries.drain(..s.entries.len() - 2000);
    }
    if save_history(&s.entries).is_err() {
        s.status = "history_unavailable".into();
    }
    if let Some(config) = &s.selection {
        if let (Some(root), Some(file)) = (&config.project, &config.project_file) {
            if let Ok(path) = destination(root, file) {
                let date = Local
                    .timestamp_millis_opt(time as i64)
                    .single()
                    .map(|d| d.format("%Y-%m-%d %H:%M:%S").to_string())
                    .unwrap_or_default();
                use std::io::Write;
                let line = format!(
                    "\n- {date} · {} · {description} · {evidence}\n",
                    safe_app(s.entries.last().map(|e| e.app.as_str()).unwrap_or_default())
                );
                if std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(path)
                    .and_then(|mut f| f.write_all(line.as_bytes()))
                    .is_err()
                {
                    s.status = "project_write_failed".into();
                }
            }
        }
    }
}

fn projection(s: &State) -> Value {
    json!({"active":s.selection.is_some(),"paused":s.paused,"status":s.status,
        "entries":s.entries.iter().rev().take(100).collect::<Vec<_>>(),
        "scope":s.selection.as_ref().map(|c| &c.scope)})
}

async fn service(registry: &ModuleRegistry, payload: Value) -> Result<Value, String> {
    use crate::logging::{write_activity_failure, ActivityStage};
    use evohime_service_contract::ServiceErrorCode;
    let stage = match payload["operation"].as_str() {
        Some("list") => Some(ActivityStage::List),
        Some("start") => Some(ActivityStage::Start),
        Some("poll") => Some(ActivityStage::Poll),
        Some("stop") => Some(ActivityStage::Stop),
        _ => None,
    };
    let retry_list = matches!(stage, Some(ActivityStage::List));
    let result = registry
        .desktop_read_detailed("computer_use.passive_events", payload.clone())
        .await;
    // Listing is read-only and can safely open a fresh transport after an I/O failure.
    let result = match result {
        Err(error) if retry_list && error.code == ServiceErrorCode::Unavailable => {
            registry
                .desktop_read_detailed("computer_use.passive_events", payload)
                .await
        }
        result => result,
    };
    match result {
        Ok(value) => Ok(value),
        Err(error) => {
            if let Some(stage) = stage {
                write_activity_failure(stage, &error);
            }
            Err(if error.code == ServiceErrorCode::Unavailable {
                "desktop_observation_unavailable"
            } else {
                "desktop_observation_failed"
            }
            .into())
        }
    }
}

/// Lists process names with visible windows without exposing window titles.
pub(crate) async fn observation_apps(registry: &ModuleRegistry) -> Result<Value, String> {
    let list = service(registry, json!({"operation":"list"})).await?;
    summarize_windows(&list)
}

fn window_id(target: &Value) -> String {
    use sha2::{Digest, Sha256};
    hex::encode(Sha256::digest(target.to_string().as_bytes()))
}

pub(crate) async fn approved_target(
    registry: &ModuleRegistry,
    input: &Value,
) -> Result<Value, String> {
    let list = service(registry, json!({"operation":"list"})).await?;
    let windows = list["windows"]
        .as_array()
        .ok_or("desktop_observation_failed")?;
    let mut matches = windows.iter().filter(|w| {
        w["target"]["pid"] == input["pid"]
            && input["window_id"] == window_id(&w["target"])
            && w["app"]
                .as_str()
                .is_some_and(|a| input["app"] == safe_app(a))
            && w["title"].as_str().is_some_and(|t| !sensitive_title(t))
    });
    let current = matches.next().ok_or("desktop_target_changed")?;
    if matches.next().is_some() {
        return Err("desktop_ambiguous_window".into());
    }
    Ok(current["target"].clone())
}

fn summarize_windows(list: &Value) -> Result<Value, String> {
    let entries = list["windows"]
        .as_array()
        .ok_or("desktop_observation_failed")?;
    let mut windows = Vec::new();
    let mut apps = Vec::new();
    let mut incomplete = list["truncated"] != false;
    for entry in entries {
        let target = &entry["target"];
        let Some((app, pid)) = entry["app"]
            .as_str()
            .zip(target["pid"].as_u64())
            .filter(|(_, pid)| (1..=u64::from(u32::MAX)).contains(pid))
        else {
            incomplete = true;
            continue;
        };
        if sensitive_title(entry["title"].as_str().unwrap_or_default()) {
            incomplete = true;
            continue;
        }
        let app = safe_app(app);
        let bounds = &target["bounds"];
        windows.push(json!({
            "app": app, "pid": pid, "window_id":window_id(target), "foreground": entry["foreground"].as_bool(),
            "bounds": {"left":bounds["left"].as_i64(),"top":bounds["top"].as_i64(),
                "right":bounds["right"].as_i64(),"bottom":bounds["bottom"].as_i64()}
        }));
        apps.push(app);
    }
    apps.sort();
    apps.dedup();
    Ok(json!({"processes":apps,"windows":windows,"truncated":incomplete}))
}

pub(crate) async fn command(operation: &str, settings: &str, registry: &ModuleRegistry) -> Value {
    if operation == "activity.list" {
        return match service(registry, json!({"operation":"list"})).await {
            Ok(list) => {
                let windows: Vec<_> = list["windows"].as_array().into_iter().flatten().map(|w| {
                    let title = w["title"].as_str().unwrap_or_default();
                    json!({"target":{"hwnd":hwnd(&w["target"])},"app":safe_app(w["app"].as_str().unwrap_or_default()),
                        "title":if sensitive_title(title) { "Окно входа" } else { title },
                        "excluded":sensitive_title(title)})
                }).collect();
                json!({"windows":windows,"truncated":list["truncated"]})
            }
            Err(_) => json!({"status":"desktop_unavailable","windows":[]}),
        };
    }
    let mut s = state().lock().await;
    match operation {
        "activity.status" => {}
        "activity.stop" | "activity.pause" => {
            s.generation = s.generation.wrapping_add(1);
            if let Some(cancel) = s.cancel.take() {
                cancel.cancel();
            }
            if s.hooks {
                if service(registry, json!({"operation":"stop"}))
                    .await
                    .is_err()
                {
                    s.paused = true;
                    s.status = "stop_unconfirmed".into();
                    return projection(&s);
                }
                s.hooks = false;
            }
            s.pending.clear();
            if operation == "activity.stop" {
                s.selection = None;
                s.windows.clear();
                s.paused = false;
                s.status = "stopped".into();
            } else if s.selection.is_some() {
                s.paused = true;
                s.status = "paused".into();
            }
        }
        "activity.delete" => {
            if settings != "confirmed" {
                return json!({"status":"confirmation_required"});
            }
            if s.selection.is_some() && !s.paused {
                return json!({"status":"pause_before_delete"});
            }
            if save_history(&[]).is_err() {
                return json!({"status":"history_unavailable"});
            }
            s.entries.clear();
        }
        "activity.start" | "activity.resume" => {
            if (operation == "activity.start" && s.selection.is_some())
                || (operation == "activity.resume" && !s.paused)
            {
                return json!({"status":"invalid_scope"});
            }
            let config = if operation == "activity.resume" {
                s.selection.clone()
            } else {
                serde_json::from_str::<Selection>(settings).ok()
            };
            let Some(config) = config else {
                return json!({"status":"invalid_scope"});
            };
            if !matches!(config.scope.as_str(), "one" | "multiple" | "switches")
                || config.windows.is_empty()
                || config.windows.len() > 16
                || (config.scope == "one" && config.windows.len() != 1)
                || config.windows.iter().collect::<HashSet<_>>().len() != config.windows.len()
                || config
                    .profiles
                    .values()
                    .any(|p| !matches!(p.as_str(), "general" | "browser" | "cad" | "game"))
                || config.project.is_some() != config.project_file.is_some()
                || (config.watch_files && config.project.is_none())
                || config
                    .project
                    .as_ref()
                    .zip(config.project_file.as_ref())
                    .is_some_and(|(r, f)| destination(r, f).is_err())
            {
                return json!({"status":"invalid_scope"});
            }
            let list = match service(registry, json!({"operation":"list"})).await {
                Ok(v) => v,
                Err(_) => return json!({"status":"desktop_unavailable"}),
            };
            let mut windows = Vec::new();
            for id in &config.windows {
                let found = list["windows"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .find(|w| hwnd(&w["target"]) == id);
                let Some(w) = found else {
                    return json!({"status":"window_unavailable"});
                };
                if sensitive_title(w["title"].as_str().unwrap_or_default()) {
                    return json!({"status":"excluded_window"});
                }
                let app = safe_app(w["app"].as_str().unwrap_or_default());
                if config.excluded_windows.contains(id)
                    || config
                        .excluded_apps
                        .iter()
                        .any(|a| a.eq_ignore_ascii_case(&app))
                {
                    return json!({"status":"excluded_window"});
                }
                if operation == "activity.resume"
                    && !s
                        .windows
                        .iter()
                        .any(|old| same_window(&old.target, &w["target"]))
                {
                    return json!({"status":"window_unavailable"});
                }
                windows.push(Window {
                    target: w["target"].clone(),
                    app,
                    profile: config
                        .profiles
                        .get(id)
                        .cloned()
                        .unwrap_or_else(|| "general".into()),
                });
            }
            let targets: Vec<_> = windows.iter().map(|w| w.target.clone()).collect();
            if service(registry, json!({"operation":"start","mode":config.scope,"targets":targets,"excluded":config.excluded_windows})).await.is_err() {
                return json!({"status":"desktop_unavailable"});
            }
            s.selection = Some(config);
            s.generation = s.generation.wrapping_add(1);
            s.cancel = Some(tokio_util::sync::CancellationToken::new());
            s.windows = windows;
            s.paused = false;
            s.hooks = true;
            s.recovery_attempted = false;
            s.status = "watching".into();
            s.pending.clear();
            s.last_visual.clear();
        }
        _ => return json!({"status":"invalid_operation"}),
    }
    projection(&s)
}

fn classify_event(event: &str, sample: Option<&Value>) -> (&'static str, &'static str) {
    if event == "scope_left" {
        return ("gap", "outside_scope");
    }
    if event == "shown" {
        if let Some(nodes) = sample.and_then(|v| v["nodes"].as_array()) {
            for node in nodes {
                if node["control_type"] != 50032 {
                    continue;
                }
                let name = node["name"]
                    .as_str()
                    .unwrap_or_default()
                    .trim()
                    .to_lowercase();
                if matches!(
                    name.as_str(),
                    "save as" | "save" | "сохранить как" | "сохранить"
                ) {
                    return ("save_dialog", "observed");
                }
                if matches!(name.as_str(), "open" | "открыть") {
                    return ("open_dialog", "observed");
                }
            }
        }
    }
    match event {
        "foreground" => ("foreground", "observed"),
        "shown" => ("shown", "observed"),
        "hidden" => ("hidden", "observed"),
        "focus" => ("focus", "observed"),
        "state" => ("state", "observed"),
        "changed" if sample.is_some() => ("changed", "observed"),
        _ => ("gap", "unavailable"),
    }
}

fn allowed_file(root: &Path, path: &Path, output: Option<&Path>) -> bool {
    let Ok(relative) = path.strip_prefix(root) else {
        return false;
    };
    if relative.as_os_str().is_empty()
        || relative.components().any(|c| {
            !matches!(c, Component::Normal(n) if !n.to_string_lossy().starts_with('.')
            && !["password", "passwd", "secret", "token", "credential", "парол", "код входа"]
                .iter().any(|s| n.to_string_lossy().to_lowercase().contains(s)))
        })
    {
        return false;
    }
    if output.is_some_and(|p| p == path) {
        return false;
    }
    matches!(
        path.extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase)
            .as_deref(),
        Some(
            "txt"
                | "md"
                | "pdf"
                | "docx"
                | "xlsx"
                | "csv"
                | "json"
                | "rs"
                | "py"
                | "js"
                | "ts"
                | "tsx"
                | "dwg"
                | "cdw"
                | "frw"
                | "m3d"
                | "a3d"
                | "sldprt"
                | "sldasm"
                | "step"
                | "stp"
        )
    )
}

/// Returns only the explicitly authorized project directory for the existing file watcher.
#[cfg(windows)]
pub(crate) async fn watch_root() -> Option<PathBuf> {
    let s = state().lock().await;
    if s.paused {
        return None;
    }
    s.selection
        .as_ref()
        .filter(|c| c.watch_files)?
        .project
        .as_ref()?
        .canonicalize()
        .ok()
}

pub(crate) async fn file_changed(root: &Path, path: &Path, kind: &str) {
    let mut s = state().lock().await;
    let Some(c) = s.selection.as_ref().filter(|_| !s.paused) else {
        return;
    };
    let Some(project) = c.project.as_ref().filter(|_| c.watch_files) else {
        return;
    };
    if project.canonicalize().ok().as_deref() != Some(root) {
        return;
    }
    let output = c
        .project_file
        .as_ref()
        .and_then(|f| destination(project, f).ok());
    if kind == "overflow" {
        record(
            &mut s,
            "Файловая система",
            "gap",
            "watch_overflow",
            "general",
            now(),
        );
    } else if matches!(kind, "added" | "modified" | "renamed_to")
        && allowed_file(root, path, output.as_deref())
    {
        if s.pending.len() >= 64 && !s.pending.contains_key(path) {
            record(
                &mut s,
                "Файловая система",
                "gap",
                "watch_overflow",
                "general",
                now(),
            );
            return;
        }
        s.pending
            .insert(path.to_path_buf(), (now(), 0, String::new()));
    }
}

fn file_signature(path: &Path, root: &Path) -> Option<String> {
    let canonical = path.canonicalize().ok()?;
    if !canonical.starts_with(root) || path.is_symlink() {
        return None;
    }
    let m = canonical.metadata().ok()?;
    if !m.is_file() || m.len() > 16 * 1024 * 1024 {
        return None;
    }
    let modified = m
        .modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_millis();
    use sha2::{Digest, Sha256};
    use std::io::Read;
    let mut file = std::fs::File::open(canonical).ok()?;
    let mut hash = Sha256::new();
    let mut buffer = [0u8; 8192];
    let mut remaining = 16 * 1024 * 1024 + 1;
    loop {
        let count = file.read(&mut buffer).ok()?;
        if count == 0 {
            break;
        }
        if count >= remaining {
            return None;
        }
        remaining -= count;
        hash.update(&buffer[..count]);
    }
    Some(format!(
        "{}:{modified}:{}",
        m.len(),
        hex::encode(hash.finalize())
    ))
}
fn confirmed_file(previous: &str, current: &str) -> bool {
    !previous.is_empty() && previous == current
}

struct PollGuard;
static POLLING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn recovery_targets(windows: &[Window], list: &Value) -> Option<Vec<Value>> {
    let candidates = list["windows"].as_array()?;
    windows
        .iter()
        .map(|window| {
            let candidate = candidates.iter().find(|candidate| {
                same_window(&window.target, &candidate["target"])
                    && safe_app(candidate["app"].as_str().unwrap_or_default()) == window.app
                    && !sensitive_title(candidate["title"].as_str().unwrap_or_default())
            })?;
            Some(candidate["target"].clone())
        })
        .collect()
}

// Called with the state locked so a concurrent pause cannot race with reactivation.
async fn recover_observation(registry: &ModuleRegistry, s: &State) -> bool {
    let Some(config) = &s.selection else {
        return false;
    };
    if s.paused || !s.hooks || s.windows.is_empty() {
        return false;
    }
    if service(registry, json!({"operation":"stop"}))
        .await
        .is_err()
    {
        return false;
    }
    let Ok(list) = service(registry, json!({"operation":"list"})).await else {
        return false;
    };
    let Some(targets) = recovery_targets(&s.windows, &list) else {
        return false;
    };
    service(
        registry,
        json!({"operation":"start","mode":config.scope,"targets":targets,"excluded":config.excluded_windows}),
    )
    .await
    .is_ok()
}

impl Drop for PollGuard {
    fn drop(&mut self) {
        POLLING.store(false, std::sync::atomic::Ordering::Release);
    }
}

pub(crate) async fn poll(registry: &ModuleRegistry) {
    use std::sync::atomic::Ordering;
    if POLLING
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return;
    }
    let _guard = PollGuard;
    let (generation, cancel) = {
        let Ok(s) = state().try_lock() else {
            return;
        };
        if !observing(&s) {
            return;
        }
        let Some(cancel) = s.cancel.clone() else {
            return;
        };
        (s.generation, cancel)
    };
    tokio::select! {
        biased;
        _ = cancel.cancelled() => {},
        _ = poll_inner(registry, generation) => {},
    }
}

async fn poll_inner(registry: &ModuleRegistry, generation: u64) {
    let events = service(registry, json!({"operation":"poll"})).await;
    let events = match events {
        Ok(v) => v,
        Err(error) => {
            let mut s = state().lock().await;
            if s.generation != generation {
                return;
            }
            if error == "desktop_observation_unavailable" && !s.recovery_attempted {
                s.recovery_attempted = true;
                if recover_observation(registry, &s).await {
                    record(
                        &mut s,
                        "Ева",
                        "gap",
                        "desktop_unavailable",
                        "general",
                        now(),
                    );
                    return;
                }
            }
            let stopped = service(registry, json!({"operation":"stop"})).await.is_ok();
            s.status = if stopped {
                "desktop_unavailable"
            } else {
                "stop_unconfirmed"
            }
            .into();
            s.paused = true;
            s.hooks = !stopped;
            record(
                &mut s,
                "Ева",
                "gap",
                "desktop_unavailable",
                "general",
                now(),
            );
            return;
        }
    };
    let list = if events["events"].as_array().is_some_and(|v| !v.is_empty()) {
        service(registry, json!({"operation":"list"})).await.ok()
    } else {
        None
    };
    {
        let mut s = state().lock().await;
        if s.generation != generation || !observing(&s) {
            return;
        }
        if events["dropped"].as_u64().unwrap_or_default() > 0 {
            record(&mut s, "Ева", "gap", "events_dropped", "general", now());
        }
    }
    let mut handled = HashSet::new();
    let mut samples = 0usize;
    for event in events["events"].as_array().into_iter().flatten() {
        let kind = event["kind"].as_str().unwrap_or_default();
        let (w, switches, visual) = {
            let mut s = state().lock().await;
            if s.generation != generation || !observing(&s) {
                return;
            }
            if kind == "scope_left" {
                record(&mut s, "Ева", "gap", "outside_scope", "general", now());
                continue;
            }
            let Some(index) = event["target"]
                .as_u64()
                .and_then(|i| usize::try_from(i).ok())
            else {
                continue;
            };
            if !handled.insert((index, kind.to_owned())) {
                continue;
            }
            let Some(w) = s.windows.get(index).cloned() else {
                continue;
            };
            let switches = s.selection.as_ref().is_some_and(|c| c.scope == "switches");
            let visual = s.selection.as_ref().is_some_and(|c| c.visual);
            (w, switches, visual)
        };
        let event_hwnd = event["hwnd"].as_str().unwrap_or_default();
        let current = list
            .as_ref()
            .and_then(|v| v["windows"].as_array())
            .and_then(|v| {
                v.iter().find(|c| {
                    let target = &c["target"];
                    !sensitive_title(c["title"].as_str().unwrap_or_default())
                        && if switches || hwnd(target) == event_hwnd {
                            hwnd(target) == event_hwnd
                                && target["pid"] == w.target["pid"]
                                && target["process_start_filetime"]
                                    == w.target["process_start_filetime"]
                        } else {
                            same_window(&w.target, target)
                        }
                })
            })
            .map(|c| c["target"].clone());
        if current.is_none() {
            let mut s = state().lock().await;
            if s.generation != generation || !observing(&s) {
                return;
            }
            record(
                &mut s,
                &w.app,
                "gap",
                "window_unavailable",
                &w.profile,
                now(),
            );
            continue;
        }
        if samples >= 4 {
            let mut s = state().lock().await;
            if s.generation != generation || !observing(&s) {
                return;
            }
            record(
                &mut s,
                "Ева",
                "gap",
                "sample_budget_exceeded",
                "general",
                now(),
            );
            break;
        }
        let sample = if matches!(kind, "shown" | "changed" | "foreground") {
            samples += 1;
            if let Some(target) = current.as_ref() {
                registry
                    .desktop_read("computer_use.observe_window", target.clone())
                    .await
                    .ok()
                    .filter(|v| v["nodes"].as_array().is_some_and(|n| n.len() > 1))
            } else {
                None
            }
        } else {
            None
        };
        let capture =
            if visual && sample.is_none() && matches!(kind, "shown" | "changed" | "foreground") {
                let mut s = state().lock().await;
                if s.generation != generation || !observing(&s) {
                    return;
                }
                let key = hwnd(&w.target).to_owned();
                let due = now().saturating_sub(*s.last_visual.get(&key).unwrap_or(&0)) >= 30_000;
                if due {
                    s.last_visual.insert(key, now());
                }
                due
            } else {
                false
            };
        let visual_kind = if capture {
            if let Some(target) = current.as_ref() {
                crate::local_observation::passive_visual(target).await
            } else {
                None
            }
        } else {
            None
        };
        let (classified, evidence) = if let Some(kind) = visual_kind {
            (kind, "observed_visual")
        } else {
            classify_event(kind, sample.as_ref())
        };
        let mut s = state().lock().await;
        if s.generation != generation || !observing(&s) {
            return;
        }
        record(&mut s, &w.app, classified, evidence, &w.profile, now());
        if sample.is_none() && visual_kind.is_none() && matches!(kind, "shown" | "foreground") {
            record(&mut s, &w.app, "gap", "ui_unavailable", &w.profile, now());
        }
    }
    let (root, pending) = {
        let s = state().lock().await;
        if s.generation != generation || !observing(&s) {
            return;
        }
        let root = s
            .selection
            .as_ref()
            .and_then(|c| c.project.as_ref())
            .and_then(|r| r.canonicalize().ok());
        (
            root,
            s.pending
                .iter()
                .take(8)
                .map(|(p, v)| (p.clone(), v.clone()))
                .collect::<Vec<_>>(),
        )
    };
    if let Some(root) = root {
        for (path, pending_at) in pending {
            let time = now();
            if time.saturating_sub(pending_at.0) < 2000 {
                continue;
            }
            let file = path.clone();
            let directory = root.clone();
            let sig = tokio::task::spawn_blocking(move || file_signature(&file, &directory))
                .await
                .ok()
                .flatten();
            let mut s = state().lock().await;
            if s.generation != generation || !observing(&s) {
                return;
            }
            if s.pending.get(&path) != Some(&pending_at) {
                continue;
            }
            let Some(sig) = sig else {
                s.pending.remove(&path);
                record(
                    &mut s,
                    "Файловая система",
                    "gap",
                    "file_unverified",
                    "general",
                    time,
                );
                continue;
            };
            if confirmed_file(&pending_at.2, &sig) {
                s.pending.remove(&path);
                record(
                    &mut s,
                    "Файловая система",
                    "file",
                    "confirmed_file_metadata",
                    "general",
                    time,
                );
            } else if let Some(entry) = s.pending.get_mut(&path) {
                entry.2 = sig;
            }
        }
    }
}
#[cfg(windows)]
pub(crate) async fn watch_failed() {
    let mut s = state().lock().await;
    if let Some(config) = s.selection.as_mut() {
        config.watch_files = false;
        s.status = "file_watch_unavailable".into();
        record(
            &mut s,
            "Файловая система",
            "gap",
            "file_watch_unavailable",
            "general",
            now(),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_summary_exposes_geometry_without_private_titles_or_handles() {
        let window = json!({"app":"Editor","title":"secret document","foreground":true,
            "target":{"hwnd":"deadbeef","pid":42,"bounds":{"left":-500,"top":10,"right":0,"bottom":300}}});
        let id = window_id(&window["target"]);
        let mut protected = window.clone();
        protected["title"] = json!("Password");
        let list =
            summarize_windows(&json!({"windows":[window,protected],"truncated":false})).unwrap();
        assert_eq!(
            list,
            json!({"processes":["Editor"],"truncated":true,"windows":[
                {"app":"Editor","pid":42,"window_id":id,"foreground":true,"bounds":{"left":-500,"top":10,"right":0,"bottom":300}}
            ]})
        );
        assert!(summarize_windows(&json!({})).is_err());
    }

    #[test]
    fn recovery_requires_every_original_window_and_rejects_sensitive_titles() {
        let target = json!({"hwnd":"a","pid":12,"thread_id":7,"process_start_filetime":"123"});
        let windows = vec![Window {
            target: target.clone(),
            app: "Editor".into(),
            profile: "general".into(),
        }];
        let candidate = json!({"target":target,"app":"Editor","title":"Document"});
        assert!(recovery_targets(&windows, &json!({"windows":[candidate.clone()]})).is_some());
        assert!(recovery_targets(&windows, &json!({"windows":[]})).is_none());
        let mut changed = candidate.clone();
        changed["target"]["process_start_filetime"] = json!("456");
        assert!(recovery_targets(&windows, &json!({"windows":[changed]})).is_none());
        let mut sensitive = candidate;
        sensitive["title"] = json!("Sign in");
        assert!(recovery_targets(&windows, &json!({"windows":[sensitive]})).is_none());
    }

    #[test]
    fn switching_and_dialogs_are_observations_until_disk_evidence() {
        assert_eq!(
            classify_event("foreground", None),
            ("foreground", "observed")
        );
        let dialog = json!({"nodes":[{"control_type":50032,"name":"Save As"}]});
        assert_eq!(
            classify_event("shown", Some(&dialog)),
            ("save_dialog", "observed")
        );
        assert_ne!(classify_event("shown", Some(&dialog)).0, "file");
        assert_eq!(classify_event("changed", None), ("gap", "unavailable"));
        assert_eq!(classify_event("scope_left", None), ("gap", "outside_scope"));
    }

    #[test]
    fn identity_and_exclusions_are_checked() {
        let a = json!({"hwnd":"a","pid":12,"thread_id":7,"process_start_filetime":"123"});
        let b = json!({"hwnd":"b","pid":12,"thread_id":7,"process_start_filetime":"123"});
        assert!(same_window(&a, &a));
        assert!(!same_window(&a, &b));
        assert!(sensitive_title("Sign in"));
        assert!(!allowed_file(
            Path::new("project"),
            Path::new("project/.env"),
            None
        ));
        assert!(!allowed_file(
            Path::new("project"),
            Path::new("project/password.txt"),
            None
        ));
        assert!(!allowed_file(
            Path::new("project"),
            Path::new("other/file.txt"),
            None
        ));
        assert!(allowed_file(
            Path::new("project"),
            Path::new("project/drawing.cdw"),
            None
        ));
    }

    #[test]
    fn stopped_and_paused_sessions_reject_events() {
        let mut s = State::default();
        assert!(!observing(&s));
        s.selection = Some(Selection {
            scope: "switches".into(),
            windows: vec!["a".into(), "b".into()],
            excluded_windows: vec![],
            excluded_apps: vec![],
            profiles: HashMap::new(),
            project: None,
            project_file: None,
            watch_files: false,
            visual: false,
        });
        s.hooks = true;
        assert!(observing(&s));
        s.paused = true;
        assert!(!observing(&s));
        s.selection = None;
        assert!(!observing(&s));
    }

    #[test]
    fn profiles_do_not_infer_game_cad_or_browser_actions() {
        for profile in ["game", "cad", "browser", "general"] {
            assert_eq!(
                classify_event("changed", Some(&json!({"nodes":[]}))),
                ("changed", "observed")
            );
            assert!(!label("changed", profile).contains("сохранён"));
        }
    }

    #[test]
    fn file_requires_stable_on_disk_evidence() {
        let root = std::env::temp_dir().join(format!(
            "evohime-activity-{}",
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let root = root.canonicalize().unwrap();
        let path = root.join("drawing.cdw");
        std::fs::write(&path, "first").unwrap();
        let first = file_signature(&path, &root).unwrap();
        std::fs::write(&path, "other").unwrap();
        let second = file_signature(&path, &root).unwrap();
        assert!(!confirmed_file("", &second));
        assert!(!confirmed_file(&first, &second));
        assert!(confirmed_file(
            &second,
            &file_signature(&path, &root).unwrap()
        ));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn example_application_profiles_share_scope_and_evidence_rules() {
        for (app, profile) in [
            ("BDO", "game"),
            ("КОМПАС-3D", "cad"),
            ("Browser", "browser"),
        ] {
            assert!(!safe_app(app).is_empty());
            assert_eq!(classify_event("foreground", None).1, "observed");
            assert_eq!(label("file", profile), "Запись файла на диск подтверждена");
        }
    }
}
