#![cfg_attr(
    not(test),
    deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)
)]
use evohime_local_storage::{LocalDatabase, SCHEMA_VERSION};
use jni::{
    objects::{JClass, JObject, JString, JValue},
    sys::jstring,
    JNIEnv,
};
use std::path::{Path, PathBuf};
mod mobile_background;
mod mobile_developer_report;
mod mobile_evals;
mod mobile_github;
mod mobile_history;
mod mobile_identity;
mod mobile_network;
mod mobile_team;
mod mobile_tools;
mod mobile_trace;
mod mobile_usage;
mod modules;
use evohime_core::{CoreVersion, EventJournal};
use evohime_hive::{
    honeycomb_db::{HiveDatabase, HIVE_DB_SCHEMA_VERSION},
    honeycomb_engine::HoneycombEngine,
};
use std::sync::Mutex;
fn valid_chat_id(id: &str) -> bool {
    if id == "android-eva-chat" {
        return true;
    }
    let Some(suffix) = id.strip_prefix("android-chat-") else {
        return false;
    };
    suffix.len() == 36
        && suffix.bytes().enumerate().all(|(i, b)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                b == b'-'
            } else {
                b.is_ascii_hexdigit()
            }
        })
}
static LINKED_MODULES: Mutex<Option<evohime_core::module_registry::ModuleRegistry>> =
    Mutex::new(None);
fn linked_registry() -> Result<evohime_core::module_registry::ModuleRegistry, String> {
    let mut slot = LINKED_MODULES
        .lock()
        .map_err(|_| "Module registry unavailable")?;
    if let Some(registry) = slot.as_ref() {
        return Ok(registry.clone());
    }
    let registry = evohime_core::module_registry::ModuleRegistry::linked_portable()
        .map_err(|_| "Portable modules unavailable")?;
    registry
        .register_linked(evohime_research::ResearchService::new())
        .map_err(|_| "Research module unavailable")?;
    registry
        .register_linked(evohime_evals_service::EvalsService::new())
        .map_err(|_| "Evaluation module unavailable")?;
    registry
        .register_linked(evohime_media_voice::MediaVoiceService::new())
        .map_err(|_| "Media voice module unavailable")?;
    registry
        .register_linked(evohime_tools_workspace::ToolsWorkspaceService::new())
        .map_err(|_| "Workspace module unavailable")?;
    *slot = Some(registry.clone());
    Ok(registry)
}
async fn android_provider_route(
    id: &str,
    key: String,
    model: String,
) -> Result<evohime_model_gateway::ModelRouteConfig, String> {
    // The router module resolves the explicit profile. Only Core attaches the
    // platform credential, and neither the model nor Java supplies an endpoint.
    let registry = linked_registry()?;
    let selection = registry
        .invoke(
            uuid::Uuid::new_v4().to_string(),
            "model_router.resolve_explicit_profile",
            serde_json::json!({"profile_id":id,"model":model}),
            None,
            |permissions| {
                if permissions.len() == 1 && permissions[0] == "model.route" {
                    Ok(())
                } else {
                    Err("Unsupported route permission".into())
                }
            },
        )
        .await
        .map_err(|_| "Model router rejected provider selection")?;
    let profile = selection["profile_id"]
        .as_str()
        .ok_or("Invalid route result")?;
    let model = selection["model"].as_str().ok_or("Invalid route model")?;
    let route = evohime_model_gateway::ModelGatewayConfig::build_profile_route(
        key,
        Some(profile),
        None,
        model.to_owned(),
    );
    route
        .validate_provider_profile()
        .map_err(|_| "Provider configuration error")?;
    Ok(route)
}
// Model execution is bounded independently of conversations. Three foreground
// chat slots and one reserve for voice; provider pacing remains in the gateway.
struct ModelSlots(Mutex<usize>);
impl ModelSlots {
    const fn new() -> Self {
        Self(Mutex::new(0))
    }
    fn acquire(&self) -> Result<ModelSlot<'_>, String> {
        let mut count = self.0.lock().map_err(|_| "Model slots unavailable")?;
        if *count >= 4 {
            return Err("Все слоты чатов заняты".into());
        }
        *count += 1;
        Ok(ModelSlot(self))
    }
}
struct ModelSlot<'a>(&'a ModelSlots);
impl Drop for ModelSlot<'_> {
    fn drop(&mut self) {
        if let Ok(mut count) = self.0 .0.lock() {
            *count = count.saturating_sub(1);
        }
    }
}
static MODEL_SLOTS: ModelSlots = ModelSlots::new();
// Conversation lease spans admission through final persistence, not just the
// interval when the progress observer reports an active turn.
struct ChatScopes(Mutex<Vec<String>>);

impl ChatScopes {
    const fn new() -> Self {
        Self(Mutex::new(Vec::new()))
    }

    fn acquire(&self, chat: &str) -> Result<ChatScope<'_>, String> {
        if !valid_chat_id(chat) {
            return Err("Invalid chat ID".into());
        }
        let mut active = self.0.lock().map_err(|_| "Chat scope unavailable")?;
        if active.iter().any(|id| id == chat) {
            return Err("Ева ещё выполняет операцию в этом чате".into());
        }
        active.push(chat.to_owned());
        Ok(ChatScope {
            scopes: self,
            chat: chat.to_owned(),
        })
    }
}

struct ChatScope<'a> {
    scopes: &'a ChatScopes,
    chat: String,
}

impl Drop for ChatScope<'_> {
    fn drop(&mut self) {
        if let Ok(mut active) = self.scopes.0.lock() {
            active.retain(|id| id != &self.chat);
        }
    }
}

static CHAT_SCOPES: ChatScopes = ChatScopes::new();

static GITHUB_PUBLICATION_LOCK: Mutex<()> = Mutex::new(());
static REPORT: Mutex<Option<String>> = Mutex::new(None);
static STARTUP: Mutex<()> = Mutex::new(());
struct Worker {
    root: PathBuf,
    stop: tokio::sync::oneshot::Sender<()>,
    requests: tokio::sync::mpsc::Sender<modules::Request>,
    teams: tokio::sync::mpsc::UnboundedSender<mobile_team::Command>,
    thread: std::thread::JoinHandle<()>,
}
static WORKER: Mutex<Option<Worker>> = Mutex::new(None);

fn probe(root: &Path) -> Result<String, Box<dyn std::error::Error>> {
    let _guard = STARTUP.lock().map_err(|_| "Startup lock poisoned")?;
    let mut worker = WORKER.lock().map_err(|_| "Worker lock poisoned")?;
    if let Some(active) = worker.as_ref() {
        if !active.thread.is_finished() {
            if active.root != root {
                return Err("Core root mismatch".into());
            }
            return REPORT
                .lock()
                .map_err(|_| "Report lock poisoned")?
                .clone()
                .ok_or_else(|| "Core report unavailable".into());
        }
    }
    if let Some(active) = worker.take() {
        let _ = active.thread.join();
    }
    let db = LocalDatabase::open(root.join("evohime.db"))?;
    let version = db.schema_version()?;
    if version != SCHEMA_VERSION || !db.has_events_table()? {
        return Err("Storage schema verification failed".into());
    }
    drop(db);
    let path = root.join("evohime.db");
    let hive_path = root.join("hive.db");
    let (stop, mut shutdown) = tokio::sync::oneshot::channel();
    let (requests, mut commands) = tokio::sync::mpsc::channel::<modules::Request>(16);
    let (teams, mut team_commands) = tokio::sync::mpsc::unbounded_channel::<mobile_team::Command>();
    let registry = linked_registry()?;
    let (ready, result) = std::sync::mpsc::sync_channel(1);
    let thread = std::thread::Builder::new().stack_size(8 * 1024 * 1024).spawn(move || {
        let run = || -> Result<(), String> {
            let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|e| e.to_string())?;
            runtime.block_on(async {
                let journal = EventJournal::open(path).map_err(|e| e.to_string())?;
                journal.recover_and_reconcile_after_restart().await.map_err(|e| e.to_string())?;
                journal.recover_persistent_agent_registry().await.map_err(|e| e.to_string())?;
                journal.recover_grounded_research_sessions().await.map_err(|e| e.to_string())?;
                journal.recover_execution_environment_profiles().await.map_err(|e| e.to_string())?;
                journal.recover_model_provenance_on_startup().await.map_err(|e| e.to_string())?;
                journal.recover_continuation_runs().await.map_err(|e| e.to_string())?;
                journal.recover_retained_children().await.map_err(|e| e.to_string())?;
                journal.recover_analysis_kernels().await.map_err(|e| e.to_string())?;
                journal.recover_durable_background_execution(evohime_core::task_memory::now_millis() as i64).await.map_err(|e| e.to_string())?;
                evohime_core::portable_background::recover(&journal).await?;
                let retention = evohime_core::spawn_model_provenance_retention(journal.clone());
                let ambient = evohime_core::spawn_ambient_retention(journal.clone());
                let mut hive = HoneycombEngine::open_logical_world(HiveDatabase::open(&hive_path).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
                hive.set_active_mode(false, false, false).map_err(|e| e.to_string())?;
                let world = hive.world();
                let agents: usize = world.cities.iter().flat_map(|city| &city.sectors).map(|sector| sector.agents.len()).sum();
                let report = format!("Rust / SQLite: OK\nSchema: {version}\nCore {}: running\nHive: storage ready (schema {HIVE_DB_SCHEMA_VERSION})\nHive city agents: {agents}\nHive dispatch: on demand", CoreVersion::current());
                *REPORT.lock().map_err(|_| "Report lock poisoned")? = Some(report.clone());
                let _ = ready.send(Ok(report));
                let mut team_owner = mobile_team::Owner::default();
                loop {
                    tokio::select! {
                        biased;
                        _ = &mut shutdown => break,
                        command = team_commands.recv() => {
                            if let Some(command) = command { team_owner.handle(&mut hive, command); }
                        }
                        request = commands.recv() => {
                            let Some(request) = request else { break; };
                            if let modules::Action::SyncProjects(ref projects, _) = request.action {
                                if !team_owner.allows_projects(projects) {
                                    let _ = request.reply.send(Err("Проект занят командой Улья".into()));
                                    continue;
                                }
                            }
                            let result = modules::handle(&journal, &mut hive, &registry, request.action).await;
                            let _ = request.reply.send(result);
                        }
                    }
                }
                let _ = hive.set_active_mode(false, false, false);
                drop((retention, ambient, journal, hive));
                if let Ok(mut report) = REPORT.lock() { *report = None; }
                Ok(())
            })
        };
        if let Err(error) = run() { let _ = ready.send(Err(error)); }
    })?;
    match result.recv() {
        Ok(Ok(report)) => {
            *worker = Some(Worker {
                root: root.to_path_buf(),
                stop,
                requests,
                teams,
                thread,
            });
            Ok(report)
        }
        Ok(Err(error)) => {
            let _ = thread.join();
            Err(error.into())
        }
        Err(error) => {
            let _ = thread.join();
            Err(error.into())
        }
    }
}

