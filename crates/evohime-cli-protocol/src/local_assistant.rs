//! Local assistant exchange over the authenticated CLI transport, never a generic Core RPC.

use super::client::CoreClient;
use evohime_desktop_ipc::{generated, session};
use serde_json::{json, Value};
use tokio::io::{AsyncRead, AsyncWrite};

const MAX_BRIDGE_RESPONSE_BYTES: usize = 64 * 1024;
const MAX_GOAL_BYTES: usize = 2000;

fn valid_hex(value: &str, bytes: usize) -> bool {
    value.len() == bytes * 2
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
}

fn valid_uuid(id: &str) -> bool {
    uuid::Uuid::parse_str(id).ok().is_some_and(|uuid| {
        uuid.get_version_num() == 4
            && uuid.get_variant() == uuid::Variant::RFC4122
            && uuid.to_string() == id
    })
}

fn valid_connection(id: &str) -> bool {
    id.strip_prefix("local-assistant-").is_some_and(valid_uuid)
}

fn valid_goal(goal: &str) -> bool {
    !goal.trim().is_empty()
        && goal.len() <= MAX_GOAL_BYTES
        && !goal
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
}

fn credential(value: &str) -> Result<ring::signature::Ed25519KeyPair, String> {
    if !(64..=1024).contains(&value.len())
        || !value.len().is_multiple_of(2)
        || !valid_hex(value, value.len() / 2)
    {
        return Err("invalid_local_bridge_credential".into());
    }
    let mut key = hex::decode(value).map_err(|_| "invalid_local_bridge_credential".to_owned())?;
    // Node and OS toolchains may emit PKCS#8 v1 without a public-key suffix;
    // ring derives the public key from the private seed.
    let result = ring::signature::Ed25519KeyPair::from_pkcs8_maybe_unchecked(&key)
        .map_err(|_| "invalid_local_bridge_credential".to_owned());
    key.fill(0);
    result
}

struct Challenge {
    version: u64,
    nonce: String,
}

// Closed operation set; no caller-supplied method name or generic RPC.
enum ProposalOperation<'a> {
    Submit { goal: &'a str },
    Status,
    Cancel,
}

impl ProposalOperation<'_> {
    fn name(&self) -> &'static str {
        match self {
            Self::Submit { .. } => "local_bridge.submit_proposal",
            Self::Status => "local_bridge.get_proposal_status",
            Self::Cancel => "local_bridge.cancel_proposal",
        }
    }
}

fn safe_pairing(value: &Value, expected_fingerprint: &str) -> Result<Value, String> {
    let id = value["connection_id"]
        .as_str()
        .filter(|id| valid_connection(id));
    let fingerprint = value["fingerprint"]
        .as_str()
        .filter(|value| valid_hex(value, 32) && *value == expected_fingerprint);
    let state = value["state"]
        .as_str()
        .filter(|state| matches!(*state, "pairing" | "active"));
    let expiry = value["expires_at_ms"].as_i64().filter(|value| *value > 0);
    let version = value["version"].as_u64().filter(|value| *value > 0);
    match (id, fingerprint, state, expiry, version) {
        (Some(id), Some(fingerprint), Some(state), Some(expiry), Some(version)) => Ok(json!({
            "connection_id":id,"fingerprint":fingerprint,"state":state,"expires_at_ms":expiry,"version":version
        })),
        _ => Err("local_bridge_invalid_response".into()),
    }
}

fn safe_project_id(value: &Value) -> bool {
    value
        .as_str()
        .is_some_and(|id| !id.is_empty() && id.len() <= 128 && !id.chars().any(char::is_control))
}

fn safe_proposal(value: &Value, id: &str) -> Result<Value, String> {
    if value["proposal_id"].as_str() != Some(id)
        || !safe_project_id(&value["project_id"])
        || !value["state"].as_str().is_some_and(|state| {
            matches!(state, "pending" | "cancelled" | "reviewed" | "dismissed")
        })
        || !value["created_at_ms"]
            .as_u64()
            .zip(value["updated_at_ms"].as_u64())
            .is_some_and(|(created, updated)| created <= updated)
    {
        return Err("local_bridge_invalid_response".into());
    }
    Ok(json!({
        "proposal_id":id,
        "project_id":value["project_id"],
        "state":value["state"],
        "created_at_ms":value["created_at_ms"],
        "updated_at_ms":value["updated_at_ms"],
    }))
}

fn safe_code(value: &Value) -> bool {
    value.is_null()
        || value.as_str().is_some_and(|code| {
            !code.is_empty()
                && code.len() <= 80
                && code
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        })
}

