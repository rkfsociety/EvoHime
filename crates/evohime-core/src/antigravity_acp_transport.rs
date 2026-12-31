//! ACP v1 native ordinary-turn transport with version-bound configuration readback.
//! Explicit ordinary-chat native Full only. Entry requires a committed
//! authenticated Main one-use consent and separate durable launch/prompt claims.
//! ACP callbacks and a Windows Job Object are not filesystem/network isolation.
//! No unattended Hive path or independent containment backend is provided.

use serde::de::{Error as _, MapAccess, SeqAccess, Visitor};
use serde::Deserialize;
use serde_json::{json, Map, Number, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::Path;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::time::{timeout_at, Instant};
use tokio_util::sync::CancellationToken;

const ACP_ARGS: &[&str] = &[
    "acp",
    "--sandbox",
    "--process-per-session",
    "--include-default-customizations=false",
    "--disable-telemetry",
];
const MAX_FRAME: usize = 64 * 1024;
const MAX_INPUT: usize = 32 * 1024;
const MAX_WIRE_BYTES: usize = 4 * 1024 * 1024;
const MAX_FRAMES: usize = 4096;
const MAX_TEXT: usize = 128 * 1024;
const MAX_STDERR: usize = 64 * 1024;
const SETUP_TIMEOUT: Duration = Duration::from_secs(30);
const TURN_TIMEOUT: Duration = Duration::from_secs(600);
const CLEANUP_TIMEOUT: Duration = Duration::from_secs(3);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Failure {
    InvalidIntent,
    AuthorityUnavailable,
    Transport,
    Protocol,
    AuthenticationRequired,
    Configuration,
    ConfigurationDrift,
    UnexpectedCallback,
    Limit,
    Timeout,
    CancelledBeforeDispatch,
    CancelledDuringDispatch,
    CleanupUnconfirmed,
}
type Result<T> = std::result::Result<T, Failure>;

// Never derive Debug/Serialize on structures that contain prompts, paths,
// process/session IDs or agent output. Only a matching conversation journal
// may consume the bounded agent text; no logging or renderer broadcast here.
#[derive(Clone, PartialEq, Eq)]
struct Selection {
    cli_version: String,
    flat_id: String,
    base_model: String,
    thought_level: Option<String>,
    native_mode: String,
    // This digest is the exact externally validated flat/base/effort mapping;
    // no model-ID suffix interpretation is performed in the wire transport.
    verified_mapping_digest: String,
}
enum AuthorityBoundary {
    // Explicit, one-use native USER privilege scope, not an Eva limited mode
    // or OS sandbox. The owner must see and confirm this exact distinction.
    NativeUserFullOwnerConfirmed {
        consent_receipt_id: String,
        native_scope_digest: String,
    },
    // Independent containment proof: never inferred from Job/ACP metadata.
    #[cfg(test)]
    IndependentlyContained {
        containment_identity: String,
        attestation_digest: String,
    },
}
struct TurnIntent {
    grant_id: String,
    grant_revision: u64,
    task_id: String,
    chat_id: String,
    project_id: String,
    project_version: u64,
    identity_digest: String,
    executable_digest: String,
    authority: AuthorityBoundary,
    cwd: String,
    selection: Selection,
    prompt: String,
    prompt_digest: String,
}

fn safe_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value.as_bytes()[0].is_ascii_alphanumeric()
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
}
fn digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn positive(value: u64) -> bool {
    value > 0 && value <= 9_007_199_254_740_991
}
fn bounded(value: &str, max: usize) -> bool {
    !value.is_empty() && value.len() <= max && !value.chars().any(char::is_control)
}
impl AuthorityBoundary {
    fn valid(&self) -> bool {
        match self {
            Self::NativeUserFullOwnerConfirmed {
                consent_receipt_id,
                native_scope_digest,
            } => bounded(consent_receipt_id, 128) && digest(native_scope_digest),
            #[cfg(test)]
            Self::IndependentlyContained {
                containment_identity,
                attestation_digest,
            } => bounded(containment_identity, 128) && digest(attestation_digest),
        }
    }
}
impl TurnIntent {
    fn valid(&self) -> bool {
        bounded(&self.grant_id, 128) && positive(self.grant_revision)
            && bounded(&self.task_id, 128) && bounded(&self.chat_id, 128)
            && bounded(&self.project_id, 128) && positive(self.project_version)
            && digest(&self.identity_digest) && digest(&self.executable_digest)
            && self.authority.valid()
            && bounded(&self.cwd, 2048) && Path::new(&self.cwd).is_absolute()
            && crate::antigravity_acp_probe::supported_native_cli_version(&self.selection.cli_version)
            && safe_id(&self.selection.flat_id) && safe_id(&self.selection.base_model)
            && self.selection.thought_level.as_deref().is_none_or(safe_id)
            // Observed default is native ACP mode, NOT an EvoHime permission.
            // Other native modes require a separately verified product contract.
            && self.selection.native_mode == "default"
            && digest(&self.selection.verified_mapping_digest)
            && !self.prompt.is_empty() && self.prompt.len() <= MAX_INPUT
            && digest(&self.prompt_digest)
            && crate::sha256_hex(self.prompt.as_bytes()) == self.prompt_digest
    }
}

// The private backend binds the actual immutable Core receipt and exact
// AuthorityBoundary before any launch.
// Native Full requires an explicit one-shot owner confirmation of actual ambient
// native OS-user authority, exact request/model/prompt pin, no persistent grant.
// IndependentlyContained requires independently verified OS identity/root/network.
// A bool from IPC, CLI sandbox flags or process-job membership is insufficient.
// The factory must be cancellation-safe and own all descendants. Use only ACP_ARGS,
// exact verified agy binary/digest/version, no inherited provider/bridge credentials,
// no shell invocation and no unattended Hive or mode fallback.
#[cfg(windows)]
#[path = "antigravity_native_process_owner.rs"]
mod native_process_owner;

// The authenticated Main approval and Core atomic one-use launch claim
// mint the permit here. No raw constructor, Deserialize, Clone, Default,
// IPC input, or metadata-derived authority.
#[cfg(windows)]
mod native_admission {
    use super::{AuthorityBoundary, Selection, TurnIntent};
    use std::path::{Path, PathBuf};
    use std::time::Instant;