/// JNI diagnostic entry point for the Android bootstrap.
#[no_mangle]
pub extern "system" fn Java_com_evohime_android_NativeBridge_probe(
    mut env: JNIEnv,
    _class: JClass,
    root: JString,
) -> jstring {
    let result = match env.get_string(&root) {
        Ok(value) => {
            let path: String = value.into();
            match std::panic::catch_unwind(|| probe(Path::new(&path))) {
                Ok(Ok(report)) => report,
                Ok(Err(error)) => format!("Rust / SQLite: {error}"),
                Err(_) => "Rust / SQLite: native failure".to_owned(),
            }
        }
        Err(error) => format!("JNI: {error}"),
    };
    match env.new_string(result.replace("\\n", "\n")) {
        Ok(value) => value.into_raw(),
        Err(_) => std::ptr::null_mut(),
    }
}

fn stop_worker() -> Result<(), String> {
    let _guard = STARTUP.lock().map_err(|_| "Startup lock poisoned")?;
    let mut worker = WORKER.lock().map_err(|_| "Worker lock poisoned")?;
    if let Some(active) = worker.take() {
        let _ = active.stop.send(());
        active.thread.join().map_err(|_| "Core thread failed")?;
    }
    Ok(())
}

fn team_sender(
    root: &Path,
) -> Result<tokio::sync::mpsc::UnboundedSender<mobile_team::Command>, String> {
    let worker = WORKER.lock().map_err(|_| "Ядро недоступно")?;
    let active = worker
        .as_ref()
        .filter(|w| w.root == root && !w.thread.is_finished())
        .ok_or("Ядро недоступно")?;
    Ok(active.teams.clone())
}

fn module_request(root: &Path, action: modules::Action) -> Result<String, String> {
    probe(root).map_err(|_| "Ядро недоступно".to_owned())?;
    let sender = {
        let worker = WORKER.lock().map_err(|_| "Ядро недоступно")?;
        let active = worker.as_ref().ok_or("Ядро недоступно")?;
        if active.root != root {
            return Err("Неверное хранилище".into());
        }
        active.requests.clone()
    };
    let (reply, result) = std::sync::mpsc::channel();
    sender
        .try_send(modules::Request { action, reply })
        .map_err(|_| "Ядро занято")?;
    result
        .recv_timeout(std::time::Duration::from_secs(15))
        .map_err(|_| "Нет ответа ядра. Обновите список перед повтором.".to_owned())?
}

/// Executes a bounded mobile module request on the existing Core/Hive owner thread.
#[no_mangle]
pub extern "system" fn Java_com_evohime_android_NativeBridge_moduleRequest(
    mut env: JNIEnv,
    _class: JClass,
    root: JString,
    action: JString,
    id: JString,
    content: JString,
) -> jstring {
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(
        || -> Result<String, String> {
            let root: String = env.get_string(&root).map_err(|_| "JNI path error")?.into();
            let action: String = env
                .get_string(&action)
                .map_err(|_| "JNI action error")?
                .into();
            let id: String = env.get_string(&id).map_err(|_| "JNI id error")?.into();
            let content: String = env
                .get_string(&content)
                .map_err(|_| "JNI content error")?
                .into();
            let action = modules::Action::parse(&action, id, content)?;
            module_request(Path::new(&root), action)
        },
    ));
    let response = match result {
        Ok(Ok(json)) => format!("OK\n{json}"),
        Ok(Err(error)) => format!("ERR\n{error}"),
        Err(_) => "ERR\nОшибка модуля".to_owned(),
    };
    env.new_string(response)
        .map(|s| s.into_raw())
        .unwrap_or(std::ptr::null_mut())
}

fn publication_requires_ci(prompt: &str) -> bool {
    let prompt = prompt.to_lowercase();
    prompt
        .split(|c: char| !c.is_alphanumeric())
        .any(|word| word == "ci")
        || prompt.contains("github actions")
        || prompt.contains("экшен")
}
// A confirmed push is durable before this read-only continuation. Verification
// errors cannot turn it back into an unpublished proposal; exact SHA and scope
// are matched against the frozen journal. CI polling re-enters this function
// without replaying the original model/tool write sequence.
async fn finish_published_verification(
    root: &Path,
    chat: &str,
    turn: &str,
    account: &mobile_github::Account,
    sha: &str,
    ci: Option<&serde_json::Value>,
) -> Result<Option<serde_json::Value>, String> {
    // Timestamp the completed observation before any potentially slow
    // independent file readback. The journal stores UTC across restarts.
    let observed_at = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .map(|d| d.as_secs());
    let Some((plan, prompt, mut receipt)) = mobile_history::published_plan(
        root,
        chat,
        turn,
        &account.repository,
        &account.branch,
        sha,
    )?
    else {
        return Ok(None);
    };
    if !mobile_github::publication_scope_matches(account, &plan) {
        return Err("github_scope_changed".into());
    }
    if receipt["readback_verified"] != true {
        let raw = plan.to_string();
        match tokio::time::timeout(
            std::time::Duration::from_secs(40),
            mobile_github::verify_published_plan(account, &raw, sha),
        )
        .await
        {
            Ok(Ok(count)) => {
                receipt["readback_verified"] = serde_json::json!(true);
                receipt["verified_files"] = serde_json::json!(count);
                receipt["verification_error"] = serde_json::Value::Null;
            }
            Ok(Err(code)) => {
                receipt["readback_verified"] = serde_json::json!(false);
                receipt["verification_error"] =
                    mobile_history::publication_error(&code)["error"].clone();
            }
            Err(_) => {
                receipt["readback_verified"] = serde_json::json!(false);
                receipt["verification_error"] = serde_json::json!("github_verification_timeout");
            }
        }
        // Persist readback before fetching/publishing any CI status.
        mobile_history::github(root, chat, turn, "published", &plan, &receipt)?;
    }
    if let Some(report) = ci {
        if report["sha"] != sha {
            return Err("github_invalid_ref".into());
        }
        let (state, candidate) = mobile_history::observe_publication_ci(
            report,
            &receipt["ci_candidate"],
            &plan,
            sha,
            observed_at,
        );
        receipt["ci_state"] = serde_json::json!(state);
        receipt["ci_candidate"] = candidate;
    }
    let verified = receipt["readback_verified"] == true;
    let ci_state = receipt["ci_state"].as_str().unwrap_or("pending").to_owned();
    receipt["ci_state"] = serde_json::json!(ci_state);
    // Persist the observation window before projecting it or finalizing the
    // task. Restart/reopen reuses the same immutable receipt, never a write.
    mobile_history::github(root, chat, turn, "published", &plan, &receipt)?;
    if let Some(report) = ci {
        mobile_history::save_ci(
            root,
            chat,
            turn,
            &account.repository,
            &account.branch,
            report,
            &ci_state,
        )?;
    }
    // The existing blocked task receives a final durable result only after
    // exact published-file verification, and CI success if requested. No
    // claim that CI passed on pending/empty/truncated evidence.
    if verified && (!publication_requires_ci(&prompt) || ci_state == "success") {
        let count = receipt["verified_files"].as_u64().unwrap_or(0);
        let ci_text = match ci_state.as_str() {
            "success" => {
                "CI: наблюдаемые проверки устойчиво успешны; возможны более поздние запуски."
            }
            "failed" => "CI: есть ошибки.",
            _ => "CI: результат ещё не подтверждён.",
        };
        let text=format!("Публикация подтверждена: коммит {sha}. Независимо проверены содержимое и состав изменений ({count} файлов по плану). {ci_text}");
        let journal = EventJournal::open(root.join("evohime.db"))
            .map_err(|_| "storage_unavailable".to_owned())?;
        let registry = linked_registry()?;
        let task = evohime_core::portable_task::PortableTask {
            chat,
            workspace: "android-local",
            turn,
        };
        task.confirm_verified_publication(&journal, &registry, &text)
            .await?;
    }
    Ok(Some(receipt))
}

