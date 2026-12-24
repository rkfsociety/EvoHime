//! Registry and invocation proxy for isolated EvoHime service modules.
//!
//! Each external module advertises its capabilities through
//! [`evohime_service_contract::ServiceDescriptor`]. `ModuleRegistry` validates
//! descriptors, tracks availability, enforces Core permission checks before
//! dispatch, and routes capability invocations without coupling `evohime-core`
//! to module-internal implementations.

use serde_json::Value;
use std::collections::BTreeMap;
use std::future::Future;
use std::io::{Read, Write};
#[cfg(windows)]
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, RwLock};
#[cfg(windows)]
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

use evohime_service_contract::{
    compute_service_proof, decode_frame, dispatch_request, encode_frame, generate_handshake_nonce,
    generate_session_secret, validate_descriptor, ServiceCapabilityDescriptor,
    ServiceContractError, ServiceDescriptor, ServiceHandler, ServiceRequest, ServiceResponse,
    MAX_SERVICE_FRAME_BYTES, SERVICE_SESSION_SECRET_ENV,
};

/// Boxed `Send` future returned by [`ServiceTransport`].
pub type ServiceFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Created only after Core has recorded a policy-authorized action.
pub struct ApprovedWindowAction {
    id: String,
    target: Value,
    input: Value,
    cancellation: tokio_util::sync::CancellationToken,
    created: std::time::Instant,
}

/// Transport abstraction between `evohime-core` and an isolated service module.
pub trait ServiceTransport: Send + Sync {
    /// Generic and linked transports cannot authorize foreground input.
    fn control(&self, _: ApprovedWindowAction) -> ServiceFuture<'_, Result<Value, String>> {
        Box::pin(async { Err("desktop_transport_unavailable".into()) })
    }

    /// Sends one [`ServiceRequest`] to the target module and awaits its
    /// [`ServiceResponse`].
    fn send(
        &self,
        request: ServiceRequest,
    ) -> ServiceFuture<'_, Result<ServiceResponse, ServiceContractError>>;
}

/// Runtime availability state of a registered service module.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModuleAvailability {
    /// Module is healthy and ready to accept invocations.
    Ready,
    /// Module is temporarily unreachable or disabled; invocations fail cleanly
    /// with [`evohime_service_contract::ServiceErrorCode::Unavailable`].
    Unavailable {
        /// Diagnostic reason why the module is unavailable.
        reason: String,
    },
}

/// Summary snapshot of a registered service module for diagnostics and UI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegisteredModuleInfo {
    /// Canonical module identifier.
    pub service_id: String,
    /// Running module version.
    pub version: String,
    /// Current availability state.
    pub availability: ModuleAvailability,
    /// Number of capabilities exposed by this module.
    pub capability_count: usize,
}

struct RegisteredModule {
    descriptor: ServiceDescriptor,
    availability: ModuleAvailability,
    transport: Arc<dyn ServiceTransport>,
}

#[derive(Default)]
struct RegistryState {
    modules: BTreeMap<String, RegisteredModule>,
    capability_owner: BTreeMap<String, String>,
}

/// Canonical list of isolated service module executables discovered beside
/// `evohime-core.exe`.
pub const SERVICE_MODULE_EXECUTABLES: [&str; 13] = [
    "evohime-evals.exe",
    "evohime-media-voice.exe",
    "evohime-research.exe",
    "evohime-remote.exe",
    "evohime-ambient.exe",
    "evohime-computer-use.exe",
    "evohime-workflow.exe",
    "evohime-rag-memory.exe",
    "evohime-tools-workspace.exe",
    "evohime-tools-exec.exe",
    "evohime-model-adapters.exe",
    "evohime-model-router.exe",
    "evohime-verify.exe",
];

/// Launch arguments passed to a service-module executable when Core spawns it
/// as a child. Executables not listed here are started without arguments.
pub const SERVICE_MODULE_LAUNCH_ARGS: &[(&str, &[&str])] = &[("evohime-verify.exe", &["--serve"])];

/// Returns the launch arguments for `exe_name`, or an empty slice.
pub fn service_module_launch_args(exe_name: &str) -> &'static [&'static str] {
    SERVICE_MODULE_LAUNCH_ARGS
        .iter()
        .find(|(name, _)| *name == exe_name)
        .map_or(&[], |(_, args)| args)
}

/// Thread-safe registry and invocation proxy for external service modules.
#[derive(Clone, Default)]
pub struct ModuleRegistry {
    state: Arc<RwLock<RegistryState>>,
}

/// In-process transport for explicitly linked, trusted portable service handlers.
///
/// This preserves the same bounded request/response contract and registry
/// permission gate. It does not provide child-process isolation or hot restart.
struct LinkedServiceTransport<H> {
    handler: Arc<H>,
}

impl<H: ServiceHandler + 'static> ServiceTransport for LinkedServiceTransport<H> {
    fn send(
        &self,
        request: ServiceRequest,
    ) -> ServiceFuture<'_, Result<ServiceResponse, ServiceContractError>> {
        let handler = Arc::clone(&self.handler);
        Box::pin(async move {
            let frame = encode_frame(&request)?;
            let request = decode_frame::<ServiceRequest>(&frame)?;
            tokio::task::spawn_blocking(move || {
                let response = dispatch_request(handler.as_ref(), request);
                decode_frame::<ServiceResponse>(&encode_frame(&response)?)
            })
            .await
            .map_err(|_| ServiceContractError::unavailable("linked service failed"))?
        })
    }
}

/// [`ServiceTransport`] backed by a child service-module process speaking
/// `evohime-service-contract` frames over `stdin`/`stdout`.
///
/// Every spawned child receives a fresh session secret through the
/// [`SERVICE_SESSION_SECRET_ENV`] environment variable and must complete the
/// one-shot `Authenticate` handshake before the first real request. A failed
/// handshake kills the child and reports
/// [`evohime_service_contract::ServiceErrorCode::Unavailable`]; the next
/// request spawns a new child and retries the handshake.
pub struct StdioProcessTransport {
    executable: PathBuf,
    launch_args: Vec<String>,
    process: Arc<Mutex<Option<ServiceChild>>>,
}

impl Clone for StdioProcessTransport {
    fn clone(&self) -> Self {
        Self {
            executable: self.executable.clone(),
            launch_args: self.launch_args.clone(),
            process: Arc::clone(&self.process),
        }
    }
}