    pub(super) struct LaunchFields {
        pub(super) consent_receipt_id: String,
        pub(super) native_scope_digest: String,
        pub(super) request_digest: String,
        pub(super) grant_id: String,
        pub(super) grant_revision: u64,
        pub(super) task_id: String,
        pub(super) chat_id: String,
        pub(super) project_id: String,
        pub(super) project_version: u64,
        pub(super) identity_digest: String,
        pub(super) prompt_digest: String,
        pub(super) selection: Selection,
        pub(super) executable_path: PathBuf,
        pub(super) executable_sha256: String,
        pub(super) executable_volume_serial: u32,
        pub(super) executable_file_index: u64,
        pub(super) canonical_cwd: PathBuf,
        pub(super) cwd_volume_serial: u32,
        pub(super) cwd_file_index: u64,
        pub(super) launch_deadline: Instant,
    }
    pub(super) struct CoreVerifiedNativeLaunchPermit {
        fields: LaunchFields,
    }
    impl CoreVerifiedNativeLaunchPermit {
        pub(super) fn matches_intent(&self, intent: &TurnIntent) -> bool {
            let f = &self.fields;
            let (receipt, scope) = match &intent.authority {
                AuthorityBoundary::NativeUserFullOwnerConfirmed {
                    consent_receipt_id,
                    native_scope_digest,
                } => (consent_receipt_id, native_scope_digest),
                #[cfg(test)]
                AuthorityBoundary::IndependentlyContained { .. } => return false,
            };
            let now = Instant::now();
            intent.valid()
                && now < f.launch_deadline
                && f.launch_deadline.saturating_duration_since(now) <= super::SETUP_TIMEOUT
                && super::digest(&f.request_digest)
                && &f.consent_receipt_id == receipt
                && &f.native_scope_digest == scope
                && f.grant_id == intent.grant_id
                && f.grant_revision == intent.grant_revision
                && f.task_id == intent.task_id
                && f.chat_id == intent.chat_id
                && f.project_id == intent.project_id
                && f.project_version == intent.project_version
                && f.identity_digest == intent.identity_digest
                && f.prompt_digest == intent.prompt_digest
                && f.selection == intent.selection
                && f.executable_sha256 == intent.executable_digest
                && f.canonical_cwd.as_path() == Path::new(&intent.cwd)
        }
        // Consumed once by the exact process owner.
        pub(super) fn into_fields(self) -> LaunchFields {
            self.fields
        }
        // Permit mint is private to the native transport and requires the
        // sealed committed FIFO ticket. No constructor accepts IPC input.
        pub(super) fn from_committed(
            ticket: &crate::ordinary_chat_turn_queue::NativeCommittedTurn,
            intent: &TurnIntent,
        ) -> super::Result<Self> {
            let scope = ticket.scope();
            let permit = Self {
                fields: LaunchFields {
                    consent_receipt_id: ticket.confirmation_id().to_owned(),
                    native_scope_digest: ticket.scope_digest().to_owned(),
                    request_digest: scope.intent_digest.clone(),
                    grant_id: intent.grant_id.clone(),
                    grant_revision: intent.grant_revision,
                    task_id: scope.task_id.clone(),
                    chat_id: scope.chat_id.clone(),
                    project_id: scope.project_id.clone(),
                    project_version: u64::try_from(scope.project_version)
                        .map_err(|_| super::Failure::AuthorityUnavailable)?,
                    identity_digest: scope.identity_digest.clone(),
                    prompt_digest: scope.prompt_digest.clone(),
                    selection: intent.selection.clone(),
                    executable_path: PathBuf::from(&scope.executable_path),
                    executable_sha256: scope.executable_sha256.clone(),
                    executable_volume_serial: scope.executable_volume,
                    executable_file_index: scope
                        .executable_index
                        .parse()
                        .map_err(|_| super::Failure::AuthorityUnavailable)?,
                    canonical_cwd: PathBuf::from(&scope.canonical_cwd),
                    cwd_volume_serial: scope.cwd_volume,
                    cwd_file_index: scope
                        .cwd_index
                        .parse()
                        .map_err(|_| super::Failure::AuthorityUnavailable)?,
                    launch_deadline: ticket.deadline(),
                },
            };
            if !permit.matches_intent(intent) {
                return Err(super::Failure::AuthorityUnavailable);
            }
            Ok(permit)
        }
    }
}
trait VerifiedBackend {
    type Process: OwnedProcessTree;
    async fn validate(&mut self, intent: &TurnIntent) -> Result<()>;
    async fn launch(&mut self, intent: &TurnIntent, args: &[&str]) -> Result<Self::Process>;
    async fn validate_live(&mut self, intent: &TurnIntent, generation: &str) -> Result<()>;
    // Durably reserve exact task/chat/grant/project/selection/prompt digest,
    // process generation, session, and RPC id before ANY prompt bytes are sent.
    // Reject replay/changed intent; revalidate authority and make the operation
    // non-retriable on ambiguous delivery. Must not return success on a mere
    // in-memory flag or enqueue acknowledgment.
    async fn claim_prompt(
        &mut self,
        intent: &TurnIntent,
        generation: &str,
        session: &str,
        request_id: u64,
    ) -> Result<()>;
}

trait OwnedProcessTree {
    type Output: AsyncRead + Unpin;
    type Input: AsyncWrite + Unpin;
    type Diagnostic: AsyncRead + Unpin;
    fn generation(&self) -> &str;
    fn take_stdio(&mut self) -> Result<(Self::Output, Self::Input, Self::Diagnostic)>;
    // Must terminate ONLY the uniquely owned tree, synchronously on Drop.
    fn abort_tree_now(&mut self);
    // Verify descendant quiescence via actual owned OS process accounting,
    // not only leader exit, transport EOF or success of a kill request.
    async fn confirm_tree_quiescence(&mut self) -> Result<()>;
}

struct ProcessGuard<P: OwnedProcessTree> {
    process: P,
    quiescent: bool,
}
impl<P: OwnedProcessTree> Drop for ProcessGuard<P> {
    fn drop(&mut self) {
        if !self.quiescent {
            self.process.abort_tree_now();
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum StopReason {
    EndTurn,
    MaxTokens,
    MaxTurnRequests,
    Refusal,
    Cancelled,
}

struct ProtocolReceipt {
    stop_reason: StopReason,
    cancellation_requested: bool,
    agent_text: String,
    // Means protocol selection observed, NOT billing, provider identity,
    // faithful delivery of code, or proof of a real model dispatch.
    model: String,
    thought_level: Option<String>,
}

enum Outcome {
    NotDispatched(Failure),
    ProtocolTerminal(ProtocolReceipt),
    // A caller MUST durably fence the turn and block replay/new work until
    // its exact admission/effect outcome is reconciled. No fallback.
    Unknown(Failure),
}

// serde_json::Value alone silently accepts duplicate map keys. Reject
// duplicate keys recursively before interpreting IDs, mode/config or stop reason.
struct StrictValue(Value);
impl<'de> Deserialize<'de> for StrictValue {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        struct StrictVisitor;
        impl<'de> Visitor<'de> for StrictVisitor {
            type Value = StrictValue;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("JSON without duplicate keys")
            }
            fn visit_bool<E: serde::de::Error>(
                self,
                v: bool,
            ) -> std::result::Result<Self::Value, E> {
                Ok(StrictValue(Value::Bool(v)))
            }
            fn visit_i64<E: serde::de::Error>(self, v: i64) -> std::result::Result<Self::Value, E> {
                Ok(StrictValue(Value::Number(Number::from(v))))
            }
            fn visit_u64<E: serde::de::Error>(self, v: u64) -> std::result::Result<Self::Value, E> {
                Ok(StrictValue(Value::Number(Number::from(v))))
            }
            fn visit_f64<E: serde::de::Error>(self, v: f64) -> std::result::Result<Self::Value, E> {
                Number::from_f64(v)
                    .map(|v| StrictValue(Value::Number(v)))
                    .ok_or_else(|| E::custom("invalid number"))
            }
            fn visit_str<E: serde::de::Error>(
                self,
                v: &str,
            ) -> std::result::Result<Self::Value, E> {
                Ok(StrictValue(Value::String(v.to_owned())))
            }
            fn visit_string<E: serde::de::Error>(
                self,
                v: String,
            ) -> std::result::Result<Self::Value, E> {
                Ok(StrictValue(Value::String(v)))
            }
            fn visit_unit<E: serde::de::Error>(self) -> std::result::Result<Self::Value, E> {
                Ok(StrictValue(Value::Null))
            }
            fn visit_none<E: serde::de::Error>(self) -> std::result::Result<Self::Value, E> {
                Ok(StrictValue(Value::Null))
            }
            fn visit_seq<A: SeqAccess<'de>>(
                self,
                mut a: A,
            ) -> std::result::Result<Self::Value, A::Error> {
                let mut values = Vec::new();
                while let Some(value) = a.next_element::<StrictValue>()? {
                    values.push(value.0);
                }
                Ok(StrictValue(Value::Array(values)))
            }
            fn visit_map<A: MapAccess<'de>>(
                self,
                mut a: A,
            ) -> std::result::Result<Self::Value, A::Error> {
                let mut values = Map::new();
                while let Some((key, value)) = a.next_entry::<String, StrictValue>()? {
                    if values.insert(key, value.0).is_some() {
                        return Err(A::Error::custom("duplicate key"));
                    }
                }
                Ok(StrictValue(Value::Object(values)))
            }
        }
        d.deserialize_any(StrictVisitor)
    }
}