/// User-triggered GitHub account verification or explicitly reviewed publication.
#[no_mangle]
pub extern "system" fn Java_com_evohime_android_NativeBridge_githubAccountRequestWithTurn(
    mut env: JNIEnv,
    _class: JClass,
    root: JString,
    action: JString,
    token: JString,
    scope: JString,
    plan: JString,
    chat_id: JString,
    turn: JString,
) -> jstring {
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(
        || -> Result<String, String> {
            let root: String = env.get_string(&root).map_err(|_| "JNI error")?.into();
            let action: String = env.get_string(&action).map_err(|_| "JNI error")?.into();
            let token: String = env.get_string(&token).map_err(|_| "JNI error")?.into();
            let scope: String = env.get_string(&scope).map_err(|_| "JNI error")?.into();
            let plan: String = env.get_string(&plan).map_err(|_| "JNI error")?.into();
            let chat_id: String = env.get_string(&chat_id).map_err(|_| "JNI error")?.into();
            let turn: String = env.get_string(&turn).map_err(|_| "JNI error")?.into();
            let per_turn = matches!(action.as_str(), "publish" | "recover_plan")
                || (matches!(action.as_str(), "preview" | "ci_status") && !turn.is_empty());
            let _chat_scope = if per_turn {
                Some(CHAT_SCOPES.acquire(&chat_id)?)
            } else {
                None
            };
            let _publication_guard = if matches!(action.as_str(), "publish" | "recover_plan")
                || (matches!(action.as_str(), "preview" | "ci_status") && !turn.is_empty())
            {
                Some(
                    GITHUB_PUBLICATION_LOCK
                        .lock()
                        .map_err(|_| "github_publication_busy")?,
                )
            } else {
                None
            };
            if action == "preview" && !turn.is_empty() {
                let value: serde_json::Value =
                    serde_json::from_str(&plan).map_err(|_| "github_invalid_plan")?;
                if mobile_history::load_ready_plan(Path::new(&root), &chat_id, &turn)? != value {
                    return Err("github_invalid_plan".into());
                }
            }
            let proposal: serde_json::Value = if action == "publish" {
                let value: serde_json::Value =
                    serde_json::from_str(&plan).map_err(|_| "github_invalid_plan")?;
                if mobile_history::load_ready_plan(Path::new(&root), &chat_id, &turn)? != value {
                    return Err("github_invalid_plan".into());
                }
                mobile_history::github(
                    Path::new(&root),
                    &chat_id,
                    &turn,
                    "publishing",
                    &value,
                    &serde_json::Value::Null,
                )?;
                value
            } else {
                serde_json::Value::Null
            };
            let verification_key = if action == "publish" {
                Some(token.clone())
            } else {
                None
            };
            let verification_scope = scope.clone();
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|_| "Runtime unavailable")?;
            let mut result = runtime.block_on(async {
                tokio::time::timeout(std::time::Duration::from_secs(100), async {
                    match action.as_str() {
                        "verify" => mobile_github::verify(token, &scope).await,
                        "identity" => mobile_github::account_identity(&token).await,
                        "repositories" => {
                            mobile_github::repositories(&token, scope.parse::<u64>().unwrap_or(1))
                                .await
                        }
                        "branches" => {
                            let account = mobile_github::Account::parse(token, &scope)?;
                            let input: serde_json::Value =
                                serde_json::from_str(&plan).map_err(|_| "github_invalid_input")?;
                            let repository = input["repository"]
                                .as_str()
                                .ok_or("github_invalid_repository")?;
                            mobile_github::branches(
                                &account,
                                repository,
                                input["page"].as_u64().unwrap_or(1),
                            )
                            .await
                        }
                        "create_repository" => {
                            let account = mobile_github::Account::parse(token, &scope)?;
                            mobile_github::create_repository(&account, &plan).await
                        }
                        "preview" => {
                            let account = mobile_github::Account::parse(token, &scope)?;
                            mobile_github::preview(&account, &plan).await
                        }
                        "publish" => {
                            let account = mobile_github::Account::parse(token, &scope)?;
                            mobile_github::publish(&account, &plan).await
                        }
                        "ci_status" => {
                            let account = mobile_github::Account::parse(token, &scope)?;
                            let input: serde_json::Value =
                                serde_json::from_str(&plan).map_err(|_| "github_invalid_input")?;
                            let hash = input["sha"].as_str().ok_or("github_invalid_ref")?;
                            let response = mobile_github::commit_status(&account, hash).await?;
                            if !turn.is_empty() {
                                let mut report: serde_json::Value = serde_json::from_str(&response)
                                    .map_err(|_| "github_invalid_response")?;
                                match finish_published_verification(
                                    Path::new(&root),
                                    &chat_id,
                                    &turn,
                                    &account,
                                    hash,
                                    Some(&report),
                                )
                                .await
                                {
                                    Ok(Some(receipt)) => {
                                        report["readback_verified"] =
                                            receipt["readback_verified"].clone();
                                        report["verified_files"] =
                                            receipt["verified_files"].clone();
                                        report["ci_state"] = receipt["ci_state"].clone();
                                        report["ci_settling"] = serde_json::json!(
                                            receipt["ci_state"] == "pending"
                                                && receipt["ci_candidate"].is_object()
                                        );
                                        return Ok(report.to_string());
                                    }
                                    Ok(None) => {
                                        report["ci_state"] = serde_json::json!("unavailable");
                                        return Ok(report.to_string());
                                    }
                                    Err(error) => {
                                        mobile_tools::diagnostic(
                                            Path::new(&root),
                                            "publication_lifecycle_save_failed",
                                            0,
                                        );
                                        // A missing/frozen mismatching scope cannot be repaired
                                        // by polling its receipt; transient storage errors can.
                                        report["ci_state"] = serde_json::json!(if matches!(
                                            error.as_str(),
                                            "github_scope_changed" | "github_no_saved_plan"
                                        ) {
                                            "unavailable"
                                        } else {
                                            "pending"
                                        });
                                        return Ok(report.to_string());
                                    }
                                }
                            }
                            Ok(response)
                        }
                        "recover_plan" => {
                            let account = mobile_github::Account::parse(token, &scope)?;
                            let saved =
                                mobile_history::load_ready_plan(Path::new(&root), &chat_id, &turn)?;
                            mobile_github::recover_ready(&account, &saved.to_string()).await
                        }
                        _ => Err("github_invalid_action".into()),
                    }
                })
                .await
                .map_err(|_| "github_timeout_check_remote".to_owned())
                .and_then(|result| result)
            });
            if action == "publish" {
                let data = match &result {
                    Ok(text) => serde_json::from_str::<serde_json::Value>(text).unwrap_or_default(),
                    Err(error) => mobile_history::publication_error(error),
                };
                let state = if result.is_ok() && data["sha"].as_str().is_some() {
                    "published"
                } else {
                    "uncertain"
                };
                if mobile_history::github(
                    Path::new(&root),
                    &chat_id,
                    &turn,
                    state,
                    &proposal,
                    &data,
                )
                .is_err()
                {
                    return Err("github_outcome_storage_failed_check_remote".into());
                }
                if state == "published" {
                    // Durable published receipt already exists. Read-only verification
                    // failure must not make the application offer another commit.
                    if let (Some(key), Some(sha)) = (verification_key, data["sha"].as_str()) {
                        if let Ok(account) = mobile_github::Account::parse(key, &verification_scope)
                        {
                            let verified = runtime.block_on(async {
                                let ci = tokio::time::timeout(
                                    std::time::Duration::from_secs(15),
                                    mobile_github::commit_status(&account, sha),
                                )
                                .await
                                .ok()
                                .and_then(Result::ok)
                                .and_then(|text| {
                                    serde_json::from_str::<serde_json::Value>(&text).ok()
                                });
                                finish_published_verification(
                                    Path::new(&root),
                                    &chat_id,
                                    &turn,
                                    &account,
                                    sha,
                                    ci.as_ref(),
                                )
                                .await
                            });
                            match verified {
                                Ok(Some(receipt)) => result = Ok(receipt.to_string()),
                                _ => mobile_tools::diagnostic(
                                    Path::new(&root),
                                    "publication_lifecycle_save_failed",
                                    0,
                                ),
                            }
                        }
                    }
                }
            }
            if action == "preview" && !turn.is_empty() {
                if let Err(error) = &result {
                    mobile_history::github(
                        Path::new(&root),
                        &chat_id,
                        &turn,
                        "rejected",
                        &serde_json::Value::Null,
                        &mobile_history::publication_error(error),
                    )?;
                }
            }
            mobile_tools::diagnostic(
                Path::new(&root),
                if result.is_ok() {
                    "github_account_ok"
                } else {
                    "github_account_error"
                },
                0,
            );
            result
        },
    ));
    let response = match result {
        Ok(Ok(value)) => format!("OK\n{value}"),
        Ok(Err(code)) => format!("ERR\n{code}"),
        Err(_) => "ERR\ngithub_internal_error".to_owned(),
    };
    env.new_string(response)
        .map(|s| s.into_raw())
        .unwrap_or(std::ptr::null_mut())
}

#[no_mangle]
pub extern "system" fn Java_com_evohime_android_NativeBridge_recordChatOutcome(
    mut env: JNIEnv,
    _class: JClass,
    root: JString,
    chat: JString,
    turn: JString,
    state: JString,
) -> jstring {
    let result = (|| -> Result<(), String> {
        let root: String = env.get_string(&root).map_err(|_| "JNI error")?.into();
        let chat: String = env.get_string(&chat).map_err(|_| "JNI error")?.into();
        let turn: String = env.get_string(&turn).map_err(|_| "JNI error")?.into();
        let state: String = env.get_string(&state).map_err(|_| "JNI error")?.into();
        let _chat_scope = CHAT_SCOPES.acquire(&chat)?;
        if state == "cancelled_turn" {
            if !valid_chat_id(&chat) {
                return Err("Invalid chat ID".into());
            }
            let registry = linked_registry()?;
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|_| "Runtime unavailable")?;
            rt.block_on(async {
                let journal = EventJournal::open(Path::new(&root).join("evohime.db"))
                    .map_err(|_| "Хранилище недоступно")?;
                let task = evohime_core::portable_task::PortableTask {
                    chat: &chat,
                    workspace: "android-local",
                    turn: &turn,
                };
                task.cancel(&journal, &registry).await
            })?;
            return mobile_history::cancel_turn(Path::new(&root), &chat, &turn);
        }
        if !matches!(state.as_str(), "cancelled" | "rejected" | "uncertain") {
            return Err("Invalid outcome".into());
        }
        // The chat lease excludes its own publication; unrelated status
        // changes do not need to wait for a remote GitHub operation.
        mobile_history::github(
            Path::new(&root),
            &chat,
            &turn,
            &state,
            &serde_json::Value::Null,
            &serde_json::Value::Null,
        )
    })();
    let value = if result.is_ok() { "OK" } else { "ERR" };
    env.new_string(value)
        .map(|s| s.into_raw())
        .unwrap_or(std::ptr::null_mut())
}

/// Initializes the Android system certificate verifier before network requests.
#[cfg(target_os = "android")]
#[no_mangle]
pub extern "system" fn Java_com_evohime_android_NativeBridge_initialize<'local>(
    mut unowned_env: jni22::EnvUnowned<'local>,
    _class: jni22::objects::JClass<'local>,
    context: jni22::objects::JObject<'local>,
) -> jni22::sys::jboolean {
    use jni22::errors::ThrowRuntimeExAndDefault;

    unowned_env
        .with_env(|env| -> Result<_, jni22::errors::Error> {
            rustls_platform_verifier::android::init_with_env(env, context)?;
            Ok(jni22::sys::JNI_TRUE)
        })
        .resolve::<ThrowRuntimeExAndDefault>()
}

#[no_mangle]
pub extern "system" fn Java_com_evohime_android_NativeBridge_stop(
    env: JNIEnv,
    _class: JClass,
) -> jstring {
    let report = match stop_worker() {
        Ok(()) => "Core: stopped\nHive: stopped".to_owned(),
        Err(error) => error,
    };
    env.new_string(report)
        .map(|s| s.into_raw())
        .unwrap_or(std::ptr::null_mut())
}

