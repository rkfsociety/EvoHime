//! Local, opt-in observation sources driven by the existing event-source tick.
#[cfg(windows)]
use base64::{engine::general_purpose::STANDARD, Engine};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio::io::AsyncWriteExt;

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    profile: String,
    mode: String,
    #[serde(default)]
    directory: PathBuf,
    #[serde(default)]
    process: String,
    target: Value,
}

#[derive(Default)]
struct State {
    settings: Option<Settings>,
    generation: u64,
    busy: bool,
    status: String,
    last_success: Option<u64>,
    started: u64,
    seen: HashMap<String, u64>,
    samples: HashMap<PathBuf, (u64, u64)>,
    last_frame: Option<(String, u64)>,
    next: Option<Instant>,
    paused: bool,
    owner: Option<PathBuf>,
}

fn state() -> &'static Mutex<State> {
    static STATE: OnceLock<Mutex<State>> = OnceLock::new();
    STATE.get_or_init(|| Mutex::new(load_state()))
}

#[derive(Deserialize, Serialize)]
struct SavedState {
    settings: Option<Settings>,
    owner: Option<PathBuf>,
    paused: bool,
    started: u64,
    last_success: Option<u64>,
}

fn state_path() -> PathBuf {
    crate::export::local_data_dir().join("local-observation.json")
}

fn load_state() -> State {
    let Some(saved) = std::fs::read(state_path())
        .ok()
        .and_then(|b| serde_json::from_slice::<SavedState>(&b).ok())
    else {
        return State::default();
    };
    let settings = saved.settings.filter(|s| {
        profile(&s.profile).is_some_and(|p| p.validate(&s.target, &s.mode, &s.process).is_ok())
    });
    State {
        status: if settings.is_some() && saved.paused {
            "paused"
        } else if settings.is_some() {
            "watching"
        } else {
            "stopped"
        }
        .into(),
        settings,
        owner: saved.owner,
        paused: saved.paused,
        started: saved.started,
        last_success: saved.last_success,
        ..State::default()
    }
}

fn save_state(s: &State) -> Result<(), String> {
    let saved = SavedState {
        settings: s.settings.clone(),
        owner: s.owner.clone(),
        paused: s.paused,
        started: s.started,
        last_success: s.last_success,
    };
    let path = state_path();
    let parent = path.parent().ok_or("state_persistence_failed")?;
    std::fs::create_dir_all(parent).map_err(|_| "state_persistence_failed")?;
    let bytes = serde_json::to_vec(&saved).map_err(|_| "state_persistence_failed")?;
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, bytes).map_err(|_| "state_persistence_failed")?;
    std::fs::rename(&tmp, &path).map_err(|_| "state_persistence_failed")?;
    Ok(())
}

/// A profile validates its own target and consumes locally recognized text.
pub(crate) trait Profile: Sync {
    fn validate(&self, target: &Value, mode: &str, process: &str) -> Result<(), String>;
    fn apply(
        &self,
        target: &Value,
        lines: &[String],
        time: u64,
        hash: &str,
    ) -> Result<bool, String>;
    fn refresh_endpoint(&self, _target: &Value) -> Option<(String, String)> {
        None
    }
}

fn profile(name: &str) -> Option<&'static dyn Profile> {
    match name {
        "markdown" => Some(&crate::markdown_observation::MarkdownProfile),
        "journal" => Some(&JournalProfile),
        _ => None,
    }
}

struct JournalProfile;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct JournalTarget {
    root: PathBuf,
    file: PathBuf,
}

fn journal_path(target: &Value) -> Result<PathBuf, String> {
    use std::path::Component;
    let t: JournalTarget = serde_json::from_value(target.clone()).map_err(|_| "invalid_target")?;
    if t.file.extension().and_then(|e| e.to_str()) != Some("md")
        || t.file
            .components()
            .any(|c| !matches!(c, Component::Normal(n) if !n.to_string_lossy().starts_with('.')))
    {
        return Err("invalid_target".into());
    }
    let root = t.root.canonicalize().map_err(|_| "panel_unavailable")?;
    let path = root.join(t.file);
    let parent = path
        .parent()
        .ok_or("invalid_target")?
        .canonicalize()
        .map_err(|_| "panel_unavailable")?;
    if !parent.starts_with(&root)
        || path.is_symlink()
        || (path.exists()
            && !path
                .canonicalize()
                .map_err(|_| "panel_unavailable")?
                .starts_with(&root))
    {
        return Err("invalid_target".into());
    }
    Ok(path)
}

