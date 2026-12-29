//! Один владелец рабочего Codex app-server на процесс Core.
//! Обычный Codex CLI чат и каталог Electron не запускают Hive threads.

use serde_json::{json, Value};
use std::{
    collections::HashSet,
    path::PathBuf,
    process::Stdio,
    sync::{Arc, Mutex as StdMutex, OnceLock},
    time::{Duration, Instant},
};
use tokio::{io::AsyncReadExt, process::Command, sync::Mutex};

use super::hive_codex_protocol::{AppServerClient, ProtocolError};

pub(crate) struct HiveCodexProcess {
    pub(crate) client: AppServerClient,
    /// Отдельный пустой каталог, не workspace проекта.
    pub(crate) neutral_root: PathBuf,
    /// Only normalized admission is cached, never account IDs/credentials.
    admission: Mutex<Option<(String, Instant, crate::hive_state::HiveCodexAdmission)>>,
    /// Assignments currently owned by a live session/create call in this Core.
    active_assignments: StdMutex<HashSet<String>>,
}

pub(crate) struct HiveCodexAssignmentClaim {
    process: Arc<HiveCodexProcess>,
    assignment_id: String,
}

impl Drop for HiveCodexAssignmentClaim {
    fn drop(&mut self) {
        if let Ok(mut active) = self.process.active_assignments.lock() {
            active.remove(&self.assignment_id);
        }
    }
}

#[derive(Default)]
struct OwnerSlot {
    process: Option<Arc<HiveCodexProcess>>,
    last_failure: Option<Instant>,
}
static OWNER: OnceLock<Mutex<OwnerSlot>> = OnceLock::new();

pub(crate) async fn owner() -> Result<Arc<HiveCodexProcess>, ProtocolError> {
    let owner = OWNER.get_or_init(|| Mutex::new(OwnerSlot::default()));
    let mut slot = owner.lock().await;
    if let Some(process) = slot
        .process
        .as_ref()
        .filter(|process| !process.client.is_closed())
    {
        return Ok(Arc::clone(process));
    }
    if slot
        .last_failure
        .is_some_and(|at| at.elapsed() < Duration::from_secs(10))
    {
        return Err(ProtocolError::Closed);
    }
    // Record before awaiting so a cancelled snapshot cannot cause a spawn loop.
    slot.last_failure = Some(Instant::now());
    let process = Arc::new(
        tokio::time::timeout(Duration::from_secs(30), start())
            .await
            .map_err(|_| ProtocolError::Timeout)??,
    );
    slot.process = Some(Arc::clone(&process));
    slot.last_failure = None;
    Ok(process)
}

struct StartupGuard(Option<AppServerClient>);
impl Drop for StartupGuard {
    fn drop(&mut self) {
        if let Some(client) = self.0.take() {
            client.close();
        }
    }
}