/// Dispatches a bounded voice text turn through the same module contract as desktop Core.
#[no_mangle]
pub extern "system" fn Java_com_evohime_android_NativeBridge_voiceRequest(
    mut env: JNIEnv,
    _class: JClass,
    capability: JString,
    text: JString,
) -> jstring {
    let response = (|| -> Result<String, String> {
        let capability: String = env
            .get_string(&capability)
            .map_err(|_| "JNI voice capability error")?
            .into();
        let text: String = env
            .get_string(&text)
            .map_err(|_| "JNI voice text error")?
            .into();
        let required = match capability.as_str() {
            "voice.input_prepare" | "voice.command_parse" => "voice.input",
            "voice.output_prepare" => "voice.output",
            _ => return Err("Unsupported voice capability".into()),
        };
        if text.len() > 64_000 {
            return Err("Voice text too large".into());
        }
        let registry = linked_registry()?;
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|_| "Voice runtime unavailable")?;
        let result = rt
            .block_on(registry.invoke(
                uuid::Uuid::new_v4().to_string(),
                &capability,
                serde_json::json!({"text":text}),
                None,
                |permissions| {
                    if permissions.len() == 1 && permissions[0] == required {
                        Ok(())
                    } else {
                        Err("Voice permission denied".into())
                    }
                },
            ))
            .map_err(|_| "Voice request rejected")?;
        if capability == "voice.command_parse" {
            return Ok(format!("OK\n{result}"));
        }
        let spoken = result["text"]
            .as_str()
            .ok_or("Invalid voice module reply")?;
        Ok(format!("OK\n{spoken}"))
    })();
    let value = response.unwrap_or_else(|e| format!("ERR\n{e}"));
    env.new_string(value)
        .map(|s| s.into_raw())
        .unwrap_or(std::ptr::null_mut())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shared_voice_module_is_registered_and_enforces_permissions() {
        let registry = linked_registry().unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let result = registry
                .invoke(
                    "test-voice",
                    "voice.input_prepare",
                    serde_json::json!({"text":"  Ева  "}),
                    None,
                    |permissions| {
                        if permissions.len() == 1 && permissions[0] == "voice.input" {
                            Ok(())
                        } else {
                            Err("denied".into())
                        }
                    },
                )
                .await
                .unwrap();
            assert_eq!(result["text"], "Ева");
            let command = registry
                .invoke(
                    "test-voice-command",
                    "voice.command_parse",
                    serde_json::json!({"text":"Ева, открой камеру"}),
                    None,
                    |permissions| {
                        if permissions.len() == 1 && permissions[0] == "voice.input" {
                            Ok(())
                        } else {
                            Err("denied".into())
                        }
                    },
                )
                .await
                .unwrap();
            assert_eq!(command["matched"], true);
            assert_eq!(command["kind"], "open_app");
            assert_eq!(command["target"], "камеру");
            assert!(registry
                .invoke(
                    "test-voice-denied",
                    "voice.output_prepare",
                    serde_json::json!({"text":"привет"}),
                    None,
                    |_| Err("denied".into()),
                )
                .await
                .is_err());
        });
    }
    #[test]
    fn mobile_routes_use_canonical_profiles_and_reject_custom_urls() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            use evohime_model_gateway::{providers::ProviderKind, ProviderProfileId};
            for (id, profile) in [
                ("routmy", ProviderProfileId::Rout),
                ("unorouter", ProviderProfileId::UnoRouter),
                ("deepseek", ProviderProfileId::DeepSeek),
            ] {
                let route = android_provider_route(id, "test".into(), "model".into())
                    .await
                    .unwrap();
                assert_eq!(route.provider, ProviderKind::OpenAICompatible);
                assert_eq!(route.provider_profile_id, Some(profile));
                assert_eq!(
                    Some(route.literouter.base_url.as_str()),
                    profile.default_base_url()
                );
            }
            let route = android_provider_route("literouter", "test".into(), "model".into())
                .await
                .unwrap();
            assert_eq!(route.provider, ProviderKind::LiteRouter);
            assert!(
                android_provider_route("https://example.com", "test".into(), "model".into())
                    .await
                    .is_err()
            );
            let route = android_provider_route(
                "unorouter",
                "test".into(),
                "deepseek-v4.1-flash-1017:free".into(),
            )
            .await
            .unwrap();
            assert_eq!(route.request_pacing.free_interval_ms, 60_250);
            let registry = linked_registry().unwrap();
            assert!(evohime_core::portable_agent::validate_native_tool_batch(
                &registry,
                vec!["same", "same"]
            )
            .await
            .is_err());
            assert!(evohime_core::portable_agent::validate_native_tool_batch(
                &registry,
                vec!["one", "two"]
            )
            .await
            .is_ok());
        });
    }
    #[test]
    fn public_network_uses_registered_research_contract() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let registry = linked_registry().unwrap();
            let specs = mobile_network::specs();
            assert_eq!(specs.len(), 4);
            let schema = registry.capability("research.public_open").unwrap();
            assert_eq!(
                schema.required_permissions,
                vec!["network.fetch".to_owned()]
            );
            let denied = registry
                .invoke(
                    "test-denied",
                    "research.public_open",
                    serde_json::json!({"url":"https://127.0.0.1"}),
                    None,
                    |_| Err("not authorized".into()),
                )
                .await
                .unwrap_err();
            assert_eq!(denied.message, "not authorized");
            let call = evohime_model_gateway::tools::NativeToolCall {
                id: "test".into(),
                name: "web_open".into(),
                arguments: r#"{"url":"https://127.0.0.1"}"#.into(),
            };
            assert_eq!(
                mobile_network::execute(&call).await,
                Err("network_target_denied")
            );
        });
    }
    #[test]
    fn chat_ids_are_scoped() {
        assert!(valid_chat_id("android-eva-chat"));
        assert!(valid_chat_id(
            "android-chat-12345678-1234-1234-1234-123456789abc"
        ));
        assert!(!valid_chat_id("other-agent"));
        assert!(!valid_chat_id("android-chat-../../"));
    }
    #[test]
    fn model_slots_are_bounded_and_released() {
        let slots = ModelSlots::new();
        let a = slots.acquire().unwrap();
        let b = slots.acquire().unwrap();
        let c = slots.acquire().unwrap();
        let d = slots.acquire().unwrap();
        assert!(slots.acquire().is_err());
        drop(b);
        assert!(slots.acquire().is_ok());
        drop(a);
        drop(c);
        drop(d);
        assert_eq!(*slots.0.lock().unwrap(), 0);
    }
    #[test]
    fn chat_scope_excludes_same_chat_and_releases_independent_chats() {
        let scopes = ChatScopes::new();
        let first = "android-eva-chat";
        let second = "android-chat-12345678-1234-1234-1234-123456789abc";
        let running = scopes.acquire(first).unwrap();
        assert!(scopes.acquire(first).is_err());
        assert!(scopes.acquire("foreign-chat").is_err());
        let other = scopes.acquire(second).unwrap();
        assert!(scopes.acquire(second).is_err());
        drop(other);
        assert!(scopes.acquire(second).is_ok());
        assert!(scopes.acquire(first).is_err());
        drop(running);
        assert!(scopes.acquire(first).is_ok());
    }
    #[test]
    fn deletes_only_the_requested_android_chat() {
        let root = tempfile::tempdir().unwrap();
        let journal = EventJournal::open(root.path().join("evohime.db")).unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let target = "android-eva-chat";
        let other = "android-chat-12345678-1234-1234-1234-123456789abc";
        let foreign = "android-chat-22345678-1234-1234-1234-123456789abc";
        runtime.block_on(async {
            journal
                .accept_hive_agent_turn(target, "android-local", "delete-turn", "first")
                .await
                .unwrap();
            journal
                .append_hive_agent_result(target, "android-local", "delete-turn", "answer")
                .await
                .unwrap();
            journal
                .accept_hive_agent_turn(other, "android-local", "other-turn", "keep")
                .await
                .unwrap();
            journal
                .accept_hive_agent_turn(foreign, "other-workspace", "foreign-turn", "keep")
                .await
                .unwrap();
            assert!(!journal.hive_agent_history(target).await.unwrap().is_empty());
            assert!(delete_android_chat(root.path(), foreign).is_err());
            assert!(delete_android_chat(root.path(), "other-agent").is_err());
            let scopes = ChatScopes::new();
            let running = scopes.acquire(other).unwrap();
            let deleting = scopes.acquire(target).unwrap();
            delete_android_chat(root.path(), target).unwrap();
            delete_android_chat(root.path(), target).unwrap();
            assert!(scopes.acquire(other).is_err());
            drop(deleting);
            drop(running);
            assert!(journal.hive_agent_history(target).await.unwrap().is_empty());
            assert!(!journal.hive_agent_history(other).await.unwrap().is_empty());
            assert!(!journal
                .hive_agent_history(foreign)
                .await
                .unwrap()
                .is_empty());
        });
    }
    #[test]
    fn managed_scheduled_chat_uses_real_history_and_preserves_failed_export_and_delete_guard() {
        use evohime_core::portable_background as background;
        let root = tempfile::tempdir().unwrap();
        let journal = EventJournal::open(root.path().join("evohime.db")).unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let def = background::AgentDefinition {
                project: uuid::Uuid::new_v4().to_string(),
                provider: "literouter".into(),
                model: "test".into(),
                task: "private user task".into(),
                network: false,
                github_session: String::new(),
                repository: String::new(),
                branch: String::new(),
                publish: false,
                interval_ms: 900000,
            };
            background::create_with_chat_mode(&journal, def, "shared")
                .await
                .unwrap();
            let run = background::due(&journal).await.unwrap().remove(0);
            background::claim(&journal, &run).await.unwrap();
            let linked = background::run_history(&journal, &run).await.unwrap();
            let chat = linked["chat_id"].as_str().unwrap();
            let turn = linked["chat_turn_id"].as_str().unwrap();
            assert!(valid_chat_id(chat));
            assert!(ensure_foreground_chat(root.path(), chat).is_err());
            assert!(ensure_foreground_chat(root.path(), "android-eva-chat").is_ok());
            let active = mobile_history::rows(root.path(), chat, false).unwrap();
            assert!(active
                .iter()
                .any(|r| r["role"] == "user" && r["turn"] == turn));
            assert!(!active
                .iter()
                .any(|r| r["data"]["recover_prompt"].is_string()));
            assert_eq!(
                mobile_history::accepted_pending(root.path(), chat, &[turn.to_owned()]).unwrap(),
                vec![turn.to_owned()]
            );
            background::finish(&journal, &run, Err("provider_timeout"))
                .await
                .unwrap();
            let rows = mobile_history::rows(root.path(), chat, true).unwrap();
            assert!(rows.iter().any(|r| r["role"] == "assistant"
                && r["turn"] == turn
                && r["content"].as_str().unwrap().contains("provider_timeout")));
            let activity = rows.iter().find(|r| r["role"] == "activity").unwrap();
            assert_eq!(activity["data"]["state"], "failed");
            assert!(activity["data"]["calls"].is_null());
            assert!(!activity["data"]["recover_prompt"].is_string());
            let metrics = export_metrics(&rows, chat, true).unwrap();
            assert!(metrics.contains("provider_timeout"));
            assert!(!metrics.contains("private user task"));
            assert!(export_metrics(&rows, chat, false)
                .unwrap()
                .contains("время неизвестно"));
            assert!(delete_android_chat(root.path(), chat).is_err());
            assert_eq!(journal.hive_agent_history(chat).await.unwrap().len(), 2);
        });
    }
    #[test]
    fn export_distinguishes_active_turn_from_interrupted_turn() {
        let rows = vec![
            serde_json::json!({"role":"activity","turn":"a","data":{"state":"running"}}),
            serde_json::json!({"role":"activity","turn":"b","data":{"state":"interrupted"}}),
        ];
        let markdown = export_metrics(&rows, "chat", false).unwrap();
        assert!(markdown.starts_with("# Диагностическая сводка"));
        assert!(markdown.contains("running: 1"));
        assert!(markdown.contains("interrupted: 1"));
        let jsonl = export_metrics(&rows, "chat", true).unwrap();
        let header: serde_json::Value =
            serde_json::from_str(jsonl.lines().next().unwrap()).unwrap();
        assert_eq!(header["task_states"]["running"], 1);
        assert_eq!(header["task_states"]["interrupted"], 1);
    }
    #[test]
    fn exports_live_steps_and_turn_error_without_final_answer() {
        let root = tempfile::tempdir().unwrap();
        let chat = "android-eva-chat";
        let turn = "live";
        let journal = EventJournal::open(root.path().join("evohime.db")).unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            journal
                .accept_hive_agent_turn(chat, "android-local", turn, "audit")
                .await
                .unwrap();
        });
        mobile_history::checkpoint(root.path(),chat,turn,1,1,&serde_json::json!({"kind":"tool_start","detail":"github_read_file_range||src/lib.rs","elapsed_seconds":1})).unwrap();
        mobile_history::checkpoint(root.path(),chat,turn,2,1,&serde_json::json!({"kind":"tool_ok","detail":"github_read_file_range||src/lib.rs","elapsed_seconds":2})).unwrap();
        mobile_history::turn_diagnostic(root.path(), chat, turn, "provider_api", 0).unwrap();
        mobile_history::measurement(
            root.path(),
            chat,
            turn,
            serde_json::json!({"kind":"tool_result","offset":4000,"end_offset":8000}),
        )
        .unwrap();
        let trace = export_metrics(
            &mobile_history::rows(root.path(), chat, true).unwrap(),
            chat,
            true,
        )
        .unwrap();
        assert!(!trace.contains("audit"));
        assert!(trace.lines().any(
            |line| serde_json::from_str::<serde_json::Value>(line).unwrap()["event"]["offset"]
                == 4000
        ));
        assert!(!export_metrics(
            &mobile_history::rows(root.path(), chat, true).unwrap(),
            chat,
            false
        )
        .unwrap()
        .contains("audit"));
        assert!(
            mobile_history::turn_diagnostic(root.path(), chat, turn, "secret text", 0).is_err()
        );
        let export = export_android_chat(root.path(), chat).unwrap();
        assert!(export.contains("Хронология сохранённых событий"));
        assert!(export.contains("end_offset=8000"));
        assert!(export.contains("+1 с · Начало инструмента"));
        assert!(export.contains("provider_api · HTTP-статус неизвестен"));
        assert!(!export.contains("secret text"));
        assert!(!export.contains("## Ева\n"));
    }
    #[test]
    fn exports_all_retained_chat_messages_in_order_and_only_from_local_workspace() {
        let root = tempfile::tempdir().unwrap();
        let journal = EventJournal::open(root.path().join("evohime.db")).unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let target = "android-eva-chat";
        let other = "android-chat-12345678-1234-1234-1234-123456789abc";
        let foreign = "android-chat-22345678-1234-1234-1234-123456789abc";
        runtime.block_on(async {
            for i in 0..51 {
                let turn = format!("export-turn-{i}");
                journal
                    .accept_hive_agent_turn(target, "android-local", &turn, &format!("Вопрос {i}"))
                    .await
                    .unwrap();
                journal
                    .append_hive_agent_result(
                        target,
                        "android-local",
                        &turn,
                        &format!("**Ответ {i}**\n```text\nкод\n```"),
                    )
                    .await
                    .unwrap();
            }
            journal
                .accept_hive_agent_turn(other, "android-local", "other-export", "other secret")
                .await
                .unwrap();
            journal
                .accept_hive_agent_turn(
                    foreign,
                    "other-workspace",
                    "foreign-export",
                    "foreign secret",
                )
                .await
                .unwrap();
        });
        let result = export_android_chat(root.path(), target).unwrap();
        assert_eq!(result.matches("## Пользователь\n").count(), 51);
        assert_eq!(result.matches("## Ева\n").count(), 51);
        assert!(result.starts_with("## Пользователь\n\nВопрос 0\n"));
        assert!(result.contains("**Ответ 50**\n```text\nкод\n```"));
        assert!(result.find("Вопрос 49").unwrap() < result.find("Вопрос 50").unwrap());
        assert!(!result.contains("other secret"));
        assert!(!result.contains("foreign secret"));
        assert!(export_android_chat(root.path(), foreign).is_err());
        assert!(export_android_chat(root.path(), "other-agent").is_err());
        assert!(export_android_chat(
            root.path(),
            "android-chat-32345678-1234-1234-1234-123456789abc"
        )
        .unwrap()
        .is_empty());
    }
    #[test]
    fn opens_and_reopens_shared_schema() {
        let root = tempfile::tempdir().unwrap();
        assert!(probe(root.path()).unwrap().contains("Hive: storage ready"));
        assert!(probe(root.path()).unwrap().contains("running"));
        let snapshot = module_request(root.path(), modules::Action::Snapshot).unwrap();
        let snapshot: serde_json::Value = serde_json::from_str(&snapshot).unwrap();
        assert_eq!(snapshot["dispatch_enabled"], false);
        assert!(snapshot["city_count"].as_u64().unwrap() >= 1);
        assert_eq!(snapshot["memory_ready"], true);
        stop_worker().unwrap();
        assert!(probe(root.path()).unwrap().contains("OK"));
        stop_worker().unwrap();
    }
}