fn safe_project_status(value: &Value) -> Result<Value, String> {
    let capabilities = value["capabilities"]
        .as_array()
        .ok_or("local_bridge_invalid_response")?;
    let status_cap = capabilities
        .iter()
        .any(|entry| entry.as_str() == Some("project_status"));
    let proposal_cap = ["submit_proposal", "get_proposal_status", "cancel_proposal"]
        .iter()
        .all(|expected| {
            capabilities
                .iter()
                .any(|actual| actual.as_str() == Some(*expected))
        });
    if !status_cap
        || (capabilities.len() != 1 && (!proposal_cap || capabilities.len() != 4))
        || value["schema_version"].as_u64() != Some(1)
        || !safe_project_id(&value["project_id"])
        || !value["label"].as_str().is_some_and(|label| {
            label.len() <= 640
                && label.chars().count() <= 160
                && !label.chars().any(char::is_control)
        })
        || value["paused"].as_bool().is_none()
        || !safe_code(&value["queen_status"])
        || !safe_code(&value["reason_code"])
        || value["active_agents"].as_u64().is_none()
        || value["attention_count"].as_u64().is_none()
        || value["survey_stale"].as_bool().is_none()
        || value["observed_at_ms"].as_u64().is_none()
        || (!value["last_scan_ms"].is_null() && value["last_scan_ms"].as_u64().is_none())
    {
        return Err("local_bridge_invalid_response".into());
    }
    let capabilities = if proposal_cap {
        json!([
            "project_status",
            "submit_proposal",
            "get_proposal_status",
            "cancel_proposal"
        ])
    } else {
        json!(["project_status"])
    };
    Ok(
        json!({"schema_version":1,"observed_at_ms":value["observed_at_ms"],
        "project_id":value["project_id"],"label":value["label"],"paused":value["paused"],
        "queen_status":value["queen_status"],"reason_code":value["reason_code"],
        "active_agents":value["active_agents"],"attention_count":value["attention_count"],
        "survey_stale":value["survey_stale"],"last_scan_ms":value["last_scan_ms"],
        "capabilities":capabilities}),
    )
}

fn safe_inventory(value: &Value) -> Result<Value, String> {
    let invalid = "local_bridge_invalid_response";
    let rows = value["projects"].as_array().ok_or(invalid)?;
    let total = value["total_projects"]
        .as_u64()
        .filter(|total| *total <= 256)
        .ok_or(invalid)?;
    if value["schema_version"].as_u64() != Some(1)
        || value["observed_at_ms"].as_u64().is_none()
        || value["capabilities"] != json!(["hive_inventory"])
        || rows.len() as u64 != total.min(64)
        || value["truncated"].as_bool() != Some(total > 64)
    {
        return Err(invalid.into());
    }
    let mut ids = std::collections::HashSet::new();
    let mut projects = Vec::new();
    for row in rows {
        let available = row["status_available"].as_bool().ok_or(invalid)?;
        let id = row["project_id"].as_str().ok_or(invalid)?;
        if !safe_project_id(&row["project_id"])
            || !ids.insert(id)
            || !row["label"].as_str().is_some_and(|label| {
                label.chars().count() <= 80 && !label.chars().any(char::is_control)
            })
            || row["paused"].as_bool().is_none()
            || !safe_code(&row["queen_status"])
            || !safe_code(&row["reason_code"])
            || (!row["last_scan_ms"].is_null() && row["last_scan_ms"].as_u64().is_none())
        {
            return Err(invalid.into());
        }
        let status_fields = [
            "queen_status",
            "reason_code",
            "active_agents",
            "attention_count",
            "survey_stale",
            "last_scan_ms",
        ];
        if status_fields.iter().any(|field| row.get(*field).is_none())
            || if available {
                !row["active_agents"]
                    .as_u64()
                    .is_some_and(|count| count <= u64::from(u16::MAX))
                    || !row["attention_count"]
                        .as_u64()
                        .is_some_and(|count| count <= u64::from(u16::MAX))
                    || row["survey_stale"].as_bool().is_none()
            } else {
                status_fields.iter().any(|field| !row[*field].is_null())
            }
        {
            return Err(invalid.into());
        }
        // Never forward the full IPC payload. Raw paths, logs and other fields
        // are absent even if a future Core adds them to its local response.
        projects.push(json!({
            "project_id":id,"label":row["label"],"paused":row["paused"],
            "status_available":available,
            "queen_status":row["queen_status"],"reason_code":row["reason_code"],
            "active_agents":row["active_agents"],"attention_count":row["attention_count"],
            "survey_stale":row["survey_stale"],"last_scan_ms":row["last_scan_ms"],
        }));
    }
    Ok(json!({
        "schema_version":1,"observed_at_ms":value["observed_at_ms"],
        "projects":projects,"total_projects":total,"truncated":total > 64,
        "capabilities":["hive_inventory"]
    }))
}

