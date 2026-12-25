//! Shared browser runtime used by both the authenticated desktop surface and
//! approved agent tool calls. The journal owns the handle, so there is exactly
//! one live conversation-scoped owner and effect worker per browser session.

use crate::{
    agentic_browser_session::{BrowserSession, ControlOwner, SessionState, CONTRACT_VERSION},
    browser_backend::BrowserBackendProcess,
    EventJournal,
};
use evohime_local_storage::browser_session_store::DRAFT_BROWSER_OWNER;
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::Arc,
};
use tokio::sync::Mutex;

const MAX_SESSIONS: usize = 6;
const MAX_ELEMENTS: usize = 128;
const MAX_PREVIEW_B64: usize = 256 * 1024;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Origin {
    Agent,
    Human,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct BrowserInput {
    pub(crate) operation: String,
    #[serde(default)]
    pub(crate) session_id: Option<String>,
    #[serde(default)]
    pub(crate) expected_revision: Option<u64>,
    #[serde(default)]
    page_ref: Option<String>,
    #[serde(default)]
    element_ref: Option<String>,
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    value: Option<String>,
    #[serde(default)]
    delta: Option<i64>,
}

#[derive(Default)]
pub(crate) struct BrowserSessions {
    live: HashMap<String, Arc<Mutex<Option<LiveBrowser>>>>,
}

impl BrowserSessions {
    fn prune(&mut self) {
        self.live.retain(|_, slot| {
            if let Ok(mut current) = slot.try_lock() {
                if current
                    .as_mut()
                    .is_some_and(|live| !live.backend.is_alive())
                {
                    *current = None;
                }
                current.is_some() || Arc::strong_count(slot) > 1
            } else {
                true
            }
        });
    }

    pub(crate) fn has_live_session(&self, owner: &str) -> bool {
        self.live
            .get(owner)
            .is_some_and(|slot| match slot.try_lock() {
                Ok(current) => current.is_some(),
                Err(_) => true,
            })
    }
}

struct LiveBrowser {
    session: BrowserSession,
    backend: BrowserBackendProcess,
    snapshot: Option<SnapshotRefs>,
    url: Option<String>,
    used: VecDeque<String>,
}

struct SnapshotRefs {
    page: String,
    elements: HashSet<String>,
}

impl BrowserInput {
    fn validate(&self) -> Result<(), &'static str> {
        fn bounded(value: &Option<String>, size: usize) -> bool {
            value
                .as_ref()
                .is_some_and(|text| !text.is_empty() && text.len() <= size)
        }
        let op = self.operation.as_str();
        if matches!(op, "legacy" | "legacy_selector" | "raw_cdp") {
            return Err("legacy_disabled");
        }
        let scoped = !matches!(op, "create" | "status");
        if scoped && (!bounded(&self.session_id, 64) || self.expected_revision.is_none()) {
            return Err("session_revision_required");
        }
        if !scoped && self.session_id.is_some() {
            return Err("unexpected_session");
        }
        let element = matches!(op, "click" | "fill" | "select");
        // Do not accept unrelated fields; in particular a model may not spoof
        // BrowserAccess's URL scope with a URL ignored by a click/fill.
        if (self.url.is_some() && op != "navigate")
            || ((self.element_ref.is_some() || self.page_ref.is_some()) && !element)
            || (self.text.is_some() && op != "fill")
            || (self.value.is_some() && op != "select")
            || (self.delta.is_some() && op != "scroll")
        {
            return Err("unexpected_browser_argument");
        }
        let element_refs = || bounded(&self.page_ref, 128) && bounded(&self.element_ref, 16);
        match op {
            "create" | "status" => Ok(()),
            "navigate" if bounded(&self.url, 8192) => Ok(()),
            "snapshot" | "close" | "take_control" | "return_control" | "back" | "forward"
            | "reload" | "adopt" => Ok(()),
            "click" if element_refs() => Ok(()),
            "fill"
                if element_refs() && self.text.as_ref().is_some_and(|text| text.len() <= 16384) =>
            {
                Ok(())
            }
            "select"
                if element_refs()
                    && self.value.as_ref().is_some_and(|value| value.len() <= 1024) =>
            {
                Ok(())
            }
            "scroll"
                if self
                    .delta
                    .is_some_and(|delta| (-10000..=10000).contains(&delta)) =>
            {
                Ok(())
            }
            _ => Err("unsupported_or_invalid_operation"),
        }
    }

    fn validate_target(
        &self,
        session: &BrowserSession,
        snapshot: Option<&SnapshotRefs>,
    ) -> Result<(), &'static str> {
        if self.session_id.as_deref() != Some(session.session_id.to_string().as_str()) {
            return Err("session_mismatch");
        }
        if self.expected_revision != Some(session.revision) {
            return Err("stale_revision");
        }
        if matches!(self.operation.as_str(), "click" | "fill" | "select") {
            let refs = snapshot.ok_or("stale_element_ref")?;
            if self.page_ref.as_deref() != Some(refs.page.as_str())
                || !self
                    .element_ref
                    .as_ref()
                    .is_some_and(|id| refs.elements.contains(id))
            {
                return Err("stale_element_ref");
            }
        }
        Ok(())
    }

    fn worker_payload(&self) -> Value {
        let mut payload = json!({});
        for (key, value) in [
            ("url", &self.url),
            ("ref", &self.element_ref),
            ("page_ref", &self.page_ref),
            ("text", &self.text),
            ("value", &self.value),
        ] {
            if let Some(value) = value {
                payload[key] = json!(value);
            }
        }
        if let Some(delta) = self.delta {
            payload["delta"] = json!(delta);
        }
        payload
    }
}

