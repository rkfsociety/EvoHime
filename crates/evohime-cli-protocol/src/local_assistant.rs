//! Local assistant exchange over the authenticated CLI transport, never a generic Core RPC.

use super::client::CoreClient;
use evohime_desktop_ipc::{generated, session};
use serde_json::{json, Value};
use tokio::io::{AsyncRead, AsyncWrite};

const MAX_BRIDGE_RESPONSE_BYTES: usize = 1024 * 1024;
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

fn specialist_response_valid(
    value: &Value,
    request_id: &str,
    project_id: &str,
    operation_id: &str,
    action: &str,
    intent: &Value,
) -> bool {
    fn keys(value: &Value, expected: &[&str]) -> bool {
        value.as_object().is_some_and(|fields| {
            fields.len() == expected.len() && expected.iter().all(|key| fields.contains_key(*key))
        })
    }
    fn digest(value: &Value) -> bool {
        value.as_str().is_some_and(|hash| valid_hex(hash, 32))
    }
    fn revision(value: &Value) -> bool {
        value
            .as_u64()
            .is_some_and(|revision| (1..=9_007_199_254_740_991).contains(&revision))
    }
    fn pin(value: &Value) -> bool {
        keys(value, &["revision", "hash"]) && revision(&value["revision"]) && digest(&value["hash"])
    }
    fn id(value: &Value) -> bool {
        value.as_str().is_some_and(|id| {
            !id.is_empty()
                && id.len() <= 128
                && id.as_bytes()[0].is_ascii_alphanumeric()
                && id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.:".contains(&b))
        })
    }
    fn state(value: &Value) -> bool {
        matches!(value.as_str(), Some("active" | "paused" | "archived"))
    }
    fn route_reason(value: &Value) -> bool {
        value.is_null()
            || matches!(
                value.as_str(),
                Some(
                    "specialist_backend_or_route_unavailable"
                        | "specialist_reasoning_unavailable"
                        | "specialist_route_not_configured"
                )
            )
    }
    fn normalized_model(value: &Value) -> bool {
        value.as_str().is_some_and(|model| {
            !model.is_empty()
                && model.len() <= 256
                && model.as_bytes()[0].is_ascii_alphanumeric()
                && model
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"_.:/@+-".contains(&byte))
                && !model.contains(":/")
                && !model
                    .split('/')
                    .any(|part| part.is_empty() || part == "." || part == "..")
        })
    }
    fn configured_route(value: &Value) -> bool {
        let Some(fields) = value.as_object() else {
            return false;
        };
        let settings = &value["settings"];
        let route = &settings["route"];
        fields.len() == 3
            && ["settings", "selectable", "unsupported_reason"]
                .iter()
                .all(|key| fields.contains_key(*key))
            && settings.as_object().is_some_and(|settings| {
                settings.len() == 3
                    && ["route", "model", "reasoning_effort"]
                        .iter()
                        .all(|key| settings.contains_key(*key))
            })
            && route.as_object().is_some_and(|route| {
                route.len() == 4
                    && ["backend", "route_ref", "provider", "provider_profile"]
                        .iter()
                        .all(|key| route.contains_key(*key))
            })
            && route["backend"] == "model_gateway"
            && route["route_ref"] == "hive"
            && matches!(
                route["provider"].as_str(),
                Some("literouter" | "openai_compatible" | "openai_responses")
            )
            && (route["provider_profile"].is_null()
                || matches!(
                    route["provider_profile"].as_str(),
                    Some(
                        "custom"
                            | "openai"
                            | "openrouter"
                            | "groq"
                            | "gemini"
                            | "mistral"
                            | "cloudflare_workers_ai"
                            | "nvidia_nim"
                            | "cerebras"
                            | "hugging_face"
                            | "deepseek"
                            | "xai"
                            | "together_ai"
                            | "fireworks_ai"
                            | "moonshot"
                            | "zai"
                            | "sambanova"
                            | "nebius"
                            | "rout"
                            | "anymodel"
                            | "unorouter"
                    )
                ))
            && normalized_model(&settings["model"])
            && (settings["reasoning_effort"].is_null()
                || matches!(
                    settings["reasoning_effort"].as_str(),
                    Some("auto" | "off" | "low" | "medium" | "high" | "xhigh" | "max")
                ))
            && value["selectable"].is_boolean()
            && (value["selectable"].as_bool() == Some(value["unsupported_reason"].is_null()))
            && route_reason(&value["unsupported_reason"])
    }
    if !keys(
        value,
        &[
            "request_id",
            "accepted",
            "project_id",
            "operation_id",
            "result",
        ],
    ) || value["request_id"].as_str() != Some(request_id)
        || value["accepted"].as_bool() != Some(true)
        || value["project_id"].as_str() != Some(project_id)
        || value["operation_id"].as_str() != Some(operation_id)
    {
        return false;
    }
    let result = &value["result"];
    if action == "list" {
        if !keys(result, &["kind", "page"]) || result["kind"] != "list" {
            return false;
        }
        let page = &result["page"];
        let legacy_page = keys(page, &["project_binding_digest", "rows", "next_after"]);
        let catalog_page = keys(
            page,
            &[
                "project_binding_digest",
                "rows",
                "next_after",
                "configured_routes",
                "inherited_runtime_unavailable_reason",
            ],
        );
        if !(legacy_page
            || (catalog_page && intent["include_route_catalog"].as_bool() == Some(true)))
            || !digest(&page["project_binding_digest"])
            || (catalog_page
                && (!page["configured_routes"].as_array().is_some_and(|routes| {
                    routes.len() <= 1 && routes.iter().all(configured_route)
                }) || !route_reason(&page["inherited_runtime_unavailable_reason"])))
        {
            return false;
        }
        let Some(limit) = intent["limit"].as_u64().filter(|n| (1..=32).contains(n)) else {
            return false;
        };
        let Some(rows) = page["rows"]
            .as_array()
            .filter(|rows| rows.len() as u64 <= limit)
        else {
            return false;
        };
        let mut last = intent["after"].as_str().unwrap_or("");
        for row in rows {
            if !keys(
                row,
                &[
                    "specialist_id",
                    "binding_revision",
                    "agent",
                    "profile_id",
                    "profile",
                    "display_name",
                    "role_slug",
                    "priority",
                    "state",
                    "assignment_state",
                ],
            ) || !id(&row["specialist_id"])
                || !id(&row["profile_id"])
                || !id(&row["role_slug"])
                || !revision(&row["binding_revision"])
                || !pin(&row["agent"])
                || !pin(&row["profile"])
                || !row["display_name"].as_str().is_some_and(|name| {
                    !name.trim().is_empty()
                        && name.len() <= 1024
                        && !name
                            .chars()
                            .any(|ch| ch.is_control() && !matches!(ch, '\n' | '\r' | '\t'))
                })
                || !row["priority"]
                    .as_u64()
                    .is_some_and(|n| (1..=100).contains(&n))
                || !state(&row["state"])
                || !(row["assignment_state"].is_null()
                    || matches!(
                        row["assignment_state"].as_str(),
                        Some(
                            "reserved"
                                | "running"
                                | "unknown"
                                | "completed"
                                | "failed"
                                | "cancelled"
                        )
                    ))
            {
                return false;
            }
            let Some(current) = row["specialist_id"].as_str() else {
                return false;
            };
            if current <= last {
                return false;
            }
            last = current;
        }
        return page["next_after"].is_null()
            || (rows.len() as u64 == limit && page["next_after"].as_str() == Some(last));
    }
    if !keys(result, &["kind", "receipt"]) || result["kind"] != "save" {
        return false;
    }
    let receipt = &result["receipt"];
    let expected_state = match action {
        "create" => Some("active"),
        "pause" => Some("paused"),
        "retire" => Some("archived"),
        "revise" => intent["draft"]["state"].as_str(),
        _ => return false,
    };
    keys(
        receipt,
        &[
            "operation_id",
            "project_id",
            "project_binding_digest",
            "specialist_id",
            "binding_revision",
            "agent",
            "profile_id",
            "profile",
            "state",
            "committed_at_ms",
        ],
    ) && receipt["operation_id"].as_str() == Some(operation_id)
        && receipt["project_id"].as_str() == Some(project_id)
        && digest(&receipt["project_binding_digest"])
        && receipt["project_binding_digest"] == intent["expected_binding_digest"]
        && id(&receipt["specialist_id"])
        && id(&receipt["profile_id"])
        && revision(&receipt["binding_revision"])
        && pin(&receipt["agent"])
        && pin(&receipt["profile"])
        && receipt["committed_at_ms"].as_u64().is_some()
        && state(&receipt["state"])
        && receipt["state"].as_str() == expected_state
        && if action == "create" {
            receipt["specialist_id"].as_str() == Some(format!("specialist-{operation_id}").as_str())
                && receipt["profile_id"].as_str()
                    == Some(format!("specialist-profile-{operation_id}").as_str())
                && receipt["binding_revision"].as_u64() == Some(1)
                && receipt["agent"]["revision"].as_u64() == Some(1)
                && receipt["profile"]["revision"].as_u64() == Some(1)
        } else {
            receipt["specialist_id"] == intent["specialist_id"]
                && intent["expected"]["binding_revision"]
                    .as_u64()
                    .and_then(|n| n.checked_add(1))
                    == receipt["binding_revision"].as_u64()
                && intent["expected"]["agent"]["revision"]
                    .as_u64()
                    .and_then(|n| n.checked_add(1))
                    == receipt["agent"]["revision"].as_u64()
                && (receipt["profile"] == intent["expected"]["profile"]
                    || intent["expected"]["profile"]["revision"]
                        .as_u64()
                        .and_then(|n| n.checked_add(1))
                        == receipt["profile"]["revision"].as_u64())
        }
}

fn specialist_rejection_valid(
    value: &Value,
    request_id: &str,
    project_id: &str,
    operation_id: &str,
) -> bool {
    let safe_reason = matches!(
        value["error_code"].as_str(),
        Some(
            "invalid_specialist_request"
                | "invalid_specialist_page"
                | "invalid_specialist_model_policy"
                | "invalid_project_settings"
                | "permission_denied"
                | "project_not_registered"
                | "project_binding_changed"
                | "specialist_backend_or_route_unavailable"
                | "specialist_model_or_effort_not_configured"
                | "specialist_reasoning_unavailable"
                | "specialist_route_not_configured"
                | "specialist_storage_unavailable"
                | "specialist_revision_conflict"
                | "specialist_operation_conflict"
                | "specialist_integrity_mismatch"
                | "specialist_assignment_conflict"
                | "specialist_assignment_busy_or_unknown"
                | "specialist_project_read_denied"
                | "specialist_not_found"
                | "project_unavailable"
                | "project_identity_unavailable"
                | "unauthorized"
        )
    );
    let exact_keys = value.as_object().is_some_and(|fields| {
        fields.len() == 5
            && [
                "request_id",
                "accepted",
                "error_code",
                "project_id",
                "operation_id",
            ]
            .iter()
            .all(|key| fields.contains_key(*key))
    });
    exact_keys
        && value["accepted"].as_bool() == Some(false)
        && value["request_id"].as_str() == Some(request_id)
        && value["project_id"].as_str() == Some(project_id)
        && value["operation_id"].as_str() == Some(operation_id)
        && safe_reason
}

fn valid_project_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 128 && !id.chars().any(char::is_control)
}
fn safe_project_id(value: &Value) -> bool {
    value.as_str().is_some_and(valid_project_id)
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
    let specialist_cap = capabilities
        .iter()
        .any(|entry| entry.as_str() == Some("project_specialists"));
    if !status_cap
        || !matches!(
            (capabilities.len(), proposal_cap, specialist_cap),
            (1, false, false) | (4, true, false) | (5, true, true)
        )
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
    let mut capabilities = vec!["project_status"];
    if proposal_cap {
        capabilities.extend(["submit_proposal", "get_proposal_status", "cancel_proposal"]);
    }
    if specialist_cap {
        capabilities.push("project_specialists");
    }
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

fn valid_shell_project(id: &str) -> bool {
    id.strip_prefix("shell-project-")
        .is_some_and(|digest| valid_hex(digest, 32))
}

fn followup_chat_seed(chat_id: &str) -> Option<&str> {
    chat_id
        .strip_prefix("local-assistant-chat-")
        .filter(|id| valid_uuid(id))
}

fn followup_task_matches(task_id: &str, chat_id: &str) -> bool {
    let Some(seed) = followup_chat_seed(chat_id) else {
        return false;
    };
    task_id
        .strip_prefix("local-assistant-task-followup-")
        .and_then(|id| id.strip_prefix(seed))
        .and_then(|id| id.strip_prefix('-'))
        .is_some_and(|turn| valid_uuid(turn) && turn != seed)
}

fn valid_followup_model(model: &str) -> bool {
    model == "qwen/qwen4-35b"
}

fn safe_followup_settings(value: &Value, expected_model: Option<&str>) -> Result<Value, String> {
    let invalid = "local_bridge_invalid_response";
    let model = value["model"]
        .as_str()
        .filter(|model| {
            expected_model.map_or_else(
                || valid_followup_model(model),
                |expected| expected == *model && valid_selected_model(expected),
            )
        })
        .ok_or(invalid)?;
    let expected = json!({
        "permission_mode":"read_only","isolation_mode":"shared_workspace",
        "provider":"openai_compatible","profile_id":"rout","model":model,
        "reasoning_selection":"core_default","route_policy":"verified_free_only"
    });
    if *value != expected {
        return Err(invalid.into());
    }
    Ok(expected)
}

#[derive(serde::Serialize)]
struct FollowupIntent<'a> {
    chat_id: &'a str,
    goal_sha256: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    expected_model: Option<&'a str>,
}

fn followup_digest(
    chat_id: &str,
    goal: Option<&str>,
    expected_model: Option<&str>,
) -> Result<String, String> {
    let invalid = "invalid_local_bridge_followup";
    if followup_chat_seed(chat_id).is_none()
        || goal.is_some_and(|goal| !valid_goal(goal))
        || expected_model.is_some_and(|model| !valid_selected_model(model))
    {
        return Err(invalid.into());
    }
    let bytes = match goal {
        Some(goal) => {
            let hash =
                hex::encode(ring::digest::digest(&ring::digest::SHA256, goal.as_bytes()).as_ref());
            serde_json::to_vec(&FollowupIntent {
                chat_id,
                goal_sha256: &hash,
                expected_model,
            })
            .map_err(|_| invalid.to_owned())?
        }
        None => {
            if let Some(model) = expected_model {
                #[derive(serde::Serialize)]
                struct StatusIntent<'a> {
                    chat_id: &'a str,
                    expected_model: &'a str,
                }
                serde_json::to_vec(&StatusIntent {
                    chat_id,
                    expected_model: model,
                })
                .map_err(|_| invalid.to_owned())?
            } else {
                chat_id.as_bytes().to_vec()
            }
        }
    };
    Ok(hex::encode(
        ring::digest::digest(&ring::digest::SHA256, &bytes).as_ref(),
    ))
}

fn safe_followup_receipt(
    value: &Value,
    project_id: &str,
    chat_id: &str,
    operation_id: &str,
    expected_model: Option<&str>,
) -> Result<Value, String> {
    let invalid = "local_bridge_invalid_response";
    let state = value["state"].as_str().ok_or(invalid)?;
    if value["schema_version"].as_u64() != Some(1)
        || value["project_id"].as_str() != Some(project_id)
        || value["chat_id"].as_str() != Some(chat_id)
        || value["operation_id"].as_str() != Some(operation_id)
        || !valid_shell_project(project_id)
        || followup_chat_seed(chat_id).is_none()
        || !valid_uuid(operation_id)
        || !matches!(
            state,
            "queued"
                | "paused"
                | "leased"
                | "dispatch_unknown"
                | "admitted"
                | "rejected"
                | "expired"
        )
    {
        return Err(invalid.into());
    }
    let mut result = json!({
        "schema_version":1,"project_id":project_id,"chat_id":chat_id,"operation_id":operation_id,
        "state":state,"effective_settings":safe_followup_settings(&value["effective_settings"], expected_model)?
    });
    if matches!(state, "admitted" | "dispatch_unknown") {
        let task = value["task_id"]
            .as_str()
            .filter(|task| followup_task_matches(task, chat_id))
            .ok_or(invalid)?;
        result["task_id"] = json!(task);
    } else if value.get("task_id").is_some() {
        return Err(invalid.into());
    }
    if state == "admitted" {
        let execution = value["execution_state"]
            .as_str()
            .filter(|execution| {
                matches!(
                    *execution,
                    "queued"
                        | "started"
                        | "completed"
                        | "partial"
                        | "failed"
                        | "stopped"
                        | "waiting_for_ci"
                        | "budget_exhausted"
                        | "unknown"
                )
            })
            .ok_or(invalid)?;
        result["execution_state"] = json!(execution);
    } else if value.get("execution_state").is_some() {
        return Err(invalid.into());
    }
    if let Some(error) = value.get("error_code") {
        let error = error
            .as_str()
            .filter(|error| {
                matches!(
                    *error,
                    "verified_free_route_unavailable"
                        | "followup_authority_changed"
                        | "queue_dispatch_unavailable"
                        | "core_restarted"
                        | "owner_policy_changed"
                        | "owner_lease_expired"
                        | "project_changed"
                )
            })
            .ok_or(invalid)?;
        if !matches!(
            state,
            "paused" | "dispatch_unknown" | "rejected" | "expired"
        ) {
            return Err(invalid.into());
        }
        result["error_code"] = json!(error);
    }
    Ok(result)
}

// Field order is part of the signed canonical JSON contract. Do not sign a
// serde_json::Value (map ordering can differ from this typed serialization).
#[derive(Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
enum SelectedPermissionMode {
    #[default]
    ReadOnly,
    Ask,
    Full,
}

fn is_read_only_mode(value: &SelectedPermissionMode) -> bool {
    *value == SelectedPermissionMode::ReadOnly
}

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct SelectedTaskSettings {
    route_id: String,
    revision: String,
    provider: String,
    profile_id: String,
    model: String,
    reasoning_selection: String,
    #[serde(default, skip_serializing_if = "is_read_only_mode")]
    permission_mode: SelectedPermissionMode,
}

// Only exact Rout pricing IDs are transportable. This checks syntax, not
// pricing; Core must bind the catalog row and verify zero price at admission.
fn valid_selected_model(model: &str) -> bool {
    fn part(value: &str) -> bool {
        !value.is_empty()
            && value
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
    }
    if model.len() > 256 {
        return false;
    }
    let base = match model.split_once('@') {
        Some((base, slug))
            if part(slug)
                && !matches!(
                    slug.to_ascii_lowercase().as_str(),
                    "cheapest" | "stable" | "fastest"
                ) =>
        {
            base
        }
        Some(_) => return false,
        None => model,
    };
    base.split_once('/')
        .is_some_and(|(maker, name)| part(maker) && part(name))
}

impl SelectedTaskSettings {
    fn parse(value: &Value) -> Result<Self, String> {
        let settings: Self = serde_json::from_value(value.clone())
            .map_err(|_| "invalid_local_bridge_task_settings".to_owned())?;
        if !valid_uuid(&settings.route_id)
            || !valid_uuid(&settings.revision)
            || settings.route_id == settings.revision
            || settings.provider != "openai_compatible"
            || settings.profile_id != "rout"
            || !valid_selected_model(&settings.model)
            || settings.reasoning_selection != "core_default"
        {
            return Err("invalid_local_bridge_task_settings".into());
        }
        Ok(settings)
    }