// UI-only callback; a failed/destroyed renderer cannot abort an otherwise valid turn.
fn chat_progress(env: &mut JNIEnv, callback: &JObject, kind: &str, detail: &str) {
    if callback.is_null() {
        return;
    }
    let _ = (|| -> jni::errors::Result<()> {
        let kind = JObject::from(env.new_string(kind)?);
        let detail = JObject::from(env.new_string(detail)?);
        let result = env.call_method(
            callback,
            "onProgress",
            "(Ljava/lang/String;Ljava/lang/String;)V",
            &[JValue::Object(&kind), JValue::Object(&detail)],
        );
        let _ = env.delete_local_ref(kind);
        let _ = env.delete_local_ref(detail);
        result.map(|_| ())
    })();
    if env.exception_check().unwrap_or(false) {
        let _ = env.exception_clear();
    }
}

#[no_mangle]
pub extern "system" fn Java_com_evohime_android_NativeBridge_chat(
    env: JNIEnv,
    _class: JClass,
    key: JString,
    model: JString,
    prompt: JString,
    root: JString,
    turn: JString,
    chat_id: JString,
    project_id: JString,
    provider_id: JString,
    effort: JString,
    use_memory: jni::sys::jboolean,
    use_tools: jni::sys::jboolean,
    use_network: jni::sys::jboolean,
    github_token: JString,
    github_scope: JString,
    automatic_publish: jni::sys::jboolean,
    detailed: jni::sys::jboolean,
    progress: JObject,
) -> jstring {
    chat_impl(
        env,
        _class,
        key,
        model,
        prompt,
        root,
        turn,
        chat_id,
        project_id,
        provider_id,
        effort,
        use_memory,
        use_tools,
        use_network,
        github_token,
        github_scope,
        automatic_publish,
        detailed,
        progress,
        None,
    )
}

#[no_mangle]
pub extern "system" fn Java_com_evohime_android_NativeBridge_chatWithImage(
    env: JNIEnv,
    _class: JClass,
    key: JString,
    model: JString,
    prompt: JString,
    root: JString,
    turn: JString,
    chat_id: JString,
    project_id: JString,
    provider_id: JString,
    effort: JString,
    use_memory: jni::sys::jboolean,
    use_tools: jni::sys::jboolean,
    use_network: jni::sys::jboolean,
    github_token: JString,
    github_scope: JString,
    automatic_publish: jni::sys::jboolean,
    detailed: jni::sys::jboolean,
    progress: JObject,
    image_mime: JString,
    image_bytes: jni::objects::JByteArray,
    image_sha: JString,
) -> jstring {
    chat_impl(
        env,
        _class,
        key,
        model,
        prompt,
        root,
        turn,
        chat_id,
        project_id,
        provider_id,
        effort,
        use_memory,
        use_tools,
        use_network,
        github_token,
        github_scope,
        automatic_publish,
        detailed,
        progress,
        Some((image_mime, image_bytes, image_sha)),
    )
}

fn ensure_foreground_chat(root: &Path, chat: &str) -> Result<(), String> {
    let db = LocalDatabase::open(root.join("evohime.db")).map_err(|_| "Storage unavailable")?;
    if evohime_local_storage::automation_store::android_chat_owned(db.connection(), chat)
        .map_err(|_| "Scheduled chat lookup failed")?
    {
        return Err("Чат расписания доступен для просмотра и экспорта. Для нового сообщения создайте обычный чат проекта.".into());
    }
    Ok(())
}