fn rejected(owner: &str, operation: &str, request_id: &str, code: &str) -> Value {
    json!({"schema_version":CONTRACT_VERSION,"request_id":request_id,"operation":operation,"status":"rejected","error_code":code,
        "projection_json":{"owner_scope":owner,"error_code":code,"raw_payload":false,"credentials":false,"cdp_endpoint":false}})
}

fn projection(live: &LiveBrowser, operation: Value) -> Value {
    json!({"schema_version":CONTRACT_VERSION,"owner_scope":live.session.conversation_id,"session_id":live.session.session_id,
        "state":live.session.state,"revision":live.session.revision,"control_owner":live.session.control_owner,
        "control_generation":live.session.control_generation,"url":live.url,
        "profile_policy":live.session.profile_policy,"network_policy":live.session.network_policy,
        "raw_payload":false,"credentials":false,"cdp_endpoint":false,"operation":operation})
}

fn ok(live: &LiveBrowser, operation: &str, request_id: &str, details: Value) -> Value {
    json!({"schema_version":CONTRACT_VERSION,"request_id":request_id,"operation":operation,"status":"ok",
        "session_id":live.session.session_id,"revision":live.session.revision,"control_owner":live.session.control_owner,
        "control_generation":live.session.control_generation,"projection_json":projection(live, details)})
}

async fn persist(journal: &EventJournal, session: &BrowserSession) -> Result<(), &'static str> {
    let database = journal.database().lock().await;
    let state = serde_json::to_value(session.state).map_err(|_| "invalid_state")?;
    let owner = serde_json::to_value(session.control_owner).map_err(|_| "invalid_owner")?;
    evohime_local_storage::browser_session_store::upsert(
        database.connection(),
        &evohime_local_storage::browser_session_store::BrowserSessionMetadata {
            session_id: session.session_id.to_string(),
            conversation_id: session.conversation_id.clone(),
            run_id: session.run_id.clone(),
            state: state.as_str().ok_or("invalid_state")?.into(),
            revision: session.revision,
            control_generation: session.control_generation,
            control_owner: owner.as_str().ok_or("invalid_owner")?.into(),
            profile_policy: session.profile_policy.clone(),
            network_policy: session.network_policy.clone(),
            policy_hash: session.policy_hash.clone(),
            updated_at_ms: chrono::Utc::now().timestamp_millis(),
        },
    )
    .map_err(|_| "browser_metadata_write_failed")
}

/// URL projections never expose userinfo, search parameters or fragments.
pub(crate) fn safe_url_projection(raw: &str) -> Option<String> {
    let mut url = reqwest::Url::parse(raw).ok()?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return None;
    }
    url.set_query(None);
    url.set_fragment(None);
    Some(url.to_string())
}