    fn digest(&self) -> Result<String, String> {
        let bytes = serde_json::to_vec(self)
            .map_err(|_| "invalid_local_bridge_task_settings".to_owned())?;
        Ok(sha256_hex(&bytes))
    }

    fn intent_digest(&self, goal: &str) -> Result<String, String> {
        #[derive(serde::Serialize)]
        struct Intent<'a> {
            goal_sha256: String,
            settings: &'a SelectedTaskSettings,
        }
        let bytes = serde_json::to_vec(&Intent {
            goal_sha256: sha256_hex(goal.as_bytes()),
            settings: self,
        })
        .map_err(|_| "invalid_local_bridge_task_settings".to_owned())?;
        Ok(sha256_hex(&bytes))
    }

    fn effective(&self) -> Value {
        json!({
            "permission_mode": match self.permission_mode {
                SelectedPermissionMode::ReadOnly => "read_only",
                SelectedPermissionMode::Ask => "ask",
                SelectedPermissionMode::Full => "full",
            },
            "isolation_mode":"shared_workspace",
            "provider":self.provider,"profile_id":self.profile_id,"model":self.model,
            "reasoning_selection":self.reasoning_selection,"route_policy":"verified_free_only",
            "route_id":self.route_id,"revision":self.revision
        })
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(ring::digest::digest(&ring::digest::SHA256, bytes).as_ref())
}

fn selected_receipt_settings(value: &Value) -> Result<(Value, String), String> {
    let invalid = "local_bridge_invalid_response";
    let effective = value.get("effective_settings").ok_or(invalid)?;
    let selection = SelectedTaskSettings::parse(&json!({
        "route_id":effective["route_id"],"revision":effective["revision"],
        "provider":effective["provider"],"profile_id":effective["profile_id"],
        "model":effective["model"],"reasoning_selection":effective["reasoning_selection"],
        "permission_mode":effective["permission_mode"]
    }))
    .map_err(|_| invalid.to_owned())?;
    let digest = selection.digest().map_err(|_| invalid.to_owned())?;
    if *effective != selection.effective() || value["settings_digest"] != digest {
        return Err(invalid.into());
    }
    Ok((selection.effective(), digest))
}

fn safe_control_task(value: &Value, project_id: &str, operation_id: &str) -> Result<Value, String> {
    let invalid = "local_bridge_invalid_response";
    let state = value["state"].as_str().ok_or(invalid)?;
    if value["schema_version"].as_u64() != Some(1)
        || value["project_id"].as_str() != Some(project_id)
        || value["operation_id"].as_str() != Some(operation_id)
        || !valid_shell_project(project_id)
        || !valid_uuid(operation_id)
        || !matches!(
            state,
            "pending" | "admitted" | "rejected" | "expired" | "dispatch_unknown"
        )
    {
        return Err(invalid.into());
    }
    let mut result = json!({
        "schema_version":1,"project_id":project_id,"operation_id":operation_id,"state":state,
    });
    if matches!(state, "admitted" | "dispatch_unknown") {
        let task_id = value["task_id"].as_str().ok_or(invalid)?;
        let chat_id = value["chat_id"].as_str().ok_or(invalid)?;
        // A selected seed has a distinct task namespace. Never accept a
        // legacy task as evidence of verified-free selected dispatch, or
        // interpret a selected task ID as a legacy default.
        let task_prefix = if value.get("settings_digest").is_some() {
            "local-assistant-task-selected-"
        } else {
            "local-assistant-task-"
        };
        let task_suffix = task_id.strip_prefix(task_prefix).ok_or(invalid)?;
        let chat_suffix = chat_id
            .strip_prefix("local-assistant-chat-")
            .ok_or(invalid)?;
        if task_suffix != chat_suffix || !valid_uuid(task_suffix) {
            return Err(invalid.into());
        }
        result["task_id"] = json!(task_id);
        result["chat_id"] = json!(chat_id);
    } else if value.get("task_id").is_some() || value.get("chat_id").is_some() {
        return Err(invalid.into());
    }
    if state == "admitted" {
        let execution_state = value["execution_state"].as_str().ok_or(invalid)?;
        if !matches!(
            execution_state,
            "queued"
                | "started"
                | "completed"
                | "partial"
                | "failed"
                | "stopped"
                | "waiting_for_ci"
                | "budget_exhausted"
                | "unknown"
        ) {
            return Err(invalid.into());
        }
        result["execution_state"] = json!(execution_state);
    } else if value.get("execution_state").is_some() {
        return Err(invalid.into());
    }
    if let Some(error) = value.get("error_code") {
        let error = error.as_str().ok_or(invalid)?;
        let valid = match state {
            "expired" => error == "owner_shell_unavailable",
            "rejected" => matches!(
                error,
                "project_or_grant_changed"
                    | "project_not_available"
                    | "chat_capacity"
                    | "reservation_failed"
                    | "task_runtime_unavailable"
                    | "task_queue_unavailable"
                    | "verified_free_route_unavailable"
                    | "verified_free_task_authority_stale"
            ),
            _ => false,
        };
        if !valid
            || (matches!(
                error,
                "verified_free_route_unavailable" | "verified_free_task_authority_stale"
            ) && value.get("settings_digest").is_none())
        {
            return Err(invalid.into());
        }
        result["error_code"] = json!(error);
    }
    if value.get("settings_digest").is_some() {
        let (settings, digest) = selected_receipt_settings(value)?;
        result["effective_settings"] = settings;
        result["settings_digest"] = json!(digest);
    } else if let Some(settings) = value.get("effective_settings") {
        result["effective_settings"] = safe_fixed_ordinary_settings(settings)?;
    }
    Ok(result)
}

fn safe_update_modules(value: &Value) -> Result<Value, String> {
    let invalid = "local_bridge_invalid_response";
    let rows = value
        .as_array()
        .filter(|rows| rows.len() <= 64)
        .ok_or(invalid)?;
    let mut seen = std::collections::BTreeSet::new();
    let mut modules = Vec::with_capacity(rows.len());
    for row in rows {
        let module = row["module"]
            .as_str()
            .filter(|module| {
                !module.is_empty()
                    && module.len() <= 48
                    && module
                        .bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            })
            .ok_or(invalid)?;
        let version = row["version"]
            .as_str()
            .filter(|version| {
                version.len() <= 32
                    && version.split('.').count() == 3
                    && version
                        .split('.')
                        .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
            })
            .ok_or(invalid)?;
        if !seen.insert(module) {
            return Err(invalid.into());
        }
        modules.push(json!({"module":module,"version":version}));
    }
    Ok(json!(modules))
}

fn valid_ui_view_target(view: &str, chat_id: Option<&str>) -> bool {
    match view {
        "scheduled" | "operations" | "listening" | "hive" | "settings" => chat_id.is_none(),
        "chat" | "chat_context" | "chat_summary" => chat_id
            .and_then(|id| id.strip_prefix("local-assistant-chat-"))
            .is_some_and(valid_uuid),
        _ => false,
    }
}

// This typed field order is part of the signed cross-client target digest.
// Option::None is deliberately serialized as null, not omitted.
#[derive(serde::Serialize)]
struct UiViewTarget<'a> {
    view: &'a str,
    chat_id: Option<&'a str>,
}

fn ui_view_target_digest(view: &str, chat_id: Option<&str>) -> Result<String, String> {
    if !valid_ui_view_target(view, chat_id) {
        return Err("invalid_local_bridge_ui_view".into());
    }
    let bytes = serde_json::to_vec(&UiViewTarget { view, chat_id })
        .map_err(|_| "invalid_local_bridge_ui_view".to_owned())?;
    Ok(hex::encode(
        ring::digest::digest(&ring::digest::SHA256, &bytes).as_ref(),
    ))
}

fn valid_chat_lifecycle_target(project_id: &str, chat_id: &str) -> bool {
    valid_shell_project(project_id)
        && (chat_id
            .strip_prefix("local-assistant-chat-")
            .is_some_and(valid_uuid)
            || valid_uuid(chat_id))
}

fn valid_chat_lifecycle_action(action: &str) -> bool {
    matches!(action, "inspect" | "archive" | "unarchive" | "delete")
}

#[derive(serde::Serialize)]
struct ChatLifecycleTarget<'a> {
    project_id: &'a str,
    chat_id: &'a str,
    action: &'a str,
}

fn chat_lifecycle_digest(
    project_id: &str,
    chat_id: &str,
    action: Option<&str>,
) -> Result<String, String> {
    if !valid_chat_lifecycle_target(project_id, chat_id)
        || action.is_some_and(|action| !valid_chat_lifecycle_action(action))
        || action == Some("delete") && chat_id.strip_prefix("local-assistant-chat-").is_none()
    {
        return Err("invalid_local_bridge_chat_lifecycle".into());
    }
    let bytes = match action {
        Some(action) => serde_json::to_vec(&ChatLifecycleTarget {
            project_id,
            chat_id,
            action,
        })
        .map_err(|_| "invalid_local_bridge_chat_lifecycle".to_owned())?,
        None => chat_id.as_bytes().to_vec(),
    };
    Ok(hex::encode(
        ring::digest::digest(&ring::digest::SHA256, &bytes).as_ref(),
    ))
}

fn safe_chat_lifecycle_receipt(
    value: &Value,
    id: &str,
    project_id: &str,
    chat_id: &str,
    expected_action: Option<&str>,
) -> Result<Value, String> {
    let invalid = "local_bridge_invalid_response";
    let action = value["action"].as_str().ok_or(invalid)?;
    let state = value["state"].as_str().ok_or(invalid)?;
    let time = |value: &Value| value.as_u64().filter(|time| *time <= 9_007_199_254_740_991);
    let created = time(&value["created_at_ms"]).ok_or(invalid)?;
    let updated = time(&value["updated_at_ms"])
        .filter(|updated| *updated >= created)
        .ok_or(invalid)?;
    let archived = match value.get("archived") {
        Some(Value::Bool(archived)) if state == "applied" && action != "delete" => Some(*archived),
        Some(Value::Null) if state != "applied" || action == "delete" => None,
        _ => return Err(invalid.into()),
    };
    let deleted = match value.get("deleted") {
        Some(Value::Bool(deleted)) if state == "applied" && *deleted == (action == "delete") => {
            Some(*deleted)
        }
        Some(Value::Null) if state != "applied" => None,
        _ => return Err(invalid.into()),
    };
    if value["schema_version"].as_u64() != Some(1)
        || value["operation_id"].as_str() != Some(id)
        || value["project_id"].as_str() != Some(project_id)
        || value["chat_id"].as_str() != Some(chat_id)
        || !valid_chat_lifecycle_target(project_id, chat_id)
        || !valid_chat_lifecycle_action(action)
        || action == "delete" && chat_id.strip_prefix("local-assistant-chat-").is_none()
        || expected_action.is_some_and(|expected| expected != action)
        || !matches!(
            state,
            "pending"
                | "leased"
                | "authorized"
                | "applied"
                | "blocked"
                | "stale"
                | "expired"
                | "unknown"
        )
        || (action == "archive" && archived == Some(false))
        || (action == "unarchive" && archived == Some(true))
    {
        return Err(invalid.into());
    }
    Ok(json!({
        "schema_version":1,"operation_id":id,"project_id":project_id,"chat_id":chat_id,
        "action":action,"state":state,"archived":archived,"deleted":deleted,
        "created_at_ms":created,"updated_at_ms":updated
    }))
}

fn safe_ui_view_receipt(
    value: &Value,
    id: &str,
    expected_target: Option<(&str, Option<&str>)>,
) -> Result<Value, String> {
    let invalid = "local_bridge_invalid_response";
    let view = value["view"].as_str().ok_or(invalid)?;
    let chat_id = match value.get("chat_id") {
        Some(Value::Null) => None,
        Some(Value::String(chat_id)) => Some(chat_id.as_str()),
        _ => return Err(invalid.into()),
    };
    let state = value["state"]
        .as_str()
        .filter(|state| {
            matches!(
                *state,
                "pending"
                    | "leased"
                    | "authorized"
                    | "applied"
                    | "blocked"
                    | "stale"
                    | "expired"
                    | "unknown"
            )
        })
        .ok_or(invalid)?;
    let generation = match value.get("view_generation") {
        Some(Value::Null) => None,
        Some(Value::String(generation)) if valid_uuid(generation) => Some(generation.as_str()),
        _ => return Err(invalid.into()),
    };
    let time = |value: &Value| value.as_u64().filter(|time| *time <= 9_007_199_254_740_991);
    let created = time(&value["created_at_ms"]).ok_or(invalid)?;
    let updated = time(&value["updated_at_ms"])
        .filter(|updated| *updated >= created)
        .ok_or(invalid)?;
    if value["schema_version"].as_u64() != Some(1)
        || value["operation_id"].as_str() != Some(id)
        || !valid_ui_view_target(view, chat_id)
        || expected_target.is_some_and(|expected| expected != (view, chat_id))
        || (state == "pending" && generation.is_some())
        || (matches!(state, "leased" | "authorized" | "applied") && generation.is_none())
    {
        return Err(invalid.into());
    }
    Ok(json!({
        "schema_version":1,
        "operation_id":id,
        "view":view,
        "chat_id":chat_id,
        "state":state,
        "created_at_ms":created,
        "updated_at_ms":updated,
        "view_generation":generation
    }))
}