fn chat_impl(
    mut env: JNIEnv,
    _class: JClass,
    key: JString,
    model: JString,
    prompt: JString,
    root: JString,
    turn: JString,
    chat_id: JString,
    project_id: JString,
    provider_id: JString,
    effort: JString,
    use_memory: jni::sys::jboolean,
    use_tools: jni::sys::jboolean,
    use_network: jni::sys::jboolean,
    github_token: JString,
    github_scope: JString,
    automatic_publish: jni::sys::jboolean,
    detailed: jni::sys::jboolean,
    progress: JObject,
    image_args: Option<(JString, jni::objects::JByteArray, JString)>,
) -> jstring {
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(
        || -> Result<String, String> {
            use evohime_model_gateway::providers::{
                ChatMessage, ChatRequestOptions, ChatRole, ReasoningEffort,
            };
            let _model_slot = MODEL_SLOTS.acquire()?;
            let root: String = env.get_string(&root).map_err(|_| "JNI path error")?.into();
            let chat_id: String = env
                .get_string(&chat_id)
                .map_err(|_| "JNI chat error")?
                .into();
            let _chat_scope = CHAT_SCOPES.acquire(&chat_id)?;
            // Scheduled chats contain immutable real occurrences; they are not a
            // new foreground conversation or a grant to repeat a scheduled turn.
            ensure_foreground_chat(Path::new(&root), &chat_id)?;
            let turn: String = env.get_string(&turn).map_err(|_| "JNI turn error")?.into();
            let provider_id: String = env
                .get_string(&provider_id)
                .map_err(|_| "JNI provider error")?
                .into();
            let key: String = env
                .get_string(&key)
                .map_err(|_| "JNI credential error")?
                .into();
            let model: String = env
                .get_string(&model)
                .map_err(|_| "JNI model error")?
                .into();
            let prompt: String = env
                .get_string(&prompt)
                .map_err(|_| "JNI message error")?
                .into();
            let effort: String = env
                .get_string(&effort)
                .map_err(|_| "JNI reasoning error")?
                .into();
            let project_id: String = env
                .get_string(&project_id)
                .map_err(|_| "JNI project error")?
                .into();
            let reasoning_effort = ReasoningEffort::from_str_opt(&effort);
            if effort != "auto" && reasoning_effort.is_none() {
                return Err("Invalid reasoning effort".into());
            }
            let options = ChatRequestOptions {
                reasoning_effort,
                ..Default::default()
            };
            let github_token: String = env
                .get_string(&github_token)
                .map_err(|_| "JNI GitHub error")?
                .into();
            let github_scope: String = env
                .get_string(&github_scope)
                .map_err(|_| "JNI GitHub error")?
                .into();
            let account = if github_token.is_empty() && github_scope.is_empty() {
                None
            } else {
                Some(mobile_github::Account::parse(github_token, &github_scope)?)
            };
            if key.trim().is_empty()
                || model.trim().is_empty()
                || prompt.trim().is_empty()
                || prompt.len() > 16000
            {
                return Err("Заполните ключ, модель и сообщение".into());
            }
            let image = if let Some((mime, bytes, sha)) = image_args {
                if use_memory != jni::sys::JNI_FALSE
                    || use_tools != jni::sys::JNI_FALSE
                    || use_network != jni::sys::JNI_FALSE
                    || automatic_publish != jni::sys::JNI_FALSE
                    || account.is_some()
                {
                    return Err(
                        "Для фото выберите режим без инструментов, памяти и публикации".into(),
                    );
                }
                if prompt.trim_start().starts_with('/') {
                    return Err("Команды не поддерживаются в сообщении с фото".into());
                }
                let length = env
                    .get_array_length(&bytes)
                    .map_err(|_| "Image length unavailable")?;
                if length <= 0
                    || length as usize > evohime_core::user_chat_image::MAX_USER_IMAGE_BYTES
                {
                    return Err("Размер фото превышает лимит".into());
                }
                let mime: String = env
                    .get_string(&mime)
                    .map_err(|_| "Image format unavailable")?
                    .into();
                let sha: String = env
                    .get_string(&sha)
                    .map_err(|_| "Image digest unavailable")?
                    .into();
                let bytes = env
                    .convert_byte_array(&bytes)
                    .map_err(|_| "Image bytes unavailable")?;
                Some(
                    evohime_core::user_chat_image::UserChatImage::prepare(&bytes, &mime, &sha)
                        .map_err(str::to_owned)?,
                )
            } else {
                None
            };
            let image_input = image.is_some();
            let personal_draft = mobile_history::personal_draft_scope(
                &chat_id,
                &project_id,
                account.is_some(),
                image_input,
                automatic_publish != jni::sys::JNI_FALSE,
            );
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|_| "Runtime unavailable")?;
            runtime.block_on(async {
            let route=android_provider_route(&provider_id,key,model.clone()).await?;
            // Private technical history is independent of the conversation and optional
            // under the existing detailed diagnostics preference.
            let mut developer_report=if detailed!=jni::sys::JNI_FALSE{
                let profile=route.provider_profile_id.map(|p|p.as_str()).unwrap_or(provider_id.as_str());
                mobile_developer_report::Recorder::begin(Path::new(&root),profile,route.provider.as_str(),&route.literouter.model,&effort)
            }else{None};
            let journal = EventJournal::open(Path::new(&root).join("evohime.db")).map_err(|_| "Хранилище недоступно")?;
            let team_route = route.clone();
            let mut provider=evohime_core::portable_model_session::PortableModelSession::new_scoped(
                &provider_id,route,journal.clone(),turn.clone(),chat_id.clone(),
                evohime_local_storage::domains::receipts::DispatchTrafficScope::Chat,
            ).map_err(|_|"Provider configuration error")?;
            if image_input {
                if provider.confirm_image_input().await.is_err(){
                    if let Some(report)=developer_report.as_mut(){report.finish("failed","image_preflight_rejected");}
                    return Err("Поддержка фото выбранной моделью не подтверждена".into());
                }
            }
            let task=evohime_core::portable_task::PortableTask{chat:&chat_id,workspace:"android-local",turn:&turn};
            let registry=linked_registry()?;
            if let Some(receipt)=mobile_history::published_receipt(Path::new(&root),&chat_id,&turn)?{
                if image_input { return Err("Этот идентификатор уже принадлежит публикации".into()); }
                if let Some(report)=developer_report.as_mut(){report.finish("reused_saved_answer","saved_answer_reused");}
                // Never re-run a mutation after an authoritative publication receipt.
                // A pending verifier is resumed via the existing GitHub status action.
                let hash=receipt["sha"].as_str().ok_or("github_invalid_ref")?;
                let proof=if receipt["readback_verified"]==true{"Содержимое и состав изменений проверены."}else{"Независимая проверка содержимого ещё не подтверждена."};
                let ci=match receipt["ci_state"].as_str(){Some("success")=>"CI: наблюдаемые проверки успешны.",Some("failed")=>"CI: есть ошибки.",_=>"CI: результат не подтверждён."};
                return Ok(format!("OK\nПубликация коммита {hash} подтверждена. {proof} {ci} Повторная публикация не требуется."));
            }
            let admission=if let Some(ref image)=image {task.begin_with_image(&journal,&registry,&prompt,image).await?} else {task.begin(&journal,&registry,&prompt).await?};
            let detailed=detailed!=jni::sys::JNI_FALSE;
            let (registration,cancel)=mobile_trace::register(&chat_id,&turn)?;
            chat_progress(&mut env, &progress, "accepted", "");
            if let evohime_core::portable_task::Admission::Completed(text)=admission{
                if let Some(report)=developer_report.as_mut(){report.finish("reused_saved_answer","saved_answer_reused");}
                let stored=mobile_history::turn_usage(Path::new(&root),&chat_id,&turn)?;
                chat_progress(&mut env,&progress,"usage_total",&stored.to_string());
                return Ok(format!("OK\n{text}"));
            }
            // An actually accepted foreground model task, not Hive dispatch.
            let _foreground = modules::ForegroundWork::begin(&project_id);
            let root_path=Path::new(&root);
            let previous=mobile_history::turn_activity(root_path,&chat_id,&turn)?;
            let previous_seconds=previous["seconds"].as_u64().unwrap_or_default();
            let mut calls=previous["calls"].as_u64().unwrap_or_default();
            let mut steps=previous["steps"].as_array().cloned().unwrap_or_default();
            if !previous.is_null(){
                if steps.len()>=mobile_history::MAX_ACTIVITY_STEPS{steps.remove(0);}
                let step=serde_json::json!({"kind":"attempt_resumed","detail":"","elapsed_seconds":previous_seconds,"at_ms":evohime_core::task_memory::now_millis()});
                mobile_history::checkpoint(root_path,&chat_id,&turn,previous_seconds,calls,&step)?;
                steps.push(step);
            }
            mobile_history::activity(root_path,&chat_id,&turn,"interrupted",previous_seconds,calls,&steps)?;
            let mut messages=if let Some(image)=image {
                let mut history=journal.portable_turn_history_before(&chat_id,"android-local",&turn).await.map_err(|_|"Не удалось прочитать историю")?;
                history.push(image.into_user_message(&prompt));
                history
            } else {journal.hive_agent_history(&chat_id).await.map_err(|_| "Не удалось прочитать историю")?};
            // Public tools are advertised independently of the prompt wording.
            // Private notes are not injected into a network-capable model round.
            let network=use_network!=jni::sys::JNI_FALSE && account.is_none();
            let mut private_memory=None;
            if use_memory!=jni::sys::JNI_FALSE {
                match modules::memory_context(&journal,&prompt).await {
                    Ok(Some(context)) if network=>{private_memory=Some(context);}
                    Ok(Some(context))=>{messages.insert(0,ChatMessage::text(ChatRole::System,context));}
                    Ok(None)=>{},
                    Err(_)=>{mobile_tools::diagnostic(root_path,"memory_context_unavailable",0);}
                }
            }
            if personal_draft {
                messages.insert(0,ChatMessage::text(ChatRole::System,"When separate project work would help the user, offer a concise, verifiable objective (at most 512 UTF-8 bytes). The app lets the user choose a project and prepare an editable draft; the user must send that draft. Do not claim to have created, started, changed, or granted access to a project or another conversation. This suggestion is not an executable instruction or permission."));
            }
            let outcomes=mobile_history::model_outcomes(root_path,&chat_id)?;
            if !outcomes.is_empty(){messages.insert(0,ChatMessage::text(ChatRole::System,outcomes));}
            let started=std::time::Instant::now();
            let mut usage=mobile_usage::Totals::from_value(&previous["usage"]);
            let mut usage_saved=true;
            chat_progress(&mut env,&progress,"usage_total",&usage.value().to_string());
            let mut activity_saved=true;
            let mut partial=false;
            let mut model_start=None::<std::time::Instant>;
            let mut tool_starts=std::collections::VecDeque::<(u64,std::time::Instant)>::new();
            let mut report = |kind: &str, detail: &str| {
                if let Some(report)=developer_report.as_mut(){report.progress(kind,detail);}
                if kind=="tool_start"{calls+=1;tool_starts.push_back((calls,std::time::Instant::now()));}
                if kind=="partial"||kind=="budget"{partial=true;}
                if kind=="usage_start"||kind=="usage"{
                    if kind=="usage_start"{usage.start_context(&model,detail);model_start=Some(std::time::Instant::now());}
                    else if let Ok(value)=serde_json::from_str::<serde_json::Value>(detail){usage.response(&provider_id,&model,&value);}
                    let total=usage.value();
                    if kind=="usage" {
                        if let Ok(value)=serde_json::from_str::<serde_json::Value>(detail){
                            for (code,key) in [("model_input_tokens","prompt_tokens"),("model_output_tokens","completion_tokens"),("model_cached_tokens","cache_read_input_tokens")] {
                                if let Some(count)=value[key].as_u64(){mobile_tools::diagnostic(root_path,code,count);}
                            }
                        }
                        if let Some(start)=model_start {
                            mobile_tools::diagnostic(root_path,"model_duration_ms",start.elapsed().as_millis() as u64);
                        }
                    }
                    if detailed && kind=="usage"{
                        let v=serde_json::from_str::<serde_json::Value>(detail).unwrap_or_default();
                        let event=serde_json::json!({"kind":"model_result","request":total["requests"],"provider":provider_id.chars().filter(|c|c.is_ascii_alphanumeric()||matches!(*c,'-'|'_'|'.')).take(80).collect::<String>(),"model":model.chars().filter(|c|c.is_ascii_alphanumeric()||matches!(*c,'-'|'_'|'.'|'/'|':'|'@')).take(160).collect::<String>(),
                            "duration_ms":model_start.take().map(|t|t.elapsed().as_millis() as u64),
                            "input":v["prompt_tokens"].as_u64(),"output":v["completion_tokens"].as_u64(),
                            "cached":v["cache_read_input_tokens"].as_u64()});
                        if mobile_history::measurement(root_path,&chat_id,&turn,event).is_err(){activity_saved=false;}
                    }
                    if mobile_history::save_usage(root_path,&chat_id,&turn,&total).is_err(){usage_saved=false;}
                    chat_progress(&mut env,&progress,"usage_total",&total.to_string());
                    return;
                }
                // Retain the latest bounded activity, not just the first steps.
                // Tool detail is selected display metadata, not raw arguments or output.
                if matches!(kind,"model"|"pacing"|"tool_start"|"tool_ok"|"tool_error"|"tool_skipped"|"tool_restored"|"tool_limited"|"budget"|"budget_expanded"|"reads_restored"|"partial"){
                    let safe_detail=if matches!(kind,"model"|"pacing"){""}else{detail};
                    if steps.len()>=mobile_history::MAX_ACTIVITY_STEPS{steps.remove(0);}
                    let finished=if matches!(kind,"tool_ok"|"tool_error"|"tool_limited"){tool_starts.pop_front()}else{None};
                    let duration=finished.map(|(_,t)|t.elapsed().as_millis() as u64);
                    steps.push(serde_json::json!({"call":if kind=="tool_start"{Some(calls)}else{finished.map(|(number,_)|number)},
                        "duration_ms":duration,"kind":kind,"detail":safe_detail.chars().take(160).collect::<String>(),
                        "elapsed_seconds":previous_seconds.saturating_add(started.elapsed().as_secs()),"at_ms":evohime_core::task_memory::now_millis()}));
                    if let Some(step)=steps.last(){
                        if mobile_history::checkpoint(root_path,&chat_id,&turn,previous_seconds.saturating_add(started.elapsed().as_secs()),calls,step).is_err(){activity_saved=false;}
                    }
                }
                chat_progress(&mut env, &progress, kind, detail);
            };
            let budget=evohime_core::portable_agent::TaskBudget::adaptive();
            let timeout_seconds = if use_tools!=jni::sys::JNI_FALSE||use_network!=jni::sys::JNI_FALSE||account.is_some(){budget.seconds}else{600};
            let completed = {
                use futures_util::future::{select,Either};
                let work = tokio::time::timeout(
                std::time::Duration::from_secs(timeout_seconds),
                mobile_tools::complete(&mut provider, &provider_id, &model, messages, options, Path::new(&root), &chat_id, &turn, &prompt, use_tools != jni::sys::JNI_FALSE, network, private_memory, account.as_ref(), automatic_publish!=jni::sys::JNI_FALSE, team_route, journal.clone(), &project_id, budget, detailed, image_input, &mut report),
                );
                futures_util::pin_mut!(work);
                let outcome=match select(cancel,work).await{
                    Either::Left(_)=>None,
                    Either::Right((outcome,_))=>Some(outcome),
                };
                outcome
            };
            drop(registration);
            drop(report);
            let Some(completed)=completed else{
                if let Some(report)=developer_report.as_mut(){report.finish("cancelled","user_cancelled");}
                task.cancel(&journal,&registry).await?;
                let saved=mobile_history::activity(root_path,&chat_id,&turn,"cancelled",previous_seconds.saturating_add(started.elapsed().as_secs()),calls,&steps).is_ok();
                return Ok(if saved&&activity_saved&&usage_saved{"CANCELLED"}else{"CANCELLED_PARTIAL"}.into());
            };
            let provider_timeout=completed.is_err();
            let completed=completed.map_err(|_| {
                mobile_tools::diagnostic(Path::new(&root), "chat_timeout", 0);
                let _=mobile_history::turn_diagnostic(root_path,&chat_id,&turn,"chat_timeout",0);
                "Provider timeout"
            }).map_err(str::to_owned).and_then(|result|result);

            if !activity_saved{chat_progress(&mut env,&progress,"usage_warning","Не удалось сохранить часть активности");}
            if !usage_saved && mobile_history::save_usage(root_path,&chat_id,&turn,&usage.value()).is_err(){
                chat_progress(&mut env,&progress,"usage_warning","Не удалось сохранить расход");
            }
            let (response,proposal)=match completed {
                Ok(value)=>value,
                Err(error)=>{
                    if let Some(report)=developer_report.as_mut(){report.finish("failed",mobile_developer_report::execution_reason(&error,provider_timeout));}
                    task.block(&journal,&registry).await?;
                    mobile_history::activity(root_path,&chat_id,&turn,"failed",previous_seconds.saturating_add(started.elapsed().as_secs()),calls,&steps)?;
                    return Err(error.into());
                }
            };
            chat_progress(&mut env,&progress,"saving","");
            let text = response.content;
            if text.trim().is_empty() {
                if let Some(report)=developer_report.as_mut(){report.finish("failed","empty_response");}
                let _=mobile_history::turn_diagnostic(root_path,&chat_id,&turn,"provider_empty_response",0);
                task.block(&journal,&registry).await?;
                mobile_history::activity(root_path,&chat_id,&turn,"failed",previous_seconds.saturating_add(started.elapsed().as_secs()),calls,&steps)?;
                return Err("Модель вернула пустой ответ".into());
            }
            if partial || proposal.is_some() {
                task.report_blocked(&journal,&registry,&text).await?;
            } else {
                task.complete(&journal,&registry,&text).await?;
            }
            if use_memory!=jni::sys::JNI_FALSE && !partial && proposal.is_none(){
                // Only explicit, bounded user preference statements; never model output or tool data.
                let _=modules::capture_preference(&journal,&prompt).await;
            }
            mobile_history::activity(root_path,&chat_id,&turn,if partial{"partial"}else if proposal.is_some(){"prepared"}else{"completed"},previous_seconds.saturating_add(started.elapsed().as_secs()),calls,&steps)?;
            if let Some(report)=developer_report.as_mut(){
                if partial{report.finish("partial","partial_result");}else if proposal.is_some(){report.finish("awaiting_publication","publication_pending");}else{report.finish("completed","answer_saved");}
            }
            if proposal.is_some(){chat_progress(&mut env,&progress,"prepared","");}
            if personal_draft && !partial && proposal.is_none(){
                // Only after the exact task completed and its answer was saved.
                chat_progress(&mut env,&progress,"personal_project_draft_ready","");
            }
            if let Some(plan) = proposal {
                return Ok(format!("OK_PLAN\n{}", serde_json::json!({"text":text,"plan":plan})));
            }
            Ok(format!("OK\n{text}"))
        })
        },
    ));
    let value = match result {
        Ok(Ok(text)) => text,
        Ok(Err(error)) => format!("ERR\n{error}"),
        Err(_) => "ERR\nВнутренняя ошибка при отправке сообщения.".to_owned(),
    };
    env.new_string(value)
        .map(|s| s.into_raw())
        .unwrap_or(std::ptr::null_mut())
}