/// Redacts browser form values and navigation parameters from tool traces.
pub(crate) fn trace_arguments(input: &Value) -> Value {
    let mut projected = input.clone();
    if let Some(raw) = input["url"].as_str() {
        projected["url"] =
            json!(safe_url_projection(raw).unwrap_or_else(|| "<redacted_url>".into()));
    }
    for key in ["text", "value"] {
        if let Some(value) = input[key].as_str() {
            projected[key] = json!({"characters":value.chars().count(),"redacted":true});
        }
    }
    projected
}

/// Live page observations must not enter the durable tool journal or
/// diagnostics. Only operation status and counts are reported there.
pub(crate) fn trace_result(result: &Value, succeeded: bool) -> Value {
    let details = &result["projection_json"]["operation"];
    let snapshot = &details["snapshot"];
    json!({
        "status": if succeeded { "ok" } else { "rejected" },
        "operation": result["operation"].as_str().unwrap_or("unknown"),
        "revision": result["revision"].as_u64(),
        "control_owner": result["control_owner"].as_str(),
        "observed_elements": snapshot["elements"].as_array().map(Vec::len),
        "observed_text_chars": snapshot["text"].as_str().map(|text| text.chars().count()),
        "dispatched": details["dispatched"].as_bool(),
        "redacted": true,
    })
}

/// Prefix only Core-generated tool observations with this marker; context
/// compaction may discard an old browser observation, never persist its body.
pub(crate) const EPHEMERAL_OBSERVATION_PREFIX: &str = "[EVOHIME_EPHEMERAL_BROWSER_OBSERVATION]\n";

fn read_snapshot(response: &Value) -> Result<(SnapshotRefs, Value, String), &'static str> {
    let token = response["page_ref"]
        .as_str()
        .filter(|s| uuid::Uuid::parse_str(s).is_ok())
        .ok_or("invalid_page_ref")?;
    let snapshot = &response["snapshot"];
    let url = snapshot["url"]
        .as_str()
        .filter(|s| s.len() <= 8192 && (s.starts_with("https://") || s.starts_with("http://")))
        .ok_or("invalid_snapshot")?;
    let url = safe_url_projection(url).ok_or("invalid_snapshot")?;
    let title = snapshot["title"]
        .as_str()
        .filter(|s| s.len() <= 2048)
        .ok_or("invalid_snapshot")?;
    let text = snapshot["text"]
        .as_str()
        .filter(|s| s.len() <= 65536)
        .ok_or("invalid_snapshot")?;
    let elements = snapshot["elements"]
        .as_array()
        .filter(|s| s.len() <= MAX_ELEMENTS)
        .ok_or("invalid_snapshot")?;
    let mut ids = HashSet::new();
    let mut projected = Vec::new();
    for element in elements {
        let id = element["ref_id"]
            .as_str()
            .filter(|s| {
                s.strip_prefix('e')
                    .and_then(|n| n.parse::<u16>().ok())
                    .is_some_and(|n| usize::from(n) < MAX_ELEMENTS)
            })
            .ok_or("invalid_element_ref")?;
        if !ids.insert(id.to_owned()) {
            return Err("invalid_element_ref");
        }
        let name = element["name"]
            .as_str()
            .filter(|s| s.len() <= 1024)
            .ok_or("invalid_snapshot")?;
        let role = element["role"]
            .as_str()
            .filter(|s| s.len() <= 256)
            .ok_or("invalid_snapshot")?;
        projected.push(json!({"ref_id":id,"name":name,"role":role}));
    }
    Ok((
        SnapshotRefs {
            page: token.into(),
            elements: ids,
        },
        json!({"page_ref":token,"snapshot":{"url":url,"title":title,"text":text,"elements":projected},"raw_dom":false,"untrusted_content":true}),
        url,
    ))
}