impl Profile for JournalProfile {
    fn validate(&self, target: &Value, _mode: &str, _process: &str) -> Result<(), String> {
        journal_path(target).map(|_| ())
    }

    fn apply(
        &self,
        target: &Value,
        lines: &[String],
        time: u64,
        hash: &str,
    ) -> Result<bool, String> {
        use chrono::TimeZone;
        use std::io::Write;
        let path = journal_path(target)?;
        if lines.is_empty() || hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Ok(false);
        }
        let marker = format!("<!-- local-observation:{hash} -->");
        let old = if path.exists() {
            std::fs::read_to_string(&path).map_err(|_| "panel_unavailable")?
        } else {
            String::new()
        };
        if old.contains(&marker) {
            return Ok(false);
        }
        let date = chrono::Local
            .timestamp_millis_opt(i64::try_from(time).map_err(|_| "invalid_time")?)
            .single()
            .ok_or("invalid_time")?
            .format("%Y-%m-%d %H:%M:%S")
            .to_string();
        let mut entry = format!("\n\n## {date}\n{marker}\n");
        for line in lines.iter().take(500) {
            let safe: String = line
                .chars()
                .take(1000)
                .filter(|c| !c.is_control())
                .collect();
            entry.push_str("> ");
            entry.push_str(&safe.replace('<', "&lt;").replace('>', "&gt;"));
            entry.push('\n');
        }
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .map_err(|_| "panel_write_failed")?;
        file.write_all(entry.as_bytes())
            .and_then(|_| file.sync_all())
            .map_err(|_| "panel_write_failed")?;
        Ok(true)
    }
}