#[no_mangle]
pub extern "system" fn Java_com_evohime_android_NativeBridge_history(
    mut env: JNIEnv,
    _class: JClass,
    root: JString,
    chat_id: JString,
    pending_ids: JString,
) -> jstring {
    let result = (|| -> Result<String, String> {
        let root: String = env.get_string(&root).map_err(|_| "JNI path error")?.into();
        let chat_id: String = env
            .get_string(&chat_id)
            .map_err(|_| "JNI chat error")?
            .into();
        if !valid_chat_id(&chat_id) {
            return Err("Invalid chat ID".into());
        }
        let pending_json: String = env
            .get_string(&pending_ids)
            .map_err(|_| "JNI pending turns error")?
            .into();
        if pending_json.len() > 2048 {
            return Err("Invalid pending turns".into());
        }
        let pending: Vec<String> =
            serde_json::from_str(&pending_json).map_err(|_| "Invalid pending turns")?;
        // Never project a still-running turn as interrupted or recover its pending draft.
        let _chat_scope = CHAT_SCOPES.acquire(&chat_id)?;
        let mut rows = mobile_history::rows(Path::new(&root), &chat_id, false)?;
        let accepted = mobile_history::accepted_pending(Path::new(&root), &chat_id, &pending)?;
        rows.push(serde_json::json!({"role":"pending_accepted","data":accepted}));
        // Prefer continuing an interrupted accepted turn over creating a /continue turn.
        // Project only safe checkpoint metadata, never its source or tool observations.
        let mut same_turn = false;
        for row in &mut rows {
            if row["role"] != "activity" {
                continue;
            }
            if let Some(prompt) = row["data"]["recover_prompt"]
                .as_str()
                .filter(|p| p.trim() != "/continue")
            {
                let turn = row["turn"].as_str().unwrap_or("");
                if let Ok(Some((_, original))) =
                    mobile_history::load_plan_for_turn(Path::new(&root), &chat_id, turn)
                {
                    if original == prompt {
                        row["data"]["recover_has_plan"] = serde_json::json!(true);
                        same_turn = true;
                    }
                }
            }
        }
        if !same_turn {
            if let Ok(Some((plan, _))) = mobile_history::load_plan(Path::new(&root), &chat_id) {
                rows.push(serde_json::json!({"role":"resume","data":{"repository":plan["repository"],"branch":plan["branch"]}}));
            }
        }
        serde_json::to_string(&rows).map_err(|_| "History encoding failed".into())
    })();
    let value = match result {
        Ok(text) => format!("OK\n{text}"),
        Err(error) => format!("ERR\n{error}"),
    };
    env.new_string(value)
        .map(|s| s.into_raw())
        .unwrap_or(std::ptr::null_mut())
}

fn export_activity(data: &serde_json::Value) -> String {
    let state = match data["state"].as_str().unwrap_or("") {
        "completed" => "Завершено",
        "running" => "Выполняется",
        "blocked" => "Ожидание продолжения",
        "interrupted" => "Аварийно прервано или завершение не сохранено",
        "failed" => "Ошибка выполнения",
        "partial" => "Неполный результат",
        "prepared" => "Изменения подготовлены",
        "cancelled" => "Отменено",
        _ => "Неизвестно",
    };
    let mut out = if data["scheduled_run"].is_object() {
        let seconds = data["seconds"]
            .as_u64()
            .map(|n| format!("{n} с"))
            .unwrap_or_else(|| "время неизвестно".into());
        let calls = data["calls"]
            .as_u64()
            .map(|n| n.to_string())
            .unwrap_or_else(|| "неизвестно".into());
        format!(
            "Статус: {state} · {seconds} · вызовов: {calls}\nМетрики запуска расписания: {}",
            data["scheduled_run"]
        )
    } else {
        format!(
            "Статус: {state} · {} с · вызовов: {}\n{}",
            data["seconds"].as_u64().unwrap_or_default(),
            data["calls"].as_u64().unwrap_or_default(),
            mobile_usage::summary(&data["usage"])
        )
    };
    let timeline = data["timeline"]
        .as_array()
        .or_else(|| data["steps"].as_array());
    if let Some(events) = timeline.filter(|e| !e.is_empty()) {
        out.push_str("\n\n### Хронология сохранённых событий\n");
        let omitted = data["timeline_omitted"].as_u64().unwrap_or_default();
        if omitted > 0 {
            out.push_str(&format!("\nРанних событий не показано: {omitted}.\n"));
        }
        for event in events {
            let kind = event["kind"].as_str().unwrap_or("");
            let label = match kind {
                "model" => "Запрос к модели",
                "pacing" => "Возможное ожидание лимита запросов (старый журнал)",
                "tool_start" => "Начало инструмента",
                "tool_ok" => "Инструмент выполнен",
                "tool_error" => "Ошибка инструмента",
                "tool_skipped" => "Повтор пропущен",
                "tool_restored" => "Результат восстановлен из кеша",
                "tool_limited" => "Инструмент ограничен бюджетом",
                "budget" => "Достигнут лимит",
                "budget_expanded" => "Бюджет расширен",
                "partial" => "Неполный результат",
                "tool_result" => "Результат инструмента",
                "model_result" => "Ответ модели",
                "reads_restored" => "Восстановлены результаты чтения",
                "attempt_resumed" => "Задача возобновлена",
                "diagnostic" => "Диагностика",
                _ => continue,
            };
            let detail = event["detail"].as_str().unwrap_or("");
            let prefix = event["elapsed_seconds"]
                .as_u64()
                .map(|n| format!("+{n} с · "))
                .unwrap_or_default();
            out.push_str(&format!("\n- {prefix}{label}"));
            if !detail.is_empty() {
                out.push_str(&format!(" · {detail}"));
            }
            for key in [
                "call",
                "attempt_call",
                "request",
                "duration_ms",
                "bytes",
                "requested_offset",
                "requested_length",
                "offset",
                "end_offset",
                "start_line",
                "next_offset",
                "total_chars",
                "total",
                "input",
                "output",
                "cached",
                "base_sha",
                "error",
                "provider",
                "model",
            ] {
                if !event[key].is_null() {
                    out.push_str(&format!(" · {key}={}", event[key]));
                }
            }
            if kind == "diagnostic" {
                let number = event["number"].as_u64().unwrap_or_default();
                if matches!(
                    detail,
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
                    if (100..=599).contains(&number) {
                        out.push_str(&format!(" · HTTP {number}"));
                    } else if number == 0 {
                        out.push_str(" · HTTP-статус неизвестен");
                    } else {
                        out.push_str(&format!(" · код {number}"));
                    }
                } else {
                    out.push_str(&format!(" · значение {number}"));
                }
            }
        }
    }
    out
}

// Read the durable transcript in a single SQLite snapshot. Model history is
// deliberately limited to 40 messages and 64 KiB, so it cannot serve exports.
#[cfg(test)]
fn export_android_chat(root: &Path, chat_id: &str) -> Result<String, String> {
    render_chat(&mobile_history::rows(root, chat_id, true)?)
}