impl<S> CoreClient<S>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    async fn bridge_exchange(
        &mut self,
        envelope: generated::CommandEnvelope,
    ) -> Result<Value, String> {
        let request_id = envelope.request_id.clone();
        let reply = async {
            self.write(envelope).await?;
            for _ in 0..512 {
                let event = self.read_event().await?;
                if event.event_type != "local_assistant_bridge.result" || event.sequence_id != 0 {
                    continue;
                }
                if event.payload.len() > MAX_BRIDGE_RESPONSE_BYTES {
                    return Err("local_bridge_response_limit".into());
                }
                let response: Value = serde_json::from_slice(&event.payload)
                    .map_err(|_| "local_bridge_invalid_response".to_owned())?;
                if response["request_id"].as_str() != Some(request_id.as_str()) {
                    continue;
                }
                if response["accepted"].as_bool() != Some(true) {
                    let code = response["error_code"]
                        .as_str()
                        .filter(|code| {
                            !code.is_empty()
                                && code.len() <= 80
                                && code
                                    .bytes()
                                    .all(|byte| byte.is_ascii_lowercase() || byte == b'_')
                        })
                        .unwrap_or("local_bridge_rejected");
                    return Err(code.to_owned());
                }
                return response
                    .get("result")
                    .cloned()
                    .ok_or_else(|| "local_bridge_invalid_response".to_owned());
            }
            Err("local_bridge_response_unavailable".into())
        };
        tokio::time::timeout(std::time::Duration::from_secs(10), reply)
            .await
            .map_err(|_| "local_bridge_response_timeout".to_owned())?
    }

    fn bridge_envelope(
        &self,
        operation: &str,
        id: &str,
        version: u64,
        payload: Vec<u8>,
    ) -> generated::CommandEnvelope {
        self.command_envelope(
            generated::command_envelope::Command::RemoteConversationChannels(
                generated::RemoteConversationChannelsCommand {
                    schema_version: 1,
                    operation: operation.into(),
                    connection_id: id.into(),
                    payload,
                    expected_version: version,
                    idempotency_key: uuid::Uuid::new_v4().to_string(),
                },
            ),
        )
    }

    async fn bridge_challenge(&mut self, id: &str) -> Result<Challenge, String> {
        let challenge_envelope = self.bridge_envelope("local_bridge.challenge", id, 0, Vec::new());
        let challenge = self.bridge_exchange(challenge_envelope).await?;
        let version = challenge["version"]
            .as_u64()
            .filter(|version| *version > 0)
            .ok_or_else(|| "invalid_local_bridge_challenge".to_owned())?;
        let nonce = challenge["nonce"]
            .as_str()
            .filter(|nonce| valid_hex(nonce, 32))
            .ok_or_else(|| "invalid_local_bridge_challenge".to_owned())?;
        if challenge["connection_id"].as_str() != Some(id) {
            return Err("invalid_local_bridge_challenge".into());
        }
        Ok(Challenge {
            version,
            nonce: nonce.to_owned(),
        })
    }

    fn set_bridge_payload(
        envelope: &mut generated::CommandEnvelope,
        body: Value,
    ) -> Result<(), String> {
        let Some(generated::command_envelope::Command::RemoteConversationChannels(command)) =
            envelope.command.as_mut()
        else {
            return Err("local_bridge_protocol_error".into());
        };
        command.payload =
            serde_json::to_vec(&body).map_err(|_| "local_bridge_protocol_error".to_owned())?;
        Ok(())
    }

    /// Requests an owner-approved local pairing for a public Ed25519 key.
    /// The caller retains its private key; the result includes a public fingerprint.
    pub async fn local_bridge_request(&mut self, public_key: &str) -> Result<Value, String> {
        if !valid_hex(public_key, 32) {
            return Err("invalid_public_key".into());
        }
        let payload = serde_json::to_vec(&json!({"public_key":public_key}))
            .map_err(|_| "invalid_public_key".to_owned())?;
        let envelope = self.bridge_envelope("local_bridge.request", "", 0, payload);
        let bytes = hex::decode(public_key).map_err(|_| "invalid_public_key".to_owned())?;
        let fingerprint = hex::encode(ring::digest::digest(&ring::digest::SHA256, &bytes).as_ref());
        safe_pairing(&self.bridge_exchange(envelope).await?, &fingerprint)
    }

    /// Reads only the approved project's status. The private key is supplied
    /// via process memory/stdin, never transmitted to Core or printed.
    pub async fn local_bridge_status(
        &mut self,
        id: &str,
        private_key_pkcs8_hex: &str,
    ) -> Result<Value, String> {
        if !valid_connection(id) {
            return Err("invalid_local_bridge_credential".into());
        }
        let keypair = credential(private_key_pkcs8_hex)?;
        let challenge = self.bridge_challenge(id).await?;
        let mut envelope =
            self.bridge_envelope("local_bridge.status", id, challenge.version, Vec::new());
        let message = session::local_assistant_status_challenge_message(
            id,
            &self.client_id,
            challenge.version,
            &envelope.request_id,
            &challenge.nonce,
        );
        let signature = hex::encode(keypair.sign(&message).as_ref());
        Self::set_bridge_payload(&mut envelope, json!({"signature":signature}))?;
        safe_project_status(&self.bridge_exchange(envelope).await?)
    }

    /// Reads the explicitly approved Hive inventory category only. It never
    /// reads chat contents, filesystem paths, raw logs, or task instructions.
    pub async fn local_bridge_inventory(
        &mut self,
        id: &str,
        private_key_pkcs8_hex: &str,
    ) -> Result<Value, String> {
        if !valid_connection(id) {
            return Err("invalid_local_bridge_credential".into());
        }
        let keypair = credential(private_key_pkcs8_hex)?;
        let challenge = self.bridge_challenge(id).await?;
        let operation = "local_bridge.inventory";
        let mut envelope = self.bridge_envelope(operation, id, challenge.version, Vec::new());
        let message = session::local_assistant_proposal_challenge_message(
            id,
            &self.client_id,
            challenge.version,
            &envelope.request_id,
            &challenge.nonce,
            operation,
            "",
            "",
        );
        Self::set_bridge_payload(
            &mut envelope,
            json!({"signature":hex::encode(keypair.sign(&message).as_ref())}),
        )?;
        safe_inventory(&self.bridge_exchange(envelope).await?)
    }

    async fn local_bridge_proposal(
        &mut self,
        id: &str,
        private_key_pkcs8_hex: &str,
        proposal_id: &str,
        operation: ProposalOperation<'_>,
    ) -> Result<Value, String> {
        if !valid_connection(id) || !valid_uuid(proposal_id) {
            return Err("invalid_local_bridge_proposal".into());
        }
        let goal_hash = match &operation {
            ProposalOperation::Submit { goal } if valid_goal(goal) => {
                hex::encode(ring::digest::digest(&ring::digest::SHA256, goal.as_bytes()).as_ref())
            }
            ProposalOperation::Submit { .. } => return Err("invalid_local_bridge_goal".into()),
            _ => String::new(),
        };
        let keypair = credential(private_key_pkcs8_hex)?;
        let challenge = self.bridge_challenge(id).await?;
        let name = operation.name();
        let mut envelope = self.bridge_envelope(name, id, challenge.version, Vec::new());
        let message = session::local_assistant_proposal_challenge_message(
            id,
            &self.client_id,
            challenge.version,
            &envelope.request_id,
            &challenge.nonce,
            name,
            proposal_id,
            &goal_hash,
        );
        let signature = hex::encode(keypair.sign(&message).as_ref());
        let body = match operation {
            ProposalOperation::Submit { goal } => {
                json!({"proposal_id":proposal_id,"goal":goal,"signature":signature})
            }
            _ => json!({"proposal_id":proposal_id,"signature":signature}),
        };
        Self::set_bridge_payload(&mut envelope, body)?;
        safe_proposal(&self.bridge_exchange(envelope).await?, proposal_id)
    }

    /// Submit a uniquely identified, bounded proposal to the approved project.
    /// The proposal is owner-reviewed data only, not a task execution command.
    pub async fn local_bridge_submit_proposal(
        &mut self,
        id: &str,
        key: &str,
        proposal_id: &str,
        goal: &str,
    ) -> Result<Value, String> {
        self.local_bridge_proposal(id, key, proposal_id, ProposalOperation::Submit { goal })
            .await
    }

    /// Query the status of a specific previously submitted proposal without its text.
    pub async fn local_bridge_get_proposal_status(
        &mut self,
        id: &str,
        key: &str,
        proposal_id: &str,
    ) -> Result<Value, String> {
        self.local_bridge_proposal(id, key, proposal_id, ProposalOperation::Status)
            .await
    }

    /// Request cancellation of a pending proposal belonging to this grant only.
    pub async fn local_bridge_cancel_proposal(
        &mut self,
        id: &str,
        key: &str,
        proposal_id: &str,
    ) -> Result<Value, String> {
        self.local_bridge_proposal(id, key, proposal_id, ProposalOperation::Cancel)
            .await
    }
}