impl StdioProcessTransport {
    /// Creates a lazy process transport for `executable`.
    ///
    /// `launch_args` are passed to every spawned child (service executables
    /// such as `evohime-verify.exe` select their serving mode through them).
    pub fn new(executable: impl AsRef<Path>, launch_args: &[&str]) -> Self {
        Self {
            executable: executable.as_ref().to_path_buf(),
            launch_args: launch_args.iter().map(|arg| (*arg).to_string()).collect(),
            process: Arc::new(Mutex::new(None)),
        }
    }

    fn send_blocking(
        &self,
        request: ServiceRequest,
    ) -> Result<ServiceResponse, ServiceContractError> {
        let frame = encode_frame(&request)?;
        let mut guard = self
            .process
            .lock()
            .map_err(|_| ServiceContractError::unavailable("service process lock poisoned"))?;
        let keep = self.keep_session(&request, guard.is_some());
        let action = matches!(
            &request,
            ServiceRequest::Invoke { capability, .. } if capability == "computer_use.execute_toggle"
        );
        exchange_session(
            &mut guard,
            keep,
            action,
            || self.spawn_authenticated_child(),
            |child| exchange_frame(&mut child.0, &frame),
        )
    }

    fn keep_session(&self, request: &ServiceRequest, active: bool) -> bool {
        let file = self.executable.file_name().and_then(|name| name.to_str());
        file == Some("evohime-computer-use.exe")
            && !matches!(request, ServiceRequest::Shutdown)
            && (active || matches!(request, ServiceRequest::Invoke { .. }))
    }

    /// Spawns a child process with a fresh session secret and completes the
    /// `Authenticate` handshake before the child becomes usable. On any
    /// handshake failure the child is killed so the next request starts from a
    /// clean state.
    fn spawn_authenticated_child(&self) -> Result<ServiceChild, ServiceContractError> {
        let session_secret = generate_session_secret().map_err(|err| {
            ServiceContractError::unavailable(format!(
                "failed to generate service session secret: {}",
                err.message
            ))
        })?;
        let mut command = Command::new(&self.executable);
        #[cfg(windows)]
        command.creation_flags(CREATE_NO_WINDOW);
        let mut child = command
            .args(&self.launch_args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .env(SERVICE_SESSION_SECRET_ENV, &session_secret)
            .spawn()
            .map_err(|err| {
                ServiceContractError::unavailable(format!(
                    "failed to spawn {}: {err}",
                    self.executable.display()
                ))
            })?;
        if let Err(err) = authenticate_child(&mut child, &session_secret) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(err);
        }
        Ok(ServiceChild(child, session_secret))
    }
}

/// Performs the one-shot `Authenticate` handshake with a freshly spawned child
/// process: a fresh nonce, the HMAC proof over it, and an
/// [`ServiceResponse::Authenticated`] acknowledgement.
fn authenticate_child(child: &mut Child, session_secret: &str) -> Result<(), ServiceContractError> {
    let nonce = generate_handshake_nonce().map_err(|err| {
        ServiceContractError::unavailable(format!(
            "failed to generate handshake nonce: {}",
            err.message
        ))
    })?;
    let proof = compute_service_proof(session_secret, &nonce);
    let frame = encode_frame(&ServiceRequest::Authenticate { nonce, proof })?;
    let stdin = child
        .stdin
        .as_mut()
        .ok_or_else(|| ServiceContractError::unavailable("service stdin is unavailable"))?;
    if let Err(err) = stdin.write_all(&frame).and_then(|()| stdin.flush()) {
        return Err(ServiceContractError::unavailable(format!(
            "failed to write authentication frame: {err}"
        )));
    }
    let stdout = child
        .stdout
        .as_mut()
        .ok_or_else(|| ServiceContractError::unavailable("service stdout is unavailable"))?;
    match read_response_frame(stdout)? {
        ServiceResponse::Authenticated => Ok(()),
        ServiceResponse::Error { error, .. } => Err(ServiceContractError::unavailable(format!(
            "service authentication rejected: {}",
            error.message
        ))),
        other => Err(ServiceContractError::unavailable(format!(
            "unexpected response to the authentication handshake: {other:?}"
        ))),
    }
}

/// Reads one length-prefixed [`ServiceResponse`] frame from the child stdout.
fn read_response_frame(stdout: &mut impl Read) -> Result<ServiceResponse, ServiceContractError> {
    let mut len_buf = [0u8; 4];
    if let Err(err) = stdout.read_exact(&mut len_buf) {
        return Err(ServiceContractError::unavailable(format!(
            "failed to read response header: {err}"
        )));
    }
    let payload_len = u32::from_be_bytes(len_buf) as usize;
    if payload_len > MAX_SERVICE_FRAME_BYTES {
        return Err(ServiceContractError::invalid_input(format!(
            "service response {payload_len} bytes exceeds limit {MAX_SERVICE_FRAME_BYTES}"
        )));
    }
    let mut full_frame = Vec::with_capacity(4 + payload_len);
    full_frame.extend_from_slice(&len_buf);
    full_frame.resize(4 + payload_len, 0);
    if let Err(err) = stdout.read_exact(&mut full_frame[4..]) {
        return Err(ServiceContractError::unavailable(format!(
            "failed to read response body: {err}"
        )));
    }
    decode_frame(&full_frame)
}

// The last shared slot owner reaps the child. A transient spawn_blocking
// clone must never invalidate another request's live UIA observation.
struct ServiceChild(Child, String);