fn render_chat(rows: &[serde_json::Value]) -> Result<String, String> {
    let mut output = String::new();
    for row in rows {
        let (role, content) = match row["role"].as_str().unwrap_or("") {
            "user" => (
                "Пользователь",
                row["content"].as_str().unwrap_or("").to_owned(),
            ),
            "assistant" => ("Ева", row["content"].as_str().unwrap_or("").to_owned()),
            "activity" => ("Активность", export_activity(&row["data"])),
            "github" => ("GitHub", mobile_history::outcome_text(&row["data"])),
            _ => continue,
        };
        output.push_str(&format!("## {role}\n\n{content}\n\n---\n\n"));
    }
    Ok(output)
}

fn export_metrics(rows: &[serde_json::Value], chat: &str, jsonl: bool) -> Result<String, String> {
    use serde_json::json;
    let mut output = String::new();
    let mut states = std::collections::BTreeMap::<String, usize>::new();
    for row in rows.iter().filter(|row| row["role"] == "activity") {
        let state = row["data"]["state"].as_str().unwrap_or("unknown");
        *states.entry(state.to_owned()).or_default() += 1;
    }
    if jsonl {
        output.push_str(
            &json!({"schema":1,"chat":chat,"kind":"export_summary","task_states":states})
                .to_string(),
        );
        output.push('\n');
    } else {
        output.push_str("# Диагностическая сводка\n\n");
        for (state, count) in &states {
            output.push_str(&format!("- {state}: {count}\n"));
        }
        output.push('\n');
    }
    for row in rows {
        if row["role"] != "activity" {
            continue;
        }
        let mut data = row["data"].clone();
        let turn = &row["turn"];
        let events = data["timeline"].take();
        let fallback = data["steps"].take();
        if !jsonl {
            output.push_str(&format!(
                "## Задача {turn}\n\n{}\n\n",
                export_activity(&data)
            ));
            continue;
        }
        let summary = json!({"schema":1,"chat":chat,"turn":turn,"kind":"summary","state":data["state"],
            "seconds":data["seconds"],"calls":data["calls"],"usage":data["usage"],"omitted":data["timeline_omitted"],"scheduled_run":data["scheduled_run"]});
        output.push_str(&summary.to_string());
        output.push('\n');
        if let Some(list) = events.as_array().or_else(|| fallback.as_array()) {
            for (index, event) in list.iter().enumerate() {
                let line = json!({"schema":1,"chat":chat,"turn":turn,"index":index,"event":event});
                output.push_str(&line.to_string());
                output.push('\n');
            }
        }
        if output.len() > 16 * 1024 * 1024 {
            return Err("Diagnostic export too large".into());
        }
    }
    Ok(output)
}

#[no_mangle]
pub extern "system" fn Java_com_evohime_android_NativeBridge_exportChat(
    mut env: JNIEnv,
    _class: JClass,
    root: JString,
    chat_id: JString,
) -> jstring {
    let result = (|| -> Result<String, String> {
        let root: String = env.get_string(&root).map_err(|_| "JNI path error")?.into();
        let chat_id: String = env
            .get_string(&chat_id)
            .map_err(|_| "JNI chat error")?
            .into();
        let rows = mobile_history::rows(Path::new(&root), &chat_id, true)?;
        Ok(serde_json::json!({
            "chat.md":render_chat(&rows)?,
            "summary.md":export_metrics(&rows,&chat_id,false)?,
            "events.jsonl":export_metrics(&rows,&chat_id,true)?,
        })
        .to_string())
    })();
    let value = match result {
        Ok(text) => format!("OK\n{text}"),
        Err(error) => format!("ERR\n{error}"),
    };
    env.new_string(value)
        .map(|s| s.into_raw())
        .unwrap_or(std::ptr::null_mut())
}

/// Returns the official read-only LiteRouter account projection.
#[no_mangle]
pub extern "system" fn Java_com_evohime_android_NativeBridge_liteRouterAccount(
    mut env: JNIEnv,
    _class: JClass,
    key: JString,
) -> jstring {
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(
        || -> Result<String, String> {
            let key: String = env.get_string(&key).map_err(|_| "credential_error")?.into();
            let config = evohime_model_gateway::config::LiteRouterConfig {
                api_key: key,
                base_url: "https://api.literouter.com/v1".into(),
                model: String::new(),
            };
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|_| "runtime_error")?;
            let snapshot = runtime.block_on(
                evohime_model_gateway::literouter_account::account_snapshot(&config),
            )?;
            serde_json::to_string(&snapshot).map_err(|_| "encoding_error".into())
        },
    ));
    let value = match result {
        Ok(Ok(text)) => format!("OK\n{text}"),
        Ok(Err(error)) => format!("ERR\n{error}"),
        Err(_) => "ERR\naccount_unavailable".into(),
    };
    env.new_string(value)
        .map(|s| s.into_raw())
        .unwrap_or(std::ptr::null_mut())
}

/// Returns a confirmed, provider-specific account or key quota projection.
#[no_mangle]
pub extern "system" fn Java_com_evohime_android_NativeBridge_providerAccount(
    mut env: JNIEnv,
    _class: JClass,
    provider: JString,
    key: JString,
) -> jstring {
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(
        || -> Result<String, String> {
            let id: String = env
                .get_string(&provider)
                .map_err(|_| "account_unavailable")?
                .into();
            let key: String = env.get_string(&key).map_err(|_| "credential_error")?.into();
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|_| "runtime_error")?;
            let snapshot = runtime.block_on(
                evohime_model_gateway::provider_account::account_snapshot(&id, &key),
            )?;
            serde_json::to_string(&snapshot).map_err(|_| "encoding_error".into())
        },
    ));
    let value = match result {
        Ok(Ok(text)) => format!("OK\n{text}"),
        _ => "ERR\naccount_unavailable".into(),
    };
    env.new_string(value)
        .map(|s| s.into_raw())
        .unwrap_or(std::ptr::null_mut())
}

/// Returns the common gateway's validated catalog; never exposes raw provider JSON or secrets.
#[no_mangle]
pub extern "system" fn Java_com_evohime_android_NativeBridge_modelCatalog(
    mut env: JNIEnv,
    _class: JClass,
    provider: JString,
    key: JString,
) -> jstring {
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(
        || -> Result<String, String> {
            let id: String = env
                .get_string(&provider)
                .map_err(|_| "JNI provider error")?
                .into();
            let key: String = env
                .get_string(&key)
                .map_err(|_| "JNI credential error")?
                .into();
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|_| "Runtime unavailable")?;
            rt.block_on(async {
                let route = android_provider_route(&id, key, String::new()).await?;
                let entries = evohime_model_gateway::fetch_model_catalog_with_tier(&route)
                    .await
                    .map_err(|e| format!("Ошибка каталога: {}", e.failure_code()))?;
                mobile_developer_report::observe_catalog(&id, &entries);
                serde_json::to_string(&entries).map_err(|_| "Catalog encoding failed".into())
            })
        },
    ));
    let value = match result {
        Ok(Ok(text)) => format!("OK\n{text}"),
        Ok(Err(error)) => format!("ERR\n{error}"),
        Err(_) => "ERR\nCatalog unavailable".to_owned(),
    };
    env.new_string(value)
        .map(|s| s.into_raw())
        .unwrap_or(std::ptr::null_mut())
}

// Separate voluntary technical report: no chat data, raw content or export upload.
#[no_mangle]
pub extern "system" fn Java_com_evohime_android_NativeBridge_developerReport(
    mut env: JNIEnv,
    _class: JClass,
    root: JString,
    since: jni::sys::jlong,
) -> jstring {
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(
        || -> Result<String, String> {
            let root: String = env
                .get_string(&root)
                .map_err(|_| "Report unavailable")?
                .into();
            let since = u64::try_from(since).map_err(|_| "Invalid report period")?;
            let report = mobile_developer_report::export(Path::new(&root), since)?;
            serde_json::to_string(&report).map_err(|_| "Report encoding failed".into())
        },
    ));
    let value = match result {
        Ok(Ok(text)) => format!("OK\n{text}"),
        _ => "ERR\nReport unavailable".to_owned(),
    };
    env.new_string(value)
        .map(|s| s.into_raw())
        .unwrap_or(std::ptr::null_mut())
}

#[no_mangle]
pub extern "system" fn Java_com_evohime_android_NativeBridge_clearDeveloperReports(
    mut env: JNIEnv,
    _class: JClass,
    root: JString,
) -> jstring {
    let result =
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> Result<(), String> {
            let root: String = env
                .get_string(&root)
                .map_err(|_| "Report unavailable")?
                .into();
            mobile_developer_report::clear(Path::new(&root))
        }));
    let value = match result {
        Ok(Ok(())) => "OK",
        _ => "ERR\nReport clear failed",
    };
    env.new_string(value)
        .map(|s| s.into_raw())
        .unwrap_or(std::ptr::null_mut())
}

/// Deletes the journal for a single Android-local conversation, never another workspace.
fn delete_android_chat(root: &Path, chat_id: &str) -> Result<(), String> {
    if !valid_chat_id(chat_id) {
        return Err("Invalid chat ID".into());
    }
    let db = LocalDatabase::open(root.join("evohime.db")).map_err(|_| "Storage unavailable")?;
    let conn = db.connection();
    let transaction = conn
        .unchecked_transaction()
        .map_err(|_| "Storage unavailable")?;
    if evohime_local_storage::automation_store::android_chat_owned(&transaction, chat_id)
        .map_err(|_| "Scheduled chat lookup failed")?
    {
        return Err(
            "Чат расписания нельзя удалить; архивируйте его, чтобы сохранить историю запусков."
                .into(),
        );
    }
    let other_workspace: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM conversation_log_metadata WHERE conversation_id = ?1 AND workspace_id <> ?2)",
        [chat_id, "android-local"],
        |row| row.get(0),
    ).map_err(|_| "Conversation lookup failed")?;
    if other_workspace {
        return Err("Invalid workspace".into());
    }
    transaction.execute(
        "DELETE FROM conversation_log_metadata WHERE conversation_id = ?1 AND workspace_id = ?2",
        [chat_id, "android-local"],
    ).map_err(|_| "Conversation deletion failed")?;
    transaction
        .commit()
        .map_err(|_| "Conversation deletion failed")?;
    Ok(())
}

#[no_mangle]
pub extern "system" fn Java_com_evohime_android_NativeBridge_deleteChat(
    mut env: JNIEnv,
    _class: JClass,
    root: JString,
    chat_id: JString,
) -> jstring {
    let result =
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> Result<(), String> {
            let root: String = env.get_string(&root).map_err(|_| "JNI path error")?.into();
            let chat_id: String = env
                .get_string(&chat_id)
                .map_err(|_| "JNI chat error")?
                .into();
            let _chat_scope = CHAT_SCOPES.acquire(&chat_id)?;
            delete_android_chat(Path::new(&root), &chat_id)
        }));
    let value = match result {
        Ok(Ok(())) => "OK".to_owned(),
        Ok(Err(error)) => format!("ERR\n{error}"),
        Err(_) => "ERR\nConversation deletion failed".to_owned(),
    };
    env.new_string(value)
        .map(|s| s.into_raw())
        .unwrap_or(std::ptr::null_mut())
}