enum Incoming {
    Response {
        id: u64,
        result: std::result::Result<Value, i64>,
    },
    Notification {
        method: String,
        params: Value,
    },
    Callback {
        id: Value,
        method: String,
        params: Value,
    },
}

fn parse_incoming(frame: &[u8]) -> Result<Incoming> {
    let StrictValue(value) = serde_json::from_slice(frame).map_err(|_| Failure::Protocol)?;
    let fields = value.as_object().ok_or(Failure::Protocol)?;
    if value["jsonrpc"].as_str() != Some("2.0") {
        return Err(Failure::Protocol);
    }
    if let Some(method) = value.get("method") {
        if fields
            .keys()
            .any(|k| !matches!(k.as_str(), "jsonrpc" | "method" | "params" | "id"))
        {
            return Err(Failure::Protocol);
        }
        let method = method
            .as_str()
            .filter(|s| bounded(s, 128))
            .ok_or(Failure::Protocol)?
            .to_owned();
        let params = value.get("params").cloned().ok_or(Failure::Protocol)?;
        if !params.is_object() {
            return Err(Failure::Protocol);
        }
        match value.get("id") {
            Some(id) if id.as_u64().is_some() || id.as_str().is_some_and(|s| bounded(s, 128)) => {
                Ok(Incoming::Callback {
                    id: id.clone(),
                    method,
                    params,
                })
            }
            Some(_) => Err(Failure::Protocol),
            None => Ok(Incoming::Notification { method, params }),
        }
    } else {
        if fields
            .keys()
            .any(|k| !matches!(k.as_str(), "jsonrpc" | "id" | "result" | "error"))
        {
            return Err(Failure::Protocol);
        }
        let id = value["id"].as_u64().ok_or(Failure::Protocol)?;
        let result = match (value.get("result"), value.get("error")) {
            (Some(result), None) => Ok(result.clone()),
            (None, Some(error)) => Err(error["code"].as_i64().ok_or(Failure::Protocol)?),
            _ => return Err(Failure::Protocol),
        };
        Ok(Incoming::Response { id, result })
    }
}

struct Wire<R, W> {
    reader: BufReader<R>,
    writer: W,
    frame: Vec<u8>,
    read_bytes: usize,
    write_bytes: usize,
    frames: usize,
}
impl<R: AsyncRead + Unpin, W: AsyncWrite + Unpin> Wire<R, W> {
    fn new(reader: R, writer: W) -> Self {
        Self {
            reader: BufReader::with_capacity(4096, reader),
            writer,
            frame: Vec::new(),
            read_bytes: 0,
            write_bytes: 0,
            frames: 0,
        }
    }
    async fn send(&mut self, value: &Value, deadline: Instant) -> Result<()> {
        let mut bytes = serde_json::to_vec(value).map_err(|_| Failure::Protocol)?;
        bytes.push(b'\n');
        if bytes.len() > MAX_FRAME || self.write_bytes.saturating_add(bytes.len()) > MAX_WIRE_BYTES
        {
            return Err(Failure::Limit);
        }
        // Account the attempted bytes even if a partial write times out.
        self.write_bytes += bytes.len();
        timeout_at(deadline, async {
            self.writer
                .write_all(&bytes)
                .await
                .map_err(|_| Failure::Transport)?;
            self.writer.flush().await.map_err(|_| Failure::Transport)
        })
        .await
        .map_err(|_| Failure::Timeout)?
    }
    async fn next(&mut self, deadline: Instant) -> Result<Option<Incoming>> {
        // frame lives in self: cancellation of fill_buf cannot discard already
        // consumed fragments. Never call unbounded read_line/read_until.
        loop {
            let buffer = timeout_at(deadline, self.reader.fill_buf())
                .await
                .map_err(|_| Failure::Timeout)?
                .map_err(|_| Failure::Transport)?;
            if buffer.is_empty() {
                return if self.frame.is_empty() {
                    Ok(None)
                } else {
                    Err(Failure::Protocol)
                };
            }
            let end = buffer.iter().position(|byte| *byte == b'\n');
            let count = end.map_or(buffer.len(), |i| i + 1);
            if self.frame.len().saturating_add(count) > MAX_FRAME
                || self.read_bytes.saturating_add(count) > MAX_WIRE_BYTES
            {
                return Err(Failure::Limit);
            }
            self.frame.extend_from_slice(&buffer[..count]);
            self.reader.consume(count);
            self.read_bytes += count;
            if end.is_some() {
                self.frames += 1;
                if self.frames > MAX_FRAMES {
                    return Err(Failure::Limit);
                }
                let frame = std::mem::take(&mut self.frame);
                return parse_incoming(&frame).map(Some);
            }
        }
    }
    async fn exchange(
        &mut self,
        id: u64,
        method: &str,
        params: Value,
        deadline: Instant,
    ) -> Result<Value> {
        self.send(
            &json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}),
            deadline,
        )
        .await?;
        match self.next(deadline).await? {
            Some(Incoming::Response {
                id: received,
                result,
            }) if received == id => result.map_err(|code| {
                if code == -32000 {
                    Failure::AuthenticationRequired
                } else {
                    Failure::Protocol
                }
            }),
            Some(Incoming::Callback { .. }) => Err(Failure::UnexpectedCallback),
            _ => Err(Failure::Protocol),
        }
    }
    async fn finish(&mut self, deadline: Instant) -> Result<()> {
        timeout_at(deadline, self.writer.shutdown())
            .await
            .map_err(|_| Failure::Timeout)?
            .map_err(|_| Failure::Transport)?;
        // Exactly one terminal response, no delayed callbacks/duplicate replies.
        match self.next(deadline).await? {
            None => Ok(()),
            Some(_) => Err(Failure::Protocol),
        }
    }
}

struct ConfigItem {
    current: String,
    options: BTreeSet<String>,
}
struct Config(BTreeMap<String, ConfigItem>);
impl Config {
    fn parse(value: &Value) -> Result<Self> {
        let items = value
            .as_array()
            .filter(|a| (2..=3).contains(&a.len()))
            .ok_or(Failure::Configuration)?;
        let mut map = BTreeMap::new();
        for item in items {
            let id = item["id"]
                .as_str()
                .filter(|id| matches!(*id, "mode" | "model" | "thought_level"))
                .ok_or(Failure::Configuration)?;
            if item["type"].as_str() != Some("select") {
                return Err(Failure::Configuration);
            }
            let current = item["currentValue"]
                .as_str()
                .filter(|v| safe_id(v))
                .ok_or(Failure::Configuration)?;
            let options = item["options"]
                .as_array()
                .filter(|a| !a.is_empty() && a.len() <= 128)
                .ok_or(Failure::Configuration)?;
            let mut seen = BTreeSet::new();
            for option in options {
                let candidate = option["value"]
                    .as_str()
                    .filter(|v| safe_id(v))
                    .ok_or(Failure::Configuration)?;
                if !seen.insert(candidate.to_owned()) {
                    return Err(Failure::Configuration);
                }
            }
            if !seen.contains(current)
                || map
                    .insert(
                        id.to_owned(),
                        ConfigItem {
                            current: current.to_owned(),
                            options: seen,
                        },
                    )
                    .is_some()
            {
                return Err(Failure::Configuration);
            }
        }
        if !map.contains_key("model") || !map.contains_key("mode") {
            return Err(Failure::Configuration);
        }
        Ok(Self(map))
    }
    fn current(&self, key: &str) -> Option<&str> {
        self.0.get(key).map(|entry| entry.current.as_str())
    }
    fn supports(&self, key: &str, value: &str) -> bool {
        self.0
            .get(key)
            .is_some_and(|entry| entry.options.contains(value))
    }
    fn exact(&self, selection: &Selection) -> bool {
        self.current("model") == Some(selection.base_model.as_str())
            && self.current("mode") == Some(selection.native_mode.as_str())
            && self.current("thought_level") == selection.thought_level.as_deref()
    }
}