#[derive(serde::Serialize)]
struct UiSnapshotTarget<'a> {
    navigation_operation_id: &'a str,
    view_generation: &'a str,
}
#[derive(serde::Serialize)]
struct UiWindowSnapshotTarget<'a> {
    region: &'a str,
}
fn ui_snapshot_window_target_digest() -> Result<String, String> {
    let bytes = serde_json::to_vec(&UiWindowSnapshotTarget {
        region: "app_window",
    })
    .map_err(|_| "invalid_local_bridge_ui_snapshot".to_owned())?;
    Ok(hex::encode(
        ring::digest::digest(&ring::digest::SHA256, &bytes).as_ref(),
    ))
}
fn ui_snapshot_target_digest(navigation: &str, generation: &str) -> Result<String, String> {
    if !valid_uuid(navigation) || !valid_uuid(generation) {
        return Err("invalid_local_bridge_ui_snapshot".into());
    }
    let bytes = serde_json::to_vec(&UiSnapshotTarget {
        navigation_operation_id: navigation,
        view_generation: generation,
    })
    .map_err(|_| "invalid_local_bridge_ui_snapshot".to_owned())?;
    Ok(hex::encode(
        ring::digest::digest(&ring::digest::SHA256, &bytes).as_ref(),
    ))
}
fn safe_ui_snapshot_receipt(
    value: &Value,
    id: &str,
    expected: Option<(&str, &str)>,
) -> Result<Value, String> {
    safe_ui_snapshot_receipt_for_region(value, id, expected, Some("appearance_theme_cards"))
}
fn window_png_dimensions(encoded: &str) -> Option<(u64, u64)> {
    // The first 32 Base64 characters encode PNG magic, IHDR framing and
    // both dimensions. The MCP projection performs full CRC/pixel validation.
    let prefix = encoded.as_bytes().get(..32)?;
    let mut bytes = [0u8; 24];
    let digit = |value: u8| -> Option<u8> {
        match value {
            b'A'..=b'Z' => Some(value - b'A'),
            b'a'..=b'z' => Some(value - b'a' + 26),
            b'0'..=b'9' => Some(value - b'0' + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    };
    let (input_chunks, _) = prefix.as_chunks::<4>();
    let (output_chunks, _) = bytes.as_chunks_mut::<3>();
    for (input, output) in input_chunks.iter().zip(output_chunks) {
        let a = digit(input[0])?;
        let b = digit(input[1])?;
        let c = digit(input[2])?;
        let d = digit(input[3])?;
        output[0] = (a << 2) | (b >> 4);
        output[1] = (b << 4) | (c >> 2);
        output[2] = (c << 6) | d;
    }
    if bytes.get(..16)? != b"\x89PNG\r\n\x1a\n\x00\x00\x00\x0dIHDR" {
        return None;
    }
    let width = u32::from_be_bytes(bytes.get(16..20)?.try_into().ok()?);
    let height = u32::from_be_bytes(bytes.get(20..24)?.try_into().ok()?);
    Some((u64::from(width), u64::from(height)))
}
fn safe_ui_snapshot_receipt_for_region(
    value: &Value,
    id: &str,
    expected: Option<(&str, &str)>,
    expected_region: Option<&str>,
) -> Result<Value, String> {
    let invalid = "local_bridge_invalid_response";
    let region = value["region"]
        .as_str()
        .filter(|v| matches!(*v, "appearance_theme_cards" | "app_window"))
        .ok_or(invalid)?;
    if expected_region.is_some_and(|want| want != region) {
        return Err(invalid.into());
    }
    let is_window = region == "app_window";
    let (navigation, generation): (Option<&str>, Option<&str>) = if is_window {
        if !value["navigation_operation_id"].is_null()
            || !value["view_generation"].is_null()
            || expected.is_some()
        {
            return Err(invalid.into());
        }
        (None, None)
    } else {
        let navigation = value["navigation_operation_id"]
            .as_str()
            .filter(|v| valid_uuid(v))
            .ok_or(invalid)?;
        let generation = value["view_generation"]
            .as_str()
            .filter(|v| valid_uuid(v))
            .ok_or(invalid)?;
        if expected.is_some_and(|pair| pair != (navigation, generation)) {
            return Err(invalid.into());
        }
        (Some(navigation), Some(generation))
    };
    let state = value["state"]
        .as_str()
        .filter(|v| {
            matches!(
                *v,
                "pending"
                    | "leased"
                    | "authorized"
                    | "captured"
                    | "blocked"
                    | "stale"
                    | "expired"
                    | "unknown"
                    | "consumed"
            )
        })
        .ok_or(invalid)?;
    let captured = state == "captured";
    let diagnostic_reason = value["diagnostic_reason"].as_str();
    if value.get("diagnostic_reason").is_some()
        && (!matches!(state, "blocked" | "stale")
            || !diagnostic_reason.is_some_and(|reason| {
                matches!(
                    reason,
                    "window_precondition_rejected"
                        | "renderer_attestation_rejected"
                        | "presentation_changed"
                        | "capture_failed"
                        | "image_too_large"
                )
            }))
    {
        return Err(invalid.into());
    }
    let fields = (if captured { 10 } else { 6 }) + if diagnostic_reason.is_some() { 1 } else { 0 };
    if value["schema_version"] != 1
        || value["operation_id"] != id
        || value.as_object().is_none_or(|obj| obj.len() != fields)
    {
        return Err(invalid.into());
    }
    let mut result = json!({
        "schema_version": 1,
        "operation_id": id,
        "navigation_operation_id": navigation,
        "view_generation": generation,
        "state": state,
        "region": region
    });
    if let Some(reason) = diagnostic_reason {
        result["diagnostic_reason"] = json!(reason);
    }
    if captured {
        let (max_width, max_height, max_bytes, max_b64) = if is_window {
            (
                1280u64,
                800u64,
                512usize * 1024,
                (512usize * 1024).div_ceil(3) * 4,
            )
        } else {
            (960u64, 720u64, 160usize * 1024, 218_456usize)
        };
        let width = value["width"]
            .as_u64()
            .filter(|n| (1..=max_width).contains(n))
            .ok_or(invalid)?;
        let height = value["height"]
            .as_u64()
            .filter(|n| (1..=max_height).contains(n))
            .ok_or(invalid)?;
        let image = value["image_base64"]
            .as_str()
            .filter(|v| {
                let pad = v.bytes().rev().take_while(|b| *b == b'=').count();
                v.starts_with("iVBORw0KGgo")
                    && v.len() >= 60
                    && v.len() <= max_b64
                    && v.len().is_multiple_of(4)
                    && pad <= 2
                    && v[..v.len() - pad]
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/'))
                    && v.len() / 4 * 3 - pad <= max_bytes
            })
            .ok_or(invalid)?;
        // Exact captured payload has four extra fields; image structure is
        // independently checked by the MCP adapter before returning image data.
        if value["mime_type"] != "image/png"
            || (is_window && window_png_dimensions(image) != Some((width, height)))
        {
            return Err(invalid.into());
        }
        result["mime_type"] = json!("image/png");
        result["width"] = json!(width);
        result["height"] = json!(height);
        result["image_base64"] = json!(image);
    }
    Ok(result)
}

fn safe_update_receipt(
    value: &Value,
    id: &str,
    expected_action: Option<&str>,
) -> Result<Value, String> {
    let invalid = "local_bridge_invalid_response";
    let action = value["action"]
        .as_str()
        .filter(|action| {
            matches!(*action, "status" | "check")
                && expected_action.is_none_or(|expected| expected == *action)
        })
        .ok_or(invalid)?;
    let state = value["state"]
        .as_str()
        .filter(|state| {
            matches!(
                *state,
                "queued" | "running" | "completed" | "failed" | "unknown"
            )
        })
        .ok_or(invalid)?;
    let time = |value: &Value| value.as_u64().filter(|time| *time <= 9_007_199_254_740_991);
    let created = time(&value["created_at_ms"]).ok_or(invalid)?;
    let updated = time(&value["updated_at_ms"])
        .filter(|updated| *updated >= created)
        .ok_or(invalid)?;
    if value["schema_version"].as_u64() != Some(1)
        || value["operation_id"].as_str() != Some(id)
        || value.get("result").is_none()
    {
        return Err(invalid.into());
    }
    let result = &value["result"];
    let result = if result.is_null() {
        if state == "completed" {
            return Err(invalid.into());
        }
        Value::Null
    } else {
        if !matches!(state, "completed" | "failed") {
            return Err(invalid.into());
        }
        let phase = result["phase"]
            .as_str()
            .filter(|phase| {
                matches!(
                    *phase,
                    "disabled"
                        | "idle"
                        | "checking"
                        | "up-to-date"
                        | "available"
                        | "preparing"
                        | "ready"
                        | "applying"
                        | "failed"
                )
            })
            .ok_or(invalid)?;
        let outcome = result["check_outcome"]
            .as_str()
            .filter(|outcome| match action {
                "status" => *outcome == "not_requested",
                _ => matches!(*outcome, "observed" | "busy" | "unavailable"),
            })
            .ok_or(invalid)?;
        if (state == "failed") != (phase == "failed" || outcome == "unavailable") {
            return Err(invalid.into());
        }
        let observed = time(&result["observed_at_ms"])
            .filter(|time| *time >= created && *time <= updated.saturating_add(5_000))
            .ok_or(invalid)?;
        let restart_required = result["restart_required"].as_bool().ok_or(invalid)?;
        json!({"phase":phase,"installed_modules":safe_update_modules(&result["installed_modules"])?,"available_modules":safe_update_modules(&result["available_modules"])?,"restart_required":restart_required,"observed_at_ms":observed,"check_outcome":outcome})
    };
    Ok(
        json!({"schema_version":1,"operation_id":id,"action":action,"state":state,"created_at_ms":created,"updated_at_ms":updated,"result":result}),
    )
}

fn safe_hive_autonomy_receipt(
    value: &Value,
    operation_id: &str,
    action: &str,
    requested_revision: u64,
) -> Result<Value, String> {
    let invalid = "local_bridge_invalid_response";
    if value["schema_version"].as_u64() != Some(1)
        || value["operation_id"].as_str() != Some(operation_id)
    {
        return Err(invalid.into());
    }
    if action == "status" {
        let mode = value["mode"]
            .as_str()
            .filter(|v| matches!(*v, "run" | "drain" | "stop"))
            .ok_or(invalid)?;
        let revision = value["settings_revision"].as_u64().ok_or(invalid)?;
        if requested_revision != 0 && revision != requested_revision {
            return Err(invalid.into());
        }
        let admitted = value["autonomous_admission_enabled"]
            .as_bool()
            .ok_or(invalid)?;
        let enabled = value["proactive_evolution_enabled"]
            .as_bool()
            .ok_or(invalid)?;
        let paused = value["autonomous_admission_paused"]
            .as_bool()
            .ok_or(invalid)?;
        let expected_mode = if !enabled {
            "stop"
        } else if paused {
            "drain"
        } else {
            "run"
        };
        if admitted != (enabled && !paused) || mode != expected_mode {
            return Err(invalid.into());
        }
        let drain = &value["drain_observation"];
        let drain_state = drain["state"]
            .as_str()
            .filter(|v| matches!(*v, "not_draining" | "draining" | "unknown"))
            .ok_or(invalid)?;
        let idle = drain["idle_confirmed"].as_bool().ok_or(invalid)?;
        let delivery = drain["delivery_status"]
            .as_str()
            .filter(|v| matches!(*v, "settled" | "pending" | "unknown"))
            .ok_or(invalid)?;
        if idle
            || (mode != "drain" && drain_state != "not_draining")
            || (drain_state == "draining" && delivery != "pending")
            || (drain_state == "unknown" && delivery != "unknown")
        {
            return Err(invalid.into());
        }
        let safe_count = |key: &str| {
            drain[key]
                .as_u64()
                .filter(|count| *count <= 1_000_000)
                .ok_or(invalid)
        };
        return Ok(json!({
            "schema_version":1,"operation_id":operation_id,"action":"status","mode":mode,
            "settings_revision":revision,"autonomous_admission_enabled":admitted,
            "proactive_evolution_enabled":enabled,"autonomous_admission_paused":paused,
            "drain_observation":{
                "state":drain_state,"idle_confirmed":idle,
                "active_root_tasks":safe_count("active_root_tasks")?,
                "active_child_workers":safe_count("active_child_workers")?,
                "attention_observations":safe_count("attention_observations")?,
                "delivery_status":delivery,
                "evidence":drain["evidence"].as_str().filter(|evidence| *evidence == "coordinator_activity_only").ok_or(invalid)?
            }
        }));
    }
    let result_action = value["action"].as_str().ok_or(invalid)?;
    let expected_revision = value["expected_settings_revision"]
        .as_u64()
        .filter(|revision| *revision <= 9_007_199_254_740_991)
        .ok_or(invalid)?;
    if expected_revision != requested_revision {
        return Err(invalid.into());
    }
    let receipt_revision = value["settings_revision"]
        .as_u64()
        .filter(|revision| *revision <= 9_007_199_254_740_991)
        .ok_or(invalid)?;
    let observed_at_ms = value["observed_at_ms"]
        .as_u64()
        .filter(|time| *time <= 9_007_199_254_740_991)
        .ok_or(invalid)?;
    if result_action != action
        || !matches!(action, "run" | "drain" | "stop")
        || value["state"].as_str() != Some("applied")
        || expected_revision.checked_add(1) != Some(receipt_revision)
        || value["replayed"].as_bool().is_none()
    {
        return Err(invalid.into());
    }
    let read_back = &value["read_back"];
    let mode = read_back["mode"]
        .as_str()
        .filter(|v| matches!(*v, "run" | "drain" | "stop"))
        .ok_or(invalid)?;
    let replayed = value["replayed"].as_bool().ok_or(invalid)?;
    let current_revision = read_back["settings_revision"].as_u64().ok_or(invalid)?;
    let admitted = read_back["autonomous_admission_enabled"]
        .as_bool()
        .ok_or(invalid)?;
    let enabled = read_back["proactive_evolution_enabled"]
        .as_bool()
        .ok_or(invalid)?;
    let paused = read_back["autonomous_admission_paused"]
        .as_bool()
        .ok_or(invalid)?;
    let current_mode = if !enabled {
        "stop"
    } else if paused {
        "drain"
    } else {
        "run"
    };
    if current_revision < receipt_revision
        || current_revision > 9_007_199_254_740_991
        || admitted != (enabled && !paused)
        || current_mode != mode
        || (!replayed && mode != action)
    {
        return Err(invalid.into());
    }
    Ok(json!({
        "schema_version":1,"operation_id":operation_id,"action":action,"state":"applied",
        "expected_settings_revision":expected_revision,
        "settings_revision":receipt_revision,"observed_at_ms":observed_at_ms,
        "replayed":replayed,"read_back":{
            "mode":current_mode,"settings_revision":current_revision,
            "autonomous_admission_enabled":admitted,
            "proactive_evolution_enabled":enabled,
            "autonomous_admission_paused":paused
        }
    }))
}

fn safe_fixed_ordinary_settings(value: &Value) -> Result<Value, String> {
    let expected = json!({
        "permission_mode": "read_only",
        "isolation_mode": "shared_workspace",
        "provider_selection": "core_default",
        "model_selection": "core_default",
        "reasoning_selection": "core_default"
    });
    if *value != expected {
        return Err("local_bridge_invalid_response".into());
    }
    Ok(expected)
}

fn safe_ordinary_create_receipt(value: &Value, operation_id: &str) -> Result<Value, String> {
    let invalid = "local_bridge_invalid_response";
    let allowed = [
        "schema_version",
        "operation_id",
        "state",
        "error_code",
        "created_at_ms",
        "updated_at_ms",
        "project_id",
        "project_version",
        "identity_digest",
    ];
    if value
        .as_object()
        .is_none_or(|fields| fields.keys().any(|key| !allowed.contains(&key.as_str())))
    {
        return Err(invalid.into());
    }
    if value["schema_version"].as_u64() != Some(1)
        || value["operation_id"] != operation_id
        || !matches!(
            value["state"].as_str(),
            Some("pending" | "leased" | "completed" | "rejected" | "expired" | "unknown")
        )
    {
        return Err(invalid.into());
    }
    let state = value["state"].as_str().ok_or(invalid)?;
    let mut out = json!({"schema_version":1,"operation_id":operation_id,"state":value["state"]});
    let created_at = value["created_at_ms"]
        .as_i64()
        .filter(|v| *v >= 0)
        .ok_or(invalid)?;
    let updated_at = value["updated_at_ms"]
        .as_i64()
        .filter(|v| *v >= created_at)
        .ok_or(invalid)?;
    out["created_at_ms"] = json!(created_at);
    out["updated_at_ms"] = json!(updated_at);
    let mut identity_fields = 0;
    if let Some(project) = value.get("project_id") {
        if !project.as_str().is_some_and(valid_shell_project) {
            return Err(invalid.into());
        }
        out["project_id"] = project.clone();
        identity_fields += 1;
    }
    if let Some(version) = value.get("project_version") {
        if version.as_u64().filter(|v| *v > 0).is_none() {
            return Err(invalid.into());
        }
        out["project_version"] = version.clone();
        identity_fields += 1;
    }
    if let Some(digest) = value.get("identity_digest") {
        if !digest.as_str().is_some_and(|v| valid_hex(v, 32)) {
            return Err(invalid.into());
        }
        out["identity_digest"] = digest.clone();
        identity_fields += 1;
    }
    if (state == "completed" && identity_fields != 3)
        || (state != "completed" && identity_fields != 0)
    {
        return Err(invalid.into());
    }
    let code_value = value.get("error_code").ok_or(invalid)?;
    let code = if code_value.is_null() {
        None
    } else {
        Some(
            code_value
                .as_str()
                .filter(|v| {
                    matches!(
                        *v,
                        "permission_denied"
                            | "project_not_available"
                            | "path_not_authorized"
                            | "operation_conflict"
                            | "idempotency_conflict"
                            | "storage_failed"
                            | "owner_shell_unavailable"
                            | "owner_outcome_unknown"
                            | "grant_not_active"
                            | "owner_cancelled"
                            | "owner_path_unavailable"
                            | "project_conflict"
                    )
                })
                .ok_or(invalid)?,
        )
    };
    let valid_state_error = match state {
        "completed" | "pending" | "leased" => code.is_none(),
        "rejected" => code.is_some_and(|code| {
            matches!(
                code,
                "grant_not_active"
                    | "owner_cancelled"
                    | "owner_path_unavailable"
                    | "project_conflict"
            )
        }),
        "expired" => code == Some("owner_shell_unavailable"),
        "unknown" => code == Some("owner_outcome_unknown"),
        _ => false,
    };
    if !valid_state_error {
        return Err(invalid.into());
    }
    out["error_code"] = code.map_or(Value::Null, |code| json!(code));
    Ok(out)
}

#[derive(serde::Serialize)]
struct OrdinaryProjectCreateRequest<'a> {
    schema_version: u32,
    operation_id: &'a str,
    project_path_intent: &'a str,
    project_name: &'a str,
}

#[derive(serde::Serialize)]
struct OrdinaryCreateStatusRequest<'a> {
    schema_version: u32,
    operation_id: &'a str,
}

#[derive(serde::Serialize)]
struct OrdinaryChatReadbackIntent<'a> {
    schema_version: u32,
    mode: &'a str,
    project_id: &'a str,
    chat_id: Option<&'a str>,
    task_id: Option<&'a str>,
}

#[derive(serde::Serialize)]
struct OrdinaryChatReadbackRequest<'a> {
    schema_version: u32,
    mode: &'a str,
    project_id: &'a str,
    chat_id: Option<&'a str>,
    task_id: Option<&'a str>,
    signature: &'a str,
}

#[derive(Clone, Debug, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct ReadbackChat {
    chat_id: String,
    created_at_ms: i64,
    updated_at_ms: i64,
}

#[derive(Clone, Debug, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct ReadbackInventory {
    schema_version: u32,
    project_id: String,
    chats: Vec<ReadbackChat>,
    truncated: bool,
}

#[derive(Clone, Debug, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct ReadbackCriterion {
    criterion_id: String,
    statement: String,
    status: String,
}

#[derive(Clone, Debug, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct ReadbackGoal {
    goal_id: String,
    objective: String,
    status: String,
    criteria: Vec<ReadbackCriterion>,
    progress_summary: String,
    completed_criteria: Vec<String>,
    remaining_criteria: Vec<String>,
    blockers: Vec<String>,
    next_action: Option<String>,
    updated_at_ms: i64,
    text_truncated: bool,
    criteria_truncated: bool,
    completed_criteria_truncated: bool,
    remaining_criteria_truncated: bool,
    blockers_truncated: bool,
}

#[derive(Clone, Copy, Debug, serde::Deserialize, serde::Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum ReadbackTaskState {
    Unbound,
    Unknown,
    Running,
    Completed,
    Partial,
    BudgetExhausted,
    Failed,
    Stopped,
}

#[derive(Clone, Debug, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct ReadbackSnapshot {
    schema_version: u32,
    project_id: String,
    chat: ReadbackChat,
    task_id: Option<String>,
    task_state: ReadbackTaskState,
    goals: Vec<ReadbackGoal>,
    goals_truncated: bool,
}

fn safe_readback_text(value: &str, max_chars: usize) -> bool {
    value.chars().count() <= max_chars
        && !value
            .chars()
            .any(|character| character.is_control() && !matches!(character, '\n' | '\r' | '\t'))
}

fn valid_readback_token(value: &str) -> bool {
    !value.is_empty() && value.len() <= 128 && !value.chars().any(char::is_control)
}

fn safe_readback_chat(chat: &ReadbackChat) -> bool {
    valid_uuid(&chat.chat_id) && chat.created_at_ms >= 0 && chat.updated_at_ms >= chat.created_at_ms
}

fn safe_ordinary_chat_inventory(value: &Value, project_id: &str) -> Result<Value, String> {
    let invalid = "local_bridge_invalid_response";
    let result: ReadbackInventory = serde_json::from_value(value.clone()).map_err(|_| invalid)?;
    if result.schema_version != 1
        || result.project_id != project_id
        || result.chats.len() > 64
        || result.chats.iter().any(|chat| !safe_readback_chat(chat))
        || result
            .chats
            .iter()
            .map(|chat| chat.chat_id.as_str())
            .collect::<std::collections::HashSet<_>>()
            .len()
            != result.chats.len()
    {
        return Err(invalid.into());
    }
    serde_json::to_value(result).map_err(|_| invalid.into())
}

fn safe_ordinary_chat_snapshot(
    value: &Value,
    project_id: &str,
    chat_id: &str,
    task_id: &str,
) -> Result<Value, String> {
    let invalid = "local_bridge_invalid_response";
    let result: ReadbackSnapshot = serde_json::from_value(value.clone()).map_err(|_| invalid)?;
    if result.schema_version != 1
        || result.project_id != project_id
        || result.chat.chat_id != chat_id
        || !safe_readback_chat(&result.chat)
        || result.task_id.as_deref() != Some(task_id)
        || result.goals.len() > 32
        || result.goals.iter().any(|goal| {
            !valid_readback_token(&goal.goal_id)
                || !safe_readback_text(&goal.objective, 128)
                || !safe_readback_text(&goal.progress_summary, 128)
                || !matches!(
                    goal.status.as_str(),
                    "active"
                        | "paused"
                        | "blocked"
                        | "budget_limited"
                        | "completed"
                        | "failed"
                        | "cancelled"
                )
                || goal.criteria.len() > 6
                || goal.criteria.iter().any(|criterion| {
                    !valid_readback_token(&criterion.criterion_id)
                        || !safe_readback_text(&criterion.statement, 128)
                        || !matches!(
                            criterion.status.as_str(),
                            "pending" | "verified" | "failed" | "blocked"
                        )
                })
                || goal.completed_criteria.len() > 6
                || goal.remaining_criteria.len() > 6
                || goal.blockers.len() > 6
                || goal
                    .blockers
                    .iter()
                    .any(|value| !safe_readback_text(value, 128))
                || goal
                    .next_action
                    .as_deref()
                    .is_some_and(|value| !safe_readback_text(value, 128))
                || goal.updated_at_ms < 0
        })
        || result
            .goals
            .iter()
            .map(|goal| goal.goal_id.as_str())
            .collect::<std::collections::HashSet<_>>()
            .len()
            != result.goals.len()
    {
        return Err(invalid.into());
    }
    serde_json::to_value(result).map_err(|_| invalid.into())
}