impl Drop for ServiceChild {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn exchange_session<T, R>(
    slot: &mut Option<T>,
    keep: bool,
    require_existing: bool,
    spawn: impl FnOnce() -> Result<T, ServiceContractError>,
    exchange: impl FnOnce(&mut T) -> Result<R, ServiceContractError>,
) -> Result<R, ServiceContractError> {
    let mut session = match slot.take() {
        Some(session) => session,
        None if require_existing => {
            return Err(ServiceContractError::unavailable(
                "desktop session lost; observe again",
            ));
        }
        None => spawn()?,
    };
    // Never replay a frame after an I/O failure: dispatch may have occurred.
    let response = exchange(&mut session)?;
    if keep {
        *slot = Some(session);
    }
    Ok(response)
}

fn exchange_frame(
    child: &mut Child,
    frame: &[u8],
) -> Result<ServiceResponse, ServiceContractError> {
    let stdin = child
        .stdin
        .as_mut()
        .ok_or_else(|| ServiceContractError::unavailable("service stdin is unavailable"))?;
    if let Err(err) = stdin.write_all(frame).and_then(|()| stdin.flush()) {
        return Err(ServiceContractError::unavailable(format!(
            "failed to write to service stdin: {err}"
        )));
    }
    let stdout = child
        .stdout
        .as_mut()
        .ok_or_else(|| ServiceContractError::unavailable("service stdout is unavailable"))?;
    read_response_frame(stdout)
}

impl StdioProcessTransport {
    fn dispatch_window_action(&self, action: ApprovedWindowAction) -> Result<Value, String> {
        if self.executable.file_name().and_then(|n| n.to_str()) != Some("evohime-computer-use.exe")
        {
            return Err("desktop_wrong_service".to_owned());
        }
        let mut slot = self.process.lock().map_err(|_| "desktop_unavailable")?;
        let child = slot.as_mut().ok_or("desktop_session_lost")?;
        if action.cancellation.is_cancelled() || action.created.elapsed().as_secs() >= 5 {
            return Err("desktop_action_expired".into());
        }
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|_| "desktop_clock")?
            .as_millis() as u64;
        let body = serde_json::json!({"id":action.id, "time":now, "target":action.target, "input":action.input}).to_string();
        let proof = compute_service_proof(&child.1, &format!("window-control-v1/{body}"));
        let frame = encode_frame(&ServiceRequest::Invoke {
            request_id: action.id.clone(),
            capability: "computer_use.control_window".into(),
            caller_session_id: Some(action.id.clone()),
            payload: serde_json::json!({"body":body,"proof":proof}),
        })
        .map_err(|_| "desktop_invalid_action")?;
        if action.cancellation.is_cancelled() {
            return Err("desktop_cancelled".into());
        }
        match exchange_frame(&mut child.0, &frame) {
            Ok(ServiceResponse::InvokeResult {
                request_id,
                payload,
            }) if request_id == action.id => Ok(payload),
            Ok(ServiceResponse::Error { error, .. }) => {
                Err(format!("desktop_control: {}", error.message))
            }
            _ => {
                *slot = None;
                Err("desktop_unknown_effect_do_not_retry".into())
            }
        }
    }
}

impl ServiceTransport for StdioProcessTransport {
    fn control(&self, action: ApprovedWindowAction) -> ServiceFuture<'_, Result<Value, String>> {
        let this = self.clone();
        Box::pin(async move {
            tokio::task::spawn_blocking(move || this.dispatch_window_action(action))
                .await
                .map_err(|_| "desktop_unknown_effect_do_not_retry".to_owned())?
        })
    }

    fn send(
        &self,
        request: ServiceRequest,
    ) -> ServiceFuture<'_, Result<ServiceResponse, ServiceContractError>> {
        // Blocking process I/O must not stall a Core worker thread: long
        // capabilities (plan review, grounded research) run for minutes.
        let this = self.clone();
        Box::pin(async move {
            tokio::task::spawn_blocking(move || this.send_blocking(request))
                .await
                .map_err(|error| {
                    ServiceContractError::unavailable(format!(
                        "service module task failed: {error}"
                    ))
                })?
        })
    }
}

// Pin the native desktop contract before publishing any advertised routes.
fn validate_desktop_routes(descriptor: &ServiceDescriptor) -> Result<(), ServiceContractError> {
    for cap in &descriptor.capabilities {
        let permission = match cap.name.as_str() {
            "computer_use.screen_info"
            | "computer_use.passive_events"
            | "computer_use.window_candidates"
            | "computer_use.observe_window" => "computer_use.read",
            "computer_use.execute_toggle" | "computer_use.control_window" => "computer_use.execute",
            _ => continue,
        };
        let permissions = &cap.required_permissions;
        let allowed = permissions.iter().any(|item| item == permission);
        if descriptor.service_id != "computer-use" || !allowed {
            return Err(ServiceContractError::permission_denied(
                "invalid native desktop capability owner or permission",
            ));
        }
    }
    Ok(())
}

fn validate_window_sample(
    target: &serde_json::Value,
    sample: &serde_json::Value,
    read_only: bool,
) -> Result<(), ServiceContractError> {
    let bad_sample = || ServiceContractError::invalid_input("invalid desktop observation");
    let window = sample["window"].as_object().ok_or_else(bad_sample)?;
    let fields = [
        "hwnd",
        "pid",
        "thread_id",
        "process_start_filetime",
        "bounds",
        "dpi",
    ];
    // Captions can change independently and must not be used as identity.
    for field in fields {
        if target[field].is_null() || target[field] != sample["window"][field] {
            return Err(bad_sample());
        }
    }
    let nodes = sample["nodes"].as_array().ok_or_else(bad_sample)?;
    if window.len() != fields.len()
        || sample["status"] != "bounded_sample"
        || sample["action_authority"].as_bool() != Some(false)
        || sample["sensitive"].as_bool() != Some(true)
        || sample["persistence"] != "ephemeral_only"
        || nodes.is_empty()
        || nodes.len() > 96
        || (read_only && (!sample["observation"].is_null() || sample["action_ttl_ms"] != 0))
    {
        return Err(bad_sample());
    }
    Ok(())
}

fn select_app_window(candidates: &Value, pid: u32) -> Result<Value, String> {
    if pid == 0
        || candidates["status"] != "candidates_only"
        || candidates["truncated"].as_bool() != Some(false)
        || candidates["action_authority"].as_bool() != Some(false)
    {
        return Err("desktop_incomplete_candidates".into());
    }
    let windows = candidates["windows"].as_array().ok_or("no_windows")?;
    let mut matching = windows.iter().filter(|window| window["pid"] == pid);
    let selected = matching.next().ok_or("desktop_window_not_found")?;
    let mut target = selected.clone();
    if matching.next().is_some() {
        return Err("desktop_ambiguous_window".into());
    }
    if let Some(fields) = target.as_object_mut() {
        fields.remove("title");
    }
    Ok(target)
}

