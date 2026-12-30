use crate::{ToolContext, ToolError, ToolResult};
use evohime_permissions::Permission;
use serde_json::{json, Value};
use std::time::Duration;

/// Registry identifier for agent subtask delegation.
pub const NAME: &str = "run_agent";
/// Registry identifier for Hive role-based agent delegation.
pub const HIVE_DELEGATE_NAME: &str = "hive_delegate_agent";
/// Registry identifier for registering a new Hive role / sector.
pub const HIVE_REGISTER_ROLE_NAME: &str = "hive_register_role";
/// Input contract and fan-out guidance shown in tool catalogs.
pub const DESCRIPTION: &str = "Spawn a budgeted read-only subagent with its own prompt. Input: { prompt, max_steps?, timeout_ms?, model_route? }. The subagent may read files, git history and memory, but cannot edit, run commands, browse, or delegate further. Choose max_steps from the task scope: 8 for a focused lookup, 16-32 for a broad audit across several modules, and more only when the task truly needs it; there is no fixed upper cap. One step may batch several tool calls. If the answer is partial, narrow the prompt or raise the budget and retry. Fan-out by scheduling multiple run_agent steps without depends_on.";
/// Description for Hive role-based agent delegation.
pub const HIVE_DELEGATE_DESCRIPTION: &str = "Delegate a step to a specialized Hive worker role (researcher, planner, implementer, tester, reviewer, releaser, architect, or a registered custom role). Input: { role, prompt, specialist_id?, specialist_binding_revision?, agent_name?, department?, plan_summary?, scope?, acceptance_criteria?, max_steps?, timeout_ms?, model_route? }. When the Queen catalog lists a matching owner-configured specialist, pass its exact specialist_id and specialist_binding_revision together; Core rejects a stale or mismatched pin and uses only that specialist's configured instructions and model route. Do not rename the role or omit the pin to bypass a listed specialist. Always set agent_name to a unique short Russian name of 2–4 words and at most 28 characters that states the role and specific responsibility. Never use a personal name. Give parallel agents of the same role different names for their separate scopes, and reuse the same name for the same agent. For each scoped implementer, scope is exactly one confirmed workspace-relative file or existing directory, without a trailing slash (example: crates/core/src). Never pass a list, semicolon-separated paths, a glob, or an imagined module name. Split independent disjoint scopes into separate assignments. A missing path is one new file, not a directory. Only write the assigned file or descendants of the assigned directory. If a scope error occurs, correct the specific assignment; never drop scope to bypass a rejection. Core enforces each scope and removes shell and Git tools. Otherwise delegate sequentially. Follow the project's current rules and its explicit permissions configured in the Hive. When the project permits autonomous actions, do not request per-action user approval; Core still enforces each configured capability.";
/// Description for registering a new Hive agent role and sector.
pub const HIVE_REGISTER_ROLE_DESCRIPTION: &str = "Register a new specialized Hive agent role and department/sector for the city map. Input: { role, display_name, department, objective, capabilities?, strategy? }.";
/// No additional tool permission is checked by this registry adapter.
///
/// Core still enforces the subagent's read-only permission session and depth
/// limit before the nested agent loop starts.
pub const PERMISSIONS: &[Permission] = &[];
/// Maximum advertised wall-clock budget for agent delegation.
pub const TIMEOUT: Duration = Duration::from_secs(180);

/// Registry adapter for `run_agent`.
///
/// The real nested loop lives in Core (`ToolAgent::execute_agent_run`), which
/// intercepts the call before the registry. This adapter is the fail-closed
/// fallback for direct registry consumers and tool simulation.
pub async fn execute(_ctx: &ToolContext, _input: Value) -> Result<ToolResult, ToolError> {
    Err(ToolError::Execution(
        "run_agent is executed by the Core agent loop".into(),
    ))
}

/// Validated inputs passed from the tool registry to the subagent backend.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentRunInput {
    /// Nonempty prompt after leading and trailing whitespace are removed.
    pub prompt: String,
    /// Optional positive step budget when supplied. The parent chooses it;
    /// there is no upper clamp.
    pub max_steps: Option<usize>,
    /// Optional positive timeout in milliseconds.
    pub timeout_ms: Option<u64>,
    /// Optional nonempty model route override.
    pub model_route: Option<String>,
}