fn safe_ordinary_inventory(value: &Value) -> Result<Value, String> {
    let invalid = "local_bridge_invalid_response";
    let rows = value["projects"].as_array().ok_or(invalid)?;
    if value["schema_version"].as_u64() != Some(1)
        || rows.len() > 64
        || value["truncated"].as_bool().is_none()
    {
        return Err(invalid.into());
    }
    let mut ids = std::collections::HashSet::new();
    let mut projects = Vec::new();
    for row in rows {
        let project_id = row["project_id"]
            .as_str()
            .filter(|id| valid_shell_project(id))
            .ok_or(invalid)?;
        let label = row["label"]
            .as_str()
            .filter(|label| label.chars().count() <= 80 && !label.chars().any(char::is_control))
            .ok_or(invalid)?;
        let digest = row["identity_digest"]
            .as_str()
            .filter(|digest| valid_hex(digest, 32))
            .ok_or(invalid)?;
        if !ids.insert(project_id) {
            return Err(invalid.into());
        }
        let project_version = row
            .get("project_version")
            .map(|v| v.as_u64().filter(|v| *v > 0).ok_or(invalid))
            .transpose()?;
        let mut safe_row = json!({"project_id":project_id,"label":label,"identity_digest":digest});
        if let Some(version) = project_version {
            safe_row["project_version"] = json!(version);
        }
        projects.push(safe_row);
    }
    let mut result = json!({"schema_version":1,"projects":projects,"truncated":value["truncated"]});
    // New create capabilities are optional for backwards compatibility. Absence
    // means unsupported; never synthesize availability for an older Core.
    for field in [
        "ordinary_project_create_scope_allowed",
        "ordinary_project_create_status_scope_allowed",
    ] {
        if let Some(flag) = value.get(field) {
            result[field] = json!(flag.as_bool().ok_or(invalid)?);
        }
    }
    if value.get("ordinary_task_settings").is_some()
        || value.get("ordinary_task_scope_allowed").is_some()
    {
        result["ordinary_task_settings"] =
            safe_fixed_ordinary_settings(&value["ordinary_task_settings"])?;
        result["ordinary_task_scope_allowed"] = json!(value["ordinary_task_scope_allowed"]
            .as_bool()
            .ok_or(invalid)?);
    }
    let selected_scope = match value.get("ordinary_task_selected_scope_allowed") {
        Some(flag) => flag.as_bool().ok_or(invalid)?,
        None => false,
    };
    if selected_scope && result["ordinary_task_scope_allowed"] != true {
        return Err(invalid.into());
    }
    if value.get("ordinary_task_selected_scope_allowed").is_some() {
        result["ordinary_task_selected_scope_allowed"] = json!(selected_scope);
    }
    for (field, legacy) in [
        ("ordinary_route_catalog", true),
        ("ordinary_route_catalog_v2", false),
    ] {
        let Some(catalog) = value.get(field) else {
            continue;
        };
        if result["ordinary_task_scope_allowed"] != true {
            return Err(invalid.into());
        }
        let routes = catalog["routes"].as_array().ok_or(invalid)?;
        let state = catalog["state"].as_str().ok_or(invalid)?;
        let selection_available = catalog["selection_available"].as_bool().ok_or(invalid)?;
        let scope = catalog["scope"].as_str().ok_or(invalid)?;
        let expected_scope = if legacy {
            "configured_followup_compatible_default_only"
        } else {
            "configured_verified_free_candidates"
        };
        if scope != expected_scope
            || (selection_available && (!selected_scope || state != "configured"))
            || catalog["truncated"] != false
            || !((state == "unavailable" && routes.is_empty())
                || (state == "configured"
                    && !routes.is_empty()
                    && routes.len() <= if legacy { 1 } else { 32 }))
        {
            return Err(invalid.into());
        }
        let mut safe_routes = Vec::new();
        let mut unique = std::collections::HashSet::new();
        for route in routes {
            let route_id = route["route_id"]
                .as_str()
                .filter(|id| valid_uuid(id))
                .ok_or(invalid)?;
            let revision = route["revision"]
                .as_str()
                .filter(|id| valid_uuid(id) && *id != route_id)
                .ok_or(invalid)?;
            let model = route["model"]
                .as_str()
                .filter(|id| valid_selected_model(id))
                .ok_or(invalid)?;
            if !unique.insert(route_id)
                || route["provider"] != "openai_compatible"
                || route["profile_id"] != "rout"
                || (legacy && model != "qwen/qwen4-35b")
                || route["availability"] != "configured"
                || route["reasoning_effort_configurable"] != false
            {
                return Err(invalid.into());
            }
            safe_routes.push(json!({
                "route_id": route_id, "revision": revision,
                "provider": "openai_compatible", "profile_id": "rout",
                "model": model, "availability": "configured",
                "reasoning_effort_configurable": false
            }));
        }
        result[field] = json!({
            "scope": scope,
            "selection_available": selection_available,
            "state": state, "truncated": false, "routes": safe_routes
        });
    }
    for scope in [
        "chat_management_scope_allowed",
        "chat_deletion_scope_allowed",
        "ordinary_chat_readback_supported",
        "ordinary_chat_readback_scope_allowed",
        "ordinary_followup_scope_allowed",
        "ordinary_followup_status_scope_allowed",
    ] {
        result[scope] = json!(match value.get(scope) {
            Some(flag) => flag.as_bool().ok_or(invalid)?,
            None => false,
        });
    }
    for field in [
        "ordinary_selected_followup_scope_allowed",
        "ordinary_selected_followup_status_scope_allowed",
    ] {
        if let Some(flag) = value.get(field) {
            result[field] = json!(flag.as_bool().ok_or(invalid)?);
        }
    }
    if (result["ordinary_selected_followup_scope_allowed"] == true
        && result["ordinary_selected_followup_status_scope_allowed"] != true)
        || (result["ordinary_selected_followup_status_scope_allowed"] == true
            && (result["ordinary_task_scope_allowed"] != true
                || result["ordinary_task_selected_scope_allowed"] != true))
    {
        return Err(invalid.into());
    }
    if (result["chat_deletion_scope_allowed"] == true
        && result["chat_management_scope_allowed"] != true)
        || (result["ordinary_chat_readback_scope_allowed"] == true
            && result["ordinary_chat_readback_supported"] != true)
        || (result["ordinary_followup_scope_allowed"] == true
            && result["ordinary_followup_status_scope_allowed"] != true)
        || (result["ordinary_followup_status_scope_allowed"] == true
            && result["ordinary_task_scope_allowed"] != true)
    {
        return Err(invalid.into());
    }
    Ok(result)
}

#[derive(serde::Serialize)]
struct ScheduleEnabledRequest<'a> {
    schedule_id: &'a str,
    expected_revision: &'a str,
    enabled: bool,
}
fn valid_schedule_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b':' | b'.'))
}
fn safe_schedule_row(row: &Value) -> Result<Value, String> {
    let invalid = "local_bridge_invalid_response";
    let schedule_id = row["schedule_id"]
        .as_str()
        .filter(|id| valid_schedule_id(id))
        .ok_or(invalid)?;
    let definition_id = row["definition_id"]
        .as_str()
        .filter(|id| valid_schedule_id(id))
        .ok_or(invalid)?;
    let revision = row["expected_revision"]
        .as_str()
        .filter(|id| valid_hex(id, 32))
        .ok_or(invalid)?;
    let kind = row["kind"]
        .as_str()
        .filter(|kind| matches!(*kind, "daily" | "background"))
        .ok_or(invalid)?;
    if row["definition_revision"].as_u64().is_none()
        || row["enabled"].as_bool().is_none()
        || !row["hour"].as_u64().is_some_and(|hour| hour < 24)
        || !row["minute"].as_u64().is_some_and(|minute| minute < 60)
        || !row["timezone_minutes"]
            .as_i64()
            .is_some_and(|offset| (-1440..=1440).contains(&offset))
        || row["last_slot_present"].as_bool().is_none()
    {
        return Err(invalid.into());
    }
    Ok(
        json!({"schedule_id":schedule_id,"definition_id":definition_id,"definition_revision":row["definition_revision"],"expected_revision":revision,
        "enabled":row["enabled"],"kind":kind,"hour":row["hour"],"minute":row["minute"],"timezone_minutes":row["timezone_minutes"],"last_slot_present":row["last_slot_present"]}),
    )
}
fn safe_schedule_inventory(value: &Value, project_id: &str) -> Result<Value, String> {
    let invalid = "local_bridge_invalid_response";
    let rows = value["schedules"].as_array().ok_or(invalid)?;
    let runs = value["runs"].as_array().ok_or(invalid)?;
    if value["schema_version"].as_u64() != Some(1)
        || value["project_id"].as_str() != Some(project_id)
        || rows.len() > 128
        || runs.len() > 128
        || ["truncated", "runs_truncated", "scope_filtered"]
            .iter()
            .any(|field| value[*field].as_bool().is_none())
    {
        return Err(invalid.into());
    }
    let mut ids = std::collections::HashSet::new();
    let mut schedules = Vec::new();
    for row in rows {
        let id = row["schedule_id"]
            .as_str()
            .filter(|id| valid_schedule_id(id))
            .ok_or(invalid)?;
        if !ids.insert(id) {
            return Err(invalid.into());
        }
        schedules.push(safe_schedule_row(row)?);
    }
    let mut run_ids = std::collections::HashSet::new();
    let mut run_rows = Vec::new();
    for run in runs {
        let id = run["run_id"]
            .as_str()
            .filter(|id| valid_schedule_id(id))
            .ok_or(invalid)?;
        let definition = run["definition_id"]
            .as_str()
            .filter(|id| valid_schedule_id(id))
            .ok_or(invalid)?;
        let revision = run["definition_revision"].as_u64().ok_or(invalid)?;
        let state = run["state"]
            .as_str()
            .filter(|state| {
                matches!(
                    *state,
                    "admitted"
                        | "queued"
                        | "running"
                        | "waiting_approval"
                        | "paused"
                        | "completed"
                        | "failed"
                        | "cancelled"
                        | "retry_wait"
                        | "dead_letter"
                        | "unknown"
                )
            })
            .ok_or(invalid)?;
        if !run_ids.insert(id)
            || run["generation"].as_u64().is_none()
            || !schedules.iter().any(|schedule| {
                schedule["definition_id"].as_str() == Some(definition)
                    && schedule["definition_revision"].as_u64() == Some(revision)
            })
        {
            return Err(invalid.into());
        }
        run_rows.push(json!({"run_id":id,"definition_id":definition,"definition_revision":revision,"generation":run["generation"],"state":state}));
    }
    Ok(
        json!({"schema_version":1,"project_id":project_id,"schedules":schedules,"runs":run_rows,
        "truncated":value["truncated"],"runs_truncated":value["runs_truncated"],"scope_filtered":value["scope_filtered"]}),
    )
}

// Only an exact matched Core response with an explicit negative acceptance.
// Transport errors and arbitrary diagnostics never acquire this marker.
fn followup_rejection_marker(response: &Value) -> Option<String> {
    if response["accepted"].as_bool() != Some(false) || response.get("result").is_some() {
        return None;
    }
    let code = response["error_code"].as_str()?;
    if !matches!(
        code,
        "permission_denied"
            | "invalid_request"
            | "revision_conflict"
            | "proof_rejected"
            | "connection_not_available"
            | "grant_not_active"
            | "invalid_grant_record"
            | "status_rate_limited"
            | "status_capacity"
            | "status_unavailable"
            | "project_not_available"
            | "operation_conflict"
            | "followup_authority_changed"
            | "owner_worker_unavailable"
            | "verified_free_route_unavailable"
            | "verified_free_refresh_not_authorized"
            | "verified_free_catalog_refresh_unverified"
            | "verified_free_task_authority_stale"
            | "verified_free_route_pin_rejected"
            | "task_runtime_unavailable"
            | "task_receipt_limit"
            | "task_queue_unavailable"
            | "task_request_not_available"
            | "chat_lifecycle_fenced"
            | "idempotency_conflict"
            | "storage_failed"
            | "conversation_accept_failed"
    ) {
        return None;
    }
    Some(format!("core_followup_rejected_{code}"))
}

// This marker can only come from the request-id-matched Core reply path below.
// Keep it narrow so CLI/MCP can distinguish a terminal idempotency rejection
// from an I/O loss after a durable operation may have been reserved.
fn ordinary_project_create_rejection_marker(response: &Value) -> Option<String> {
    (response["accepted"].as_bool() == Some(false)
        && response.get("result").is_none()
        && response["error_code"].as_str() == Some("idempotency_conflict"))
    .then(|| "core_ordinary_project_create_rejected_idempotency_conflict".to_owned())
}