fn millis(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn snapshot_time(path: &Path, fallback: u64) -> u64 {
    use chrono::TimeZone;
    let Some(name) = path.file_stem().and_then(|s| s.to_str()) else {
        return fallback;
    };
    // Exported image(YYYYMMDD-HHMMSS) names carry the capture time.
    let Some(stamp) = name
        .strip_prefix("image(")
        .and_then(|s| s.strip_suffix(')'))
    else {
        return fallback;
    };
    let Ok(date) = chrono::NaiveDateTime::parse_from_str(stamp, "%Y%m%d-%H%M%S") else {
        return fallback;
    };
    chrono::Local
        .from_local_datetime(&date)
        .single()
        .and_then(|d| u64::try_from(d.timestamp_millis()).ok())
        .unwrap_or(fallback)
}

fn projection(s: &State) -> Value {
    json!({"active":s.settings.is_some(),"paused":s.paused,"status":s.status,"last_success":s.last_success})
}

pub(crate) fn command(request: evohime_desktop_ipc::generated::LocalObservationCommand) -> Value {
    command_for(request, None)
}

pub(crate) fn command_for(
    request: evohime_desktop_ipc::generated::LocalObservationCommand,
    owner: Option<PathBuf>,
) -> Value {
    let Ok(mut s) = state().lock() else {
        return json!({"status":"state_unavailable"});
    };
    if owner.is_some() && s.settings.is_some() && s.owner != owner {
        return json!({"status":"observation_owned_by_another_task"});
    }
    match request.operation.as_str() {
        "status" => {}
        "stop" => {
            s.generation = s.generation.wrapping_add(1);
            s.settings = None;
            s.paused = false;
            s.owner = None;
            s.status = "stopped".into();
        }
        "pause" if s.settings.is_some() => {
            s.generation = s.generation.wrapping_add(1);
            s.paused = true;
            s.status = "paused".into();
        }
        "resume" if s.settings.is_some() => {
            s.generation = s.generation.wrapping_add(1);
            s.paused = false;
            s.started = millis(SystemTime::now());
            s.next = None;
            s.status = "watching".into();
        }
        "start" => {
            let settings = serde_json::from_str::<Settings>(&request.settings_json).ok();
            let valid = settings.as_ref().is_some_and(|c| {
                ((c.mode == "folder" && c.directory.is_dir())
                    || (c.mode == "window"
                        && !c.process.is_empty()
                        && c.process
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')))
                    && profile(&c.profile)
                        .is_some_and(|p| p.validate(&c.target, &c.mode, &c.process).is_ok())
            });
            if !valid {
                return json!({"active":false,"status":"invalid_settings","last_success":s.last_success});
            }
            s.generation = s.generation.wrapping_add(1);
            s.settings = settings;
            s.owner = owner;
            s.paused = false;
            s.started = millis(SystemTime::now());
            s.seen.clear();
            s.samples.clear();
            s.last_frame = None;
            s.next = None;
            s.status = "watching".into();
        }
        _ => return json!({"status":"invalid_operation"}),
    }
    if request.operation != "status" && save_state(&s).is_err() {
        s.status = "state_persistence_failed".into();
        s.paused = true;
    }
    projection(&s)
}

#[derive(Deserialize)]
struct Recognition {
    #[serde(default)]
    hash: String,
    #[serde(default)]
    lines: Vec<String>,
    #[serde(default)]
    error: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct InspectSettings {
    process: String,
    identity: String,
    labels: Vec<String>,
}

fn inspect_settings(value: &Value) -> Result<InspectSettings, String> {
    let settings: InspectSettings =
        serde_json::from_value(value.clone()).map_err(|_| "invalid_inspect_settings")?;
    if settings.process.is_empty()
        || settings.process.len() > 100
        || !settings
            .process
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        || settings.identity.trim().is_empty()
        || settings.identity.len() > 120
        || settings.identity.contains(['\n', '\r'])
        || settings.labels.is_empty()
        || settings.labels.len() > 12
        || settings.labels.iter().any(|label| {
            label.trim().is_empty()
                || label.len() > 64
                || !label
                    .chars()
                    .all(|c| c.is_alphanumeric() || matches!(c, ' ' | '/' | '.' | '-'))
        })
    {
        return Err("invalid_inspect_settings".into());
    }
    let unique: std::collections::HashSet<_> = settings
        .labels
        .iter()
        .map(|label| label.trim().to_lowercase())
        .collect();
    if unique.len() != settings.labels.len() {
        return Err("invalid_inspect_settings".into());
    }
    Ok(settings)
}

#[cfg(any(windows, test))]
fn inspect_values(settings: &InspectSettings, lines: &[String]) -> Result<Value, String> {
    let identity = settings.identity.trim().to_lowercase();
    let confirmed = lines.iter().any(|line| {
        let line = line.trim().to_lowercase();
        line == identity || line.split_whitespace().any(|word| word == identity)
    });
    if !confirmed {
        return Err("identity_unconfirmed".into());
    }
    let mut values = serde_json::Map::new();
    for label in &settings.labels {
        let prefix = label.trim().to_lowercase();
        let matches: Vec<_> = lines
            .iter()
            .filter_map(|line| {
                let line = line.trim().to_lowercase();
                let rest = line.strip_prefix(prefix.as_str())?;
                if !rest.starts_with(|c: char| c.is_whitespace() || c == ':') {
                    return None;
                }
                let value = rest.trim_start_matches(|c: char| c.is_whitespace() || c == ':');
                if value.len() > 64
                    || !value.starts_with(|c: char| c.is_ascii_digit())
                    || !value
                        .chars()
                        .all(|c| c.is_ascii_digit() || matches!(c, '.' | ',' | '%' | '/' | ' '))
                {
                    return None;
                }
                Some(value.trim().to_owned())
            })
            .collect();
        if let [value] = matches.as_slice() {
            values.insert(label.clone(), json!(value));
        }
    }
    Ok(json!({"status":"captured","identity_confirmed":true,"values":values}))
}

/// Captures one explicitly named window locally and returns only requested numeric fields.
pub(crate) async fn inspect_window(value: &Value) -> Result<Value, String> {
    let settings = inspect_settings(value)?;
    #[cfg(windows)]
    {
        let result = recognize(json!({"mode":"window","process":settings.process})).await?;
        if !result.error.is_empty() {
            return Err(result.error);
        }
        if result.hash.is_empty() {
            return Err("capture_unavailable".into());
        }
        inspect_values(&settings, &result.lines)
    }
    #[cfg(not(windows))]
    {
        let _ = settings;
        Err("windows_required".into())
    }
}

#[cfg(windows)]
async fn recognize(input: Value) -> Result<Recognition, String> {
    use std::process::Stdio;
    let script: Vec<u8> = include_str!("local_observation_ocr.ps1")
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    let mut child = tokio::process::Command::new("powershell.exe")
        .creation_flags(0x08000000)
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-EncodedCommand",
            &STANDARD.encode(script),
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|_| "recognition_unavailable".to_owned())?;
    let mut stdin = child.stdin.take().ok_or("recognition_unavailable")?;
    let bytes = serde_json::to_vec(&input).map_err(|_| "invalid_input")?;
    stdin
        .write_all(&bytes)
        .await
        .map_err(|_| "recognition_unavailable")?;
    drop(stdin);
    let output = tokio::time::timeout(Duration::from_secs(30), child.wait_with_output())
        .await
        .map_err(|_| "recognition_timeout")?
        .map_err(|_| "recognition_unavailable")?;
    if !output.status.success() {
        return Err("recognition_unavailable".into());
    }
    serde_json::from_slice(&output.stdout).map_err(|_| "recognition_unavailable".into())
}

/// Returns only fixed visual classifications; recognized text is discarded.
pub(crate) async fn passive_visual(target: &Value) -> Option<&'static str> {
    let result = recognize(json!({"mode":"passive","hwnd":target["hwnd"],
        "pid":target["pid"],"started":target["process_start_filetime"]}))
    .await
    .ok()?;
    if !result.error.is_empty() {
        return None;
    }
    for line in result.lines {
        let text = line.trim().to_lowercase();
        if matches!(text.as_str(), "save as" | "сохранить как") {
            return Some("save_dialog");
        }
        if matches!(text.as_str(), "open file" | "открыть файл") {
            return Some("open_dialog");
        }
    }
    None
}

#[cfg(not(windows))]
async fn recognize(_: Value) -> Result<Recognition, String> {
    Err("windows_required".into())
}

fn candidates(dir: &Path) -> Result<Vec<(PathBuf, u64, u64)>, String> {
    let entries = std::fs::read_dir(dir).map_err(|_| "directory_unavailable")?;
    let mut files: Vec<_> = entries
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            let ext = path.extension()?.to_str()?.to_ascii_lowercase();
            if !matches!(ext.as_str(), "png" | "jpg" | "jpeg") {
                return None;
            }
            let meta = entry.metadata().ok()?;
            if !meta.is_file() || meta.len() == 0 || meta.len() > 64 * 1024 * 1024 {
                return None;
            }
            Some((path, millis(meta.modified().ok()?), meta.len()))
        })
        .collect();
    files.sort_by_key(|(_, time, _)| *time);
    Ok(files)
}