/// Parses and normalizes the JSON input for an agent subtask.
///
/// # Errors
///
/// Returns [`ToolError::InvalidInput`] if the prompt is missing or blank.
pub fn parse_input(input: &Value) -> Result<AgentRunInput, ToolError> {
    let prompt = input
        .get("prompt")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| ToolError::InvalidInput {
            tool: NAME.to_string(),
            message: "prompt is required".into(),
        })?
        .to_string();
    let max_steps = input
        .get("max_steps")
        .and_then(Value::as_u64)
        .map(|value| usize::try_from(value.max(1)).unwrap_or(usize::MAX));
    let timeout_ms = input
        .get("timeout_ms")
        .and_then(Value::as_u64)
        .filter(|value| *value > 0);
    let model_route = input
        .get("model_route")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    Ok(AgentRunInput {
        prompt,
        max_steps,
        timeout_ms,
        model_route,
    })
}

/// Validated inputs for Hive role-based agent delegation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HiveDelegateInput {
    /// Target role identifier (built-in or custom registered role).
    pub role: String,
    /// Nonempty task prompt for the delegated worker.
    pub prompt: String,
    /// Optional exact owner-configured specialist identity from the project catalog.
    pub specialist_id: Option<String>,
    /// Required with `specialist_id`; exact current project membership revision.
    pub specialist_binding_revision: Option<u64>,
    /// Optional human-readable Russian name for this worker.
    pub agent_name: Option<String>,
    /// Optional department / sector name.
    pub department: Option<String>,
    /// User-facing plan summary for approval preview before mutations.
    pub plan_summary: Option<String>,
    /// Optional single workspace-relative file or existing directory for an implementer.
    pub scope: Option<String>,
    /// Optional acceptance criteria list.
    pub acceptance_criteria: Vec<String>,
    /// Optional positive step budget when supplied. The parent chooses it;
    /// there is no upper clamp.
    pub max_steps: Option<usize>,
    /// Optional positive timeout in milliseconds.
    pub timeout_ms: Option<u64>,
    /// Optional nonempty model route override.
    pub model_route: Option<String>,
}