fn summarize_text_input(node: &Value) -> Option<Value> {
    if !matches!(node["control_type"].as_i64(), Some(50004 | 50030)) {
        return None;
    }
    let evidence = &node["text_input"];
    let bounds = &node["physical_screen_bounds"];
    let has_area = matches!((bounds["left"].as_i64(), bounds["top"].as_i64(), bounds["right"].as_i64(), bounds["bottom"].as_i64()),
        (Some(l), Some(t), Some(r), Some(b)) if l < r && t < b);
    let focusable = evidence["keyboard_focusable"].as_bool();
    let focused = evidence["focused"].as_bool();
    let offscreen = evidence["offscreen"].as_bool();
    let read_only = [
        evidence["value_read_only"].as_bool(),
        evidence["text_read_only"].as_bool(),
    ];
    let state = if read_only.contains(&Some(true)) {
        "read_only"
    } else if read_only.contains(&Some(false))
        && evidence["text_read_only_ambiguous"].as_bool() != Some(true)
        && node["enabled"].as_bool() == Some(true)
        && has_area
        && focusable == Some(true)
        && offscreen == Some(false)
    {
        "writable"
    } else {
        "unknown"
    };
    Some(
        serde_json::json!({"state": state, "keyboard_focusable": focusable,
        "focused": focused, "offscreen": offscreen}),
    )
}

fn summarize_app_window(sample: &Value, pid: u32) -> Result<Value, String> {
    let nodes = sample["nodes"].as_array().ok_or("desktop_no_controls")?;
    let count = |kind: i32| {
        nodes
            .iter()
            .filter(|node| node["control_type"] == kind)
            .count()
    };
    let elements: Vec<_> = nodes.iter().take(96).map(|node| {
        let b = &node["physical_screen_bounds"];
        let mut entry = serde_json::json!({"kind":node["control_type"].as_i64(),"enabled":node["enabled"].as_bool(),
            "bounds":[b["left"].as_i64(),b["top"].as_i64(),b["right"].as_i64(),b["bottom"].as_i64()]});
        if let Some(input) = summarize_text_input(node) {
            entry["text_input"] = input;
        }
        entry
    }).collect();
    let writable = |element: &&Value| element["text_input"]["state"] == "writable";
    let writable_count = elements.iter().filter(writable).count();
    let focused_count = elements
        .iter()
        .filter(writable)
        .filter(|e| e["text_input"]["focused"].as_bool() == Some(true))
        .count();
    Ok(serde_json::json!({
        "pid": pid,
        "status": "bounded_sample",
        "complete_tree": false,
        "controls": nodes.len(),
        "elements": elements,
        "document_controls": count(50030),
        "writable_text_inputs": writable_count,
        "focused_writable_text_inputs": focused_count,
        "buttons": count(50000),
        "checkboxes": count(50002),
        "edit_fields": count(50004),
        "checked_checkboxes": nodes.iter().filter(|node| {
            node["control_type"] == 50002 && node["toggle_state"].as_bool() == Some(true)
        }).count()
    }))
}

impl ModuleRegistry {
    pub(crate) async fn control_window(
        &self,
        id: String,
        target: Value,
        input: Value,
        cancellation: tokio_util::sync::CancellationToken,
    ) -> Result<Value, String> {
        let transport = {
            let state = self.state.read().map_err(|_| "desktop_unavailable")?;
            let module = state
                .modules
                .get("computer-use")
                .ok_or("desktop_unavailable")?;
            if !matches!(module.availability, ModuleAvailability::Ready)
                || !module.descriptor.capabilities.iter().any(|c| {
                    c.name == "computer_use.control_window"
                        && c.required_permissions == ["computer_use.execute"]
                })
            {
                return Err("desktop_control_unavailable".into());
            }
            Arc::clone(&module.transport)
        };
        transport
            .control(ApprovedWindowAction {
                id,
                target,
                input,
                cancellation,
                created: std::time::Instant::now(),
            })
            .await
    }

    /// Reads a bounded UIA summary without exposing captions, labels or action tokens.
    pub async fn inspect_app(&self, input: Value) -> Result<serde_json::Value, String> {
        let pid = input["pid"]
            .as_u64()
            .and_then(|pid| u32::try_from(pid).ok())
            .filter(|pid| *pid != 0)
            .ok_or("desktop_invalid_pid")?;
        let target = if input["window_id"].as_str().is_some() && input["app"].as_str().is_some() {
            crate::activity_observation::approved_target(self, &input).await?
        } else if input["window_id"].is_null() && input["app"].is_null() {
            let candidates = self
                .desktop_read("computer_use.window_candidates", serde_json::json!({}))
                .await?;
            select_app_window(&candidates, pid)?
        } else {
            return Err("desktop_exact_window_required".into());
        };
        let sample = self
            .desktop_read("computer_use.observe_window", target)
            .await?;
        let mut summary = summarize_app_window(&sample, pid)?;
        if let Some(window) = input["window_id"].as_str() {
            summary["window_id"] = serde_json::json!(window);
        }
        Ok(summary)
    }

    pub(crate) async fn desktop_read(
        &self,
        capability: &str,
        payload: serde_json::Value,
    ) -> Result<serde_json::Value, String> {
        let id = generate_handshake_nonce().map_err(|_| "desktop_request_unavailable")?;
        self.desktop_read_with_id(id, capability, payload)
            .await
            .map_err(|_| "desktop_observation_unavailable".into())
    }

    /// Reads a desktop capability with the original typed service error.
    pub(crate) async fn desktop_read_detailed(
        &self,
        capability: &str,
        payload: Value,
    ) -> Result<Value, ServiceContractError> {
        let id = generate_handshake_nonce()?;
        self.desktop_read_with_id(id, capability, payload).await
    }

    async fn desktop_read_with_id(
        &self,
        id: String,
        capability: &str,
        payload: Value,
    ) -> Result<Value, ServiceContractError> {
        self.invoke(id, capability, payload, None, |permissions| {
            if permissions == ["computer_use.read"] {
                Ok(())
            } else {
                Err("desktop_permission_mismatch".into())
            }
        })
        .await
    }

    /// Creates an empty [`ModuleRegistry`].
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers the existing portable service handlers for an embedded runtime.
    ///
    /// The caller still authorizes each invocation; registration does not expose
    /// these capabilities to a model or enable background execution.
    pub fn linked_portable() -> Result<Self, ServiceContractError> {
        let registry = Self::new();
        registry.register_linked(evohime_model_adapters::ModelAdaptersService::new())?;
        registry.register_linked(evohime_model_router::ModelRouterService::new())?;
        registry.register_linked(evohime_rag_memory::RagMemoryService::new())?;
        registry.register_linked(evohime_workflow::WorkflowEngineService::new())?;
        Ok(registry)
    }