fn stable_sample(previous: Option<&(u64, u64)>, modified: u64, size: u64) -> bool {
    size > 0 && previous == Some(&(modified, size))
}

pub(crate) fn tick() {
    let (settings, generation, started) = {
        let Ok(mut s) = state().lock() else {
            return;
        };
        let Some(settings) = s.settings.clone() else {
            return;
        };
        if s.paused || s.busy || s.next.is_some_and(|next| Instant::now() < next) {
            return;
        }
        s.busy = true;
        s.next = Some(Instant::now() + Duration::from_secs(10));
        (settings, s.generation, s.started)
    };
    tokio::spawn(async move {
        let result = observe(settings, generation, started).await;
        if let Ok(mut s) = state().lock() {
            s.busy = false;
            if s.generation == generation {
                if let Err(code) = result {
                    s.status = code.clone();
                    if code.starts_with("window_")
                        || code.starts_with("capture_")
                        || code == "stale_frame"
                        || code == "recognition_timeout"
                        || code == "recognition_unavailable"
                        || code == "directory_unavailable"
                        || code == "windows_required"
                        || code == "ocr_language_unavailable"
                    {
                        s.paused = true;
                        if save_state(&s).is_err() {
                            s.status = "state_persistence_failed".into();
                        }
                    }
                }
            }
        }
    });
}