async fn start() -> Result<HiveCodexProcess, ProtocolError> {
    let neutral_root =
        std::env::temp_dir().join(format!("evohime-hive-codex-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&neutral_root).map_err(|_| ProtocolError::Closed)?;
    let executable = crate::core_agent::resolve_codex_executable();
    let mut command = Command::new(executable);
    // CLI owns its own login; no Eva API key, inherited provider key, arbitrary
    // renderer argument, project path or --approve-for-me.
    command
        .args([
            "app-server",
            "--listen",
            "stdio://",
            "-c",
            "web_search=\"disabled\"",
            "-c",
            "model_provider=\"openai\"",
        ])
        .env_clear()
        .current_dir(&neutral_root)
        .kill_on_drop(true);
    for name in [
        "PATH",
        "USERPROFILE",
        "HOME",
        "HOMEDRIVE",
        "HOMEPATH",
        "APPDATA",
        "LOCALAPPDATA",
        "PROGRAMDATA",
        "SystemRoot",
        "WINDIR",
        "ComSpec",
        "TEMP",
        "TMP",
        "CODEX_HOME",
    ] {
        if let Ok(value) = std::env::var(name) {
            command.env(name, value);
        }
    }
    #[cfg(windows)]
    command.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(_) => {
            let _ = std::fs::remove_dir(&neutral_root);
            return Err(ProtocolError::Closed);
        }
    };
    let pipe = (child.stdin.take(), child.stdout.take(), child.stderr.take());
    let (Some(stdin), Some(stdout), Some(mut stderr)) = pipe else {
        let _ = child.kill().await;
        let _ = child.wait().await;
        let _ = std::fs::remove_dir(&neutral_root);
        return Err(ProtocolError::Closed);
    };
    let client = AppServerClient::from_streams(stdout, stdin);
    let mut startup_guard = StartupGuard(Some(client.clone()));
    let monitor = client.clone();
    let cleanup = neutral_root.clone();
    tokio::spawn(async move {
        // Drain stderr in a bounded buffer. The process may include private
        // details about configuration; never forward raw stderr.
        let drain = async {
            let mut buffer = [0u8; 8192];
            while let Ok(count) = stderr.read(&mut buffer).await {
                if count == 0 {
                    break;
                }
            }
        };
        let supervise = async {
            tokio::select! {
                _ = monitor.closed() => { let _ = child.kill().await; let _ = child.wait().await; }
                _ = child.wait() => {}
            }
            monitor.close();
        };
        tokio::join!(drain, supervise);
        // Only remove the empty directory we created; never remove user files.
        let _ = std::fs::remove_dir(cleanup);
    });
    let ready = async {
        client.initialize().await?;
        let account = client
            .request("account/read", json!({"refreshToken": false}))
            .await?;
        verify_chatgpt_account(&account)?;
        Ok::<(), ProtocolError>(())
    }
    .await;
    if let Err(error) = ready {
        client.close();
        return Err(error);
    }
    startup_guard.0 = None;
    Ok(HiveCodexProcess {
        client,
        neutral_root,
        admission: Mutex::new(None),
        active_assignments: StdMutex::new(HashSet::new()),
    })
}

/// Choosing Codex must never silently use API-key billing or another route.
pub(crate) fn verify_chatgpt_account(value: &Value) -> Result<(), ProtocolError> {
    if value
        .get("account")
        .and_then(|account| account.get("type"))
        .and_then(Value::as_str)
        != Some("chatgpt")
    {
        return Err(ProtocolError::Rejected);
    }
    Ok(())
}

impl HiveCodexProcess {
    #[cfg(test)]
    pub(crate) fn for_test(client: AppServerClient, neutral_root: PathBuf) -> Self {
        Self {
            client,
            neutral_root,
            admission: Mutex::new(None),
            active_assignments: StdMutex::new(HashSet::new()),
        }
    }

    pub(crate) fn claim_assignment(
        self: &Arc<Self>,
        assignment_id: &str,
    ) -> Option<HiveCodexAssignmentClaim> {
        let mut active = self.active_assignments.lock().ok()?;
        if !active.insert(assignment_id.to_owned()) {
            return None;
        }
        drop(active);
        Some(HiveCodexAssignmentClaim {
            process: Arc::clone(self),
            assignment_id: assignment_id.to_owned(),
        })
    }

    /// Check the real app-server catalog; Electron's presentation defaults
    /// are not proof that the account may use a model or effort.
    pub(crate) async fn validate_selection(
        &self,
        model: &str,
        effort: Option<&str>,
    ) -> Result<(), ProtocolError> {
        let account = self
            .client
            .request("account/read", json!({"refreshToken":false}))
            .await?;
        verify_chatgpt_account(&account)?;
        let mut cursor: Option<String> = None;
        for _ in 0..3 {
            let response = self
                .client
                .request(
                    "model/list",
                    json!({"includeHidden":false,"limit":100,"cursor":cursor}),
                )
                .await?;
            let models = response
                .get("data")
                .and_then(Value::as_array)
                .ok_or(ProtocolError::Malformed)?;
            if let Some(record) = models.iter().find(|record| {
                record.get("model").and_then(Value::as_str) == Some(model)
                    && record.get("hidden").and_then(Value::as_bool) != Some(true)
            }) {
                if effort.is_some_and(|effort| {
                    !record
                        .get("supportedReasoningEfforts")
                        .and_then(Value::as_array)
                        .is_some_and(|options| {
                            options.iter().any(|option| {
                                option.get("reasoningEffort").and_then(Value::as_str)
                                    == Some(effort)
                            })
                        })
                }) {
                    return Err(ProtocolError::Rejected);
                }
                return Ok(());
            }
            cursor = response
                .get("nextCursor")
                .and_then(Value::as_str)
                .filter(|value| !value.is_empty() && value.len() <= 512)
                .map(str::to_owned);
            if cursor.is_none() {
                break;
            }
        }
        Err(ProtocolError::Rejected)
    }

    /// Backend must explicitly allow included ordinary usage. The percentages
    /// and reset times do not imply recovery. No paid credits/fallback.
    pub(crate) async fn admission(&self, model: &str) -> crate::hive_state::HiveCodexAdmission {
        let mut cache = self.admission.lock().await;
        if let Some((cached_model, instant, status)) = cache.as_ref() {
            if cached_model == model && instant.elapsed() < Duration::from_secs(10) {
                return status.clone();
            }
        }
        let status = match self
            .client
            .request("account/rateLimits/read", Value::Null)
            .await
        {
            Ok(value) => normalize_admission(&value, model),
            Err(_) => unavailable("codex_limits_unavailable"),
        };
        *cache = Some((model.to_owned(), Instant::now(), status.clone()));
        status
    }
}

fn unavailable(reason: &str) -> crate::hive_state::HiveCodexAdmission {
    crate::hive_state::HiveCodexAdmission {
        available: false,
        limited: false,
        reason: reason.into(),
        retry_at_ms: None,
    }
}

pub(crate) async fn admission(model: &str) -> crate::hive_state::HiveCodexAdmission {
    // Snapshot IPC has a shorter deadline than a cold CLI start. Keep one
    // bounded owner startup alive even when the snapshot caller times out;
    // otherwise every poll kills startup and the Hive never becomes ready.
    let model = model.to_owned();
    tokio::spawn(async move {
        match owner().await {
            Ok(process) => process.admission(&model).await,
            Err(_) => unavailable("codex_runtime_unavailable"),
        }
    })
    .await
    .unwrap_or_else(|_| unavailable("codex_runtime_unavailable"))
}

fn normalize_admission(value: &Value, model: &str) -> crate::hive_state::HiveCodexAdmission {
    let Some(ordinary_allowed) = value.get("ordinaryUsageAllowed").and_then(Value::as_bool) else {
        return unavailable("codex_included_usage_unknown");
    };
    let mut snapshots = Vec::new();
    if let Some(base) = value.get("rateLimits").filter(|base| base.is_object()) {
        snapshots.push(base);
    }
    if let Some(buckets) = value.get("rateLimitsByLimitId").and_then(Value::as_object) {
        for (id, bucket) in buckets {
            if id == "codex" || bucket.get("normalModelSlug").and_then(Value::as_str) == Some(model)
            {
                snapshots.push(bucket);
            }
        }
    }
    if snapshots.is_empty() {
        return unavailable("codex_limits_unavailable");
    }
    let mut limited = !ordinary_allowed;
    let mut retry_at_ms = None;
    for snapshot in snapshots {
        // Cannot guarantee included-only execution if extra paid credits are
        // available or their state is unknown. Ordinary usage is not a promise
        // that an internal multi-request turn will never cross the limit.
        let no_credits = snapshot.get("credits").is_some_and(|credits| {
            credits.get("hasCredits").and_then(Value::as_bool) == Some(false)
                && credits.get("unlimited").and_then(Value::as_bool) == Some(false)
        });
        if !no_credits {
            return unavailable("codex_paid_credit_state_unavailable");
        }
        limited |= snapshot
            .get("rateLimitReachedType")
            .is_some_and(|v| !v.is_null())
            || snapshot.get("spendControlReached").and_then(Value::as_bool) == Some(true);
        for key in ["primary", "secondary"] {
            if let Some(window) = snapshot.get(key).filter(|window| window.is_object()) {
                let Some(percent) = window.get("usedPercent").and_then(Value::as_i64) else {
                    return unavailable("codex_limits_unavailable");
                };
                if !(0..=100).contains(&percent) {
                    return unavailable("codex_limits_unavailable");
                }
                if percent >= 100 {
                    limited = true;
                    if let Some(reset) = window
                        .get("resetsAt")
                        .and_then(Value::as_i64)
                        .and_then(|seconds| seconds.checked_mul(1000))
                    {
                        retry_at_ms = Some(retry_at_ms.map_or(reset, |old: i64| old.max(reset)));
                    }
                }
            }
        }
    }
    crate::hive_state::HiveCodexAdmission {
        available: ordinary_allowed && !limited,
        limited,
        reason: if limited {
            "codex_included_limit_reached".into()
        } else {
            String::new()
        },
        retry_at_ms,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn admission_never_uses_percentages_as_ordinary_usage_permission() {
        let mut value = json!({"rateLimits":{"primary":{"usedPercent":1,"resetsAt":123},"credits":{"hasCredits":false,"unlimited":false}}});
        assert!(!normalize_admission(&value, "model").available);
        value["ordinaryUsageAllowed"] = json!(true);
        assert!(normalize_admission(&value, "model").available);
        value["ordinaryUsageAllowed"] = json!(false);
        assert!(normalize_admission(&value, "model").limited);
        value["ordinaryUsageAllowed"] = json!(true);
        value["rateLimits"]["primary"]["usedPercent"] = json!(100);
        let blocked = normalize_admission(&value, "model");
        assert!(blocked.limited);
        assert_eq!(blocked.retry_at_ms, Some(123000));
        value["rateLimits"]["primary"]["usedPercent"] = json!(1);
        value["rateLimitsByLimitId"] = json!({"different":{"normalModelSlug":"other","primary":{"usedPercent":100}},"codex":{"primary":{"usedPercent":1},"credits":{"hasCredits":false,"unlimited":false}}});
        assert!(normalize_admission(&value, "model").available);
    }

    #[test]
    fn paid_or_unknown_extra_credits_do_not_admit_hive_turns() {
        let mut value = json!({"ordinaryUsageAllowed":true,"rateLimits":{"primary":{"usedPercent":1},"credits":{"hasCredits":true,"unlimited":false}}});
        assert!(!normalize_admission(&value, "model").available);
        value["rateLimits"]["credits"] = Value::Null;
        assert!(!normalize_admission(&value, "model").available);
        value["rateLimits"]["credits"] = json!({"hasCredits":false,"unlimited":false});
        assert!(normalize_admission(&value, "model").available);
    }

    #[test]
    fn only_chatgpt_account_is_accepted() {
        assert!(verify_chatgpt_account(&json!({"account":{"type":"chatgpt"}})).is_ok());
        assert!(verify_chatgpt_account(&json!({"account":{"type":"apiKey"}})).is_err());
        assert!(
            verify_chatgpt_account(&json!({"account":null, "requiresOpenaiAuth":true})).is_err()
        );
        assert!(verify_chatgpt_account(&json!({"account":{"type":"gcp"}})).is_err());
    }
}
