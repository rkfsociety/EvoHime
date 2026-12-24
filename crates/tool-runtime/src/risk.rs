use serde_json::Value;

/// Relative impact tier assigned before a tool call is executed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ToolRiskLevel {
    /// No material side effect is expected.
    None,
    /// Limited side effects with narrow scope.
    Low,
    /// Meaningful changes or external effects may occur.
    Medium,
    /// Arbitrary command execution or similarly broad effects may occur.
    High,
}

impl ToolRiskLevel {
    /// Returns the stable lowercase label used by policy and telemetry.
    pub fn as_str(&self) -> &'static str {
        match self {
            ToolRiskLevel::None => "none",
            ToolRiskLevel::Low => "low",
            ToolRiskLevel::Medium => "medium",
            ToolRiskLevel::High => "high",
        }
    }
}

/// Classifies a resolved tool call (name + actual JSON input) by risk tier.
/// This is evaluated after a concrete tool call has been resolved, before
/// execution begins.
pub fn classify_call_risk(tool_name: &str, input: &Value) -> ToolRiskLevel {
    match tool_name {
        "read"
        | "grep"
        | "glob"
        | "list_dir"
        | "git_status"
        | "git_diff"
        | "git_log"
        | "git_show"
        | "git_blame"
        | "git_list_changed_files"
        | "browser_session_read"
        | "browser_session_screenshot"
        | "goal_create"
        | "goal_verify"
        | "app_list"
        // `run_analysis` лишь считает по уже переданным аргументам: у него нет
        // ни файловых, ни сетевых, ни shell-прав, а объекты остаются внутри
        // task-scoped kernel-сессии.
        | "tool_search"
        | "tool_describe"
        | "skill_load"
        | "run_analysis" => ToolRiskLevel::None,

        // These tools are read-only, but their BrowserAccess or MemorySearch
        // permission is Ask by default, so the visible risk must not claim
        // that approval is impossible.
        "browser_open_page"
        | "browser_extract"
        | "web_fetch"
        | "memory_search"
        | "git_pull"
        | "git_fetch"
        | "browser_session_navigate" => ToolRiskLevel::Low,
        "mcp_discover" => ToolRiskLevel::Low,
        "browser_session" => match input["operation"].as_str() {
            Some("status" | "snapshot" | "create" | "navigate") => ToolRiskLevel::Low,
            _ => ToolRiskLevel::Medium,
        },

        "write"
        | "edit"
        | "git_commit"
        | "mcp_call"
        | "browser_session_click"
        | "browser_session_type"
        | "run_agent"
        | "image_generate"
        | "local_observation"
        // Запуск приложения меняет состояние рабочего стола, но не трогает
        // ни файлы, ни сеть от имени пользователя: это `Medium`, а не `High`
        // уровень `bash`, у которого произвольная командная строка.
        | "app_open" => ToolRiskLevel::Medium,

        // `run_script` запускает произвольный код из файла воркспейса, а `shell`
        // — произвольную командную строку платформенной оболочки, поэтому их
        // влияние такое же широкое, как у `bash`.
        "bash" | "git_push" | "git_rebase" | "file_delete" | "eva_workspace_run_command"
        | "run_script" | "shell" | "app_control" | "app_snapshot" => ToolRiskLevel::High,

        // A hard reset discards uncommitted changes; soft and mixed only move
        // repository pointers/index state and retain the working tree.
        // `git_push` is already High for normal pushes and remains High for
        // force=true, so a force request can never bypass the high-risk gate.
        "git_reset" if input.get("mode").and_then(Value::as_str) == Some("hard") => {
            ToolRiskLevel::High
        }

        _ => ToolRiskLevel::Medium,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn classifies_read_only_tools_as_none() {
        for tool in [
            "read",
            "grep",
            "glob",
            "list_dir",
            "git_status",
            "git_diff",
            "browser_session_read",
            "browser_session_screenshot",
            "run_analysis",
        ] {
            assert_eq!(
                classify_call_risk(tool, &json!({})),
                ToolRiskLevel::None,
                "{tool} should be None risk"
            );
        }
    }

    #[test]
    fn classifies_web_fetch_as_low_because_browser_access_requires_approval() {
        // web_fetch's Input struct has no `method` field — it can never mutate.
        assert_eq!(
            classify_call_risk("web_fetch", &json!({"url": "https://example.com"})),
            ToolRiskLevel::Low
        );
    }

    #[test]
    fn classifies_low_risk_tools() {
        for tool in [
            "browser_open_page",
            "browser_extract",
            "memory_search",
            "git_pull",
            "browser_session_navigate",
        ] {
            assert_eq!(classify_call_risk(tool, &json!({})), ToolRiskLevel::Low);
        }
    }

    #[test]
    fn classifies_medium_risk_tools() {
        for tool in [
            "write",
            "edit",
            "git_commit",
            "mcp_call",
            "browser_session_click",
            "browser_session_type",
            "run_agent",
        ] {
            assert_eq!(classify_call_risk(tool, &json!({})), ToolRiskLevel::Medium);
        }
    }

    #[test]
    fn classifies_high_risk_tools() {
        for tool in [
            "bash",
            "git_push",
            "file_delete",
            "git_rebase",
            "eva_workspace_run_command",
            "run_script",
            "shell",
        ] {
            assert_eq!(classify_call_risk(tool, &json!({})), ToolRiskLevel::High);
        }
    }

    #[test]
    fn classifies_reset_by_mode_and_keeps_force_push_high_risk() {
        for mode in ["soft", "mixed"] {
            assert_eq!(
                classify_call_risk("git_reset", &json!({"mode": mode})),
                ToolRiskLevel::Medium
            );
        }
        assert_eq!(
            classify_call_risk("git_reset", &json!({"mode": "hard"})),
            ToolRiskLevel::High
        );
        assert_eq!(
            classify_call_risk("git_push", &json!({"force": true})),
            ToolRiskLevel::High
        );
    }

    #[test]
    fn unknown_tool_defaults_to_medium_not_none() {
        assert_eq!(
            classify_call_risk("some.future.tool", &json!({})),
            ToolRiskLevel::Medium
        );
    }

    #[test]
    fn risk_levels_are_ordered() {
        assert!(ToolRiskLevel::None < ToolRiskLevel::Low);
        assert!(ToolRiskLevel::Low < ToolRiskLevel::Medium);
        assert!(ToolRiskLevel::Medium < ToolRiskLevel::High);
    }

    #[test]
    fn as_str_matches_expected_wire_values() {
        assert_eq!(ToolRiskLevel::None.as_str(), "none");
        assert_eq!(ToolRiskLevel::Low.as_str(), "low");
        assert_eq!(ToolRiskLevel::Medium.as_str(), "medium");
        assert_eq!(ToolRiskLevel::High.as_str(), "high");
    }
}