async fn observe(settings: Settings, generation: u64, started: u64) -> Result<(), String> {
    let adapter = profile(&settings.profile).ok_or("unknown_profile")?;
    let now = millis(SystemTime::now());
    let frames = if settings.mode == "folder" {
        let dir = settings.directory.clone();
        let files = tokio::task::spawn_blocking(move || candidates(&dir))
            .await
            .map_err(|_| "directory_unavailable")??;
        let mut s = state().lock().map_err(|_| "state_unavailable")?;
        if s.generation != generation {
            return Ok(());
        }
        s.samples
            .retain(|_, (modified, _)| now.saturating_sub(*modified) <= 900_000);
        s.seen
            .retain(|_, time| now.saturating_sub(*time) <= 900_000);
        let mut frames = Vec::new();
        for (path, time, size) in files {
            let key = format!("{}:{time}:{size}", path.display());
            let stable = stable_sample(s.samples.get(&path), time, size);
            s.samples.insert(path.clone(), (time, size));
            let captured = snapshot_time(&path, time);
            if stable
                && captured >= started
                && captured <= now
                && now - captured <= 900_000
                && !s.seen.contains_key(&key)
            {
                frames.push((json!({"mode":"folder","path":path}), captured, key));
            }
        }
        frames
    } else {
        vec![(
            json!({"mode":"window","process":settings.process}),
            now,
            String::new(),
        )]
    };
    for (input, time, key) in frames {
        let recognition = recognize(input).await?;
        let refresh = {
            let mut s = state().lock().map_err(|_| "state_unavailable")?;
            if s.generation != generation {
                return Ok(());
            }
            if !recognition.error.is_empty() {
                if settings.mode == "folder" && recognition.error == "unreadable_file" {
                    if !key.is_empty() {
                        s.seen.insert(key, time);
                    }
                    s.status = "unreadable_or_other_character".into();
                    continue;
                }
                if settings.mode == "window" || recognition.error != "incomplete_file" {
                    return Err(recognition.error);
                }
                // A stable but undecodable file may still be in the course of being written.
                continue;
            }
            if recognition.hash.is_empty() {
                continue;
            }
            if settings.mode == "window" {
                if let Some((hash, since)) = &s.last_frame {
                    if hash == &recognition.hash && now.saturating_sub(*since) > 60_000 {
                        return Err("stale_frame".into());
                    }
                    if hash != &recognition.hash {
                        s.last_frame = Some((recognition.hash.clone(), now));
                    }
                } else {
                    s.last_frame = Some((recognition.hash.clone(), now));
                }
            }
            let hash_key = format!("hash:{}", recognition.hash);
            if s.seen.contains_key(&hash_key) {
                if !key.is_empty() {
                    s.seen.insert(key, time);
                }
                continue;
            }
            // The lock serializes stop with writes, including the final generation check.
            match adapter.apply(
                &settings.target,
                &recognition.lines,
                time,
                &recognition.hash,
            ) {
                Ok(updated) => {
                    if !key.is_empty() {
                        s.seen.insert(key, time);
                    }
                    s.seen.insert(hash_key, time);
                    if updated {
                        s.last_success = Some(time);
                        s.status = "updated".into();
                        if save_state(&s).is_err() {
                            s.status = "state_persistence_failed".into();
                        }
                    } else {
                        s.status = "unreadable_or_other_character".into();
                    }
                    updated
                }
                Err(code) => return Err(code),
            }
        };
        if let (true, Some((url, header))) = (refresh, adapter.refresh_endpoint(&settings.target)) {
            // The local panel refreshes its snapshot after its existing refresh endpoint.
            if let Ok(client) = reqwest::Client::builder()
                .no_proxy()
                .timeout(Duration::from_secs(3))
                .build()
            {
                let _ = client.post(url).header(header, "1").send().await;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inspection_returns_only_requested_unambiguous_values_for_the_identity() {
        let settings = inspect_settings(&json!({
            "process":"Example", "identity":"Hero", "labels":["Уровень","Опыт","HP"]
        }))
        .unwrap();
        let lines = [
            "Hero",
            "Уровень: 58",
            "Опыт 42,892%",
            "HP 100/100",
            "HP 90/100",
            "Unrelated 123",
        ]
        .map(str::to_owned);
        let result = inspect_values(&settings, &lines).unwrap();
        assert_eq!(result["values"], json!({"Уровень":"58","Опыт":"42,892%"}));
        assert!(inspect_values(&settings, &["Other".into()]).is_err());
        assert!(inspect_settings(&json!({
            "process":"../other", "identity":"Hero", "labels":["HP"]
        }))
        .is_err());
    }

    #[test]
    fn growing_files_wait_for_a_stable_sample() {
        assert!(!stable_sample(None, 10, 100));
        assert!(!stable_sample(Some(&(10, 100)), 11, 200));
        assert!(!stable_sample(Some(&(10, 100)), 11, 100));
        assert!(stable_sample(Some(&(11, 200)), 11, 200));
        assert!(!stable_sample(Some(&(11, 0)), 11, 0));
    }

    #[test]
    fn unknown_filename_uses_file_timestamp() {
        assert_eq!(snapshot_time(Path::new("screenshot.png"), 123), 123);
    }
}
