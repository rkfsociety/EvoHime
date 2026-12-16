//! Bounded Android adapter for the existing deterministic review reconciliation service.
use evohime_evals_service::multi_reviewer_ensemble::{candidate_hash, NormalizedReviewFindingCandidate};
use evohime_model_gateway::tools::{NativeToolCall, ToolSpec};
use serde_json::{json, Value};
use std::collections::HashSet;

const TOOL: &str = "review_reconcile";
const CAPABILITY: &str = "evals.ensemble_reconcile";
const PERMISSION: &str = "evals.execute";
const MAX_INPUT_BYTES: usize = 16 * 1024;
const MAX_OUTPUT_BYTES: usize = 32 * 1024;
const MAX_CANDIDATES: usize = 32;

pub(super) fn is_tool(name: &str) -> bool { name == TOOL }

pub(super) fn specs() -> Vec<ToolSpec> {
    let Ok(registry) = super::linked_registry() else { return Vec::new(); };
    let Some(desc) = registry.capability(CAPABILITY) else { return Vec::new(); };
    if desc.required_permissions.len() != 1 || desc.required_permissions[0] != PERMISSION {
        return Vec::new();
    }
    let mut properties = serde_json::Map::new();
    let fields = ["candidate_ref", "reviewer_run_ref", "category", "severity", "resolved_position",
        "semantic_anchor", "issue_signature", "confidence", "validation_state"];
    for field in fields {
        properties.insert(field.into(), json!({"type":"string","minLength":1,"maxLength":256}));
    }
    properties.insert("evidence_refs".into(), json!({"type":"array","maxItems":16,
        "items":{"type":"string","minLength":1,"maxLength":256}}));
    let mut required = fields.to_vec();
    required.push("evidence_refs");
    vec![ToolSpec::function(TOOL,
        "Group supplied existing review findings by exact issue signature and location. Use only actual supplied reviewer and evidence references. This is metadata reconciliation, not independent review or test evidence.",
        json!({"type":"object","required":["candidates"],"additionalProperties":false,
            "properties":{"candidates":{"type":"array","minItems":1,"maxItems":MAX_CANDIDATES,
                "items":{"type":"object","properties":properties,"required":required,"additionalProperties":false}}}}))]
}

fn normalize(input: Value) -> Result<Vec<NormalizedReviewFindingCandidate>, &'static str> {
    let rows = input.as_object().filter(|v| v.len() == 1)
        .and_then(|v| v.get("candidates")).and_then(Value::as_array)
        .ok_or("tool_invalid_json")?;
    if rows.is_empty() || rows.len() > MAX_CANDIDATES { return Err("tool_invalid_candidates"); }
    let mut ids = HashSet::new();
    let mut sources = HashSet::new();
    let mut out = Vec::with_capacity(rows.len());
    let bounded = |s: &str| !s.trim().is_empty() && s.len() <= 256 && !s.chars().any(char::is_control);
    for row in rows {
        let mut object = row.as_object().filter(|v| v.len() == 10 && !v.contains_key("content_hash"))
            .ok_or("tool_invalid_candidates")?.clone();
        object.insert("content_hash".into(), json!(""));
        let mut c: NormalizedReviewFindingCandidate = serde_json::from_value(Value::Object(object))
            .map_err(|_| "tool_invalid_candidates")?;
        if ![&c.candidate_ref, &c.reviewer_run_ref, &c.category, &c.severity, &c.resolved_position,
            &c.semantic_anchor, &c.issue_signature, &c.confidence, &c.validation_state]
            .iter().all(|s| bounded(s)) || c.evidence_refs.len() > 16 ||
            !c.evidence_refs.iter().all(|s| bounded(s)) {
            return Err("tool_invalid_candidates");
        }
        if !ids.insert(c.candidate_ref.clone()) ||
            !sources.insert((c.reviewer_run_ref.clone(), c.issue_signature.clone(), c.resolved_position.clone())) {
            return Err("tool_duplicate_review_source");
        }
        c.content_hash = candidate_hash(&c).map_err(|_| "tool_invalid_candidates")?;
        out.push(c);
    }
    Ok(out)
}

pub(super) async fn execute(call: &NativeToolCall) -> Result<String, &'static str> {
    if !is_tool(&call.name) { return Err("tool_not_allowed"); }
    if call.arguments.len() > MAX_INPUT_BYTES { return Err("tool_input_too_large"); }
    let input: Value = serde_json::from_str(&call.arguments).map_err(|_| "tool_invalid_json")?;
    let candidates = normalize(input)?;
    let registry = super::linked_registry().map_err(|_| "evals_unavailable")?;
    let result = registry.invoke(uuid::Uuid::new_v4().to_string(), CAPABILITY,
        serde_json::to_value(candidates).map_err(|_| "tool_encoding_failed")?, None,
        |permissions| if permissions.len() == 1 && permissions[0] == PERMISSION { Ok(()) }
            else { Err("Evaluation permission denied".into()) },
    ).await.map_err(|_| "evals_reconciliation_failed")?;
    let encoded = serde_json::to_string(&json!({"ok":true,"output":result,
        "evidence_scope":"supplied_metadata_only","independent_review_verified":false,
        "tests_executed":false,"publication_authority":false})).map_err(|_| "tool_encoding_failed")?;
    if encoded.len() > MAX_OUTPUT_BYTES { return Err("tool_output_too_large"); }
    Ok(encoded)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn candidate(id: &str, reviewer: &str) -> Value {
        json!({"candidate_ref":id,"reviewer_run_ref":reviewer,"category":"correctness",
            "severity":"medium","resolved_position":"main.rs:10","semantic_anchor":"function",
            "issue_signature":"same-issue","evidence_refs":["source:1"],
            "confidence":"medium","validation_state":"unverified"})
    }
    fn call(name: &str, input: Value) -> NativeToolCall {
        NativeToolCall { id:"test".into(), name:name.into(), arguments:input.to_string() }
    }
    #[test]
    fn rejects_duplicates_and_unbounded_input() {
        assert!(matches!(normalize(json!({"candidates":[candidate("a","r1"),candidate("b","r1")]})),
            Err("tool_duplicate_review_source")));
        assert!(matches!(normalize(json!({"candidates":[candidate("a","r1"),candidate("a","r2")]})),
            Err("tool_duplicate_review_source")));
        assert!(normalize(json!({"candidates":[]})).is_err());
        assert!(normalize(json!({"candidates":vec![candidate("a","r1"); 33]})).is_err());
    }
    #[test]
    fn real_service_clusters_metadata_without_claiming_review() {
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        runtime.block_on(async {
            assert_eq!(specs().len(),1);
            let input=json!({"candidates":[candidate("a","r1"),candidate("b","r2")]});
            let result:Value=serde_json::from_str(&execute(&call(TOOL,input)).await.unwrap()).unwrap();
            assert_eq!(result["output"][0]["classification"],"corroborated");
            assert_eq!(result["independent_review_verified"],false);
            assert_eq!(result["tests_executed"],false);
            assert_eq!(result["publication_authority"],false);
            assert_eq!(execute(&call("shell.execute",json!({}))).await,Err("tool_not_allowed"));
        });
    }
}