fn initialize_params() -> Value {
    json!({
        "protocolVersion":1,
        "clientCapabilities":{"fs":{"readTextFile":false,"writeTextFile":false},"terminal":false},
        "clientInfo":{"name":"EvoHime","version":env!("CARGO_PKG_VERSION")}
    })
}

async fn configure<R: AsyncRead + Unpin, W: AsyncWrite + Unpin>(
    wire: &mut Wire<R, W>,
    intent: &TurnIntent,
    deadline: Instant,
) -> Result<String> {
    let init = wire
        .exchange(1, "initialize", initialize_params(), deadline)
        .await?;
    if init["protocolVersion"].as_u64() != Some(1)
        || init["agentInfo"]["name"].as_str() != Some("Antigravity ACP Server")
        || init["agentInfo"]["version"].as_str() != Some(intent.selection.cli_version.as_str())
    {
        return Err(Failure::Protocol);
    }
    let session = wire
        .exchange(
            2,
            "session/new",
            json!({"cwd":intent.cwd,"mcpServers":[]}),
            deadline,
        )
        .await?;
    let session_id = session["sessionId"]
        .as_str()
        .filter(|id| safe_id(id))
        .ok_or(Failure::Protocol)?
        .to_owned();
    let mut config = Config::parse(&session["configOptions"])?;
    if config.current("mode") != Some(intent.selection.native_mode.as_str())
        || !config.supports("model", &intent.selection.base_model)
    {
        return Err(Failure::Configuration);
    }
    // Always request the exact base model, then parse the returned full dependent
    // options list before choosing thought level. No flat-ID heuristic/fallback.
    let set = wire
        .exchange(
            3,
            "session/set_config_option",
            json!({"sessionId":session_id,"configId":"model","value":intent.selection.base_model}),
            deadline,
        )
        .await?;
    config = Config::parse(&set["configOptions"])?;
    if config.current("model") != Some(intent.selection.base_model.as_str())
        || config.current("mode") != Some(intent.selection.native_mode.as_str())
    {
        return Err(Failure::ConfigurationDrift);
    }
    if let Some(thought) = &intent.selection.thought_level {
        if !config.supports("thought_level", thought) {
            return Err(Failure::Configuration);
        }
        let set = wire
            .exchange(
                4,
                "session/set_config_option",
                json!({"sessionId":session_id,"configId":"thought_level","value":thought}),
                deadline,
            )
            .await?;
        config = Config::parse(&set["configOptions"])?;
    }
    if !config.exact(&intent.selection) {
        return Err(Failure::ConfigurationDrift);
    }
    Ok(session_id)
}

fn parse_stop(value: &Value) -> Result<StopReason> {
    match value["stopReason"].as_str() {
        Some("end_turn") => Ok(StopReason::EndTurn),
        Some("max_tokens") => Ok(StopReason::MaxTokens),
        Some("max_turn_requests") => Ok(StopReason::MaxTurnRequests),
        Some("refusal") => Ok(StopReason::Refusal),
        Some("cancelled") => Ok(StopReason::Cancelled),
        _ => Err(Failure::Protocol),
    }
}

fn update_text(
    params: &Value,
    session: &str,
    selection: &Selection,
    text: &mut String,
) -> Result<()> {
    if params["sessionId"].as_str() != Some(session) {
        return Err(Failure::Protocol);
    }
    let update = &params["update"];
    match update["sessionUpdate"].as_str() {
        Some("agent_message_chunk") => {
            if update["content"]["type"].as_str() != Some("text") {
                return Err(Failure::Protocol);
            }
            let chunk = update["content"]["text"]
                .as_str()
                .ok_or(Failure::Protocol)?;
            if text.len().saturating_add(chunk.len()) > MAX_TEXT {
                return Err(Failure::Limit);
            }
            text.push_str(chunk);
        }
        Some("config_option_update") => {
            if !Config::parse(&update["configOptions"])?.exact(selection) {
                return Err(Failure::ConfigurationDrift);
            }
        }
        Some("current_mode_update") => {
            if update["currentModeId"].as_str() != Some(selection.native_mode.as_str()) {
                return Err(Failure::ConfigurationDrift);
            }
        }
        // Information only: do not project thoughts, tool args, paths, URLs,
        // plans, private diagnostics or usage guesses. Not effect receipts.
        Some(
            "agent_thought_chunk"
            | "user_message_chunk"
            | "tool_call"
            | "tool_call_update"
            | "plan"
            | "available_commands_update"
            | "session_info_update"
            | "usage_update",
        ) => {}
        _ => return Err(Failure::Protocol),
    }
    Ok(())
}

async fn cancel_session<R: AsyncRead + Unpin, W: AsyncWrite + Unpin>(
    wire: &mut Wire<R, W>,
    session: &str,
    deadline: Instant,
) -> Result<()> {
    // Official ACP cancellation notification has no id/response. Never retry.
    wire.send(
        &json!({"jsonrpc":"2.0","method":"session/cancel","params":{"sessionId":session}}),
        deadline,
    )
    .await
}

async fn prompt<R: AsyncRead + Unpin, W: AsyncWrite + Unpin>(
    wire: &mut Wire<R, W>,
    intent: &TurnIntent,
    session: &str,
    cancel: &CancellationToken,
    turn_deadline: Instant,
) -> Result<ProtocolReceipt> {
    const ID: u64 = 5;
    let request = json!({"jsonrpc":"2.0","id":ID,"method":"session/prompt","params":{
        "sessionId":session,"prompt":[{"type":"text","text":intent.prompt}]
    }});
    // A cancelled or partially written prompt has ambiguous delivery because
    // the durable claim already happened. Dropping this write is safe only
    // when the outer owner aborts the process tree and fences the operation.
    tokio::select! {
        biased;
        _ = cancel.cancelled() => return Err(Failure::CancelledDuringDispatch),
        result = wire.send(&request, turn_deadline) => result?,
    }
    let mut deadline = turn_deadline;
    let mut cancellation_requested = false;
    let mut blocked_callback = false;
    let mut drift_seen = false;
    let mut text = String::new();
    let stop = loop {
        let event = tokio::select! {
            biased;
            _ = cancel.cancelled(), if !cancellation_requested => {
                cancellation_requested = true;
                deadline = deadline.min(Instant::now() + CLEANUP_TIMEOUT);
                cancel_session(wire, session, deadline).await?;
                continue;
            }
            value = wire.next(deadline) => value?,
        };
        match event {
            Some(Incoming::Response {
                id: received,
                result,
            }) if received == ID => {
                break match result {
                    Ok(value) => parse_stop(&value)?,
                    Err(-32800) => StopReason::Cancelled,
                    Err(_) => return Err(Failure::Protocol),
                };
            }
            Some(Incoming::Notification { method, params }) if method == "session/update" => {
                if let Err(failure) = update_text(&params, session, &intent.selection, &mut text) {
                    if failure != Failure::ConfigurationDrift {
                        return Err(failure);
                    }
                    drift_seen = true;
                    if !cancellation_requested {
                        cancellation_requested = true;
                        deadline = deadline.min(Instant::now() + CLEANUP_TIMEOUT);
                        cancel_session(wire, session, deadline).await?;
                    }
                }
            }
            Some(Incoming::Callback { id, method, params }) => {
                // No host FS/terminal/permission authority. Answer permission
                // requests with the official cancelled outcome, never approve.
                if method == "session/request_permission"
                    && params["sessionId"].as_str() == Some(session)
                {
                    wire.send(&json!({"jsonrpc":"2.0","id":id,"result":{"outcome":{"outcome":"cancelled"}}}), deadline).await?;
                } else {
                    wire.send(&json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"Unsupported client method"}}), deadline).await?;
                }
                blocked_callback = true;
                if !cancellation_requested {
                    cancellation_requested = true;
                    deadline = deadline.min(Instant::now() + CLEANUP_TIMEOUT);
                    cancel_session(wire, session, deadline).await?;
                }
            }
            _ => return Err(Failure::Protocol),
        }
    };
    if drift_seen {
        return Err(Failure::ConfigurationDrift);
    }
    if blocked_callback {
        return Err(Failure::UnexpectedCallback);
    }
    Ok(ProtocolReceipt {
        stop_reason: stop,
        cancellation_requested,
        agent_text: text,
        model: intent.selection.base_model.clone(),
        thought_level: intent.selection.thought_level.clone(),
    })
}