impl<S> CoreClient<S>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    async fn bridge_exchange(
        &mut self,
        envelope: generated::CommandEnvelope,
    ) -> Result<Value, String> {
        self.bridge_exchange_with_rejection_markers(envelope, false, false)
            .await
    }

    async fn bridge_exchange_with_rejection_markers(
        &mut self,
        envelope: generated::CommandEnvelope,
        mark_followup_rejection: bool,
        mark_ordinary_project_create_rejection: bool,
    ) -> Result<Value, String> {
        let request_id = envelope.request_id.clone();
        let reply_event_type = match envelope.command.as_ref() {
            Some(generated::command_envelope::Command::RemoteConversationChannels(command))
                if matches!(
                    command.operation.as_str(),
                    "local_bridge.owner_write_prepare"
                        | "local_bridge.owner_write_commit"
                        | "local_bridge.owner_write_inspect"
                        | "local_bridge.owner_write_revoke"
                        | "local_bridge.owner_write_invalidate"
                        | "local_bridge.owner_effect_poll"
                        | "local_bridge.owner_effect_ack"
                        | "local_bridge.owner_effect_inspect"
                ) =>
            {
                "local_assistant_owner_effect.result"
            }
            _ => "local_assistant_bridge.result",
        };
        let reply = async {
            self.write(envelope).await?;
            for _ in 0..512 {
                let event = self.read_event().await?;
                if event.event_type != reply_event_type || event.sequence_id != 0 {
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
                    let marker = if mark_followup_rejection {
                        followup_rejection_marker(&response)
                    } else if mark_ordinary_project_create_rejection {
                        ordinary_project_create_rejection_marker(&response)
                    } else {
                        None
                    };
                    if let Some(marker) = marker {
                        return Err(marker);
                    }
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
        self.local_bridge_status_for_project(id, private_key_pkcs8_hex, None)
            .await
    }

    /// Reads a registered project explicitly selected by a full-Hive grant.
    /// Omit the target only for the legacy fixed-project grant.
    pub async fn local_bridge_status_for_project(
        &mut self,
        id: &str,
        private_key_pkcs8_hex: &str,
        project_id: Option<&str>,
    ) -> Result<Value, String> {
        if !valid_connection(id) || project_id.is_some_and(|project| !valid_project_id(project)) {
            return Err("invalid_local_bridge_credential".into());
        }
        let keypair = credential(private_key_pkcs8_hex)?;
        let challenge = self.bridge_challenge(id).await?;
        let mut envelope =
            self.bridge_envelope("local_bridge.status", id, challenge.version, Vec::new());
        let message = if let Some(project) = project_id {
            session::local_assistant_project_challenge_message(
                id,
                &self.client_id,
                challenge.version,
                &envelope.request_id,
                &challenge.nonce,
                "local_bridge.status",
                project,
                "",
                "",
            )
        } else {
            session::local_assistant_status_challenge_message(
                id,
                &self.client_id,
                challenge.version,
                &envelope.request_id,
                &challenge.nonce,
            )
        };
        let signature = hex::encode(keypair.sign(&message).as_ref());
        let mut body = json!({"signature":signature});
        if let Some(project) = project_id {
            body["project_id"] = json!(project);
        }
        Self::set_bridge_payload(&mut envelope, body)?;
        let projected = safe_project_status(&self.bridge_exchange(envelope).await?)?;
        if project_id.is_some_and(|project| projected["project_id"].as_str() != Some(project)) {
            return Err("local_bridge_invalid_response".into());
        }
        Ok(projected)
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
        project_id: Option<&str>,
    ) -> Result<Value, String> {
        if !valid_connection(id)
            || !valid_uuid(proposal_id)
            || project_id.is_some_and(|project| !valid_project_id(project))
        {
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
        let message = if let Some(project) = project_id {
            session::local_assistant_project_challenge_message(
                id,
                &self.client_id,
                challenge.version,
                &envelope.request_id,
                &challenge.nonce,
                name,
                project,
                proposal_id,
                &goal_hash,
            )
        } else {
            session::local_assistant_proposal_challenge_message(
                id,
                &self.client_id,
                challenge.version,
                &envelope.request_id,
                &challenge.nonce,
                name,
                proposal_id,
                &goal_hash,
            )
        };
        let signature = hex::encode(keypair.sign(&message).as_ref());
        let mut body = match operation {
            ProposalOperation::Submit { goal } => {
                json!({"proposal_id":proposal_id,"goal":goal,"signature":signature})
            }
            _ => json!({"proposal_id":proposal_id,"signature":signature}),
        };
        if let Some(project) = project_id {
            body["project_id"] = json!(project);
        }
        Self::set_bridge_payload(&mut envelope, body)?;
        let projected = safe_proposal(&self.bridge_exchange(envelope).await?, proposal_id)?;
        if project_id.is_some_and(|project| projected["project_id"].as_str() != Some(project)) {
            return Err("local_bridge_invalid_response".into());
        }
        Ok(projected)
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
        self.local_bridge_submit_proposal_for_project(id, key, proposal_id, goal, None)
            .await
    }

    /// Submits review-only proposal text to the exact selected project.
    pub async fn local_bridge_submit_proposal_for_project(
        &mut self,
        id: &str,
        key: &str,
        proposal_id: &str,
        goal: &str,
        project_id: Option<&str>,
    ) -> Result<Value, String> {
        self.local_bridge_proposal(
            id,
            key,
            proposal_id,
            ProposalOperation::Submit { goal },
            project_id,
        )
        .await
    }

    /// Query the status of a specific previously submitted proposal without its text.
    pub async fn local_bridge_get_proposal_status(
        &mut self,
        id: &str,
        key: &str,
        proposal_id: &str,
    ) -> Result<Value, String> {
        self.local_bridge_get_proposal_status_for_project(id, key, proposal_id, None)
            .await
    }

    /// Reads an own proposal with an explicitly bound registered project identifier.
    pub async fn local_bridge_get_proposal_status_for_project(
        &mut self,
        id: &str,
        key: &str,
        proposal_id: &str,
        project_id: Option<&str>,
    ) -> Result<Value, String> {
        self.local_bridge_proposal(id, key, proposal_id, ProposalOperation::Status, project_id)
            .await
    }

    /// Request cancellation of a pending proposal belonging to this grant only.
    pub async fn local_bridge_cancel_proposal(
        &mut self,
        id: &str,
        key: &str,
        proposal_id: &str,
    ) -> Result<Value, String> {
        self.local_bridge_cancel_proposal_for_project(id, key, proposal_id, None)
            .await
    }

    /// Cancels an own proposal with an explicitly bound registered project identifier.
    pub async fn local_bridge_cancel_proposal_for_project(
        &mut self,
        id: &str,
        key: &str,
        proposal_id: &str,
        project_id: Option<&str>,
    ) -> Result<Value, String> {
        self.local_bridge_proposal(id, key, proposal_id, ProposalOperation::Cancel, project_id)
            .await
    }
    /// Applies a fixed pause/resume action to an explicitly selected registered
    /// Hive project only under the full-Hive grant. Reuse an operation ID only
    /// for the same project and action after an uncertain result.
    pub async fn local_bridge_hive_lifecycle(
        &mut self,
        id: &str,
        key: &str,
        project_id: &str,
        operation_id: &str,
        action: &str,
    ) -> Result<Value, String> {
        if !valid_connection(id)
            || !valid_project_id(project_id)
            || !valid_uuid(operation_id)
            || !matches!(action, "pause" | "resume")
        {
            return Err("invalid_local_bridge_lifecycle".into());
        }
        let keypair = credential(key)?;
        let challenge = self.bridge_challenge(id).await?;
        let operation = "local_bridge.hive_lifecycle";
        let mut envelope = self.bridge_envelope(operation, id, challenge.version, Vec::new());
        let hash =
            hex::encode(ring::digest::digest(&ring::digest::SHA256, action.as_bytes()).as_ref());
        let message = session::local_assistant_project_challenge_message(
            id,
            &self.client_id,
            challenge.version,
            &envelope.request_id,
            &challenge.nonce,
            operation,
            project_id,
            operation_id,
            &hash,
        );
        Self::set_bridge_payload(
            &mut envelope,
            json!({
                "project_id":project_id,"operation_id":operation_id,"action":action,
                "signature":hex::encode(keypair.sign(&message).as_ref())
            }),
        )?;
        let value = self.bridge_exchange(envelope).await?;
        if value["schema_version"].as_u64() != Some(1)
            || value["project_id"].as_str() != Some(project_id)
            || value["operation_id"].as_str() != Some(operation_id)
            || value["action"].as_str() != Some(action)
            || value["paused"].as_bool() != Some(action == "pause")
            || value["settings_revision"].as_u64().is_none()
            || value["observed_at_ms"].as_u64().is_none()
        {
            return Err("local_bridge_invalid_response".into());
        }
        Ok(json!({
            "schema_version":1,"operation_id":operation_id,"project_id":project_id,
            "action":action,"paused":value["paused"],"settings_revision":value["settings_revision"],
            "observed_at_ms":value["observed_at_ms"]
        }))
    }

    /// Performs one exact-project signed specialist API operation using the
    /// separately approved specialist grant category.
    pub async fn local_bridge_hive_project_specialists(
        &mut self,
        id: &str,
        key: &str,
        project_id: &str,
        operation_id: &str,
        action: &str,
        payload: &str,
    ) -> Result<Value, String> {
        if !valid_connection(id)
            || !valid_project_id(project_id)
            || !valid_uuid(operation_id)
            || !matches!(action, "list" | "create" | "revise" | "pause" | "retire")
            || payload.is_empty()
            || payload.len() > 32 * 1024
        {
            return Err("invalid_local_bridge_specialists".into());
        }
        let keypair = credential(key)?;
        let challenge = self.bridge_challenge(id).await?;
        let operation = "local_bridge.hive_project_specialists";
        let mut envelope = self.bridge_envelope(operation, id, challenge.version, Vec::new());
        let digest = hex::encode(
            ring::digest::digest(
                &ring::digest::SHA256,
                format!("{}\0{}", action, payload).as_bytes(),
            )
            .as_ref(),
        );
        let message = session::local_assistant_project_challenge_message(
            id,
            &self.client_id,
            challenge.version,
            &envelope.request_id,
            &challenge.nonce,
            operation,
            project_id,
            operation_id,
            &digest,
        );
        Self::set_bridge_payload(
            &mut envelope,
            json!({
                "project_id":project_id,"operation_id":operation_id,"action":action,
                "payload":payload,"signature":hex::encode(keypair.sign(&message).as_ref())
            }),
        )?;
        let expected_request_id = envelope.request_id.clone();
        let value = self.bridge_exchange(envelope).await?;
        let intent: Value = serde_json::from_str(payload)
            .map_err(|_| "invalid_local_bridge_specialists".to_owned())?;
        if value["accepted"].as_bool() == Some(false) {
            if !specialist_rejection_valid(&value, &expected_request_id, project_id, operation_id) {
                return Err("local_bridge_invalid_response".into());
            }
            return Ok(json!({
                "accepted":false,
                "error_code":value["error_code"],
                "request_id":expected_request_id,
                "project_id":project_id,
                "operation_id":operation_id,
            }));
        }
        if !specialist_response_valid(
            &value,
            &expected_request_id,
            project_id,
            operation_id,
            action,
            &intent,
        ) {
            return Err("local_bridge_invalid_response".into());
        }
        Ok(value)
    }

    /// Requests or reads the explicitly granted global Hive autonomy lifecycle.
    /// Every mutation is signed with both its action and expected settings revision.
    pub async fn local_bridge_hive_autonomy(
        &mut self,
        id: &str,
        key: &str,
        operation_id: &str,
        action: &str,
        expected_settings_revision: u64,
    ) -> Result<Value, String> {
        if !valid_connection(id)
            || !valid_uuid(operation_id)
            || !matches!(action, "status" | "run" | "drain" | "stop")
        {
            return Err("invalid_local_bridge_hive_autonomy".into());
        }
        let keypair = credential(key)?;
        let challenge = self.bridge_challenge(id).await?;
        let operation = "local_bridge.hive_autonomy";
        let digest_input = format!("{action}\0{expected_settings_revision}");
        let digest = hex::encode(
            ring::digest::digest(&ring::digest::SHA256, digest_input.as_bytes()).as_ref(),
        );
        let mut envelope = self.bridge_envelope(operation, id, challenge.version, Vec::new());
        let message = session::local_assistant_proposal_challenge_message(
            id,
            &self.client_id,
            challenge.version,
            &envelope.request_id,
            &challenge.nonce,
            operation,
            operation_id,
            &digest,
        );
        Self::set_bridge_payload(
            &mut envelope,
            json!({
                "operation_id":operation_id,"action":action,
                "expected_settings_revision":expected_settings_revision,
                "signature":hex::encode(keypair.sign(&message).as_ref())
            }),
        )?;
        safe_hive_autonomy_receipt(
            &self.bridge_exchange(envelope).await?,
            operation_id,
            action,
            expected_settings_revision,
        )
    }

    /// Queue one owner-granted read-only ordinary task request. A pending
    /// receipt does not prove execution: the local Shell must reserve it.
    /// The caller must reuse the exact operation ID and goal after uncertainty.
    pub async fn local_bridge_control_task_submit(
        &mut self,
        id: &str,
        key: &str,
        project_id: &str,
        operation_id: &str,
        goal: &str,
    ) -> Result<Value, String> {
        if !valid_connection(id)
            || !valid_shell_project(project_id)
            || !valid_uuid(operation_id)
            || !valid_goal(goal)
        {
            return Err("invalid_local_bridge_task".into());
        }
        self.local_bridge_control_task(id, key, project_id, operation_id, Some(goal), None)
            .await
    }

    /// Submit an ordinary read-only seed with one exact owner-authorized route
    /// selection; the signed settings digest prevents a legacy default substitution.
    pub async fn local_bridge_control_task_submit_selected(
        &mut self,
        id: &str,
        key: &str,
        project_id: &str,
        operation_id: &str,
        goal: &str,
        settings: &Value,
    ) -> Result<Value, String> {
        if !self.selected_seed_supported {
            return Err("local_bridge_selected_seed_unavailable".into());
        }
        if !valid_connection(id)
            || !valid_shell_project(project_id)
            || !valid_uuid(operation_id)
            || !valid_goal(goal)
        {
            return Err("invalid_local_bridge_task".into());
        }
        let selected = SelectedTaskSettings::parse(settings)?;
        if !is_read_only_mode(&selected.permission_mode)
            && !self.selected_permission_modes_supported
        {
            return Err("local_bridge_permission_mode_unavailable".into());
        }
        self.local_bridge_control_task(
            id,
            key,
            project_id,
            operation_id,
            Some(goal),
            Some(&selected),
        )
        .await
    }

    /// Read bounded status of the exact previously submitted ordinary task.
    pub async fn local_bridge_control_task_status(
        &mut self,
        id: &str,
        key: &str,
        project_id: &str,
        operation_id: &str,
    ) -> Result<Value, String> {
        if !valid_connection(id) || !valid_shell_project(project_id) || !valid_uuid(operation_id) {
            return Err("invalid_local_bridge_task".into());
        }
        self.local_bridge_control_task(id, key, project_id, operation_id, None, None)
            .await
    }

    async fn local_bridge_control_task(
        &mut self,
        id: &str,
        key: &str,
        project_id: &str,
        operation_id: &str,
        goal: Option<&str>,
        selected: Option<&SelectedTaskSettings>,
    ) -> Result<Value, String> {
        let keypair = credential(key)?;
        let challenge = self.bridge_challenge(id).await?;
        let operation = if selected.is_some() {
            "local_bridge.control_task_submit_selected"
        } else if goal.is_some() {
            "local_bridge.control_task_submit"
        } else {
            "local_bridge.control_task_status"
        };
        let mut envelope = self.bridge_envelope(operation, id, challenge.version, Vec::new());
        let hash = match (goal, selected) {
            (Some(goal), Some(settings)) => settings.intent_digest(goal)?,
            (Some(goal), None) => sha256_hex(goal.as_bytes()),
            (None, None) => String::new(),
            (None, Some(_)) => return Err("invalid_local_bridge_task".into()),
        };
        let message = session::local_assistant_project_challenge_message(
            id,
            &self.client_id,
            challenge.version,
            &envelope.request_id,
            &challenge.nonce,
            operation,
            project_id,
            operation_id,
            &hash,
        );
        let signature = hex::encode(keypair.sign(&message).as_ref());
        let mut payload = json!({
            "project_id":project_id,"operation_id":operation_id,"signature":signature
        });
        if let Some(goal) = goal {
            payload["goal"] = json!(goal);
        }
        if let Some(settings) = selected {
            payload["settings"] = serde_json::to_value(settings)
                .map_err(|_| "invalid_local_bridge_task_settings".to_owned())?;
        }
        Self::set_bridge_payload(&mut envelope, payload)?;
        let receipt = safe_control_task(
            &self.bridge_exchange(envelope).await?,
            project_id,
            operation_id,
        )?;
        if let Some(settings) = selected {
            if receipt["effective_settings"] != settings.effective()
                || receipt["settings_digest"] != settings.digest()?
            {
                return Err("local_bridge_invalid_response".into());
            }
        } else if receipt.get("settings_digest").is_some()
            && (goal.is_some() || !self.selected_seed_supported)
        {
            return Err("local_bridge_invalid_response".into());
        }
        Ok(receipt)
    }

    /// Enqueue one legacy signed follow-up on an exact own chat, or read its immutable receipt.
    /// This legacy method never selects a different model or a selected-origin chat.
    pub async fn local_bridge_control_task_followup(
        &mut self,
        id: &str,
        key: &str,
        project_id: &str,
        chat_id: &str,
        operation_id: &str,
        goal: Option<&str>,
    ) -> Result<Value, String> {
        self.local_bridge_control_task_followup_with_model(
            id,
            key,
            project_id,
            chat_id,
            operation_id,
            (goal, None),
        )
        .await
    }

    /// Enqueue or read an exact follow-up receipt. Some expected_model opts
    /// into the separately negotiated selected-origin contract; None retains v1.
    pub async fn local_bridge_control_task_followup_with_model(
        &mut self,
        id: &str,
        key: &str,
        project_id: &str,
        chat_id: &str,
        operation_id: &str,
        intent: (Option<&str>, Option<&str>),
    ) -> Result<Value, String> {
        let (goal, expected_model) = intent;
        if !self.signed_followup_supported
            || (expected_model.is_some()
                && (!self.selected_followup_supported || !self.selected_seed_supported))
        {
            return Err("local_bridge_followup_unavailable".into());
        }
        if !valid_connection(id) || !valid_shell_project(project_id) || !valid_uuid(operation_id) {
            return Err("invalid_local_bridge_followup".into());
        }
        let hash = followup_digest(chat_id, goal, expected_model)?;
        let keypair = credential(key)?;
        let challenge = self.bridge_challenge(id).await?;
        let operation = match (goal.is_some(), expected_model.is_some()) {
            (true, false) => "local_bridge.control_task_enqueue",
            (false, false) => "local_bridge.control_task_queue_status",
            (true, true) => "local_bridge.control_task_enqueue_selected",
            (false, true) => "local_bridge.control_task_queue_status_selected",
        };
        let mut envelope = self.bridge_envelope(operation, id, challenge.version, Vec::new());
        let message = session::local_assistant_project_challenge_message(
            id,
            &self.client_id,
            challenge.version,
            &envelope.request_id,
            &challenge.nonce,
            operation,
            project_id,
            operation_id,
            &hash,
        );
        let mut payload = json!({
            "project_id":project_id,"chat_id":chat_id,"operation_id":operation_id,
            "signature":hex::encode(keypair.sign(&message).as_ref())
        });
        if let Some(goal) = goal {
            payload["goal"] = json!(goal);
        }
        if let Some(model) = expected_model {
            payload["expected_model"] = json!(model);
        }
        Self::set_bridge_payload(&mut envelope, payload)?;
        safe_followup_receipt(
            &self
                .bridge_exchange_with_rejection_markers(envelope, true, false)
                .await?,
            project_id,
            chat_id,
            operation_id,
            expected_model,
        )
    }

    /// Lists bounded Core-registered ordinary project metadata without paths. Not live chat membership.
    /// Sends a versioned signed project path intent. The owner Shell must canonicalize and authorize it.
    pub async fn local_bridge_ordinary_project_create(
        &mut self,
        id: &str,
        key: &str,
        operation_id: &str,
        project_path_intent: &str,
        project_name: &str,
    ) -> Result<Value, String> {
        if !valid_connection(id)
            || !valid_uuid(operation_id)
            || project_path_intent.is_empty()
            || project_path_intent.len() > 1024
            || project_name.trim().is_empty()
            || project_name.chars().count() > 120
            || project_path_intent.chars().any(char::is_control)
            || project_name.chars().any(char::is_control)
        {
            return Err("invalid_local_bridge_ordinary_project_create".into());
        }
        let typed = OrdinaryProjectCreateRequest {
            schema_version: 1,
            operation_id,
            project_path_intent,
            project_name,
        };
        let canonical = serde_json::to_vec(&typed)
            .map_err(|_| "invalid_local_bridge_ordinary_project_create".to_owned())?;
        let digest = sha256_hex(&canonical);
        let request = serde_json::to_value(typed)
            .map_err(|_| "invalid_local_bridge_ordinary_project_create".to_owned())?;
        self.local_bridge_ordinary_create_call(
            id,
            key,
            "local_bridge.ordinary_project_create",
            operation_id,
            request,
            &digest,
        )
        .await
    }

    /// Reads an exact create receipt; this operation cannot repeat a mutation.
    pub async fn local_bridge_ordinary_create_status(
        &mut self,
        id: &str,
        key: &str,
        operation_id: &str,
    ) -> Result<Value, String> {
        if !valid_connection(id) || !valid_uuid(operation_id) {
            return Err("invalid_local_bridge_ordinary_create_status".into());
        }
        let typed = OrdinaryCreateStatusRequest {
            schema_version: 1,
            operation_id,
        };
        let request = serde_json::to_value(typed)
            .map_err(|_| "invalid_local_bridge_ordinary_create_status".to_owned())?;
        self.local_bridge_ordinary_create_call(
            id,
            key,
            "local_bridge.ordinary_project_create_status",
            operation_id,
            request,
            "",
        )
        .await
    }

    async fn local_bridge_ordinary_create_call(
        &mut self,
        id: &str,
        key: &str,
        operation: &str,
        operation_id: &str,
        request: Value,
        canonical_digest: &str,
    ) -> Result<Value, String> {
        let keypair = credential(key)?;
        let challenge = self.bridge_challenge(id).await?;
        let mut envelope = self.bridge_envelope(operation, id, challenge.version, Vec::new());
        let message = session::local_assistant_proposal_challenge_message(
            id,
            &self.client_id,
            challenge.version,
            &envelope.request_id,
            &challenge.nonce,
            operation,
            operation_id,
            canonical_digest,
        );
        let mut payload = request;
        payload["signature"] = json!(hex::encode(keypair.sign(&message).as_ref()));
        Self::set_bridge_payload(&mut envelope, payload)?;
        let result = if operation == "local_bridge.ordinary_project_create" {
            self.bridge_exchange_with_rejection_markers(envelope, false, true)
                .await?
        } else {
            self.bridge_exchange(envelope).await?
        };
        safe_ordinary_create_receipt(&result, operation_id)
    }

    /// Lists bounded Core-registered ordinary project metadata without paths. Not live chat membership.
    pub async fn local_bridge_project_inventory(
        &mut self,
        id: &str,
        key: &str,
    ) -> Result<Value, String> {
        if !valid_connection(id) {
            return Err("invalid_local_bridge_credential".into());
        }
        let keypair = credential(key)?;
        let challenge = self.bridge_challenge(id).await?;
        let operation = "local_bridge.project_inventory";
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
        let mut result = safe_ordinary_inventory(&self.bridge_exchange(envelope).await?)?;
        let readback_supported = self.ordinary_chat_readback_supported
            && result["ordinary_chat_readback_supported"] == true;
        let readback_scope_allowed =
            readback_supported && result["ordinary_chat_readback_scope_allowed"] == true;
        result["ordinary_chat_readback_supported"] = json!(readback_supported);
        result["ordinary_chat_readback_scope_allowed"] = json!(readback_scope_allowed);
        if !self.selected_followup_supported
            || !self.selected_seed_supported
            || !self.signed_followup_supported
        {
            for field in [
                "ordinary_selected_followup_scope_allowed",
                "ordinary_selected_followup_status_scope_allowed",
            ] {
                if result.get(field).is_some() {
                    result[field] = json!(false);
                }
            }
        }
        if !self.signed_followup_supported {
            result["ordinary_followup_scope_allowed"] = json!(false);
            result["ordinary_followup_status_scope_allowed"] = json!(false);
        }
        if !self.selected_seed_supported {
            if result.get("ordinary_task_selected_scope_allowed").is_some() {
                result["ordinary_task_selected_scope_allowed"] = json!(false);
            }
            for field in ["ordinary_route_catalog", "ordinary_route_catalog_v2"] {
                if let Some(catalog) = result.get_mut(field) {
                    catalog["selection_available"] = json!(false);
                }
            }
        }
        Ok(result)
    }

    /// Reads exact ordinary chat metadata or one exact chat/task/Goal snapshot.
    /// The call is unavailable unless Core advertises the compatible readback capability.
    pub async fn local_bridge_ordinary_chat_readback(
        &mut self,
        id: &str,
        key: &str,
        mode: &str,
        project_id: &str,
        chat_id: Option<&str>,
        task_id: Option<&str>,
    ) -> Result<Value, String> {
        if !valid_connection(id)
            || !valid_project_id(project_id)
            || !self.ordinary_chat_readback_supported
        {
            return Err("ordinary_chat_readback_unavailable".into());
        }
        match mode {
            "inventory" if chat_id.is_none() && task_id.is_none() => {}
            "snapshot" if chat_id.is_some_and(valid_uuid) && task_id.is_some_and(valid_uuid) => {}
            _ => return Err("invalid_local_bridge_readback".into()),
        }
        let intent = OrdinaryChatReadbackIntent {
            schema_version: 1,
            mode,
            project_id,
            chat_id,
            task_id,
        };
        let canonical = serde_json::to_string(&intent)
            .map_err(|_| "invalid_local_bridge_readback".to_owned())?;
        let digest = sha256_hex(canonical.as_bytes());
        let keypair = credential(key)?;
        let challenge = self.bridge_challenge(id).await?;
        let operation = "local_bridge.ordinary_chat_readback";
        let mut envelope = self.bridge_envelope(operation, id, challenge.version, Vec::new());
        let message = session::local_assistant_project_challenge_message(
            id,
            &self.client_id,
            challenge.version,
            &envelope.request_id,
            &challenge.nonce,
            operation,
            project_id,
            chat_id.unwrap_or(""),
            &digest,
        );
        let signature = hex::encode(keypair.sign(&message).as_ref());
        let request = OrdinaryChatReadbackRequest {
            schema_version: intent.schema_version,
            mode: intent.mode,
            project_id: intent.project_id,
            chat_id: intent.chat_id,
            task_id: intent.task_id,
            signature: &signature,
        };
        Self::set_bridge_payload(
            &mut envelope,
            serde_json::to_value(request)
                .map_err(|_| "invalid_local_bridge_readback".to_owned())?,
        )?;
        let result = self.bridge_exchange(envelope).await?;
        match mode {
            "inventory" => safe_ordinary_chat_inventory(&result, project_id),
            "snapshot" => safe_ordinary_chat_snapshot(
                &result,
                project_id,
                chat_id.ok_or("invalid_local_bridge_readback")?,
                task_id.ok_or("invalid_local_bridge_readback")?,
            ),
            _ => Err("invalid_local_bridge_readback".into()),
        }
    }

    /// Lists only schedules/runs bound to an explicitly selected registered Hive project.
    pub async fn local_bridge_schedule_inventory(
        &mut self,
        id: &str,
        key: &str,
        project_id: &str,
    ) -> Result<Value, String> {
        if !valid_connection(id) || !valid_project_id(project_id) {
            return Err("invalid_local_bridge_schedule".into());
        }
        let keypair = credential(key)?;
        let challenge = self.bridge_challenge(id).await?;
        let operation = "local_bridge.schedule_inventory";
        let mut envelope = self.bridge_envelope(operation, id, challenge.version, Vec::new());
        let message = session::local_assistant_project_challenge_message(
            id,
            &self.client_id,
            challenge.version,
            &envelope.request_id,
            &challenge.nonce,
            operation,
            project_id,
            "",
            "",
        );
        Self::set_bridge_payload(
            &mut envelope,
            json!({"project_id":project_id,"signature":hex::encode(keypair.sign(&message).as_ref())}),
        )?;
        safe_schedule_inventory(&self.bridge_exchange(envelope).await?, project_id)
    }

    /// Requests an owner-authorized updater status snapshot or a normal update check.
    /// The receipt may be queued; this does not request installation or restart.
    pub async fn local_bridge_update_request(
        &mut self,
        id: &str,
        key: &str,
        operation_id: &str,
        action: &str,
    ) -> Result<Value, String> {
        if !matches!(action, "status" | "check") {
            return Err("invalid_local_bridge_update".into());
        }
        self.local_bridge_update(id, key, operation_id, Some(action))
            .await
    }

    /// Reads the exact own updater receipt; this does not start or retry work.
    pub async fn local_bridge_update_receipt(
        &mut self,
        id: &str,
        key: &str,
        operation_id: &str,
    ) -> Result<Value, String> {
        self.local_bridge_update(id, key, operation_id, None).await
    }

    async fn local_bridge_update(
        &mut self,
        id: &str,
        key: &str,
        operation_id: &str,
        action: Option<&str>,
    ) -> Result<Value, String> {
        if !valid_connection(id) || !valid_uuid(operation_id) {
            return Err("invalid_local_bridge_update".into());
        }
        let keypair = credential(key)?;
        let challenge = self.bridge_challenge(id).await?;
        let (operation, digest) = match action {
            Some(action) => (
                "local_bridge.update_request",
                hex::encode(
                    ring::digest::digest(&ring::digest::SHA256, action.as_bytes()).as_ref(),
                ),
            ),
            None => ("local_bridge.update_receipt", String::new()),
        };
        let mut envelope = self.bridge_envelope(operation, id, challenge.version, Vec::new());
        let message = session::local_assistant_proposal_challenge_message(
            id,
            &self.client_id,
            challenge.version,
            &envelope.request_id,
            &challenge.nonce,
            operation,
            operation_id,
            &digest,
        );
        let signature = hex::encode(keypair.sign(&message).as_ref());
        let body = match action {
            Some(action) => {
                json!({"operation_id":operation_id,"action":action,"signature":signature})
            }
            None => json!({"operation_id":operation_id,"signature":signature}),
        };
        Self::set_bridge_payload(&mut envelope, body)?;
        safe_update_receipt(&self.bridge_exchange(envelope).await?, operation_id, action)
    }

    /// Requests or consumes an explicitly and separately authorized application image.
    pub async fn local_bridge_ui_window_snapshot(
        &mut self,
        id: &str,
        key: &str,
        operation_id: &str,
        receipt: bool,
    ) -> Result<Value, String> {
        if !valid_connection(id) || !valid_uuid(operation_id) {
            return Err("invalid_local_bridge_ui_snapshot".into());
        }
        let operation = if receipt {
            "local_bridge.ui_snapshot_receipt"
        } else {
            "local_bridge.ui_snapshot_request"
        };
        let digest = ui_snapshot_window_target_digest()?;
        let keypair = credential(key)?;
        let challenge = self.bridge_challenge(id).await?;
        let mut envelope = self.bridge_envelope(operation, id, challenge.version, Vec::new());
        let message = session::local_assistant_proposal_challenge_message(
            id,
            &self.client_id,
            challenge.version,
            &envelope.request_id,
            &challenge.nonce,
            operation,
            operation_id,
            &digest,
        );
        let signature = hex::encode(keypair.sign(&message).as_ref());
        let body =
            json!({"operation_id": operation_id, "region": "app_window", "signature": signature});
        Self::set_bridge_payload(&mut envelope, body)?;
        safe_ui_snapshot_receipt_for_region(
            &self.bridge_exchange(envelope).await?,
            operation_id,
            None,
            Some("app_window"),
        )
    }

    /// Requests only the fixed appearance theme-card region for an exact prior navigation.
    pub async fn local_bridge_ui_snapshot(
        &mut self,
        id: &str,
        key: &str,
        operation_id: &str,
        target: Option<(&str, &str)>,
    ) -> Result<Value, String> {
        if !valid_connection(id)
            || !valid_uuid(operation_id)
            || target.is_some_and(|(navigation, _)| navigation == operation_id)
        {
            return Err("invalid_local_bridge_ui_snapshot".into());
        }
        let (operation, digest) = match target {
            Some((navigation, generation)) => (
                "local_bridge.ui_snapshot_request",
                ui_snapshot_target_digest(navigation, generation)?,
            ),
            None => ("local_bridge.ui_snapshot_receipt", String::new()),
        };
        let keypair = credential(key)?;
        let challenge = self.bridge_challenge(id).await?;
        let mut envelope = self.bridge_envelope(operation, id, challenge.version, Vec::new());
        let message = session::local_assistant_proposal_challenge_message(
            id,
            &self.client_id,
            challenge.version,
            &envelope.request_id,
            &challenge.nonce,
            operation,
            operation_id,
            &digest,
        );
        let signature = hex::encode(keypair.sign(&message).as_ref());
        let body = match target {
            Some((navigation, generation)) => {
                json!({"operation_id":operation_id,"navigation_operation_id":navigation,"view_generation":generation,"signature":signature})
            }
            None => json!({"operation_id":operation_id,"signature":signature}),
        };
        Self::set_bridge_payload(&mut envelope, body)?;
        safe_ui_snapshot_receipt(&self.bridge_exchange(envelope).await?, operation_id, target)
    }

    /// Requests an owner-authorized typed UI view. This does not start work,
    /// change the selected project, modify permissions, or return chat content.
    pub async fn local_bridge_ui_view_request(
        &mut self,
        id: &str,
        key: &str,
        operation_id: &str,
        view: &str,
        chat_id: Option<&str>,
    ) -> Result<Value, String> {
        self.local_bridge_ui_view(id, key, operation_id, Some((view, chat_id)))
            .await
    }

    /// Reads the exact own UI view receipt; never starts or retries navigation.
    pub async fn local_bridge_ui_view_receipt(
        &mut self,
        id: &str,
        key: &str,
        operation_id: &str,
    ) -> Result<Value, String> {
        self.local_bridge_ui_view(id, key, operation_id, None).await
    }

    async fn local_bridge_ui_view(
        &mut self,
        id: &str,
        key: &str,
        operation_id: &str,
        target: Option<(&str, Option<&str>)>,
    ) -> Result<Value, String> {
        if !valid_connection(id) || !valid_uuid(operation_id) {
            return Err("invalid_local_bridge_ui_view".into());
        }
        let (operation, digest) = match target {
            Some((view, chat_id)) => (
                "local_bridge.ui_view_request",
                ui_view_target_digest(view, chat_id)?,
            ),
            None => ("local_bridge.ui_view_receipt", String::new()),
        };
        let keypair = credential(key)?;
        let challenge = self.bridge_challenge(id).await?;
        let mut envelope = self.bridge_envelope(operation, id, challenge.version, Vec::new());
        let message = session::local_assistant_proposal_challenge_message(
            id,
            &self.client_id,
            challenge.version,
            &envelope.request_id,
            &challenge.nonce,
            operation,
            operation_id,
            &digest,
        );
        let signature = hex::encode(keypair.sign(&message).as_ref());
        let body = match target {
            Some((view, Some(chat_id))) => {
                json!({"operation_id":operation_id,"view":view,"chat_id":chat_id,"signature":signature})
            }
            Some((view, None)) => {
                json!({"operation_id":operation_id,"view":view,"signature":signature})
            }
            None => json!({"operation_id":operation_id,"signature":signature}),
        };
        Self::set_bridge_payload(&mut envelope, body)?;
        safe_ui_view_receipt(&self.bridge_exchange(envelope).await?, operation_id, target)
    }

    /// Requests an exact lifecycle operation for one own disposable terminal chat, or reads its receipt.
    pub async fn local_bridge_chat_lifecycle(
        &mut self,
        id: &str,
        key: &str,
        operation_id: &str,
        project_id: &str,
        chat_id: &str,
        action: Option<&str>,
    ) -> Result<Value, String> {
        if !valid_connection(id) || !valid_uuid(operation_id) {
            return Err("invalid_local_bridge_chat_lifecycle".into());
        }
        let digest = chat_lifecycle_digest(project_id, chat_id, action)?;
        let operation = if action.is_some() {
            "local_bridge.chat_lifecycle_request"
        } else {
            "local_bridge.chat_lifecycle_receipt"
        };
        let keypair = credential(key)?;
        let challenge = self.bridge_challenge(id).await?;
        let mut envelope = self.bridge_envelope(operation, id, challenge.version, Vec::new());
        let message = session::local_assistant_project_challenge_message(
            id,
            &self.client_id,
            challenge.version,
            &envelope.request_id,
            &challenge.nonce,
            operation,
            project_id,
            operation_id,
            &digest,
        );
        let mut payload = json!({
            "project_id":project_id,"chat_id":chat_id,"operation_id":operation_id,
            "signature":hex::encode(keypair.sign(&message).as_ref())
        });
        if let Some(action) = action {
            payload["action"] = json!(action);
        }
        Self::set_bridge_payload(&mut envelope, payload)?;
        safe_chat_lifecycle_receipt(
            &self.bridge_exchange(envelope).await?,
            operation_id,
            project_id,
            chat_id,
            action,
        )
    }

    /// Enables/disables future firings only, using the exact observed revision.
    /// The stable operation ID is bound to the exact project, schedule and state.
    #[allow(clippy::too_many_arguments)]
    pub async fn local_bridge_schedule_set_enabled(
        &mut self,
        id: &str,
        key: &str,
        project_id: &str,
        operation_id: &str,
        schedule_id: &str,
        expected_revision: &str,
        enabled: bool,
    ) -> Result<Value, String> {
        if !valid_connection(id)
            || !valid_project_id(project_id)
            || !valid_uuid(operation_id)
            || !valid_schedule_id(schedule_id)
            || !valid_hex(expected_revision, 32)
        {
            return Err("invalid_local_bridge_schedule".into());
        }
        let request = ScheduleEnabledRequest {
            schedule_id,
            expected_revision,
            enabled,
        };
        let body =
            serde_json::to_vec(&request).map_err(|_| "local_bridge_protocol_error".to_owned())?;
        let digest = hex::encode(ring::digest::digest(&ring::digest::SHA256, &body).as_ref());
        let keypair = credential(key)?;
        let challenge = self.bridge_challenge(id).await?;
        let operation = "local_bridge.schedule_set_enabled";
        let mut envelope = self.bridge_envelope(operation, id, challenge.version, Vec::new());
        let message = session::local_assistant_project_challenge_message(
            id,
            &self.client_id,
            challenge.version,
            &envelope.request_id,
            &challenge.nonce,
            operation,
            project_id,
            operation_id,
            &digest,
        );
        Self::set_bridge_payload(
            &mut envelope,
            json!({"project_id":project_id,"operation_id":operation_id,"request":request,"signature":hex::encode(keypair.sign(&message).as_ref())}),
        )?;
        let value = self.bridge_exchange(envelope).await?;
        let schedule = safe_schedule_row(&value["schedule"])?;
        if value["schema_version"].as_u64() != Some(1)
            || value["project_id"].as_str() != Some(project_id)
            || value["operation_id"].as_str() != Some(operation_id)
            || schedule["schedule_id"].as_str() != Some(schedule_id)
            || schedule["enabled"].as_bool() != Some(enabled)
            || value["changed"].as_bool().is_none()
            || value["replayed"].as_bool().is_none()
            || value["affects_future_firings_only"].as_bool() != Some(true)
        {
            return Err("local_bridge_invalid_response".into());
        }
        Ok(
            json!({"schema_version":1,"project_id":project_id,"operation_id":operation_id,"schedule":schedule,"changed":value["changed"],"replayed":value["replayed"],"affects_future_firings_only":true}),
        )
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
            "project_specialists"
        ]);
        assert_eq!(
            safe_project_status(&value).unwrap()["capabilities"],
            value["capabilities"]
        );
        for malformed in [
            json!(["project_status", "project_specialists"]),
            json!([
                "project_status",
                "submit_proposal",
                "get_proposal_status",
                "project_specialists"
            ]),
            json!([
                "project_status",
                "submit_proposal",
                "get_proposal_status",
                "cancel_proposal",
                "project_specialists",
                "shell"
            ]),
            json!([
                "project_status",
                "submit_proposal",
                "get_proposal_status",
                "cancel_proposal",
                "project_status"
            ]),
        ] {
            value["capabilities"] = malformed;
            assert!(safe_project_status(&value).is_err());
        }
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
    #[test]
    fn followup_status_scope_is_independent_of_live_route_and_legacy_absence_is_false() {
        let mut inventory = json!({"schema_version":1,"projects":[],"truncated":false});
        let legacy = safe_ordinary_inventory(&inventory).unwrap();
        assert_eq!(legacy["ordinary_followup_scope_allowed"], false);
        assert_eq!(legacy["ordinary_followup_status_scope_allowed"], false);
        inventory["ordinary_task_settings"] = json!({
            "permission_mode":"read_only","isolation_mode":"shared_workspace",
            "provider_selection":"core_default","model_selection":"core_default","reasoning_selection":"core_default"
        });
        inventory["ordinary_task_scope_allowed"] = json!(true);
        inventory["ordinary_followup_scope_allowed"] = json!(false);
        inventory["ordinary_followup_status_scope_allowed"] = json!(true);
        let route_down = safe_ordinary_inventory(&inventory).unwrap();
        assert_eq!(route_down["ordinary_followup_scope_allowed"], false);
        assert_eq!(route_down["ordinary_followup_status_scope_allowed"], true);
        inventory["ordinary_followup_scope_allowed"] = json!(true);
        inventory["ordinary_followup_status_scope_allowed"] = json!(false);
        assert!(safe_ordinary_inventory(&inventory).is_err());
    }

    #[test]
    fn signed_followup_digest_and_receipt_bound_stable_chat_and_independent_turn() {
        let project = format!("shell-project-{}", "a".repeat(64));
        let chat = "local-assistant-chat-dddddddd-dddd-4ddd-8ddd-dddddddddddd";
        let operation = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";
        let hash =
            |bytes: &[u8]| hex::encode(ring::digest::digest(&ring::digest::SHA256, bytes).as_ref());
        let goal = "read only";
        let canonical = format!(
            r#"{{"chat_id":"{chat}","goal_sha256":"{}"}}"#,
            hash(goal.as_bytes())
        );
        assert_eq!(
            followup_digest(chat, Some(goal), None).unwrap(),
            hash(canonical.as_bytes())
        );
        assert_eq!(
            followup_digest(chat, None, None).unwrap(),
            hash(chat.as_bytes())
        );
        assert!(followup_digest("other-chat", Some(goal), None).is_err());
        let mut receipt = json!({
            "schema_version":1,"project_id":project,"chat_id":chat,"operation_id":operation,
            "state":"queued","effective_settings":{"permission_mode":"read_only","isolation_mode":"shared_workspace",
            "provider":"openai_compatible","profile_id":"rout","model":"qwen/qwen4-35b","reasoning_selection":"core_default",
            "route_policy":"verified_free_only"},"goal":"private","credential_binding":"private"
        });
        let result = safe_followup_receipt(&receipt, &project, chat, operation, None).unwrap();
        assert!(result.get("goal").is_none());
        assert!(result.get("credential_binding").is_none());
        receipt["task_id"] = json!(
            "local-assistant-task-followup-dddddddd-dddd-4ddd-8ddd-dddddddddddd-eeeeeeee-eeee-4eee-8eee-eeeeeeeeeeee"
        );
        assert!(safe_followup_receipt(&receipt, &project, chat, operation, None).is_err());
        receipt["state"] = json!("admitted");
        receipt["execution_state"] = json!("completed");
        assert!(safe_followup_receipt(&receipt, &project, chat, operation, None).is_ok());
        receipt["task_id"] = json!(
            "local-assistant-task-followup-ffffffff-ffff-4fff-8fff-ffffffffffff-eeeeeeee-eeee-4eee-8eee-eeeeeeeeeeee"
        );
        assert!(safe_followup_receipt(&receipt, &project, chat, operation, None).is_err());
        receipt["task_id"] = json!(
            "local-assistant-task-followup-dddddddd-dddd-4ddd-8ddd-dddddddddddd-eeeeeeee-eeee-4eee-8eee-eeeeeeeeeeee"
        );
        receipt["effective_settings"]["model"] = json!("qwen/qwen4-35b@cheapest");
        assert!(safe_followup_receipt(&receipt, &project, chat, operation, None).is_err());
        receipt["effective_settings"]["model"] = json!("qwen/qwen4-35b@reserve");
        assert!(safe_followup_receipt(&receipt, &project, chat, operation, None).is_err());
        receipt["effective_settings"]["model"] = json!("qwen/qwen4-35b");
        assert!(safe_followup_receipt(&receipt, &project, chat, operation, None).is_ok());
        receipt["effective_settings"]["api_key"] = json!("private");
        assert!(safe_followup_receipt(&receipt, &project, chat, operation, None).is_err());
    }

    #[test]
    fn selected_followup_signs_exact_model_and_rejects_legacy_or_forged_receipt() {
        let project = format!("shell-project-{}", "a".repeat(64));
        let chat = "local-assistant-chat-dddddddd-dddd-4ddd-8ddd-dddddddddddd";
        let operation = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";
        let model = "fixture/other-model";
        let goal = "continue read only";
        let hash =
            |bytes: &[u8]| hex::encode(ring::digest::digest(&ring::digest::SHA256, bytes).as_ref());
        let signed = format!(
            r#"{{"chat_id":"{chat}","goal_sha256":"{}","expected_model":"{model}"}}"#,
            hash(goal.as_bytes())
        );
        assert_eq!(
            followup_digest(chat, Some(goal), Some(model)).unwrap(),
            hash(signed.as_bytes())
        );
        let status = format!(r#"{{"chat_id":"{chat}","expected_model":"{model}"}}"#);
        assert_eq!(
            followup_digest(chat, None, Some(model)).unwrap(),
            hash(status.as_bytes())
        );
        assert_ne!(
            followup_digest(chat, None, Some(model)).unwrap(),
            followup_digest(chat, None, None).unwrap()
        );
        assert!(followup_digest(chat, Some(goal), Some("fixture/model@fastest")).is_err());
        let receipt = json!({"schema_version":1,"project_id":project,"chat_id":chat,"operation_id":operation,
            "state":"queued","effective_settings":{"permission_mode":"read_only","isolation_mode":"shared_workspace",
            "provider":"openai_compatible","profile_id":"rout","model":model,"reasoning_selection":"core_default","route_policy":"verified_free_only"}});
        assert!(safe_followup_receipt(&receipt, &project, chat, operation, Some(model)).is_ok());
        assert!(
            safe_followup_receipt(&receipt, &project, chat, operation, Some("qwen/qwen4-35b"))
                .is_err()
        );
        assert!(safe_followup_receipt(&receipt, &project, chat, operation, None).is_err());
    }

    #[test]
    fn followup_rejection_marker_only_accepts_explicit_safe_core_error() {
        for code in [
            "verified_free_refresh_not_authorized",
            "followup_authority_changed",
            "task_request_not_available",
            "storage_failed",
        ] {
            assert_eq!(
                followup_rejection_marker(&json!({"accepted":false,"error_code":code})),
                Some(format!("core_followup_rejected_{code}"))
            );
        }
        for response in [
            json!({"accepted":true,"error_code":"permission_denied"}),
            json!({"error_code":"permission_denied"}),
            json!({"accepted":false,"error_code":"permission_denied","result":{}}),
            json!({"accepted":false,"error_code":"provider_secret"}),
            json!({"accepted":false,"error_code":"proof_rejected\nprivate"}),
        ] {
            assert!(followup_rejection_marker(&response).is_none());
        }
    }

    #[test]
    fn ordinary_project_create_rejection_marker_requires_exact_negative_core_reply() {
        let marker = "core_ordinary_project_create_rejected_idempotency_conflict";
        assert_eq!(
            ordinary_project_create_rejection_marker(&json!({
                "accepted":false,"error_code":"idempotency_conflict"
            })),
            Some(marker.to_owned())
        );
        for response in [
            json!({"accepted":true,"error_code":"idempotency_conflict"}),
            json!({"accepted":false,"error_code":"idempotency_conflict","result":{}}),
            json!({"accepted":false,"error_code":"permission_denied"}),
            json!({"error_code":"idempotency_conflict"}),
            json!({"accepted":false,"error_code":"idempotency_conflict\nprivate"}),
        ] {
            assert_eq!(ordinary_project_create_rejection_marker(&response), None);
        }
    }
    #[test]
    fn ordinary_task_receipt_rejects_mismatched_identity_and_pending_execution() {
        let project = format!("shell-project-{}", "a".repeat(64));
        let operation = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";
        let mut pending = json!({
            "schema_version":1,"project_id":project,"operation_id":operation,
            "state":"pending","path":"private"
        });
        let result = safe_control_task(&pending, &project, operation).unwrap();
        assert_eq!(result["state"], "pending");
        assert!(result.get("path").is_none());
        pending["execution_state"] = json!("started");
        assert!(safe_control_task(&pending, &project, operation).is_err());
        let admitted = json!({
            "schema_version":1,"project_id":project,"operation_id":operation,
            "state":"admitted","execution_state":"queued",
            "chat_id":"local-assistant-chat-cccccccc-cccc-4ccc-8ccc-cccccccccccc",
            "task_id":"local-assistant-task-dddddddd-dddd-4ddd-8ddd-dddddddddddd"
        });
        assert!(safe_control_task(&admitted, &project, operation).is_err());
    }

    #[test]
    fn ordinary_inventory_omits_paths_and_rejects_duplicate_projects() {
        let project_id = format!("shell-project-{}", "a".repeat(64));
        let digest = "b".repeat(64);
        let row = json!({"project_id":project_id,"label":"Fixture","identity_digest":digest,"path":"private"});
        let mut inventory = json!({"schema_version":1,"projects":[row.clone()],"truncated":false});
        assert_eq!(
            safe_ordinary_inventory(&inventory).unwrap()["chat_deletion_scope_allowed"],
            false
        );
        assert!(safe_ordinary_inventory(&inventory).unwrap()["projects"][0]
            .get("path")
            .is_none());
        inventory["projects"] = json!([row.clone(), row]);
        assert!(safe_ordinary_inventory(&inventory).is_err());
        let mut readback = json!({"schema_version":1,"projects":[],"truncated":false,
            "ordinary_chat_readback_supported":true,"ordinary_chat_readback_scope_allowed":true});
        assert_eq!(
            safe_ordinary_inventory(&readback).unwrap()["ordinary_chat_readback_scope_allowed"],
            true
        );
        readback["ordinary_chat_readback_supported"] = json!(false);
        assert!(safe_ordinary_inventory(&readback).is_err());
    }

    #[test]
    fn ordinary_chat_readback_rejects_foreign_ids_and_raw_content() {
        let project_id = format!("shell-project-{}", "a".repeat(64));
        let chat_id = "aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee";
        let task_id = "bbbbbbbb-cccc-4ddd-8eee-ffffffffffff";
        let inventory = json!({"schema_version":1,"project_id":project_id,"chats":[{
            "chat_id":chat_id,"created_at_ms":1,"updated_at_ms":2
        }],"truncated":false});
        assert!(safe_ordinary_chat_inventory(&inventory, &project_id).is_ok());
        assert!(safe_ordinary_chat_inventory(&inventory, "shell-project-foreign").is_err());
        let snapshot = json!({"schema_version":1,"project_id":project_id,"chat":{
            "chat_id":chat_id,"created_at_ms":1,"updated_at_ms":2
        },"task_id":task_id,"task_state":"unknown","goals":[],"goals_truncated":false});
        assert!(safe_ordinary_chat_snapshot(&snapshot, &project_id, chat_id, task_id).is_ok());
        assert!(safe_ordinary_chat_snapshot(
            &snapshot,
            &project_id,
            "cccccccc-cccc-4ccc-8ccc-cccccccccccc",
            task_id
        )
        .is_err());
        assert!(safe_ordinary_chat_snapshot(
            &snapshot,
            &project_id,
            chat_id,
            "cccccccc-cccc-4ccc-8ccc-cccccccccccc"
        )
        .is_err());
        let mut raw = snapshot;
        raw["chat_text"] = json!("PRIVATE_CHAT_FIXTURE");
        assert!(safe_ordinary_chat_snapshot(&raw, &project_id, chat_id, task_id).is_err());
        let goal_snapshot = json!({"schema_version":1,"project_id":project_id,"chat":{
            "chat_id":chat_id,"created_at_ms":1,"updated_at_ms":2
        },"task_id":task_id,"task_state":"partial","goals":[{
            "goal_id":"goal-1","objective":"short","status":"active",
            "criteria":[{"criterion_id":"c1","statement":"condition","status":"pending"}],
            "progress_summary":"progress","completed_criteria":[],"remaining_criteria":["c1"],
            "blockers":[],"next_action":null,"updated_at_ms":2,"text_truncated":true,
            "criteria_truncated":true,"completed_criteria_truncated":false,
            "remaining_criteria_truncated":false,"blockers_truncated":false
        }],"goals_truncated":false});
        let bounded =
            safe_ordinary_chat_snapshot(&goal_snapshot, &project_id, chat_id, task_id).unwrap();
        assert_eq!(bounded["task_state"], "partial");
        assert_eq!(bounded["goals"][0]["criteria_truncated"], true);
    }

    #[test]
    fn route_observation_is_scoped_and_never_promoted_to_selection() {
        let mut inventory = json!({
            "schema_version":1,"projects":[],"truncated":false,
            "ordinary_task_settings":{
                "permission_mode":"read_only","isolation_mode":"shared_workspace",
                "provider_selection":"core_default","model_selection":"core_default",
                "reasoning_selection":"core_default"
            },
            "ordinary_task_scope_allowed":true,
            "ordinary_route_catalog":{
                "scope":"configured_followup_compatible_default_only",
                "selection_available":false,"state":"configured","truncated":false,
                "routes":[{
                    "route_id":"aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa",
                    "revision":"bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb",
                    "provider":"openai_compatible","profile_id":"rout",
                    "model":"qwen/qwen4-35b","availability":"configured",
                    "reasoning_effort_configurable":false,"credential":"private fixture"
                }]
            }
        });
        let safe = safe_ordinary_inventory(&inventory).unwrap();
        assert_eq!(safe["ordinary_route_catalog"]["selection_available"], false);
        assert!(!safe.to_string().contains("private fixture"));
        inventory["ordinary_task_scope_allowed"] = json!(false);
        assert!(safe_ordinary_inventory(&inventory).is_err());
        inventory["ordinary_task_scope_allowed"] = json!(true);
        inventory["ordinary_route_catalog"]["selection_available"] = json!(true);
        assert!(safe_ordinary_inventory(&inventory).is_err());
        inventory["ordinary_task_selected_scope_allowed"] = json!(true);
        assert_eq!(
            safe_ordinary_inventory(&inventory).unwrap()["ordinary_route_catalog"]
                ["selection_available"],
            true
        );
        inventory["ordinary_route_catalog"]["selection_available"] = json!(false);
        let first = inventory["ordinary_route_catalog"]["routes"][0].clone();
        let mut second = first.clone();
        second["route_id"] = json!("cccccccc-cccc-4ccc-8ccc-cccccccccccc");
        second["revision"] = json!("dddddddd-dddd-4ddd-8ddd-dddddddddddd");
        second["model"] = json!("fixture/other-model@explicit");
        inventory["ordinary_route_catalog"]["routes"] = json!([first.clone(), second.clone()]);
        assert!(safe_ordinary_inventory(&inventory).is_err()); // old scope rejects multiple routes
        let mut v2 = inventory["ordinary_route_catalog"].clone();
        v2["scope"] = json!("configured_verified_free_candidates");
        inventory["ordinary_route_catalog"]["routes"] = json!([first.clone()]);
        inventory["ordinary_route_catalog_v2"] = v2;
        let multi = safe_ordinary_inventory(&inventory).unwrap();
        assert_eq!(
            multi["ordinary_route_catalog"]["routes"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            multi["ordinary_route_catalog_v2"]["routes"][1]["model"],
            second["model"]
        );
        assert!(!multi.to_string().contains("private fixture"));
        inventory["ordinary_route_catalog_v2"]["routes"][1]["route_id"] = first["route_id"].clone();
        assert!(safe_ordinary_inventory(&inventory).is_err());
        inventory["ordinary_route_catalog_v2"]["routes"] = json!([first, second]);
        inventory["ordinary_route_catalog_v2"]["routes"][1]["model"] =
            json!("fixture/model@fastest");
        assert!(safe_ordinary_inventory(&inventory).is_err());
        inventory
            .as_object_mut()
            .unwrap()
            .remove("ordinary_route_catalog_v2");
        inventory["ordinary_route_catalog"]["routes"][0]["model"] = json!("secret-token");
        assert!(safe_ordinary_inventory(&inventory).is_err());
        inventory["ordinary_route_catalog"]["state"] = json!("unavailable");
        inventory["ordinary_route_catalog"]["routes"] = json!([]);
        assert!(safe_ordinary_inventory(&inventory).is_ok());
    }

    #[test]
    fn selected_seed_canonical_intent_and_effective_receipt_fail_closed() {
        let project_id = format!("shell-project-{}", "a".repeat(64));
        let operation = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";
        let mut settings = json!({
            "route_id":"aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa",
            "revision":"bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb",
            "provider":"openai_compatible","profile_id":"rout",
            "model":"qwen/qwen4-35b","reasoning_selection":"core_default"
        });
        let chosen = SelectedTaskSettings::parse(&settings).unwrap();
        let canonical = r#"{"route_id":"aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa","revision":"bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb","provider":"openai_compatible","profile_id":"rout","model":"qwen/qwen4-35b","reasoning_selection":"core_default"}"#;
        assert_eq!(chosen.digest().unwrap(), sha256_hex(canonical.as_bytes()));
        let intent = format!(
            r#"{{"goal_sha256":"{}","settings":{canonical}}}"#,
            sha256_hex("Проверь проект".as_bytes())
        );
        assert_eq!(
            chosen.intent_digest("Проверь проект").unwrap(),
            sha256_hex(intent.as_bytes())
        );
        let mut receipt = json!({
            "schema_version":1,"project_id":project_id,"operation_id":operation,
            "state":"pending","effective_settings":chosen.effective(),
            "settings_digest":chosen.digest().unwrap(),"credential":"private fixture"
        });
        let safe = safe_control_task(&receipt, &project_id, operation).unwrap();
        assert_eq!(safe["effective_settings"], chosen.effective());
        assert_eq!(safe["settings_digest"], chosen.digest().unwrap());
        assert!(safe.get("credential").is_none());
        receipt["state"] = json!("admitted");
        receipt["execution_state"] = json!("queued");
        receipt["chat_id"] = json!("local-assistant-chat-dddddddd-dddd-4ddd-8ddd-dddddddddddd");
        receipt["task_id"] =
            json!("local-assistant-task-selected-dddddddd-dddd-4ddd-8ddd-dddddddddddd");
        assert!(safe_control_task(&receipt, &project_id, operation).is_ok());
        receipt["task_id"] = json!("local-assistant-task-dddddddd-dddd-4ddd-8ddd-dddddddddddd");
        assert!(safe_control_task(&receipt, &project_id, operation).is_err());
        receipt["task_id"] =
            json!("local-assistant-task-selected-dddddddd-dddd-4ddd-8ddd-dddddddddddd");
        receipt["effective_settings"] = json!({
            "permission_mode":"read_only","isolation_mode":"shared_workspace",
            "provider_selection":"core_default","model_selection":"core_default",
            "reasoning_selection":"core_default"
        });
        receipt.as_object_mut().unwrap().remove("settings_digest");
        assert!(safe_control_task(&receipt, &project_id, operation).is_err());
        receipt["effective_settings"] = chosen.effective();
        receipt["settings_digest"] = json!(chosen.digest().unwrap());
        receipt["effective_settings"]["revision"] = json!("dddddddd-dddd-4ddd-8ddd-dddddddddddd");
        assert!(safe_control_task(&receipt, &project_id, operation).is_err());
        receipt["effective_settings"] = chosen.effective();
        receipt.as_object_mut().unwrap().remove("settings_digest");
        assert!(safe_control_task(&receipt, &project_id, operation).is_err());
        settings["model"] = json!("paid-model");
        assert!(SelectedTaskSettings::parse(&settings).is_err());
        settings["model"] = json!("fixture/other-model");
        assert_ne!(
            SelectedTaskSettings::parse(&settings)
                .unwrap()
                .digest()
                .unwrap(),
            chosen.digest().unwrap()
        );
        settings["model"] = json!("fixture/model@cheapest");
        assert!(SelectedTaskSettings::parse(&settings).is_err());
        settings["model"] = json!("qwen/qwen4-35b");
        settings["permission_mode"] = json!("full");
        let full = SelectedTaskSettings::parse(&settings).unwrap();
        assert_eq!(full.effective()["permission_mode"], "full");
        assert_ne!(full.digest().unwrap(), chosen.digest().unwrap());
        settings["permission_mode"] = json!("other");
        assert!(SelectedTaskSettings::parse(&settings).is_err());
    }

    #[test]
    fn ordinary_settings_are_preserved_and_unknown_modes_fail_closed() {
        let project_id = format!("shell-project-{}", "a".repeat(64));
        let operation = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";
        let settings = json!({
            "permission_mode": "read_only",
            "isolation_mode": "shared_workspace",
            "provider_selection": "core_default",
            "model_selection": "core_default",
            "reasoning_selection": "core_default"
        });
        let mut receipt = json!({
            "schema_version":1,"project_id":project_id,"operation_id":operation,
            "state":"pending","effective_settings":settings
        });
        assert_eq!(
            safe_control_task(&receipt, &project_id, operation).unwrap()["effective_settings"],
            settings
        );
        receipt["effective_settings"]["permission_mode"] = json!("full");
        assert!(safe_control_task(&receipt, &project_id, operation).is_err());
        let mut inventory = json!({
            "schema_version":1,"projects":[],"truncated":false,
            "ordinary_task_settings":settings,"ordinary_task_scope_allowed":true
        });
        let projected = safe_ordinary_inventory(&inventory).unwrap();
        assert_eq!(projected["chat_deletion_scope_allowed"], false);
        inventory["chat_management_scope_allowed"] = json!(true);
        inventory["chat_deletion_scope_allowed"] = json!(true);
        assert_eq!(
            safe_ordinary_inventory(&inventory).unwrap()["chat_deletion_scope_allowed"],
            true
        );
        inventory["chat_management_scope_allowed"] = json!(false);
        assert!(safe_ordinary_inventory(&inventory).is_err());
        inventory["chat_management_scope_allowed"] = json!(true);
        inventory["chat_deletion_scope_allowed"] = json!("true");
        assert!(safe_ordinary_inventory(&inventory).is_err());
        inventory
            .as_object_mut()
            .unwrap()
            .remove("chat_deletion_scope_allowed");
        assert_eq!(projected["ordinary_task_settings"], settings);
        assert_eq!(projected["ordinary_task_scope_allowed"], true);
        inventory["ordinary_task_settings"]["api_key"] = json!("never expose");
        assert!(safe_ordinary_inventory(&inventory).is_err());
        inventory["ordinary_task_settings"] = settings;
        inventory
            .as_object_mut()
            .unwrap()
            .remove("ordinary_task_scope_allowed");
        assert!(safe_ordinary_inventory(&inventory).is_err());
    }

    #[test]
    fn ordinary_create_status_scope_is_independent_and_create_requires_status_scope() {
        let inventory = json!({"schema_version":1,"projects":[],"truncated":false,
            "ordinary_project_create_scope_allowed":false,"ordinary_project_create_status_scope_allowed":true});
        let projected = safe_ordinary_inventory(&inventory).unwrap();
        assert_eq!(projected["ordinary_project_create_scope_allowed"], false);
        assert_eq!(
            projected["ordinary_project_create_status_scope_allowed"],
            true
        );
        let partial = json!({"schema_version":1,"projects":[],"truncated":false,
            "ordinary_project_create_scope_allowed":true,"ordinary_project_create_status_scope_allowed":false});
        let partial = safe_ordinary_inventory(&partial).unwrap();
        assert_eq!(partial["ordinary_project_create_scope_allowed"], true);
        assert_eq!(
            partial["ordinary_project_create_status_scope_allowed"],
            false
        );
    }

    #[test]
    fn ordinary_project_receipts_bind_operation_and_hide_path_fields() {
        let operation = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";
        let project = format!("shell-project-{}", "c".repeat(64));
        let raw = json!({"schema_version":1,"operation_id":operation,"state":"completed","error_code":null,
            "created_at_ms":10,"updated_at_ms":11,"project_id":project,"project_version":2,"identity_digest":"d".repeat(64),
            "project_path":"PRIVATE_PATH_FIXTURE"});
        assert!(safe_ordinary_create_receipt(&raw, operation).is_err());
        let mut safe_raw = raw.clone();
        safe_raw.as_object_mut().unwrap().remove("project_path");
        let projected = safe_ordinary_create_receipt(&safe_raw, operation).unwrap();
        assert!(!projected.to_string().contains("PRIVATE_PATH_FIXTURE"));
        assert_eq!(projected["error_code"], Value::Null);
        assert!(
            safe_ordinary_create_receipt(&safe_raw, "cccccccc-cccc-4ccc-8ccc-cccccccccccc")
                .is_err()
        );
    }

    #[test]
    fn ordinary_project_receipts_enforce_terminal_identity_and_owner_cancelled() {
        let operation = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";
        let cancelled = json!({"schema_version":1,"operation_id":operation,"state":"rejected",
            "error_code":"owner_cancelled","created_at_ms":10,"updated_at_ms":11});
        assert_eq!(
            safe_ordinary_create_receipt(&cancelled, operation).unwrap()["error_code"],
            "owner_cancelled"
        );
        let mut invalid = cancelled.clone();
        invalid["project_id"] = json!(format!("shell-project-{}", "c".repeat(64)));
        assert!(safe_ordinary_create_receipt(&invalid, operation).is_err());
        invalid = cancelled.clone();
        invalid["updated_at_ms"] = json!(9);
        assert!(safe_ordinary_create_receipt(&invalid, operation).is_err());
        invalid = cancelled;
        invalid["error_code"] = Value::Null;
        assert!(safe_ordinary_create_receipt(&invalid, operation).is_err());
        invalid["state"] = json!("core_registered");
        invalid["error_code"] = Value::Null;
        assert!(safe_ordinary_create_receipt(&invalid, operation).is_err());
    }

    #[test]
    fn updater_receipt_is_bounded_and_projects_only_safe_metadata() {
        let id = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";
        let result = json!({"phase":"available","installed_modules":[{"module":"core","version":"0.0.999","path":"private"}],"available_modules":[],"restart_required":false,"observed_at_ms":20,"check_outcome":"observed"});
        let mut receipt = json!({"schema_version":1,"operation_id":id,"action":"check","state":"completed","created_at_ms":10,"updated_at_ms":21,"result":result,"secret":"private"});
        let projected = safe_update_receipt(&receipt, id, Some("check")).unwrap();
        assert!(projected.get("secret").is_none());
        assert!(projected["result"]["installed_modules"][0]
            .get("path")
            .is_none());
        assert!(safe_update_receipt(&receipt, id, Some("status")).is_err());
        receipt["state"] = json!("queued");
        assert!(safe_update_receipt(&receipt, id, None).is_err());
        receipt["result"] = Value::Null;
        assert!(safe_update_receipt(&receipt, id, None).is_ok());
        receipt["state"] = json!("completed");
        assert!(safe_update_receipt(&receipt, id, None).is_err());
    }

    #[test]
    fn global_autonomy_receipts_require_readback_and_reject_untrusted_fields() {
        let id = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";
        let status = json!({
            "schema_version":1,"operation_id":id,"action":"status","mode":"drain",
            "settings_revision":7,"autonomous_admission_enabled":false,
            "proactive_evolution_enabled":true,"autonomous_admission_paused":true,
            "drain_observation":{"state":"draining","idle_confirmed":false,
                "active_root_tasks":1,"active_child_workers":2,"attention_observations":0,
                "delivery_status":"pending","evidence":"coordinator_activity_only"},"private_path":"redacted"
        });
        let projected = safe_hive_autonomy_receipt(&status, id, "status", 7).unwrap();
        assert!(safe_hive_autonomy_receipt(&status, id, "status", 6).is_err());
        assert!(safe_hive_autonomy_receipt(&status, id, "status", 0).is_ok());
        assert!(projected.get("private_path").is_none());
        assert_eq!(projected["drain_observation"]["idle_confirmed"], false);
        let mut applying = json!({
            "schema_version":1,"operation_id":id,"action":"drain","state":"applied",
            "expected_settings_revision":6,"settings_revision":7,"observed_at_ms":20,"replayed":false,
            "read_back":{"mode":"drain","settings_revision":7,"autonomous_admission_enabled":false,
                "proactive_evolution_enabled":true,"autonomous_admission_paused":true}
        });
        assert!(safe_hive_autonomy_receipt(&applying, id, "drain", 6).is_ok());
        applying["read_back"]["mode"] = json!("run");
        assert!(safe_hive_autonomy_receipt(&applying, id, "drain", 6).is_err());
        applying["read_back"]["mode"] = json!("drain");
        applying["settings_revision"] = json!(5);
        assert!(safe_hive_autonomy_receipt(&applying, id, "drain", 6).is_err());
        applying["settings_revision"] = json!(7);
        applying["replayed"] = json!(true);
        applying["action"] = json!("run");
        applying["read_back"]["mode"] = json!("stop");
        applying["read_back"]["settings_revision"] = json!(9);
        applying["read_back"]["autonomous_admission_enabled"] = json!(false);
        applying["read_back"]["proactive_evolution_enabled"] = json!(false);
        applying["read_back"]["autonomous_admission_paused"] = json!(false);
        assert!(safe_hive_autonomy_receipt(&applying, id, "run", 6).is_ok());
    }

    #[test]
    fn snapshot_binds_exact_navigation_and_rejects_non_image_payloads() {
        let id = "11111111-1111-4111-8111-111111111111";
        let navigation = "22222222-2222-4222-8222-222222222222";
        let generation = "33333333-3333-4333-8333-333333333333";
        let canonical = format!(
            r#"{{"navigation_operation_id":"{navigation}","view_generation":"{generation}"}}"#
        );
        assert_eq!(
            ui_snapshot_target_digest(navigation, generation).unwrap(),
            hex::encode(ring::digest::digest(&ring::digest::SHA256, canonical.as_bytes()).as_ref())
        );
        let mut receipt = json!({"schema_version":1,"operation_id":id,"navigation_operation_id":navigation,"view_generation":generation,"state":"pending","region":"appearance_theme_cards"});
        assert!(safe_ui_snapshot_receipt(&receipt, id, Some((navigation, generation))).is_ok());
        assert!(safe_ui_snapshot_receipt(&receipt, id, Some((generation, navigation))).is_err());
        receipt["image_base64"] = json!("PRIVATE");
        assert!(safe_ui_snapshot_receipt(&receipt, id, None).is_err());
        receipt["state"] = json!("captured");
        receipt["mime_type"] = json!("image/png");
        receipt["width"] = json!(2);
        receipt["height"] = json!(2);
        assert!(safe_ui_snapshot_receipt(&receipt, id, None).is_err());
        receipt["image_base64"] = json!(
            "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+jRZsAAAAASUVORK5CYII="
        );
        assert!(safe_ui_snapshot_receipt(&receipt, id, Some((navigation, generation))).is_ok());
        receipt["width"] = json!(961);
        assert!(safe_ui_snapshot_receipt(&receipt, id, None).is_err());

        assert_eq!(
            ui_snapshot_window_target_digest().unwrap(),
            hex::encode(
                ring::digest::digest(&ring::digest::SHA256, br#"{"region":"app_window"}"#).as_ref()
            )
        );
        let mut window_receipt = json!({
            "schema_version": 1,
            "operation_id": id,
            "navigation_operation_id": null,
            "view_generation": null,
            "state": "pending",
            "region": "app_window"
        });
        assert!(
            safe_ui_snapshot_receipt_for_region(&window_receipt, id, None, Some("app_window"))
                .is_ok()
        );
        window_receipt["state"] = json!("blocked");
        window_receipt["diagnostic_reason"] = json!("renderer_attestation_rejected");
        let projected =
            safe_ui_snapshot_receipt_for_region(&window_receipt, id, None, Some("app_window"))
                .unwrap();
        assert_eq!(
            projected["diagnostic_reason"],
            "renderer_attestation_rejected"
        );
        window_receipt["diagnostic_reason"] = json!("user_data_must_never_be_a_reason");
        assert!(
            safe_ui_snapshot_receipt_for_region(&window_receipt, id, None, Some("app_window"),)
                .is_err()
        );
        window_receipt
            .as_object_mut()
            .unwrap()
            .remove("diagnostic_reason");
        assert!(safe_ui_snapshot_receipt_for_region(
            &window_receipt,
            id,
            None,
            Some("appearance_theme_cards")
        )
        .is_err());
        window_receipt["state"] = json!("captured");
        window_receipt["mime_type"] = json!("image/png");
        assert!(safe_ui_snapshot_receipt(&window_receipt, id, None).is_err());
        window_receipt["width"] = json!(1);
        window_receipt["height"] = json!(1);
        window_receipt["image_base64"] = json!(
            "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+jRZsAAAAASUVORK5CYII="
        );
        assert!(
            safe_ui_snapshot_receipt_for_region(&window_receipt, id, None, Some("app_window"))
                .is_ok()
        );
        assert!(safe_ui_snapshot_receipt(&window_receipt, id, None).is_err());
        window_receipt["width"] = json!(1280);
        assert!(
            safe_ui_snapshot_receipt_for_region(&window_receipt, id, None, Some("app_window"))
                .is_err()
        );
        window_receipt["width"] = json!(1281);
        assert!(
            safe_ui_snapshot_receipt_for_region(&window_receipt, id, None, Some("app_window"))
                .is_err()
        );
    }

    #[test]
    fn chat_lifecycle_digest_and_projection_are_exact() {
        let project = format!("shell-project-{}", "a".repeat(64));
        let id = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";
        let chat = "local-assistant-chat-dddddddd-dddd-4ddd-8ddd-dddddddddddd";
        let canonical = format!(
            r#"{{"project_id":"{}","chat_id":"{}","action":"archive"}}"#,
            project, chat
        );
        let hash =
            |bytes: &[u8]| hex::encode(ring::digest::digest(&ring::digest::SHA256, bytes).as_ref());
        assert_eq!(
            chat_lifecycle_digest(&project, chat, Some("archive")).unwrap(),
            hash(canonical.as_bytes())
        );
        assert_eq!(
            chat_lifecycle_digest(&project, chat, None).unwrap(),
            hash(chat.as_bytes())
        );
        let delete_canonical = format!(
            r#"{{"project_id":"{}","chat_id":"{}","action":"delete"}}"#,
            project, chat
        );
        assert_eq!(
            chat_lifecycle_digest(&project, chat, Some("delete")).unwrap(),
            hash(delete_canonical.as_bytes())
        );
        assert!(chat_lifecycle_digest(&project, chat, Some("purge")).is_err());
        let ordinary_chat = "eeeeeeee-eeee-4eee-8eee-eeeeeeeeeeee";
        assert!(chat_lifecycle_digest(&project, ordinary_chat, Some("archive")).is_ok());
        assert!(chat_lifecycle_digest(&project, ordinary_chat, Some("inspect")).is_ok());
        assert!(chat_lifecycle_digest(&project, ordinary_chat, Some("delete")).is_err());
        assert!(chat_lifecycle_digest(&project, ordinary_chat, None).is_ok());
        let mut receipt = json!({
            "schema_version":1,"operation_id":id,"project_id":project,"chat_id":chat,
            "action":"archive","state":"pending","archived":null,"deleted":null,"created_at_ms":10,
            "updated_at_ms":10,"path":"private","secret":"private"
        });
        let result =
            safe_chat_lifecycle_receipt(&receipt, id, &project, chat, Some("archive")).unwrap();
        assert!(result.get("path").is_none());
        assert!(result.get("secret").is_none());
        assert!(
            safe_chat_lifecycle_receipt(&receipt, id, &project, chat, Some("inspect")).is_err()
        );
        receipt["state"] = json!("applied");
        receipt["deleted"] = json!(false);
        assert!(safe_chat_lifecycle_receipt(&receipt, id, &project, chat, None).is_err());
        receipt["archived"] = json!(false);
        assert!(safe_chat_lifecycle_receipt(&receipt, id, &project, chat, None).is_err());
        receipt["archived"] = json!(true);
        assert!(safe_chat_lifecycle_receipt(&receipt, id, &project, chat, None).is_ok());
        receipt["action"] = json!("delete");
        assert!(safe_chat_lifecycle_receipt(&receipt, id, &project, chat, None).is_err());
        receipt["archived"] = Value::Null;
        receipt["deleted"] = json!(true);
        assert!(safe_chat_lifecycle_receipt(&receipt, id, &project, chat, Some("delete")).is_ok());
        receipt["state"] = json!("unknown");
        assert!(safe_chat_lifecycle_receipt(&receipt, id, &project, chat, None).is_err());
        receipt["deleted"] = Value::Null;
        assert!(safe_chat_lifecycle_receipt(&receipt, id, &project, chat, None).is_ok());
    }

    #[test]
    fn ui_view_target_digest_matches_canonical_cross_client_json() {
        let chat = "local-assistant-chat-cccccccc-cccc-4ccc-8ccc-cccccccccccc";
        let global_bytes = br#"{"view":"operations","chat_id":null}"#;
        let chat_bytes = format!(r#"{{"view":"chat_context","chat_id":"{chat}"}}"#);
        for (view, chat_id, canonical) in [
            ("operations", None, global_bytes.as_slice()),
            ("chat_context", Some(chat), chat_bytes.as_bytes()),
        ] {
            let expected =
                hex::encode(ring::digest::digest(&ring::digest::SHA256, canonical).as_ref());
            assert_eq!(ui_view_target_digest(view, chat_id).unwrap(), expected);
        }
        assert!(ui_view_target_digest("settings", Some(chat)).is_err());
        assert!(ui_view_target_digest("chat", None).is_err());
        assert!(ui_view_target_digest("click", None).is_err());
    }

    #[test]
    fn ui_view_receipt_is_exact_and_does_not_expose_paths_or_chat_content() {
        let id = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";
        let chat = "local-assistant-chat-cccccccc-cccc-4ccc-8ccc-cccccccccccc";
        let generation = "dddddddd-dddd-4ddd-8ddd-dddddddddddd";
        let mut receipt = json!({"schema_version":1,"operation_id":id,"view":"chat_context","chat_id":chat,
            "state":"applied","created_at_ms":10,"updated_at_ms":12,"view_generation":generation,
            "path":"private","chat_text":"private","lease":"private","secret":"private"});
        let projected =
            safe_ui_view_receipt(&receipt, id, Some(("chat_context", Some(chat)))).unwrap();
        assert_eq!(
            projected,
            json!({"schema_version":1,"operation_id":id,"view":"chat_context","chat_id":chat,
            "state":"applied","created_at_ms":10,"updated_at_ms":12,"view_generation":generation})
        );
        assert!(safe_ui_view_receipt(&receipt, id, Some(("chat_summary", Some(chat)))).is_err());
        receipt["view_generation"] = Value::Null;
        assert!(safe_ui_view_receipt(&receipt, id, None).is_err());
        receipt["state"] = json!("pending");
        assert!(safe_ui_view_receipt(&receipt, id, None).is_ok());
        receipt["view"] = json!("operations");
        assert!(safe_ui_view_receipt(&receipt, id, None).is_err());
    }

    #[test]
    fn schedule_request_digest_order_and_projection_are_fixed() {
        let digest = "a".repeat(64);
        let request = ScheduleEnabledRequest {
            schedule_id: "schedule-1",
            expected_revision: &digest,
            enabled: false,
        };
        assert_eq!(
            serde_json::to_string(&request).unwrap(),
            format!(
                r#"{{"schedule_id":"schedule-1","expected_revision":"{}","enabled":false}}"#,
                digest
            )
        );
        let row = json!({"schedule_id":"schedule-1","definition_id":"def-1","definition_revision":1,"expected_revision":digest,"enabled":false,
          "kind":"daily","hour":14,"minute":15,"timezone_minutes":120,"last_slot_present":false,"path":"private"});
        let mut inventory = json!({"schema_version":1,"project_id":"registered","schedules":[row],"runs":[{"run_id":"run-1","definition_id":"def-1","definition_revision":1,"generation":2,"state":"completed"}],
          "truncated":false,"runs_truncated":false,"scope_filtered":false});
        let projected = safe_schedule_inventory(&inventory, "registered").unwrap();
        assert!(projected["schedules"][0].get("path").is_none());
        assert!(safe_schedule_inventory(&inventory, "wrong").is_err());
        inventory["runs"][0]["definition_revision"] = json!(2);
        assert!(safe_schedule_inventory(&inventory, "registered").is_err());
    }

    #[test]
    fn specialist_rejections_keep_only_correlated_typed_core_reasons() {
        let request = "request-a";
        let project = "project-a";
        let operation = "operation-a";
        let rejection = json!({
            "request_id":request,"accepted":false,"error_code":"specialist_model_or_effort_not_configured",
            "project_id":project,"operation_id":operation
        });
        assert!(specialist_rejection_valid(
            &rejection, request, project, operation
        ));
        assert!(!specialist_rejection_valid(
            &rejection, "other", project, operation
        ));
        assert!(!specialist_rejection_valid(
            &rejection, request, "other", operation
        ));
        assert!(!specialist_rejection_valid(
            &rejection, request, project, "other"
        ));
        let mut unsafe_reason = rejection.clone();
        unsafe_reason["error_code"] = json!("private_provider_diagnostic");
        assert!(!specialist_rejection_valid(
            &unsafe_reason,
            request,
            project,
            operation
        ));
        let mut extra_data = rejection;
        extra_data["provider_response"] = json!("secret");
        assert!(!specialist_rejection_valid(
            &extra_data,
            request,
            project,
            operation
        ));
    }

    #[test]
    fn specialist_list_accepts_only_closed_legacy_or_primary_route_catalog_pages() {
        let request = "request-a";
        let project = "project-a";
        let operation = "operation-a";
        let base = json!({"request_id":request,"accepted":true,"project_id":project,"operation_id":operation,
            "result":{"kind":"list","page":{"project_binding_digest":"a".repeat(64),"rows":[],"next_after":null}}});
        let legacy_intent = json!({"limit":1});
        assert!(specialist_response_valid(
            &base,
            request,
            project,
            operation,
            "list",
            &legacy_intent
        ));
        let intent = json!({"limit":1,"include_route_catalog":true});
        let mut current = base.clone();
        current["result"]["page"]["configured_routes"] = json!([{
            "settings":{"route":{"backend":"model_gateway","route_ref":"hive","provider":"openai_compatible","provider_profile":"rout"},
                "model":"qwen/qwen4-35b","reasoning_effort":null},
            "selectable":true,"unsupported_reason":null
        }]);
        current["result"]["page"]["inherited_runtime_unavailable_reason"] = Value::Null;
        assert!(!specialist_response_valid(
            &current,
            request,
            project,
            operation,
            "list",
            &legacy_intent
        ));
        assert!(specialist_response_valid(
            &current, request, project, operation, "list", &intent
        ));
        current["result"]["page"]["configured_routes"][0]["settings"]["route"]["route_ref"] =
            json!("hive_fallback");
        assert!(!specialist_response_valid(
            &current, request, project, operation, "list", &intent
        ));
        current = base;
        current["result"]["page"]["configured_routes"] = json!([]);
        assert!(!specialist_response_valid(
            &current, request, project, operation, "list", &intent
        ));
    }
}