    /// Attaches one trusted handler using the shared service transport contract.
    pub fn register_linked<H: ServiceHandler + 'static>(
        &self,
        handler: H,
    ) -> Result<(), ServiceContractError> {
        let descriptor = handler.descriptor();
        self.register(
            descriptor,
            Arc::new(LinkedServiceTransport {
                handler: Arc::new(handler),
            }),
        )
    }

    /// Discovers isolated service executables inside `bin_dir`, queries their
    /// capabilities via [`StdioProcessTransport`], and registers every healthy
    /// service. Missing executables are skipped cleanly.
    pub async fn discover_and_attach_services(&self, bin_dir: &Path) -> Vec<String> {
        let mut attached = Vec::new();
        for exe_name in SERVICE_MODULE_EXECUTABLES {
            let exe_path = bin_dir.join(exe_name);
            if !exe_path.is_file() {
                continue;
            }
            let transport: Arc<dyn ServiceTransport> = Arc::new(StdioProcessTransport::new(
                exe_path,
                service_module_launch_args(exe_name),
            ));
            let Ok(ServiceResponse::Capabilities(descriptor)) =
                transport.send(ServiceRequest::DescribeCapabilities).await
            else {
                continue;
            };
            let service_id = descriptor.service_id.clone();
            if self.register(descriptor, transport).is_ok() {
                attached.push(service_id);
            }
        }
        attached
    }

    /// Validates and registers a service module with its transport.
    ///
    /// Rejects invalid descriptors or capability name collisions with already
    /// registered modules.
    pub fn register(
        &self,
        descriptor: ServiceDescriptor,
        transport: Arc<dyn ServiceTransport>,
    ) -> Result<(), ServiceContractError> {
        validate_descriptor(&descriptor)?;
        validate_desktop_routes(&descriptor)?;

        let mut guard = self
            .state
            .write()
            .map_err(|_| ServiceContractError::unavailable("module registry lock poisoned"))?;

        if let Some(existing) = guard.modules.get(&descriptor.service_id) {
            let old_caps: Vec<String> = existing
                .descriptor
                .capabilities
                .iter()
                .map(|c| c.name.clone())
                .collect();
            for cap in old_caps {
                guard.capability_owner.remove(&cap);
            }
        }

        for cap in &descriptor.capabilities {
            if let Some(owner) = guard.capability_owner.get(&cap.name) {
                if owner != &descriptor.service_id {
                    return Err(ServiceContractError::invalid_input(format!(
                        "capability '{}' is already owned by module '{}'",
                        cap.name, owner
                    )));
                }
            }
        }

        for cap in &descriptor.capabilities {
            guard
                .capability_owner
                .insert(cap.name.clone(), descriptor.service_id.clone());
        }

        guard.modules.insert(
            descriptor.service_id.clone(),
            RegisteredModule {
                descriptor,
                availability: ModuleAvailability::Ready,
                transport,
            },
        );
        Ok(())
    }

    /// Updates the availability state of a registered module.
    pub fn set_availability(
        &self,
        service_id: &str,
        availability: ModuleAvailability,
    ) -> Result<(), ServiceContractError> {
        let mut guard = self
            .state
            .write()
            .map_err(|_| ServiceContractError::unavailable("module registry lock poisoned"))?;
        let module = guard.modules.get_mut(service_id).ok_or_else(|| {
            ServiceContractError::not_found(format!("unknown service module: {service_id}"))
        })?;
        module.availability = availability;
        Ok(())
    }

    /// Lists all registered modules and their current availability.
    pub fn list_modules(&self) -> Vec<RegisteredModuleInfo> {
        let Ok(guard) = self.state.read() else {
            return Vec::new();
        };
        guard
            .modules
            .values()
            .map(|m| RegisteredModuleInfo {
                service_id: m.descriptor.service_id.clone(),
                version: m.descriptor.version.clone(),
                availability: m.availability.clone(),
                capability_count: m.descriptor.capabilities.len(),
            })
            .collect()
    }

    /// Probes every registered module with `Ping` and updates its availability
    /// state in place, returning the number of healthy modules.
    pub async fn refresh_health(&self) -> usize {
        let targets = {
            let Ok(guard) = self.state.read() else {
                return 0;
            };
            guard
                .modules
                .iter()
                .map(|(id, m)| (id.clone(), Arc::clone(&m.transport)))
                .collect::<Vec<_>>()
        };
        let mut healthy = 0usize;
        for (service_id, transport) in targets {
            match transport.send(ServiceRequest::Ping).await {
                Ok(ServiceResponse::Pong { .. }) => {
                    let _ = self.set_availability(&service_id, ModuleAvailability::Ready);
                    healthy = healthy.saturating_add(1);
                }
                Ok(other) => {
                    let _ = self.set_availability(
                        &service_id,
                        ModuleAvailability::Unavailable {
                            reason: format!("unexpected ping response: {other:?}"),
                        },
                    );
                }
                Err(err) => {
                    let _ = self.set_availability(
                        &service_id,
                        ModuleAvailability::Unavailable {
                            reason: err.message,
                        },
                    );
                }
            }
        }
        healthy
    }

    /// Returns the capability descriptor for `capability_name`, if registered.
    pub fn capability(&self, capability_name: &str) -> Option<ServiceCapabilityDescriptor> {
        let guard = self.state.read().ok()?;
        let service_id = guard.capability_owner.get(capability_name)?;
        let module = guard.modules.get(service_id)?;
        module
            .descriptor
            .capabilities
            .iter()
            .find(|c| c.name == capability_name)
            .cloned()
    }

    /// Returns all registered capabilities across currently `Ready` modules
    /// for projection into Core's tool catalog.
    pub fn list_ready_capabilities(&self) -> Vec<(String, ServiceCapabilityDescriptor)> {
        let Ok(guard) = self.state.read() else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for module in guard.modules.values() {
            if matches!(module.availability, ModuleAvailability::Ready) {
                for cap in &module.descriptor.capabilities {
                    out.push((module.descriptor.service_id.clone(), cap.clone()));
                }
            }
        }
        out
    }

    /// Authorizes via `authorize_permissions` and invokes `capability_name` on
    /// its owning module.
    pub async fn invoke<F>(
        &self,
        request_id: impl Into<String>,
        capability_name: &str,
        payload: serde_json::Value,
        caller_session_id: Option<String>,
        authorize_permissions: F,
    ) -> Result<serde_json::Value, ServiceContractError>
    where
        F: FnOnce(&[String]) -> Result<(), String>,
    {
        let request_id = request_id.into();
        let (transport, required_permissions) = {
            let guard = self
                .state
                .read()
                .map_err(|_| ServiceContractError::unavailable("module registry lock poisoned"))?;
            let service_id = guard.capability_owner.get(capability_name).ok_or_else(|| {
                ServiceContractError::not_found(format!(
                    "capability '{capability_name}' is not registered"
                ))
            })?;
            let module = guard.modules.get(service_id).ok_or_else(|| {
                ServiceContractError::unavailable(format!(
                    "service module '{service_id}' is missing"
                ))
            })?;
            if let ModuleAvailability::Unavailable { reason } = &module.availability {
                return Err(ServiceContractError::unavailable(format!(
                    "service module '{service_id}' is unavailable: {reason}"
                )));
            }
            let cap = module
                .descriptor
                .capabilities
                .iter()
                .find(|c| c.name == capability_name)
                .ok_or_else(|| {
                    ServiceContractError::not_found(format!(
                        "capability '{capability_name}' is not advertised by '{service_id}'"
                    ))
                })?;
            (
                Arc::clone(&module.transport),
                cap.required_permissions.clone(),
            )
        };

        if let Err(reason) = authorize_permissions(&required_permissions) {
            return Err(ServiceContractError::permission_denied(reason));
        }

        let selection = (capability_name == "computer_use.observe_window")
            .then(|| (payload.clone(), caller_session_id.is_none()));
        let response = transport
            .send(ServiceRequest::Invoke {
                request_id: request_id.clone(),
                capability: capability_name.to_owned(),
                payload,
                caller_session_id,
            })
            .await?;

        match response {
            ServiceResponse::InvokeResult {
                request_id: resp_id,
                payload,
            } if resp_id == request_id => {
                if let Some((target, read_only)) = selection {
                    validate_window_sample(&target, &payload, read_only)?;
                }
                Ok(payload)
            }
            ServiceResponse::InvokeResult {
                request_id: resp_id,
                ..
            } => Err(ServiceContractError::invalid_input(format!(
                "mismatched response request_id: expected '{request_id}', got '{resp_id}'"
            ))),
            ServiceResponse::Error { error, .. } => Err(error),
            other => Err(ServiceContractError::invalid_input(format!(
                "unexpected response kind for Invoke: {other:?}"
            ))),
        }
    }

    /// Invokes `capability_name` only when a `Ready` service module owns it;
    /// returns `None` if no ready module owns the capability, allowing Core to
    /// fall back cleanly during incremental migration.
    pub async fn invoke_if_ready<F>(
        &self,
        request_id: impl Into<String>,
        capability_name: &str,
        payload: serde_json::Value,
        caller_session_id: Option<String>,
        authorize_permissions: F,
    ) -> Option<Result<serde_json::Value, ServiceContractError>>
    where
        F: FnOnce(&[String]) -> Result<(), String>,
    {
        let is_ready = {
            let guard = self.state.read().ok()?;
            let service_id = guard.capability_owner.get(capability_name)?;
            let module = guard.modules.get(service_id)?;
            matches!(module.availability, ModuleAvailability::Ready)
        };
        if !is_ready {
            return None;
        }
        Some(
            self.invoke(
                request_id,
                capability_name,
                payload,
                caller_session_id,
                authorize_permissions,
            )
            .await,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use evohime_service_contract::{ServiceErrorCode, SERVICE_CONTRACT_VERSION};

    struct MockTransport;

    struct FailingDesktopTransport;

    impl ServiceTransport for FailingDesktopTransport {
        fn send(
            &self,
            request: ServiceRequest,
        ) -> ServiceFuture<'_, Result<ServiceResponse, ServiceContractError>> {
            Box::pin(async move {
                match request {
                    ServiceRequest::Invoke { request_id, .. } => Ok(ServiceResponse::Error {
                        request_id: Some(request_id),
                        error: ServiceContractError::invalid_input("private diagnostic"),
                    }),
                    _ => Ok(ServiceResponse::Pong {
                        contract_version: SERVICE_CONTRACT_VERSION,
                    }),
                }
            })
        }
    }

    #[tokio::test]
    async fn detailed_desktop_read_preserves_service_error_code() {
        let registry = ModuleRegistry::new();
        let mut descriptor = sample_descriptor("computer-use", "computer_use.passive_events");
        descriptor.capabilities[0].required_permissions = vec!["computer_use.read".into()];
        registry
            .register(descriptor, Arc::new(FailingDesktopTransport))
            .expect("desktop registration");
        let error = registry
            .desktop_read_detailed(
                "computer_use.passive_events",
                serde_json::json!({"operation":"start"}),
            )
            .await
            .expect_err("service failure");
        assert_eq!(error.code, ServiceErrorCode::InvalidInput);
    }

    impl ServiceTransport for MockTransport {
        fn send(
            &self,
            request: ServiceRequest,
        ) -> ServiceFuture<'_, Result<ServiceResponse, ServiceContractError>> {
            Box::pin(async move {
                match request {
                    ServiceRequest::Invoke {
                        request_id,
                        capability,
                        payload,
                        ..
                    } => Ok(ServiceResponse::InvokeResult {
                        request_id,
                        payload: serde_json::json!({
                            "handled_by": capability,
                            "echo": payload
                        }),
                    }),
                    _ => Ok(ServiceResponse::Pong {
                        contract_version: SERVICE_CONTRACT_VERSION,
                    }),
                }
            })
        }
    }

    fn sample_descriptor(service_id: &str, cap_name: &str) -> ServiceDescriptor {
        ServiceDescriptor {
            service_id: service_id.to_owned(),
            version: "0.1.0".to_owned(),
            contract_version: SERVICE_CONTRACT_VERSION,
            capabilities: vec![ServiceCapabilityDescriptor {
                name: cap_name.to_owned(),
                description: "Sample capability".to_owned(),
                input_schema: serde_json::json!({"type": "object"}),
                required_permissions: vec!["media.generate".to_owned()],
                supports_streaming: false,
            }],
        }
    }

    #[test]
    fn only_desktop_invocations_start_a_persistent_session() {
        let desktop = StdioProcessTransport::new("evohime-computer-use.exe", &[]);
        let worker = desktop.clone();
        let other = StdioProcessTransport::new("evohime-verify.exe", &[]);
        let observe = ServiceRequest::Invoke {
            request_id: "read".into(),
            capability: "computer_use.observe_window".into(),
            payload: Value::Null,
            caller_session_id: None,
        };
        assert!(Arc::ptr_eq(&desktop.process, &worker.process));
        assert!(!worker.keep_session(&ServiceRequest::DescribeCapabilities, false));
        assert!(worker.keep_session(&observe, false));
        assert!(worker.keep_session(&ServiceRequest::Ping, true));
        assert!(!worker.keep_session(&ServiceRequest::Shutdown, true));
        assert!(!other.keep_session(&observe, false));
    }

    #[test]
    fn desktop_session_survives_worker_clones_and_fails_closed_after_io_loss() {
        let shared = Arc::new(Mutex::new(None));
        let spawn = || Ok(0_u32);
        let step = |counter: &mut u32| {
            *counter += 1;
            Ok(*counter)
        };
        {
            let worker = Arc::clone(&shared);
            let mut slot = worker.lock().expect("lock");
            let first = exchange_session(&mut slot, true, false, spawn, step);
            assert_eq!(first.expect("observe"), 1);
        }
        let mut slot = shared.lock().expect("lock");
        let second = exchange_session(&mut slot, true, true, spawn, step);
        assert_eq!(second.expect("same session"), 2);
        let mut attempts = 0;
        let failed = exchange_session(&mut slot, true, true, spawn, |_| {
            attempts += 1;
            Err::<(), _>(ServiceContractError::unavailable("lost response"))
        });
        assert!(failed.is_err());
        assert_eq!(attempts, 1);
        assert!(slot.is_none());
        assert!(exchange_session(&mut slot, true, true, spawn, step).is_err());
        assert!(slot.is_none());
        let next = exchange_session(&mut slot, false, false, spawn, step);
        assert_eq!(next.expect("fresh session"), 1);
        assert!(slot.is_none());
    }

    #[test]
    fn desktop_inspection_is_unique_and_keeps_labels_private() {
        use serde_json::json;

        let window = json!({"pid": 42, "title": "private"});
        let mut list = json!({
            "status": "candidates_only", "truncated": false,
            "action_authority": false, "windows": [window, {"pid": 7}]
        });
        let target = select_app_window(&list, 42).expect("one match");
        assert_eq!(target, json!({"pid": 42}));
        assert!(select_app_window(&list, 8).is_err());
        list["truncated"] = json!(true);
        assert!(select_app_window(&list, 42).is_err());
        list["truncated"] = json!(false);
        list["windows"][1] = window;
        assert!(select_app_window(&list, 42).is_err());

        let sample = json!({"nodes": [
            {"control_type": 50002, "name": "private", "toggle_state": true},
            {"control_type": 50004}, {"control_type": 50000}
        ]});
        let summary = summarize_app_window(&sample, 42).expect("summary");
        assert_eq!(summary["controls"], 3);
        assert_eq!(summary["checked_checkboxes"], 1);
        assert_eq!(summary["edit_fields"], 1);
        assert_eq!(summary["buttons"], 1);
        assert!(!summary.to_string().contains("private"));
    }

    #[test]
    fn desktop_document_requires_explicit_readonly_and_focus_evidence() {
        use serde_json::json;
        let document = json!({"control_type": 50030, "enabled": true, "name": "private",
            "physical_screen_bounds":{"left": 1,"top": 2,"right": 3,"bottom": 4},
            "text_input":{"keyboard_focusable":true,"focused":true,"offscreen":false,
                "text_read_only":false,"text":"private"}});
        let mut conflict = document.clone();
        conflict["text_input"]["value_read_only"] = json!(true);
        let mut ambiguous = document.clone();
        ambiguous["text_input"]["value_read_only"] = json!(false);
        ambiguous["text_input"]["text_read_only"] = Value::Null;
        ambiguous["text_input"]["text_read_only_ambiguous"] = json!(true);
        let mut hidden = document.clone();
        hidden["text_input"]["offscreen"] = json!(true);
        let mut empty = document.clone();
        empty["physical_screen_bounds"]["right"] = json!(1);
        let mut unfocused = document.clone();
        unfocused["text_input"]["focused"] = json!(false);
        let summary = summarize_app_window(
            &json!({"nodes":[document, conflict, hidden, empty, unfocused, ambiguous,
            {"control_type":50030,"enabled":true}]}),
            42,
        )
        .unwrap();
        assert_eq!(summary["edit_fields"], 0);
        assert_eq!(summary["document_controls"], 7);
        assert_eq!(summary["writable_text_inputs"], 2);
        assert_eq!(summary["focused_writable_text_inputs"], 1);
        assert_eq!(summary["elements"][1]["text_input"]["state"], "read_only");
        assert_eq!(summary["elements"][5]["text_input"]["state"], "unknown");
        assert_eq!(summary["elements"][6]["text_input"]["state"], "unknown");
        assert!(!summary.to_string().contains("private"));
    }

    #[test]
    fn desktop_routes_require_the_native_owner_and_permission() {
        let registry = ModuleRegistry::new();
        let mut descriptor = sample_descriptor("computer-use", "computer_use.observe_window");
        let transport = Arc::new(MockTransport);
        assert!(registry
            .register(descriptor.clone(), transport.clone())
            .is_err());
        descriptor.capabilities[0].required_permissions = vec!["computer_use.read".to_owned()];
        let mut foreign = descriptor.clone();
        foreign.service_id = "other".to_owned();
        assert!(registry.register(foreign, transport.clone()).is_err());
        registry
            .register(descriptor.clone(), transport.clone())
            .expect("native observation");
        descriptor.capabilities[0].name = "computer_use.execute_toggle".to_owned();
        assert!(registry.register(descriptor, transport).is_err());
    }

    #[test]
    fn window_sample_must_match_selection_and_read_only_scope() {
        use serde_json::json;

        let mut target = json!({
            "hwnd": "a1", "pid": 42, "thread_id": 8, "dpi": 96,
            "process_start_filetime": "123456",
            "bounds": {"left": 0, "top": 0, "right": 100, "bottom": 80}
        });
        let mut sample = json!({
            "window": target, "status": "bounded_sample", "nodes": [{"index": 0}],
            "action_authority": false, "sensitive": true, "persistence": "ephemeral_only",
            "observation": null, "action_ttl_ms": 0
        });
        target["title"] = json!("mutable");
        assert!(validate_window_sample(&target, &sample, true).is_ok());
        for field in sample["window"].as_object().expect("window").keys() {
            let mut changed = target.clone();
            changed[field.as_str()] = json!(null);
            assert!(validate_window_sample(&changed, &sample, true).is_err());
        }
        let mut changed = target.clone();
        changed["pid"] = json!(43);
        assert!(validate_window_sample(&changed, &sample, true).is_err());
        sample["observation"] = json!("unexpected");
        assert!(validate_window_sample(&target, &sample, true).is_err());
        sample["observation"] = json!(null);
        sample["action_authority"] = json!(true);
        assert!(validate_window_sample(&target, &sample, true).is_err());
    }

    #[tokio::test]
    async fn registry_rejects_an_echo_instead_of_a_window_sample() {
        let registry = ModuleRegistry::new();
        let name = "computer_use.observe_window";
        let mut descriptor = sample_descriptor("computer-use", name);
        descriptor.capabilities[0].required_permissions = vec!["computer_use.read".to_owned()];
        registry
            .register(descriptor, Arc::new(MockTransport))
            .expect("register desktop");
        let target = serde_json::json!({"hwnd": "a1"});
        let error = registry
            .invoke("read-1", name, target, None, |_| Ok(()))
            .await
            .expect_err("echo is not a sample");
        assert_eq!(error.code, ServiceErrorCode::InvalidInput);
    }

    /// Pins the handshake proof derivation used by `StdioProcessTransport` to
    /// the published RFC 4231 test case 2, so a regression in the contract's
    /// HMAC implementation cannot go unnoticed on the Core side.
    #[test]
    fn service_proof_matches_the_published_rfc4231_vector() {
        // RFC 4231 test case 2: key = "Jefe", data = "what do ya want for nothing?".
        assert_eq!(
            compute_service_proof("Jefe", "what do ya want for nothing?"),
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
    }

    #[tokio::test]
    async fn linked_portable_services_dispatch_real_handlers_with_permissions() {
        let registry = ModuleRegistry::linked_portable().expect("portable modules");
        assert_eq!(registry.list_modules().len(), 4);
        let payload = serde_json::json!({"profile_id": "routmy", "model": "chosen-model"});
        let denied = registry
            .invoke(
                "denied",
                "model_router.resolve_explicit_profile",
                payload.clone(),
                None,
                |_| Err("denied".into()),
            )
            .await
            .expect_err("permission gate");
        assert_eq!(denied.code, ServiceErrorCode::PermissionDenied);
        let result = registry
            .invoke(
                "route",
                "model_router.resolve_explicit_profile",
                payload,
                None,
                |perms| {
                    assert_eq!(perms, &["model.route"]);
                    Ok(())
                },
            )
            .await
            .expect("route resolution");
        assert_eq!(result["profile_id"], "rout");
        assert_eq!(result["model"], "chosen-model");
        let bad_batch = registry
            .invoke(
                "batch",
                "adapter.validate_tool_batch",
                serde_json::json!({"ids": ["same", "same"]}),
                None,
                |perms| {
                    assert_eq!(perms, &["model.normalize"]);
                    Ok(())
                },
            )
            .await
            .expect_err("duplicate ids");
        assert_eq!(bad_batch.code, ServiceErrorCode::InvalidInput);
        let good_batch = registry
            .invoke(
                "good-batch",
                "adapter.validate_tool_batch",
                serde_json::json!({"ids": ["one", "two"]}),
                None,
                |_| Ok(()),
            )
            .await
            .expect("valid batch");
        assert_eq!(good_batch["valid"], true);
    }

    #[tokio::test]
    async fn registers_and_invokes_capability() {
        let registry = ModuleRegistry::new();
        registry
            .register(
                sample_descriptor("media-voice", "media.generate_image"),
                Arc::new(MockTransport),
            )
            .expect("register module");

        let result = registry
            .invoke(
                "req-1",
                "media.generate_image",
                serde_json::json!({"prompt": "cat"}),
                None,
                |perms| {
                    assert_eq!(perms, &["media.generate"]);
                    Ok(())
                },
            )
            .await
            .expect("invoke succeeds");

        assert_eq!(result["handled_by"], "media.generate_image");
        assert_eq!(result["echo"]["prompt"], "cat");
    }

    #[tokio::test]
    async fn unavailable_module_returns_typed_unavailable() {
        let registry = ModuleRegistry::new();
        registry
            .register(
                sample_descriptor("evals", "evals.run"),
                Arc::new(MockTransport),
            )
            .expect("register");
        registry
            .set_availability(
                "evals",
                ModuleAvailability::Unavailable {
                    reason: "restarting".to_owned(),
                },
            )
            .expect("set unavailable");

        let err = registry
            .invoke(
                "req-2",
                "evals.run",
                serde_json::json!({}),
                None,
                |_| Ok(()),
            )
            .await
            .expect_err("must fail with unavailable");
        assert_eq!(err.code, ServiceErrorCode::Unavailable);
    }

    #[tokio::test]
    async fn permission_denial_blocks_dispatch() {
        let registry = ModuleRegistry::new();
        registry
            .register(
                sample_descriptor("research", "research.fetch"),
                Arc::new(MockTransport),
            )
            .expect("register");

        let err = registry
            .invoke(
                "req-3",
                "research.fetch",
                serde_json::json!({}),
                None,
                |_| Err("denied by policy".to_owned()),
            )
            .await
            .expect_err("must fail with permission denied");
        assert_eq!(err.code, ServiceErrorCode::PermissionDenied);
    }

    #[tokio::test]
    async fn invoke_if_ready_returns_none_when_missing_or_unavailable_and_refresh_health_recovers()
    {
        let registry = ModuleRegistry::new();
        assert!(registry
            .invoke_if_ready(
                "req-4",
                "evals.run",
                serde_json::json!({}),
                None,
                |_| Ok(())
            )
            .await
            .is_none());

        registry
            .register(
                sample_descriptor("evals", "evals.run"),
                Arc::new(MockTransport),
            )
            .expect("register");
        assert_eq!(registry.list_ready_capabilities().len(), 1);

        registry
            .set_availability(
                "evals",
                ModuleAvailability::Unavailable {
                    reason: "maintenance".to_owned(),
                },
            )
            .expect("set unavailable");
        assert!(registry
            .invoke_if_ready(
                "req-5",
                "evals.run",
                serde_json::json!({}),
                None,
                |_| Ok(())
            )
            .await
            .is_none());

        assert_eq!(registry.refresh_health().await, 1);
        let res = registry
            .invoke_if_ready(
                "req-6",
                "evals.run",
                serde_json::json!({}),
                None,
                |_| Ok(()),
            )
            .await
            .expect("ready module must return Some")
            .expect("invoke succeeds");
        assert_eq!(res["handled_by"], "evals.run");
    }
}