#[cfg(test)]
mod projection_tests {
    use super::*;

    #[test]
    fn proposals_fail_closed_on_wrong_identity_and_redact_extras() {
        let id = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
        let value = json!({"proposal_id":id,"project_id":"one","state":"pending","created_at_ms":5,"updated_at_ms":5,"goal":"secret","path":"forbidden"});
        let projected = safe_proposal(&value, id).unwrap();
        assert_eq!(projected.as_object().unwrap().len(), 5);
        assert!(projected.get("goal").is_none());
        assert!(safe_proposal(&value, "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb").is_err());
        let mut invalid = value;
        invalid["state"] = json!("running");
        assert!(safe_proposal(&invalid, id).is_err());
    }

    #[test]
    fn pairing_hides_scope_and_must_match_local_key_fingerprint() {
        let fingerprint = "ab".repeat(32);
        let value = json!({"connection_id":"local-assistant-aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa","fingerprint":fingerprint,"state":"pairing","expires_at_ms":100,"version":1,"project_id":"private","allow_proposals":true});
        let projected = safe_pairing(&value, &fingerprint).unwrap();
        assert_eq!(projected["version"], 1);
        assert!(projected.get("project_id").is_none());
        assert!(projected.get("allow_proposals").is_none());
        assert!(safe_pairing(&value, &"cd".repeat(32)).is_err());
    }