async fn drain_diagnostics(mut stderr: impl AsyncRead + Unpin) -> Result<()> {
    let mut bytes = [0u8; 4096];
    let mut total = 0usize;
    loop {
        let count = stderr
            .read(&mut bytes)
            .await
            .map_err(|_| Failure::Transport)?;
        if count == 0 {
            return Ok(());
        }
        total += count;
        bytes.fill(0);
        if total > MAX_STDERR {
            return Err(Failure::Limit);
        }
    }
}

async fn run_turn<B: VerifiedBackend>(
    backend: &mut B,
    intent: &TurnIntent,
    cancel: &CancellationToken,
) -> Outcome {
    if !intent.valid() {
        return Outcome::NotDispatched(Failure::InvalidIntent);
    }
    if cancel.is_cancelled() {
        return Outcome::NotDispatched(Failure::CancelledBeforeDispatch);
    }
    let setup_deadline = Instant::now() + SETUP_TIMEOUT;
    if !matches!(
        timeout_at(setup_deadline, backend.validate(intent)).await,
        Ok(Ok(()))
    ) {
        return Outcome::NotDispatched(Failure::AuthorityUnavailable);
    }
    // Launch cancellation fences unknown cleanup, including a detached
    // blocking CreateProcess worker, until the actual owner proves quiescence.
    let launch = tokio::select! {
        biased;
        _ = cancel.cancelled() => return Outcome::Unknown(Failure::CleanupUnconfirmed),
        result = timeout_at(setup_deadline, backend.launch(intent, ACP_ARGS)) => result,
    };
    let process = match launch {
        Ok(Ok(process)) => process,
        Ok(Err(Failure::CleanupUnconfirmed)) | Err(_) => {
            return Outcome::Unknown(Failure::CleanupUnconfirmed)
        }
        Ok(Err(failure)) => return Outcome::NotDispatched(failure),
    };
    let mut owner = ProcessGuard {
        process,
        quiescent: false,
    };
    let generation = owner.process.generation().to_owned();
    let mut claimed = false;
    let overall_deadline = Instant::now() + SETUP_TIMEOUT + TURN_TIMEOUT + CLEANUP_TIMEOUT;
    let result = match owner.process.take_stdio() {
        Ok((stdout, stdin, stderr)) if bounded(&generation, 128) => {
            let mut wire = Wire::new(stdout, stdin);
            let drive = async {
                if cancel.is_cancelled() {
                    return Err(Failure::CancelledBeforeDispatch);
                }
                timeout_at(setup_deadline, backend.validate_live(intent, &generation))
                    .await
                    .map_err(|_| Failure::Timeout)??;
                let session = tokio::select! {
                    _ = cancel.cancelled() => return Err(Failure::CancelledBeforeDispatch),
                    result = configure(&mut wire, intent, setup_deadline) => result?,
                };
                if cancel.is_cancelled() {
                    return Err(Failure::CancelledBeforeDispatch);
                }
                timeout_at(setup_deadline, backend.validate_live(intent, &generation))
                    .await
                    .map_err(|_| Failure::Timeout)??;
                if cancel.is_cancelled() {
                    return Err(Failure::CancelledBeforeDispatch);
                }
                // A failed/lost claim is also ambiguous. Fence before calling
                // the durable claim; never issue any second prompt attempt.
                claimed = true;
                timeout_at(
                    setup_deadline,
                    backend.claim_prompt(intent, &generation, &session, 5),
                )
                .await
                .map_err(|_| Failure::Timeout)??;
                if cancel.is_cancelled() {
                    return Err(Failure::CancelledBeforeDispatch);
                }
                let receipt = prompt(
                    &mut wire,
                    intent,
                    &session,
                    cancel,
                    Instant::now() + TURN_TIMEOUT,
                )
                .await?;
                wire.finish(Instant::now() + CLEANUP_TIMEOUT).await?;
                Ok::<_, Failure>(receipt)
            };
            timeout_at(overall_deadline, async {
                let (receipt, ()) = tokio::try_join!(drive, drain_diagnostics(stderr))?;
                Ok::<_, Failure>(receipt)
            })
            .await
            .unwrap_or(Err(Failure::Timeout))
        }
        _ => Err(Failure::Transport),
    };
    // Always terminate only the unique tree then confirm real quiescence.
    // Even a matched terminal RPC cannot prove descendants stopped.
    owner.process.abort_tree_now();
    if !matches!(
        timeout_at(
            Instant::now() + CLEANUP_TIMEOUT,
            owner.process.confirm_tree_quiescence()
        )
        .await,
        Ok(Ok(()))
    ) {
        return Outcome::Unknown(Failure::CleanupUnconfirmed);
    }
    owner.quiescent = true;
    match result {
        Ok(receipt) => Outcome::ProtocolTerminal(receipt),
        Err(failure) if claimed => Outcome::Unknown(failure),
        Err(failure) => Outcome::NotDispatched(failure),
    }
}

// No public arbitrary-execution entry. The sealed FIFO ticket is minted only
// after exact authenticated Main consent and durable dispatch_unknown.
#[cfg(windows)]
struct CommittedBackend<'a> {
    journal: &'a crate::EventJournal,
    ticket: &'a crate::ordinary_chat_turn_queue::NativeCommittedTurn,
    cancel: &'a CancellationToken,
    launched: bool,
}
#[cfg(windows)]
impl VerifiedBackend for CommittedBackend<'_> {
    type Process = native_process_owner::NativeJobTree;
    async fn validate(&mut self, intent: &TurnIntent) -> Result<()> {
        if self.cancel.is_cancelled() || !intent.valid() || !self.ticket.live(self.journal).await {
            return Err(Failure::AuthorityUnavailable);
        }
        Ok(())
    }
    async fn launch(&mut self, intent: &TurnIntent, args: &[&str]) -> Result<Self::Process> {
        if self.launched {
            return Err(Failure::AuthorityUnavailable);
        }
        self.validate(intent).await?;
        // Durable CAS forbids another process launch for this receipt,
        // even if the same borrowed committed ticket reaches this entry twice.
        // Lost acknowledgement is ambiguous; retain the owner gate.
        if !self.ticket.claim_launch(self.journal).await {
            return Err(Failure::CleanupUnconfirmed);
        }
        self.launched = true;
        let permit =
            native_admission::CoreVerifiedNativeLaunchPermit::from_committed(self.ticket, intent)?;
        native_process_owner::NativeJobTree::launch(permit, intent, args).await
    }
    async fn validate_live(&mut self, intent: &TurnIntent, generation: &str) -> Result<()> {
        if !self.launched || !balanced_generation(generation) {
            return Err(Failure::AuthorityUnavailable);
        }
        self.validate(intent).await
    }
    async fn claim_prompt(
        &mut self,
        intent: &TurnIntent,
        generation: &str,
        session: &str,
        id: u64,
    ) -> Result<()> {
        self.validate_live(intent, generation).await?;
        if self.cancel.is_cancelled()
            || !self
                .ticket
                .claim_prompt(self.journal, generation, session, id)
                .await
        {
            return Err(Failure::AuthorityUnavailable);
        }
        Ok(())
    }
}
#[cfg(windows)]
fn balanced_generation(generation: &str) -> bool {
    bounded(generation, 128)
}