/// An authenticated shell may move a human draft into one conversation. The
/// slot and worker are retained; all previous element references are revoked.
async fn adopt_draft(
    journal: &EventJournal,
    owner: &str,
    request_id: &str,
    key: &str,
    input: &BrowserInput,
) -> Result<Value, &'static str> {
    if uuid::Uuid::parse_str(owner).is_err() {
        return Err("invalid_scope");
    }
    let mut sessions = journal.browser_sessions.lock().await;
    sessions.prune();
    if sessions.live.contains_key(owner) {
        return Err("browser_session_occupied");
    }
    let slot = sessions
        .live
        .get(DRAFT_BROWSER_OWNER)
        .cloned()
        .ok_or("browser_session_unavailable")?;
    let mut current = slot.try_lock().map_err(|_| "browser_busy")?;
    drop(sessions);
    let live = current.as_mut().ok_or("browser_session_unavailable")?;
    if live.session.conversation_id != DRAFT_BROWSER_OWNER
        || live.session.control_owner != ControlOwner::Human
        || live.url.is_none()
        || !live.backend.is_alive()
    {
        return Err("draft_not_available");
    }
    input.validate_target(&live.session, live.snapshot.as_ref())?;
    if live.used.iter().any(|used| used == key) {
        return Err("duplicate_browser_operation");
    }
    let mut adopted = live.session.clone();
    adopted
        .return_control()
        .map_err(|_| "control_unavailable")?;
    adopted.conversation_id = owner.to_owned();
    let mut live = current.take().ok_or("browser_session_unavailable")?;
    live.snapshot = None;
    let response = live
        .backend
        .request(BrowserBackendProcess::command(
            request_id,
            "invalidate",
            &json!({}),
        ))
        .await;
    if !response.is_ok_and(|value| value["status"] == "ok") {
        return Err("browser_backend_unknown_outcome");
    }
    let mut sessions = journal.browser_sessions.lock().await;
    sessions.prune();
    if sessions.live.contains_key(owner) {
        *current = Some(live);
        return Err("browser_session_occupied");
    }
    let updated = {
        let database = journal.database().lock().await;
        evohime_local_storage::browser_session_store::adopt_draft(
            database.connection(),
            &adopted.session_id.to_string(),
            live.session.revision,
            owner,
            adopted.revision,
            adopted.control_generation,
            chrono::Utc::now().timestamp_millis(),
        )
    };
    match updated {
        Ok(true) => {}
        Ok(false) => {
            *current = Some(live);
            return Err("stale_revision");
        }
        Err(_) => {
            *current = Some(live);
            return Err("browser_metadata_write_failed");
        }
    }
    live.session = adopted;
    live.used.push_back(key.into());
    if live.used.len() > 64 {
        live.used.pop_front();
    }
    let result = ok(&live, "adopt", request_id, json!({}));
    *current = Some(live);
    sessions.live.remove(DRAFT_BROWSER_OWNER);
    sessions.live.insert(owner.into(), slot.clone());
    Ok(result)
}