/// Parses and normalizes JSON input for `hive_delegate_agent`.
///
/// # Errors
///
/// Returns [`ToolError::InvalidInput`] if `role` or `prompt` is missing or blank,
/// or an explicitly supplied implementer scope is malformed.
pub fn parse_hive_delegate_input(input: &Value) -> Result<HiveDelegateInput, ToolError> {
    let opt_str = |key: &str| -> Option<String> {
        input
            .get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
    };
    let role = opt_str("role")
        .ok_or_else(|| ToolError::InvalidInput {
            tool: HIVE_DELEGATE_NAME.to_string(),
            message: "role is required".into(),
        })?
        .to_lowercase();
    let prompt = opt_str("prompt").ok_or_else(|| ToolError::InvalidInput {
        tool: HIVE_DELEGATE_NAME.to_string(),
        message: "prompt is required".into(),
    })?;
    let specialist_id = match input.get("specialist_id") {
        None => None,
        Some(value) => {
            let id = value
                .as_str()
                .filter(|id| {
                    !id.is_empty()
                        && id.len() <= 128
                        && id.as_bytes()[0].is_ascii_alphanumeric()
                        && id.bytes().all(|byte| {
                            byte.is_ascii_alphanumeric()
                                || matches!(byte, b'-' | b'_' | b'.' | b':')
                        })
                })
                .ok_or_else(|| ToolError::InvalidInput {
                    tool: HIVE_DELEGATE_NAME.into(),
                    message: "specialist_id is invalid".into(),
                })?;
            Some(id.to_owned())
        }
    };
    let specialist_binding_revision = input
        .get("specialist_binding_revision")
        .and_then(Value::as_u64)
        .filter(|revision| (1..=i64::MAX as u64).contains(revision));
    if specialist_id.is_some() != specialist_binding_revision.is_some()
        || (input.get("specialist_binding_revision").is_some()
            && specialist_binding_revision.is_none())
    {
        return Err(ToolError::InvalidInput {
            tool: HIVE_DELEGATE_NAME.into(),
            message:
                "specialist_id and positive specialist_binding_revision must be supplied together"
                    .into(),
        });
    }
    // An explicitly malformed scope must never silently become an unscoped
    // implementer with access to a broader mutation session.
    let scope = opt_str("scope");
    if role == "implementer"
        && input.get("scope").is_some()
        && scope.as_deref().is_none_or(|value| {
            value.contains(';')
                || value.ends_with(['/', '\\'])
                || value.chars().any(|ch| ch.is_control())
        })
    {
        return Err(ToolError::InvalidInput {
            tool: HIVE_DELEGATE_NAME.into(),
            message: "implementer scope must contain exactly one workspace-relative file or existing directory, without a trailing slash or semicolon-separated list; split independent paths into separate assignments and correct the scope, do not omit it".into(),
        });
    }
    let acceptance_criteria = input
        .get("acceptance_criteria")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .take(8)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    let max_steps = input
        .get("max_steps")
        .and_then(Value::as_u64)
        .map(|value| usize::try_from(value.max(1)).unwrap_or(usize::MAX));
    let timeout_ms = input
        .get("timeout_ms")
        .and_then(Value::as_u64)
        .filter(|value| *value > 0);
    Ok(HiveDelegateInput {
        role,
        prompt,
        specialist_id,
        specialist_binding_revision,
        agent_name: opt_str("agent_name"),
        department: opt_str("department"),
        plan_summary: opt_str("plan_summary"),
        scope,
        acceptance_criteria,
        max_steps,
        timeout_ms,
        model_route: opt_str("model_route"),
    })
}

/// Validated inputs for registering a new Hive role and sector.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HiveRegisterRoleInput {
    /// Stable lowercase role identifier.
    pub role: String,
    /// Human-readable display title for UI and 3D sector labels.
    pub display_name: String,
    /// Department / sector identifier.
    pub department: String,
    /// Concise objective of the new role.
    pub objective: String,
    /// Requested capability names (bounded by Core policy).
    pub capabilities: Vec<String>,
    /// Strategy guidance for the role.
    pub strategy: String,
}

/// Parses and normalizes JSON input for `hive_register_role`.
///
/// # Errors
///
/// Returns [`ToolError::InvalidInput`] if required fields are missing or malformed.
pub fn parse_hive_register_role_input(input: &Value) -> Result<HiveRegisterRoleInput, ToolError> {
    let req_str = |key: &str| -> Result<String, ToolError> {
        input
            .get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
            .ok_or_else(|| ToolError::InvalidInput {
                tool: HIVE_REGISTER_ROLE_NAME.to_string(),
                message: format!("{key} is required"),
            })
    };
    let role = req_str("role")?.to_lowercase();
    if role.len() > 48
        || !role.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_' || byte == b'-'
        })
    {
        return Err(ToolError::InvalidInput {
            tool: HIVE_REGISTER_ROLE_NAME.to_string(),
            message: "role must be <= 48 chars of [a-z0-9_-]".into(),
        });
    }
    let display_name = req_str("display_name")?;
    let department = req_str("department")?.to_lowercase();
    let objective = req_str("objective")?;
    let strategy = input
        .get("strategy")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or(
            "Выполнять профильные задачи строго в рамках выданных прав и проверять результат.",
        )
        .to_string();
    let capabilities = input
        .get("capabilities")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .take(12)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_else(|| vec!["workspace.read".into(), "workspace.search".into()]);
    Ok(HiveRegisterRoleInput {
        role,
        display_name,
        department,
        objective,
        capabilities,
        strategy,
    })
}