    #[test]
    fn status_keeps_only_exact_grant_capabilities_and_redacted_fields() {
        let mut value = json!({"schema_version":1,"observed_at_ms":100,"project_id":"allowed","label":"Fixture",
            "paused":false,"queen_status":"active","reason_code":null,"active_agents":1,"attention_count":0,
            "survey_stale":false,"last_scan_ms":null,"capabilities":["project_status"],"raw_logs":"private"});
        let read_only = safe_project_status(&value).unwrap();
        assert_eq!(read_only["capabilities"], json!(["project_status"]));
        assert!(read_only.get("raw_logs").is_none());
        value["capabilities"] = json!(["project_status", "submit_proposal"]);
        assert!(safe_project_status(&value).is_err());
        value["capabilities"] = json!([
            "project_status",
            "submit_proposal",
            "get_proposal_status",
            "cancel_proposal"
        ]);
        assert_eq!(
            safe_project_status(&value).unwrap()["capabilities"],
            value["capabilities"]
        );
        value["capabilities"] = json!([
            "project_status",
            "submit_proposal",
            "get_proposal_status",
            "cancel_proposal",
            "shell"
        ]);
        assert!(safe_project_status(&value).is_err());
    }

    #[test]
    fn inventory_projection_rejects_broadened_capabilities_duplicates_and_fake_status() {
        let row = json!({"project_id":"p","label":"Fixture","paused":false,"status_available":false,
            "queen_status":null,"reason_code":null,"active_agents":null,"attention_count":null,
            "survey_stale":null,"last_scan_ms":null,"path":"private"});
        let mut value = json!({"schema_version":1,"observed_at_ms":100,"projects":[row.clone()],
            "total_projects":1,"truncated":false,"capabilities":["hive_inventory"],"logs":"private"});
        let projected = safe_inventory(&value).unwrap();
        assert!(projected.get("logs").is_none());
        assert!(projected["projects"][0].get("path").is_none());
        value["capabilities"] = json!(["hive_inventory", "submit_proposal"]);
        assert!(safe_inventory(&value).is_err());
        value["capabilities"] = json!(["hive_inventory"]);
        value["total_projects"] = json!(2);
        value["projects"] = json!([row.clone(), row.clone()]);
        assert!(safe_inventory(&value).is_err());
        value["total_projects"] = json!(1);
        value["projects"] = json!([row]);
        value["projects"][0]["active_agents"] = json!(0);
        assert!(safe_inventory(&value).is_err());
    }

    #[test]
    fn bounded_goal_and_canonical_proposal_ids() {
        assert!(valid_goal("Строка\nnext"));
        assert!(!valid_goal(" \t"));
        assert!(!valid_goal("bad\0text"));
        assert!(!valid_goal(&"é".repeat(1001)));
        assert!(valid_uuid("aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa"));
        assert!(!valid_uuid("AAAAAAAA-AAAA-4AAA-8AAA-AAAAAAAAAAAA"));
        assert!(!valid_uuid("aaaaaaaa-aaaa-1aaa-8aaa-aaaaaaaaaaaa"));
    }
}