/// Dispatch using a trusted conversation identity, never one selected by the
/// model. Removing a worker during an awaited effect ensures cancellation
/// drops it and prevents ambiguous input from being retried on the same tab.
pub(crate) async fn dispatch(
    journal: &EventJournal,
    owner: &str,
    origin: Origin,
    request_id: &str,
    key: &str,
    input: BrowserInput,
) -> Value {
    let operation = input.operation.as_str();
    let reject = |code: &str| rejected(owner, operation, request_id, code);
    if owner.is_empty()
        || owner.len() > 128
        || request_id.is_empty()
        || request_id.len() > 128
        || key.is_empty()
        || key.len() > 128
    {
        return reject("invalid_scope");
    }
    if let Err(code) = input.validate() {
        return reject(code);
    }
    if owner == DRAFT_BROWSER_OWNER
        && (origin != Origin::Human || operation == "return_control" || operation == "adopt")
    {
        return reject("control_taken");
    }
    if operation == "adopt" {
        if origin != Origin::Human {
            return reject("control_taken");
        }
        return adopt_draft(journal, owner, request_id, key, &input)
            .await
            .unwrap_or_else(reject);
    }
    let slot = {
        let mut sessions = journal.browser_sessions.lock().await;
        sessions.prune();
        if operation == "create" && !sessions.live.contains_key(owner) {
            if sessions.live.len() >= MAX_SESSIONS {
                return reject("browser_session_limit");
            }
            sessions
                .live
                .insert(owner.into(), Arc::new(Mutex::new(None)));
        }
        sessions.live.get(owner).cloned()
    };
    let closed = || {
        json!({"schema_version":CONTRACT_VERSION,"request_id":request_id,"operation":operation,"status":"ok",
        "projection_json":{"owner_scope":owner,"state":"closed","raw_payload":false,"credentials":false,"cdp_endpoint":false}})
    };
    let Some(slot) = slot else {
        return if operation == "status" {
            closed()
        } else {
            reject("browser_session_unavailable")
        };
    };
    let mut current = if origin == Origin::Human && operation == "status" {
        match slot.try_lock() {
            Ok(current) => current,
            Err(_) => return reject("browser_busy"),
        }
    } else {
        slot.lock().await
    };
    // A caller may have obtained the old draft slot just before adoption.
    // Re-check the map while holding the slot; it cannot then change ownership.
    {
        let sessions = journal.browser_sessions.lock().await;
        if !sessions
            .live
            .get(owner)
            .is_some_and(|mapped| Arc::ptr_eq(mapped, &slot))
        {
            return reject("browser_scope_changed");
        }
    }
    if current
        .as_mut()
        .is_some_and(|live| !live.backend.is_alive())
    {
        *current = None;
    }
    if operation == "create" {
        if let Some(live) = current.as_ref() {
            return ok(live, operation, request_id, json!({"existing":true}));
        }
        if input.session_id.is_some() || input.expected_revision.unwrap_or_default() != 0 {
            return reject("invalid_create");
        }
        let Ok(mut session) = BrowserSession::new(owner, None, "public-ephemeral-v1") else {
            return reject("invalid_scope");
        };
        if session.transition(SessionState::Starting).is_err() {
            return reject("invalid_state");
        }
        let Ok(backend) = BrowserBackendProcess::spawn().await else {
            return reject("browser_backend_unavailable");
        };
        if session.transition(SessionState::Ready).is_err() {
            return reject("invalid_state");
        }
        if origin == Origin::Human && session.take_control().is_err() {
            return reject("control_unavailable");
        }
        if persist(journal, &session).await.is_err() {
            return reject("browser_metadata_write_failed");
        }
        let live = LiveBrowser {
            session,
            backend,
            snapshot: None,
            url: None,
            used: VecDeque::new(),
        };
        let response = ok(&live, operation, request_id, json!({}));
        *current = Some(live);
        return response;
    }
    if operation == "status" && current.is_none() {
        return closed();
    }
    let Some(existing) = current.as_ref() else {
        return reject("browser_session_unavailable");
    };
    if operation != "status" {
        if let Err(code) = input.validate_target(&existing.session, existing.snapshot.as_ref()) {
            return reject(code);
        }
        if existing.used.iter().any(|used| used == key) {
            return reject("duplicate_browser_operation");
        }
    }
    let human_control = existing.session.control_owner == ControlOwner::Human;
    if origin == Origin::Agent
        && (human_control || matches!(operation, "take_control" | "return_control"))
        && operation != "status"
    {
        return reject("control_taken");
    }
    if origin == Origin::Human
        && !human_control
        && !matches!(operation, "status" | "take_control" | "close")
    {
        return reject("agent_has_control");
    }

    let Some(mut live) = current.take() else {
        return reject("browser_session_unavailable");
    };
    // A renderer status query may display only a bounded JPEG. It never
    // returns page text/element references to the renderer or image bytes to
    // the model. Busy status queries wait for the current serial effect.
    if operation == "status" {
        let mut details = json!({});
        if origin == Origin::Human && live.url.is_some() {
            let response = live
                .backend
                .request(BrowserBackendProcess::command(
                    request_id,
                    "preview",
                    &json!({}),
                ))
                .await;
            let Ok(response) = response else {
                return reject("browser_backend_unknown_outcome");
            };
            if let Some(image) = response["preview_jpeg"].as_str().filter(|s| {
                s.len() <= MAX_PREVIEW_B64
                    && s.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'='))
            }) {
                details["preview_jpeg"] = json!(image);
                if let Some(url) = response["url"].as_str().filter(|s| {
                    s.len() <= 8192 && (s.starts_with("http://") || s.starts_with("https://"))
                }) {
                    live.url = safe_url_projection(url);
                }
            }
        }
        let response = ok(&live, operation, request_id, details);
        *current = Some(live);
        return response;
    }
    if operation == "close" {
        // Explicit close drops the child, even if metadata persistence fails.
        if live.session.transition(SessionState::Closing).is_err()
            || live.session.transition(SessionState::Closed).is_err()
        {
            return reject("invalid_state");
        }
        let _ = live
            .backend
            .request(BrowserBackendProcess::command(
                request_id,
                "close",
                &json!({}),
            ))
            .await;
        live.session.revision = live.session.revision.saturating_add(1);
        if persist(journal, &live.session).await.is_err() {
            return reject("browser_metadata_write_failed");
        }
        return ok(&live, operation, request_id, json!({}));
    }
    let mut details = json!({});
    if matches!(operation, "take_control" | "return_control") {
        if origin != Origin::Human {
            return reject("control_taken");
        }
        let result = if operation == "take_control" {
            live.session.take_control()
        } else {
            live.session.return_control()
        };
        if result.is_err() {
            *current = Some(live);
            return reject("control_unavailable");
        }
        live.snapshot = None;
        let response = live
            .backend
            .request(BrowserBackendProcess::command(
                request_id,
                "invalidate",
                &json!({}),
            ))
            .await;
        if !response.is_ok_and(|value| value["status"] == "ok") {
            return reject("browser_backend_unknown_outcome");
        }
    } else {
        let response = live
            .backend
            .request(BrowserBackendProcess::command(
                request_id,
                operation,
                &input.worker_payload(),
            ))
            .await;
        let Ok(response) = response else {
            return reject("browser_backend_unknown_outcome");
        };
        if response["status"] != "ok" {
            // A rejected interaction may have invalidated references. Keep the
            // worker only for a new snapshot, not an automatic retry.
            live.snapshot = None;
            live.session.revision = live.session.revision.saturating_add(1);
            let code = response["error_code"]
                .as_str()
                .filter(|s| s.len() <= 64 && s.bytes().all(|b| b.is_ascii_lowercase() || b == b'_'))
                .unwrap_or("backend_error");
            if matches!(code, "backend_error" | "page_changed")
                && !matches!(operation, "snapshot" | "navigate")
            {
                return reject("browser_backend_unknown_outcome");
            }
            if operation == "navigate" {
                live.url = None;
            }
            if persist(journal, &live.session).await.is_err() {
                return reject("browser_metadata_write_failed");
            }
            *current = Some(live);
            return reject(code);
        }
        if operation == "snapshot" {
            let Ok((refs, snapshot, url)) = read_snapshot(&response) else {
                return reject("invalid_snapshot");
            };
            live.snapshot = Some(refs);
            live.url = Some(url);
            // The desktop preview never consumes raw page data.
            if origin == Origin::Agent {
                details = snapshot;
            }
        } else {
            live.snapshot = None;
            if operation == "navigate" {
                let Some(url) = response["url"].as_str().filter(|s| {
                    s.len() <= 8192 && (s.starts_with("https://") || s.starts_with("http://"))
                }) else {
                    return reject("invalid_navigation_receipt");
                };
                live.url = safe_url_projection(url);
            }
            details["dispatched"] = json!(true);
            details["requires_verification"] = json!(true);
        }
        if live.session.state == SessionState::Ready
            && live.session.transition(SessionState::Active).is_err()
        {
            return reject("invalid_state");
        }
        live.session.revision = live.session.revision.saturating_add(1);
    }
    if persist(journal, &live.session).await.is_err() {
        return reject("browser_metadata_write_failed");
    }
    live.used.push_back(key.into());
    if live.used.len() > 64 {
        live.used.pop_front();
    }
    let response = ok(&live, operation, request_id, details);
    *current = Some(live);
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn draft_is_human_only_and_adoption_never_overwrites_a_slot() {
        let dir = tempfile::tempdir().unwrap();
        let journal = EventJournal::open(dir.path().join("events.db")).unwrap();
        let target = uuid::Uuid::new_v4().to_string();
        let request = |operation: &str| {
            serde_json::from_value::<BrowserInput>(if operation == "status" {
                json!({"operation": operation})
            } else {
                json!({"operation": operation, "session_id": "draft", "expected_revision": 1})
            })
            .unwrap()
        };
        let denied = dispatch(
            &journal,
            DRAFT_BROWSER_OWNER,
            Origin::Agent,
            "request-1",
            "key-1",
            request("status"),
        )
        .await;
        assert_eq!(denied["error_code"], "control_taken");
        let denied = dispatch(
            &journal,
            &target,
            Origin::Agent,
            "request-2",
            "key-2",
            request("adopt"),
        )
        .await;
        assert_eq!(denied["error_code"], "control_taken");
        let existing = Arc::new(Mutex::new(None));
        journal
            .browser_sessions
            .lock()
            .await
            .live
            .insert(target.clone(), existing.clone());
        let denied = dispatch(
            &journal,
            &target,
            Origin::Human,
            "request-3",
            "key-3",
            request("adopt"),
        )
        .await;
        assert_eq!(denied["error_code"], "browser_session_occupied");
        let sessions = journal.browser_sessions.lock().await;
        assert!(sessions
            .live
            .get(&target)
            .is_some_and(|slot| Arc::ptr_eq(slot, &existing)));
    }

    #[test]
    fn trace_never_contains_url_query_or_form_values() {
        let projected = trace_arguments(
            &json!({"operation":"navigate","url":"https://example.com/path?token=hidden#secret","text":"private"}),
        );
        assert_eq!(projected["url"], "https://example.com/path");
        assert!(!projected.to_string().contains("hidden"));
        assert!(!projected.to_string().contains("private"));
        assert!(safe_url_projection("https://user:pass@example.com/").is_none());
    }

    #[test]
    fn trace_result_excludes_page_text_url_and_images() {
        let observation = json!({"operation":"snapshot","revision":4,"projection_json":{
            "url":"https://example.com/?secret=hidden",
            "operation":{"preview_jpeg":"raw-image","snapshot":{"text":"raw-page","elements":[{"name":"raw-label"}]}}
        }});
        let projected = trace_result(&observation, true);
        assert_eq!(projected["observed_elements"], 1);
        assert_eq!(projected["observed_text_chars"], 8);
        assert!(!projected.to_string().contains("raw-"));
        assert!(!projected.to_string().contains("hidden"));
    }

    #[test]
    fn closed_schema_refuses_raw_selectors_and_controls() {
        assert!(serde_json::from_value::<BrowserInput>(
            json!({"operation":"click","selector":"body"})
        )
        .is_err());
        assert!(serde_json::from_value::<BrowserInput>(
            json!({"operation":"navigate","owner_scope":"other"})
        )
        .is_err());
        let input: BrowserInput =
            serde_json::from_value(json!({"operation":"click","element_ref":"e0"})).unwrap();
        assert_eq!(input.validate(), Err("session_revision_required"));
    }

    #[test]
    fn current_session_revision_and_observed_reference_are_all_required() {
        let session = BrowserSession::new("one", None, "policy").unwrap();
        let refs = SnapshotRefs {
            page: "page-one".into(),
            elements: HashSet::from(["e1".into()]),
        };
        let request = json!({"operation":"click","session_id":session.session_id,"expected_revision":session.revision,"page_ref":"page-one","element_ref":"e1"});
        let valid: BrowserInput = serde_json::from_value(request.clone()).unwrap();
        assert!(valid.validate_target(&session, Some(&refs)).is_ok());
        let other = BrowserSession::new("two", None, "policy").unwrap();
        assert_eq!(
            valid.validate_target(&other, Some(&refs)),
            Err("session_mismatch")
        );
        assert_eq!(
            valid.validate_target(&session, None),
            Err("stale_element_ref")
        );
        for (field, value) in [
            ("expected_revision", json!(1)),
            ("page_ref", json!("old")),
            ("element_ref", json!("e0")),
        ] {
            let mut bad = request.clone();
            bad[field] = value;
            let input: BrowserInput = serde_json::from_value(bad).unwrap();
            assert!(input.validate_target(&session, Some(&refs)).is_err());
        }
        let mut spoof = request;
        spoof["url"] = json!("https://example.com");
        let input: BrowserInput = serde_json::from_value(spoof).unwrap();
        assert_eq!(input.validate(), Err("unexpected_browser_argument"));
    }

    #[test]
    fn snapshot_references_are_bounded_and_unique() {
        let page = uuid::Uuid::new_v4().to_string();
        let data = json!({"page_ref":page,"snapshot":{"url":"https://example.com","title":"Example","text":"Hello","elements":[{"ref_id":"e0","role":"button","name":"Go"}]}});
        assert!(read_snapshot(&data).is_ok());
        let mut duplicate = data;
        let first = duplicate["snapshot"]["elements"][0].clone();
        duplicate["snapshot"]["elements"]
            .as_array_mut()
            .unwrap()
            .push(first);
        assert!(read_snapshot(&duplicate).is_err());
    }
}