/// Formats the delegated agent summary and its bounded execution metadata.
pub fn format_result(summary: &str, steps_run: usize, truncated: bool, depth: u32) -> ToolResult {
    ToolResult {
        output: format!(
            "run_agent (depth={depth}, steps={steps_run}{}):\n{summary}",
            if truncated { ", truncated" } else { "" }
        ),
        structured: json!({
            "summary": summary,
            "steps_run": steps_run,
            "truncated": truncated,
            "depth": depth,
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn malformed_explicit_implementer_scope_never_becomes_unscoped() {
        for scope in [
            json!(null),
            json!(""),
            json!("   "),
            json!(["Persistence", "tools/SelfCheck"]),
            json!("Persistence/ ; tools/SelfCheck/"),
            json!("Persistence;tools/SelfCheck"),
            json!("Persistence/"),
            json!("Persistence\\"),
        ] {
            let result = parse_hive_delegate_input(&json!({
                "role": "implementer", "prompt": "edit assigned path", "scope": scope,
            }));
            assert!(matches!(result, Err(ToolError::InvalidInput { .. })));
        }
        let scoped = parse_hive_delegate_input(&json!({
            "role": "implementer", "prompt": "edit files", "scope": "tools/SelfCheck",
        }))
        .unwrap();
        assert_eq!(scoped.scope.as_deref(), Some("tools/SelfCheck"));
        let unscoped = parse_hive_delegate_input(&json!({
            "role": "implementer", "prompt": "sequential task",
        }))
        .unwrap();
        assert!(unscoped.scope.is_none());
    }

    #[test]
    fn specialist_identity_requires_the_exact_revision_pair() {
        let valid = parse_hive_delegate_input(&json!({
            "role": "reviewer",
            "prompt": "Inspect the change",
            "specialist_id": "reviewer-a",
            "specialist_binding_revision": 7,
        }))
        .expect("complete exact specialist pin");
        assert_eq!(valid.specialist_id.as_deref(), Some("reviewer-a"));
        assert_eq!(valid.specialist_binding_revision, Some(7));

        for invalid in [
            json!({"role":"reviewer","prompt":"inspect","specialist_id":"reviewer-a"}),
            json!({"role":"reviewer","prompt":"inspect","specialist_binding_revision":7}),
            json!({"role":"reviewer","prompt":"inspect","specialist_id":null}),
            json!({"role":"reviewer","prompt":"inspect","specialist_id":""}),
            json!({"role":"reviewer","prompt":"inspect","specialist_id":"reviewer-a","specialist_binding_revision":0}),
            json!({"role":"reviewer","prompt":"inspect","specialist_id":"reviewer-a","specialist_binding_revision":"7"}),
            json!({"role":"reviewer","prompt":"inspect","specialist_id":" reviewer-a","specialist_binding_revision":7}),
            json!({"role":"reviewer","prompt":"inspect","specialist_id":"reviewer/a","specialist_binding_revision":7}),
            json!({"role":"reviewer","prompt":"inspect","specialist_id":"reviewer-a","specialist_binding_revision":u64::MAX}),
        ] {
            assert!(matches!(
                parse_hive_delegate_input(&invalid),
                Err(ToolError::InvalidInput { .. })
            ));
        }
    }

    #[test]
    fn parse_input_requires_prompt() {
        assert!(parse_input(&json!({})).is_err());
        let parsed = parse_input(&json!({
            "prompt": " dig into auth ",
            "max_steps": 4,
            "timeout_ms": 5000,
            "model_route": "planner"
        }))
        .expect("input");
        assert_eq!(parsed.prompt, "dig into auth");
        assert_eq!(parsed.max_steps, Some(4));
        assert_eq!(parsed.timeout_ms, Some(5000));
        assert_eq!(parsed.model_route.as_deref(), Some("planner"));

        let large = parse_hive_delegate_input(&json!({
            "role": "researcher",
            "prompt": "deep audit",
            "max_steps": 982_734
        }))
        .expect("large step budget");
        assert_eq!(large.max_steps, Some(982_734));

        // The main agent decides how many steps its read-only subagent needs;
        // Core must not clamp the budget to the old 32-step ceiling.
        let subagent = parse_input(&json!({
            "prompt": "broad audit",
            "max_steps": 500
        }))
        .expect("subagent budget");
        assert_eq!(subagent.max_steps, Some(500));
    }
}