#[cfg(windows)]
pub(crate) enum NativeTurnResult {
    Terminal {
        text: String,
        code: &'static str,
    },
    Refused(&'static str),
    Unknown {
        code: &'static str,
        cleanup_unconfirmed: bool,
    },
}
#[cfg(windows)]
pub(crate) async fn execute_committed_native(
    journal: &crate::EventJournal,
    ticket: &crate::ordinary_chat_turn_queue::NativeCommittedTurn,
    cancel: &CancellationToken,
) -> NativeTurnResult {
    let scope = ticket.scope();
    let Ok(project_version) = u64::try_from(scope.project_version) else {
        return NativeTurnResult::Refused("native_scope_changed");
    };
    let intent = TurnIntent {
        // This is a one-use local Main consent identity, not a persistent
        // external assistant grant or an Eva Full privilege.
        grant_id: ticket.confirmation_id().to_owned(),
        grant_revision: 1,
        task_id: scope.task_id.clone(),
        chat_id: scope.chat_id.clone(),
        project_id: scope.project_id.clone(),
        project_version,
        identity_digest: scope.identity_digest.clone(),
        executable_digest: scope.executable_sha256.clone(),
        authority: AuthorityBoundary::NativeUserFullOwnerConfirmed {
            consent_receipt_id: ticket.confirmation_id().to_owned(),
            native_scope_digest: ticket.scope_digest().to_owned(),
        },
        cwd: scope.canonical_cwd.clone(),
        selection: Selection {
            cli_version: scope.cli_version.clone(),
            flat_id: scope.flat_model.clone(),
            base_model: scope.base_model.clone(),
            thought_level: scope.thought_level.clone(),
            native_mode: scope.native_mode.clone(),
            verified_mapping_digest: scope.mapping_digest.clone(),
        },
        prompt: ticket.prompt().to_owned(),
        prompt_digest: scope.prompt_digest.clone(),
    };
    let mut backend = CommittedBackend {
        journal,
        ticket,
        cancel,
        launched: false,
    };
    let running = run_turn(&mut backend, &intent, cancel);
    tokio::pin!(running);
    let result = loop {
        tokio::select! {
            result=&mut running=>break result,
            _=tokio::time::sleep(Duration::from_millis(100))=>{
                // Do not drop the effect future. Cancellation is delivered
                // to the actual process owner and its quiescence proof.
                if !matches!(tokio::time::timeout(Duration::from_millis(250),ticket.live(journal)).await,Ok(true)){
                    cancel.cancel();
                }
            }
        }
    };
    match result {
        Outcome::ProtocolTerminal(receipt) => {
            // Bound the downstream canonical conversation projection. Never
            // claim successful output if the actual returned text is too big.
            if receipt.agent_text.len() > 32 * 1024
                || receipt.model != scope.base_model
                || receipt.thought_level != scope.thought_level
            {
                return NativeTurnResult::Unknown {
                    code: "native_result_unverified",
                    cleanup_unconfirmed: false,
                };
            }
            let code = match receipt.stop_reason {
                StopReason::EndTurn if !receipt.cancellation_requested => "native_completed",
                StopReason::Cancelled => "native_cancelled",
                StopReason::Refusal => "native_refused",
                _ => "native_partial",
            };
            NativeTurnResult::Terminal {
                text: receipt.agent_text,
                code,
            }
        }
        Outcome::NotDispatched(failure) => NativeTurnResult::Refused(match failure {
            Failure::CancelledBeforeDispatch => "native_cancelled_before_prompt",
            Failure::AuthenticationRequired => "native_auth_required",
            _ => "native_not_dispatched",
        }),
        Outcome::Unknown(failure) => NativeTurnResult::Unknown {
            code: if failure == Failure::CleanupUnconfirmed {
                "native_cleanup_unconfirmed"
            } else {
                "native_effect_reconciliation_required"
            },
            cleanup_unconfirmed: failure == Failure::CleanupUnconfirmed,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{duplex, AsyncBufReadExt};

    fn intent() -> TurnIntent {
        TurnIntent {
            grant_id: "grant".into(),
            grant_revision: 1,
            task_id: "task".into(),
            chat_id: "chat".into(),
            project_id: "project".into(),
            project_version: 1,
            identity_digest: "a".repeat(64),
            executable_digest: "b".repeat(64),
            authority: AuthorityBoundary::IndependentlyContained {
                containment_identity: "synthetic".into(),
                attestation_digest: "d".repeat(64),
            },
            cwd: std::env::temp_dir().to_string_lossy().into_owned(),
            selection: Selection {
                cli_version: "1.6.5".into(),
                flat_id: "gemini-4-carbon-medium".into(),
                base_model: "gemini-4-carbon".into(),
                thought_level: Some("medium".into()),
                native_mode: "default".into(),
                verified_mapping_digest: "c".repeat(64),
            },
            prompt: "synthetic fixture only".into(),
            prompt_digest: crate::sha256_hex(b"synthetic fixture only"),
        }
    }
    fn choices(model: &str, thought: &str) -> Value {
        json!([
            {"id":"model","type":"select","currentValue":model,"options":[{"value":"gemini-4-carbon"},{"value":"gemini-4-neon"}]},
            {"id":"thought_level","type":"select","currentValue":thought,"options":[{"value":"medium"},{"value":"high"}]},
            {"id":"mode","type":"select","currentValue":"default","options":[{"value":"default"}]}
        ])
    }

    #[test]
    fn rejects_duplicate_keys_wrong_envelopes_and_mismatched_selection() {
        assert!(parse_incoming(br#"{"jsonrpc":"2.0","id":1,"id":2,"result":{}}"#).is_err());
        assert!(parse_incoming(br#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"one","sessionId":"two"}}"#).is_err());
        assert!(
            parse_incoming(br#"{"jsonrpc":"2.0","id":1,"result":{},"error":{"code":-1}}"#).is_err()
        );
        let intent = intent();
        assert!(Config::parse(&choices("gemini-4-carbon", "medium"))
            .unwrap()
            .exact(&intent.selection));
        assert!(!Config::parse(&choices("gemini-4-neon", "medium"))
            .unwrap()
            .exact(&intent.selection));
        assert_eq!(
            parse_stop(&json!({"stopReason":"cancelled"})),
            Ok(StopReason::Cancelled)
        );
        assert_eq!(
            parse_stop(&json!({"stopReason":"fake-success"})),
            Err(Failure::Protocol)
        );
    }

    #[tokio::test]
    async fn bounded_framing_and_exact_reply_id() {
        let (client, mut agent) = duplex(MAX_FRAME * 2);
        let (reader, writer) = tokio::io::split(client);
        let mut wire = Wire::new(reader, writer);
        agent.write_all(&vec![b'x'; MAX_FRAME + 1]).await.unwrap();
        assert!(matches!(
            wire.next(Instant::now() + Duration::from_secs(1)).await,
            Err(Failure::Limit)
        ));
        let (client, agent) = duplex(8192);
        let (reader, writer) = tokio::io::split(client);
        let mut wire = Wire::new(reader, writer);
        let fixture = tokio::spawn(async move {
            let (r, mut w) = tokio::io::split(agent);
            let mut line = String::new();
            BufReader::new(r).read_line(&mut line).await.unwrap();
            w.write_all(b"{\"jsonrpc\":\"2.0\",\"id\":9,\"result\":{}}\n")
                .await
                .unwrap();
        });
        assert!(matches!(
            wire.exchange(
                1,
                "initialize",
                initialize_params(),
                Instant::now() + Duration::from_secs(1)
            )
            .await,
            Err(Failure::Protocol)
        ));
        fixture.await.unwrap();
    }

    async fn scripted_reply<W: AsyncWrite + Unpin>(w: &mut W, id: u64, value: Value) {
        let mut bytes =
            serde_json::to_vec(&json!({"jsonrpc":"2.0","id":id,"result":value})).unwrap();
        bytes.push(b'\n');
        w.write_all(&bytes).await.unwrap();
    }
    async fn read_request<R: AsyncRead + Unpin>(r: &mut BufReader<R>) -> Value {
        let mut line = String::new();
        r.read_line(&mut line).await.unwrap();
        serde_json::from_str(&line).unwrap()
    }
    #[tokio::test]
    async fn catalog_candidate_167_requires_exact_acp_readback_before_prompt() {
        for thought in ["medium", "high"] {
            let (client, agent) = duplex(8192);
            let (r, w) = tokio::io::split(client);
            let mut wire = Wire::new(r, w);
            let fixture = tokio::spawn(async move {
                let (r, mut w) = tokio::io::split(agent);
                let mut r = BufReader::new(r);
                assert_eq!(read_request(&mut r).await["method"], "initialize");
                scripted_reply(&mut w, 1, json!({"protocolVersion":1,"agentInfo":{"name":"Antigravity ACP Server","version":"1.6.7"}})).await;
                assert_eq!(read_request(&mut r).await["method"], "session/new");
                scripted_reply(&mut w, 2, json!({"sessionId":"fixture-session","configOptions":choices("gemini-4-neon","high")})).await;
                assert_eq!(read_request(&mut r).await["params"]["configId"], "model");
                scripted_reply(
                    &mut w,
                    3,
                    json!({"configOptions":choices("gemini-4-carbon","high")}),
                )
                .await;
                assert_eq!(
                    read_request(&mut r).await["params"]["configId"],
                    "thought_level"
                );
                scripted_reply(
                    &mut w,
                    4,
                    json!({"configOptions":choices("gemini-4-carbon",thought)}),
                )
                .await;
                // configure must never send a prompt, including on mismatch.
                let mut extra = String::new();
                assert_eq!(r.read_line(&mut extra).await.unwrap(), 0);
            });
            let mut intent = intent();
            intent.selection.cli_version = "1.6.7".into();
            let result =
                configure(&mut wire, &intent, Instant::now() + Duration::from_secs(3)).await;
            assert_eq!(result.is_ok(), thought == "medium");
            drop(wire);
            fixture.await.unwrap();
        }
    }

    #[tokio::test]
    async fn candidate_rejects_different_agent_version_before_session_new() {
        let (client, agent) = duplex(8192);
        let (r, w) = tokio::io::split(client);
        let mut wire = Wire::new(r, w);
        let fixture = tokio::spawn(async move {
            let (r, mut w) = tokio::io::split(agent);
            let mut r = BufReader::new(r);
            assert_eq!(read_request(&mut r).await["method"], "initialize");
            scripted_reply(&mut w, 1, json!({"protocolVersion":1,"agentInfo":{"name":"Antigravity ACP Server","version":"1.6.5"}})).await;
            let mut extra = String::new();
            assert_eq!(r.read_line(&mut extra).await.unwrap(), 0);
        });
        let mut intent = intent();
        intent.selection.cli_version = "1.6.7".into();
        assert!(
            configure(&mut wire, &intent, Instant::now() + Duration::from_secs(3))
                .await
                .is_err()
        );
        drop(wire);
        fixture.await.unwrap();
    }

    #[tokio::test]
    async fn exact_v1_setup_then_one_prompt_and_correlated_terminal() {
        let (client, agent) = duplex(8192);
        let (r, w) = tokio::io::split(client);
        let mut wire = Wire::new(r, w);
        let fixture = tokio::spawn(async move {
            let (r, mut w) = tokio::io::split(agent);
            let mut r = BufReader::new(r);
            let call = read_request(&mut r).await;
            assert_eq!(call["method"], "initialize");
            scripted_reply(&mut w,1,json!({"protocolVersion":1,"agentInfo":{"name":"Antigravity ACP Server","version":"1.6.5"}})).await;
            let call = read_request(&mut r).await;
            assert_eq!(call["method"], "session/new");
            assert_eq!(call["params"]["mcpServers"], json!([]));
            scripted_reply(&mut w,2,json!({"sessionId":"synthetic-session","configOptions":choices("gemini-4-neon","high")})).await;
            let call = read_request(&mut r).await;
            assert_eq!(call["params"]["configId"], "model");
            scripted_reply(
                &mut w,
                3,
                json!({"configOptions":choices("gemini-4-carbon","high")}),
            )
            .await;
            let call = read_request(&mut r).await;
            assert_eq!(call["params"]["value"], "medium");
            scripted_reply(
                &mut w,
                4,
                json!({"configOptions":choices("gemini-4-carbon","medium")}),
            )
            .await;
            let call = read_request(&mut r).await;
            assert_eq!(call["method"], "session/prompt");
            assert_eq!(call["params"]["sessionId"], "synthetic-session");
            w.write_all(b"{\"jsonrpc\":\"2.0\",\"method\":\"session/update\",\"params\":{\"sessionId\":\"synthetic-session\",\"update\":{\"sessionUpdate\":\"agent_message_chunk\",\"content\":{\"type\":\"text\",\"text\":\"fixture\"}}}}\n").await.unwrap();
            scripted_reply(&mut w, 5, json!({"stopReason":"end_turn"})).await;
        });
        let intent = intent();
        let deadline = Instant::now() + Duration::from_secs(3);
        let session = configure(&mut wire, &intent, deadline).await.unwrap();
        let receipt = prompt(
            &mut wire,
            &intent,
            &session,
            &CancellationToken::new(),
            deadline,
        )
        .await
        .unwrap();
        assert_eq!(receipt.stop_reason, StopReason::EndTurn);
        assert_eq!(receipt.agent_text, "fixture");
        wire.finish(deadline).await.unwrap();
        fixture.await.unwrap();
    }

    #[tokio::test]
    async fn cancellation_interrupts_a_partial_prompt_write() {
        let (client, mut agent) = duplex(16);
        let (reader, writer) = tokio::io::split(client);
        let mut wire = Wire::new(reader, writer);
        let cancel = CancellationToken::new();
        let observer = cancel.clone();
        let fixture = tokio::spawn(async move {
            let mut first_byte = [0u8; 1];
            agent.read_exact(&mut first_byte).await.unwrap();
            assert_eq!(first_byte, [b'{']);
            observer.cancel();
            // Keep the receiver open without reading the rest of the frame.
            tokio::time::sleep(Duration::from_secs(2)).await;
        });
        let intent = intent();
        let result = tokio::time::timeout(
            Duration::from_secs(1),
            prompt(
                &mut wire,
                &intent,
                "session",
                &cancel,
                Instant::now() + TURN_TIMEOUT,
            ),
        )
        .await;
        assert!(matches!(result, Ok(Err(Failure::CancelledDuringDispatch))));
        fixture.abort();
    }

    #[tokio::test]
    async fn permission_callback_is_cancelled_never_approved() {
        let (client, agent) = duplex(8192);
        let (r, w) = tokio::io::split(client);
        let mut wire = Wire::new(r, w);
        let fixture = tokio::spawn(async move {
            let (r, mut w) = tokio::io::split(agent);
            let mut r = BufReader::new(r);
            assert_eq!(read_request(&mut r).await["id"], 5);
            w.write_all(b"{\"jsonrpc\":\"2.0\",\"id\":\"permission\",\"method\":\"session/request_permission\",\"params\":{\"sessionId\":\"session\"}}\n").await.unwrap();
            let reply = read_request(&mut r).await;
            assert_eq!(reply["result"]["outcome"]["outcome"], "cancelled");
            let cancel = read_request(&mut r).await;
            assert_eq!(cancel["method"], "session/cancel");
            assert!(cancel.get("id").is_none());
            scripted_reply(&mut w, 5, json!({"stopReason":"cancelled"})).await;
        });
        assert!(matches!(
            prompt(
                &mut wire,
                &intent(),
                "session",
                &CancellationToken::new(),
                Instant::now() + Duration::from_secs(3)
            )
            .await,
            Err(Failure::UnexpectedCallback)
        ));
        fixture.await.unwrap();
    }
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    };
    type TestStream = tokio::io::DuplexStream;
    struct FixtureProcess {
        wire: Option<TestStream>,
        aborts: Arc<AtomicUsize>,
        quiescent: bool,
    }
    impl OwnedProcessTree for FixtureProcess {
        type Output = tokio::io::ReadHalf<TestStream>;
        type Input = tokio::io::WriteHalf<TestStream>;
        type Diagnostic = tokio::io::Empty;
        fn generation(&self) -> &str {
            "fixture-process"
        }
        fn take_stdio(&mut self) -> Result<(Self::Output, Self::Input, Self::Diagnostic)> {
            let (r, w) = tokio::io::split(self.wire.take().ok_or(Failure::Transport)?);
            Ok((r, w, tokio::io::empty()))
        }
        fn abort_tree_now(&mut self) {
            self.aborts.fetch_add(1, Ordering::SeqCst);
        }
        async fn confirm_tree_quiescence(&mut self) -> Result<()> {
            if self.quiescent {
                Ok(())
            } else {
                Err(Failure::CleanupUnconfirmed)
            }
        }
    }
    struct FixtureBackend {
        authorized: bool,
        launches: usize,
        claims: usize,
        aborts: Arc<AtomicUsize>,
        quiescent: bool,
        lost_terminal: bool,
    }
    impl VerifiedBackend for FixtureBackend {
        type Process = FixtureProcess;
        async fn validate(&mut self, _: &TurnIntent) -> Result<()> {
            if self.authorized {
                Ok(())
            } else {
                Err(Failure::AuthorityUnavailable)
            }
        }
        async fn launch(&mut self, _: &TurnIntent, args: &[&str]) -> Result<Self::Process> {
            assert_eq!(args, ACP_ARGS);
            self.launches += 1;
            let lost_terminal = self.lost_terminal;
            let (client, agent) = duplex(8192);
            tokio::spawn(async move {
                let (r, mut w) = tokio::io::split(agent);
                let mut r = BufReader::new(r);
                assert_eq!(read_request(&mut r).await["method"], "initialize");
                scripted_reply(&mut w,1,json!({"protocolVersion":1,"agentInfo":{"name":"Antigravity ACP Server","version":"1.6.5"}})).await;
                assert_eq!(read_request(&mut r).await["method"], "session/new");
                scripted_reply(&mut w,2,json!({"sessionId":"fixture-session","configOptions":choices("gemini-4-neon","high")})).await;
                assert_eq!(
                    read_request(&mut r).await["params"]["value"],
                    "gemini-4-carbon"
                );
                scripted_reply(
                    &mut w,
                    3,
                    json!({"configOptions":choices("gemini-4-carbon","high")}),
                )
                .await;
                assert_eq!(read_request(&mut r).await["params"]["value"], "medium");
                scripted_reply(
                    &mut w,
                    4,
                    json!({"configOptions":choices("gemini-4-carbon","medium")}),
                )
                .await;
                assert_eq!(read_request(&mut r).await["method"], "session/prompt");
                if !lost_terminal {
                    scripted_reply(&mut w, 5, json!({"stopReason":"end_turn"})).await;
                    let mut extra = String::new();
                    assert_eq!(r.read_line(&mut extra).await.unwrap(), 0);
                }
                // Synthetic stream closes; no native effects.
            });
            Ok(FixtureProcess {
                wire: Some(client),
                aborts: self.aborts.clone(),
                quiescent: self.quiescent,
            })
        }
        async fn validate_live(&mut self, _: &TurnIntent, generation: &str) -> Result<()> {
            if self.authorized && generation == "fixture-process" {
                Ok(())
            } else {
                Err(Failure::AuthorityUnavailable)
            }
        }
        async fn claim_prompt(
            &mut self,
            _: &TurnIntent,
            generation: &str,
            session: &str,
            id: u64,
        ) -> Result<()> {
            assert_eq!(
                (generation, session, id),
                ("fixture-process", "fixture-session", 5)
            );
            self.claims += 1;
            if self.claims == 1 {
                Ok(())
            } else {
                Err(Failure::AuthorityUnavailable)
            }
        }
    }
    fn backend(authorized: bool, quiescent: bool, lost_terminal: bool) -> FixtureBackend {
        FixtureBackend {
            authorized,
            launches: 0,
            claims: 0,
            aborts: Arc::new(AtomicUsize::new(0)),
            quiescent,
            lost_terminal,
        }
    }
    #[tokio::test]
    async fn whole_turn_requires_authority_and_verified_tree_cleanup() {
        let intent = intent();
        let cancel = CancellationToken::new();
        let mut denied = backend(false, true, false);
        assert!(matches!(
            run_turn(&mut denied, &intent, &cancel).await,
            Outcome::NotDispatched(Failure::AuthorityUnavailable)
        ));
        assert_eq!((denied.launches, denied.claims), (0, 0));
        let mut known = backend(true, true, false);
        assert!(matches!(
            run_turn(&mut known, &intent, &cancel).await,
            Outcome::ProtocolTerminal(_)
        ));
        assert_eq!(
            (
                known.launches,
                known.claims,
                known.aborts.load(Ordering::SeqCst)
            ),
            (1, 1, 1)
        );
        let mut lost = backend(true, true, true);
        assert!(matches!(
            run_turn(&mut lost, &intent, &cancel).await,
            Outcome::Unknown(_)
        ));
        assert_eq!(
            (
                lost.launches,
                lost.claims,
                lost.aborts.load(Ordering::SeqCst)
            ),
            (1, 1, 1)
        );
        let mut unconfirmed = backend(true, false, false);
        assert!(matches!(
            run_turn(&mut unconfirmed, &intent, &cancel).await,
            Outcome::Unknown(Failure::CleanupUnconfirmed)
        ));
        assert_eq!((unconfirmed.launches, unconfirmed.claims), (1, 1));
        assert!(unconfirmed.aborts.load(Ordering::SeqCst) >= 1);
    }
}
