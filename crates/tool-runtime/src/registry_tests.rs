use super::*;

fn run_async_test_with_large_stack<F>(test: F)
where
    F: std::future::Future<Output = ()> + Send + 'static,
{
    std::thread::Builder::new()
        .name("evohime-tool-runtime-test".into())
        .stack_size(32 * 1024 * 1024)
        .spawn(move || {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("test runtime builds")
                .block_on(test);
        })
        .expect("test thread starts")
        .join()
        .expect("test thread completes");
}

#[test]
fn resolve_tool_id_accepts_the_historical_dotted_spelling_only() {
    let registry = ToolRegistry::bootstrap();

    assert_eq!(registry.resolve_tool_id("git.status"), Some("git_status"));
    assert_eq!(registry.resolve_tool_id("git_status"), Some("git_status"));
    // A dotted name still resolves when its underscore form is registered.
    assert_eq!(
        registry.resolve_tool_id("git.worktree.create"),
        Some("git_worktree_create")
    );

    // No alias is invented: an unregistered name stays unknown. The retired
    // long ids are gone from the canonical surface, so a stale durable record
    // fails closed instead of silently dispatching to a different tool.
    assert_eq!(registry.resolve_tool_id("git.unknown"), None);
    assert_eq!(registry.resolve_tool_id("shell.run"), None);
    assert_eq!(registry.resolve_tool_id("filesystem.read"), None);
    assert_eq!(registry.resolve_tool_id("filesystem_read"), None);
    assert_eq!(registry.resolve_tool_id("filesystem.list"), None);
    assert_eq!(registry.resolve_tool_id("shell_execute"), None);
    assert_eq!(registry.resolve_tool_id("http_fetch"), None);
    assert_eq!(registry.resolve_tool_id("process_run"), None);
    for retired in [
        "git_branch",
        "git_remote",
        "git_tag",
        "git_stash",
        "eva_workspace_git",
        "script_execute",
        "analysis_run",
    ] {
        assert_eq!(registry.resolve_tool_id(retired), None, "{retired}");
    }
    assert_eq!(registry.resolve_tool_id("plain"), None);

    // The canonical short ids are the only spellings that dispatch.
    for name in [
        "read",
        "write",
        "edit",
        "grep",
        "glob",
        "list_dir",
        "bash",
        "web_fetch",
        "file_delete",
        "file_move",
        "file_copy",
        "file_stat",
        "mkdir",
    ] {
        assert_eq!(registry.resolve_tool_id(name), Some(name), "{name}");
    }
}

#[test]
fn canonical_tool_ids_follow_the_agent_lexicon() {
    let registry = ToolRegistry::bootstrap();
    let names = registry
        .list()
        .iter()
        .map(|tool| tool.name)
        .collect::<Vec<_>>();

    for retired in [
        "filesystem_read",
        "filesystem_write",
        "filesystem_patch",
        "filesystem_search",
        "filesystem_list",
        "filesystem_delete",
        "filesystem_move",
        "filesystem_copy",
        "filesystem_stat",
        "filesystem_mkdir",
        "shell_execute",
        "http_fetch",
        "process_run",
        "git_branch",
        "git_remote",
        "git_tag",
        "git_stash",
        "eva_workspace_git",
        "script_execute",
        "analysis_run",
    ] {
        assert!(
            !names.contains(&retired),
            "retired tool id {retired} is still registered"
        );
    }
    for canonical in [
        "read",
        "write",
        "edit",
        "grep",
        "glob",
        "list_dir",
        "bash",
        "web_fetch",
        "file_delete",
        "file_move",
        "file_copy",
        "file_stat",
        "mkdir",
        "run_script",
        "run_analysis",
        "shell",
    ] {
        assert!(
            names.contains(&canonical),
            "canonical tool {canonical} is missing"
        );
        assert!(
            canonical
                .chars()
                .all(|character| character.is_ascii_lowercase()
                    || character.is_ascii_digit()
                    || character == '_')
                && canonical.starts_with(|character: char| character.is_ascii_lowercase()),
            "{canonical} must follow the canonical agent lexicon"
        );
    }
}

#[test]
fn dry_run_preview_is_side_effect_free_and_contains_edit_diff() {
    let result = dry_run_preview(
        "edit",
        &serde_json::json!({
            "path": "src/lib.rs",
            "old_text": "old",
            "new_text": "new",
            "expected_hash": "abc",
            "dry_run": true
        }),
    );

    assert_eq!(result.structured["dry_run"], true);
    assert_eq!(result.structured["side_effects"], "none");
    assert!(result.structured["diff"]
        .as_str()
        .unwrap_or_default()
        .contains("+new"));
}

#[test]
fn dry_run_preview_includes_command_without_executing_it() {
    let result = dry_run_preview(
        "bash",
        &serde_json::json!({
            "program": "git",
            "args": ["status", "--short"],
            "dry_run": true
        }),
    );

    assert_eq!(result.structured["command_preview"], "git");
    assert!(!result.output.contains("executed"));
}

#[test]
fn shell_dry_run_preview_shows_the_command_without_executing_it() {
    let result = dry_run_preview(
        "shell",
        &serde_json::json!({
            "command": "Get-ChildItem | Sort-Object Length -Descending",
            "cwd": "crates",
            "dry_run": true
        }),
    );

    assert_eq!(result.structured["dry_run"], true);
    assert_eq!(result.structured["side_effects"], "none");
    assert_eq!(
        result.structured["command_preview"],
        "Get-ChildItem | Sort-Object Length -Descending"
    );
    assert!(result.structured["input"].get("dry_run").is_none());
}

#[test]
fn git_action_tools_name_their_action() {
    let registry = ToolRegistry::bootstrap();
    let names = registry
        .list()
        .iter()
        .map(|tool| tool.name)
        .collect::<Vec<_>>();

    for (family, expected) in [
        (
            "branch",
            &[
                "git_branch_list",
                "git_branch_create",
                "git_branch_switch",
                "git_branch_delete",
            ][..],
        ),
        (
            "tag",
            &["git_tag_list", "git_tag_create", "git_tag_delete"][..],
        ),
        (
            "stash",
            &[
                "git_stash_list",
                "git_stash_push",
                "git_stash_pop",
                "git_stash_apply",
                "git_stash_drop",
            ][..],
        ),
        (
            "remote",
            &["git_remote_list", "git_remote_add", "git_remote_remove"][..],
        ),
        (
            "self-development git",
            &[
                "eva_workspace_git_status",
                "eva_workspace_git_diff",
                "eva_workspace_git_commit",
                "eva_workspace_git_push",
            ][..],
        ),
    ] {
        for tool in expected {
            assert!(
                names.contains(tool),
                "{family} action tool {tool} is missing"
            );
        }
    }
}

#[test]
fn read_only_catalog_and_git_tools_use_read_permissions() {
    let registry = ToolRegistry::bootstrap();
    let definitions = registry.list();
    for (tool, permission) in [
        ("app_list", Permission::FilesystemRead),
        ("git_branch_list", Permission::GitRead),
        ("git_tag_list", Permission::GitRead),
        ("git_stash_list", Permission::GitRead),
        ("git_remote_list", Permission::GitRead),
        ("eva_workspace_git_status", Permission::GitRead),
        ("eva_workspace_git_diff", Permission::GitRead),
    ] {
        let definition = definitions
            .iter()
            .find(|definition| definition.name == tool)
            .unwrap_or_else(|| panic!("missing tool {tool}"));
        assert_eq!(
            definition.permissions,
            &[permission],
            "wrong permission for {tool}"
        );
    }
}

#[test]
fn git_mutation_tools_keep_write_permissions() {
    let registry = ToolRegistry::bootstrap();
    let definitions = registry.list();
    for tool in [
        "git_branch_create",
        "git_tag_create",
        "git_stash_push",
        "git_remote_add",
        "eva_workspace_git_commit",
        "eva_workspace_git_push",
    ] {
        let definition = definitions
            .iter()
            .find(|definition| definition.name == tool)
            .unwrap_or_else(|| panic!("missing tool {tool}"));
        assert_eq!(
            definition.permissions,
            &[Permission::GitWrite],
            "wrong permission for {tool}"
        );
    }
}

#[test]
fn legacy_dotted_name_resolves_to_the_canonical_manifest() {
    let registry = ToolRegistry::bootstrap();
    let manifest = registry
        .manifest_for("git.diff")
        .expect("historical dotted id still resolves");
    assert_eq!(manifest.tool_id, "git_diff");
    assert!(registry.manifest_for("git.diff.extra").is_none());
}

#[test]
fn self_development_tools_are_only_available_to_the_queen() {
    run_async_test_with_large_stack(async {
        let registry = ToolRegistry::bootstrap();
        let dir = tempfile::tempdir().expect("workspace");
        let context = ToolContext {
            workspace_root: dir.path().to_path_buf(),
            task_id: Uuid::new_v4(),
            session_id: None,
            progress_tx: None,
            eva_workspace_root: None,
            self_development_profile: Some("researcher".into()),
            agent_depth: 1,
            self_development_test_gate: Default::default(),
        };
        assert!(matches!(
            registry
                .execute(
                    &context,
                    "eva_workspace_read_file",
                    serde_json::json!({"path":"x.rs"})
                )
                .await,
            Err(ToolError::PermissionDenied(_))
        ));
        assert!(matches!(
            registry
                .preflight(
                    &context,
                    "eva_workspace_read_file",
                    &serde_json::json!({"path":"x.rs"})
                )
                .await,
            Ok(ToolPreflightDecision::Denied(_))
        ));
    });
}

#[test]
fn bootstrap_registers_read_and_read_many_with_catalog_meta_tools() {
    let registry = ToolRegistry::bootstrap();
    let tools = registry.list();
    // Exact-count bound: adding or removing a declared tool must update
    // `BUILTIN_TOOL_COUNT` in the same change, so diagnostics keep a truthful
    // expected surface.
    assert_eq!(
        tools.len(),
        crate::BUILTIN_TOOL_COUNT,
        "declared tool surface drifted from BUILTIN_TOOL_COUNT"
    );
    let read_many = tools
        .iter()
        .find(|tool| tool.name == "read_many")
        .expect("read_many is registered");
    let schema = read_many.manifest().input_schema;
    assert!(schema["properties"]["files"].is_object());
    assert!(schema["properties"]["files"]["items"]["properties"]["path"].is_object());

    for name in [
        "run_agent",
        "run_analysis",
        "app_list",
        "app_open",
        "archive_create",
        "archive_extract",
        "archive_list",
        "archive_read",
        "browser_extract",
        "browser_open_page",
        "cargo_build",
        "cargo_check",
        "cargo_clippy",
        "cargo_fmt",
        "cargo_test",
        "file_copy",
        "file_delete",
        "glob",
        "list_dir",
        "mkdir",
        "file_move",
        "edit",
        "read",
        "read_many",
        "sqlite_inspect",
        "sqlite_schema",
        "sqlite_query",
        "grep",
        "file_stat",
        "write",
        "git_blame",
        "git_branch_create",
        "git_branch_delete",
        "git_branch_list",
        "git_branch_switch",
        "git_list_changed_files",
        "git_cherry_pick",
        "git_commit",
        "git_fetch",
        "git_diff",
        "git_log",
        "git_merge",
        "git_pull",
        "git_push",
        "git_rebase",
        "git_remote_add",
        "git_remote_list",
        "git_remote_remove",
        "git_reset",
        "git_revert",
        "git_show",
        "git_stash_apply",
        "git_stash_drop",
        "git_stash_list",
        "git_stash_pop",
        "git_stash_push",
        "git_status",
        "git_tag_create",
        "git_tag_delete",
        "git_tag_list",
        "web_fetch",
        "logs_grep",
        "logs_tail",
        "mcp_call",
        "memory_search",
        "tool_search",
        "tool_describe",
        "skill_load",
        "bash",
        "shell",
        "run_script",
        "workflow_get_catalog",
        "workflow_start",
        "workflow_get_status",
        "workflow_cancel",
        "eva_workspace_read_file",
        "eva_workspace_write_file",
        "eva_workspace_run_command",
        "eva_workspace_git_status",
        "eva_workspace_git_diff",
        "eva_workspace_git_commit",
        "eva_workspace_git_push",
    ] {
        assert!(
            tools.iter().any(|tool| tool.name == name),
            "missing tool {name}"
        );
    }
    for name in ["tool_search", "tool_describe", "skill_load"] {
        assert!(
            tools.iter().any(|tool| tool.name == name),
            "missing meta tool {name}"
        );
    }
}

#[test]
fn all_registered_builtin_schemas_are_valid_explicit_and_action_free() {
    let registry = ToolRegistry::bootstrap();
    let stub_schema = serde_json::json!({
        "type": "object",
        "properties": {
            "input": {
                "type": "object",
                "description": "Tool-specific structured input"
            }
        },
        "required": [],
        "additionalProperties": false
    });
    for manifest in registry.manifests() {
        manifest
            .validate()
            .unwrap_or_else(|error| panic!("manifest {} invalid: {error}", manifest.tool_id));
        assert_ne!(
            manifest.input_schema, stub_schema,
            "tool {} still uses the generic input stub schema",
            manifest.tool_id
        );
        assert_eq!(
            manifest
                .input_schema
                .get("additionalProperties")
                .and_then(serde_json::Value::as_bool),
            Some(false),
            "tool {} must reject unknown fields",
            manifest.tool_id
        );
        let requires_action = manifest
            .input_schema
            .get("required")
            .and_then(serde_json::Value::as_array)
            .is_some_and(|items| items.iter().any(|item| item.as_str() == Some("action")));
        assert!(
            !requires_action,
            "tool {} must not require an `action` discriminator field",
            manifest.tool_id
        );
    }
}

#[test]
fn parallel_calls_complete_independently() {
    run_async_test_with_large_stack(parallel_calls_complete_independently_inner());
}

async fn parallel_calls_complete_independently_inner() {
    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::write(dir.path().join("a.txt"), "a").expect("write a");
    std::fs::write(dir.path().join("b.txt"), "b").expect("write b");
    let registry = ToolRegistry::bootstrap();
    let context = ToolContext {
        workspace_root: dir.path().to_path_buf(),
        task_id: Uuid::nil(),
        session_id: None,
        progress_tx: None,
        eva_workspace_root: None,
        self_development_profile: None,
        agent_depth: 1,
        self_development_test_gate: std::sync::Arc::new(tokio::sync::Mutex::new(
            crate::tools::self_development::TestGate::default(),
        )),
    };
    let results = registry
        .execute_parallel(
            &context,
            vec![
                ("read".into(), serde_json::json!({"path":"a.txt"})),
                ("read".into(), serde_json::json!({"path":"b.txt"})),
            ],
            tokio_util::sync::CancellationToken::new(),
        )
        .await;
    assert_eq!(results.len(), 2);
    assert!(results.iter().all(Result::is_ok));
}

#[test]
fn cancellation_stops_call() {
    run_async_test_with_large_stack(cancellation_stops_call_inner());
}

async fn cancellation_stops_call_inner() {
    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::write(dir.path().join("a.txt"), "a").expect("write");
    let permissions = PermissionEngine::new();
    permissions
        .set_mode(
            evohime_permissions::Permission::ShellExecute,
            evohime_permissions::PermissionMode::Allow,
        )
        .await;
    let registry = ToolRegistry::bootstrap_with_permissions(permissions);
    let context = ToolContext {
        workspace_root: dir.path().to_path_buf(),
        task_id: Uuid::nil(),
        session_id: None,
        progress_tx: None,
        eva_workspace_root: None,
        self_development_profile: None,
        agent_depth: 1,
        self_development_test_gate: std::sync::Arc::new(tokio::sync::Mutex::new(
            crate::tools::self_development::TestGate::default(),
        )),
    };
    let token = tokio_util::sync::CancellationToken::new();
    token.cancel();
    let result = registry
        .execute_cancellable(&context, "read", serde_json::json!({"path":"a.txt"}), token)
        .await;
    assert!(matches!(result, Err(ToolError::Execution(message)) if message == "tool cancelled"));
}

#[test]
fn cancellation_propagates_into_shell_execution() {
    std::thread::Builder::new()
        .name("evohime-shell-cancellation-test".into())
        .stack_size(32 * 1024 * 1024)
        .spawn(|| {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("test runtime builds")
                .block_on(cancellation_propagates_into_shell_execution_inner());
        })
        .expect("test thread starts")
        .join()
        .expect("test thread completes");
}

async fn cancellation_propagates_into_shell_execution_inner() {
    let dir = tempfile::tempdir().expect("tempdir");
    let permissions = PermissionEngine::new();
    permissions
        .set_mode(
            evohime_permissions::Permission::ShellExecute,
            evohime_permissions::PermissionMode::Allow,
        )
        .await;
    let registry = ToolRegistry::bootstrap_with_permissions(permissions);
    let context = ToolContext {
        workspace_root: dir.path().to_path_buf(),
        task_id: Uuid::nil(),
        session_id: None,
        progress_tx: None,
        eva_workspace_root: None,
        self_development_profile: None,
        agent_depth: 1,
        self_development_test_gate: std::sync::Arc::new(tokio::sync::Mutex::new(
            crate::tools::self_development::TestGate::default(),
        )),
    };
    let token = CancellationToken::new();
    let (program, args) = if cfg!(windows) {
        ("ping", vec!["-n", "5", "127.0.0.1"])
    } else {
        ("sleep", vec!["2"])
    };
    let handle = tokio::spawn({
        let registry = registry.clone();
        let context = context.clone();
        let token = token.clone();
        async move {
            registry
                .execute_cancellable(
                    &context,
                    "bash",
                    serde_json::json!({"program":program,"args":args}),
                    token,
                )
                .await
        }
    });
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    token.cancel();
    let result = handle.await.expect("task join");
    assert!(matches!(result, Err(ToolError::Execution(message)) if message == "tool cancelled"));
}

#[test]
fn cancellation_stops_non_shell_tool_in_parallel_execution() {
    run_async_test_with_large_stack(
        cancellation_stops_non_shell_tool_in_parallel_execution_inner(),
    );
}

async fn cancellation_stops_non_shell_tool_in_parallel_execution_inner() {
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    let _ssrf = crate::ssrf::lock_private_override(Some(true));
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/slow"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_string("late")
                .set_delay(std::time::Duration::from_secs(2)),
        )
        .mount(&server)
        .await;

    let permissions = PermissionEngine::new();
    permissions
        .set_mode(
            evohime_permissions::Permission::BrowserAccess,
            evohime_permissions::PermissionMode::Allow,
        )
        .await;
    let registry = ToolRegistry::bootstrap_with_permissions(permissions);
    let dir = tempfile::tempdir().expect("tempdir");
    let context = ToolContext {
        workspace_root: dir.path().to_path_buf(),
        task_id: Uuid::nil(),
        session_id: None,
        progress_tx: None,
        eva_workspace_root: None,
        self_development_profile: None,
        agent_depth: 1,
        self_development_test_gate: std::sync::Arc::new(tokio::sync::Mutex::new(
            crate::tools::self_development::TestGate::default(),
        )),
    };
    let token = CancellationToken::new();
    let cancel = token.clone();
    let handle = tokio::spawn(async move {
        registry
            .execute_parallel(
                &context,
                vec![(
                    "browser_open_page".into(),
                    serde_json::json!({ "url": format!("{}/slow", server.uri()) }),
                )],
                token,
            )
            .await
    });

    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    cancel.cancel();
    let results = handle.await.expect("parallel task");
    assert!(matches!(
        results.as_slice(),
        [Err(ToolError::Execution(message))] if message == "tool cancelled"
    ));
}

#[test]
fn registry_dispatches_browser_open_page_when_allowed() {
    run_async_test_with_large_stack(registry_dispatches_browser_open_page_when_allowed_inner());
}

async fn registry_dispatches_browser_open_page_when_allowed_inner() {
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    let _ssrf = crate::ssrf::lock_private_override(Some(true));
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/page"))
        .respond_with(ResponseTemplate::new(200).set_body_string(
            "<html><head><title>Hi</title></head><body><p>hello registry</p></body></html>",
        ))
        .mount(&server)
        .await;

    let permissions = PermissionEngine::new();
    permissions
        .set_mode(
            evohime_permissions::Permission::BrowserAccess,
            evohime_permissions::PermissionMode::Allow,
        )
        .await;
    let registry = ToolRegistry::bootstrap_with_permissions(permissions);
    let dir = tempfile::tempdir().expect("tempdir");
    let context = ToolContext {
        workspace_root: dir.path().to_path_buf(),
        task_id: Uuid::nil(),
        session_id: None,
        progress_tx: None,
        eva_workspace_root: None,
        self_development_profile: None,
        agent_depth: 1,
        self_development_test_gate: std::sync::Arc::new(tokio::sync::Mutex::new(
            crate::tools::self_development::TestGate::default(),
        )),
    };
    let result = registry
        .execute(
            &context,
            "browser_open_page",
            serde_json::json!({ "url": format!("{}/page", server.uri()) }),
        )
        .await
        .expect("browser_open_page should dispatch");
    assert!(result.output.to_lowercase().contains("hi") || result.output.contains("hello"));
}

#[test]
fn scope_from_input_prefers_path_then_cwd_then_url() {
    assert_eq!(
        scope_from_input("write", &serde_json::json!({ "path": "src\\main.rs" })),
        "src/main.rs"
    );
    assert_eq!(
        scope_from_input("bash", &serde_json::json!({ "cwd": "scripts" })),
        "scripts"
    );
    assert_eq!(
        scope_from_input(
            "browser_open_page",
            &serde_json::json!({ "url": "https://example.com" })
        ),
        "https://example.com"
    );
    assert_eq!(
        scope_from_input("git_status", &serde_json::json!({})),
        "workspace"
    );
}

#[test]
fn approval_preview_describes_shell_command_without_full_input_dump() {
    let input = serde_json::json!({
        "program": "cargo",
        "args": ["test", "-p", "evohime-core"],
        "cwd": "crates/evohime-core",
        "token": "must-not-be-previewed"
    });
    let preview = approval_preview(
        tools::shell::NAME,
        "crates/evohime-core",
        Some("cargo test -p evohime-core"),
        &input,
    );

    assert_eq!(preview.kind, "command");
    assert_eq!(preview.cwd.as_deref(), Some("crates/evohime-core"));
    assert_eq!(
        preview.command.as_deref(),
        Some("cargo test -p evohime-core")
    );
    assert!(preview.details.is_none());
}

#[test]
fn approval_preview_bounds_patch_details() {
    let input = serde_json::json!({
        "path": "src/lib.rs",
        "patch": "x".repeat(MAX_APPROVAL_PREVIEW_DETAILS + 32)
    });
    let preview = approval_preview(tools::patch::NAME, "src/lib.rs", None, &input);

    assert_eq!(preview.kind, "diff");
    assert!(preview.truncated);
    assert!(preview
        .details
        .as_deref()
        .is_some_and(|details| { details.len() <= MAX_APPROVAL_PREVIEW_DETAILS + 32 }));
}

#[test]
fn policy_denies_shell_subject_after_cd_prefix_is_resolved() {
    run_async_test_with_large_stack(
        policy_denies_shell_subject_after_cd_prefix_is_resolved_inner(),
    );
}

async fn policy_denies_shell_subject_after_cd_prefix_is_resolved_inner() {
    let permissions = evohime_permissions::PermissionEngine::new();
    permissions
        .set_policy_rules(evohime_permissions::PolicyRuleSet::new(vec![
            evohime_permissions::PolicyRule {
                permission: evohime_permissions::Permission::ShellExecute,
                pattern: "rm *".into(),
                mode: evohime_permissions::PermissionMode::Deny,
            },
        ]))
        .await;
    let registry = ToolRegistry::bootstrap_with_permissions(permissions);
    let dir = tempfile::tempdir().expect("workspace");
    let context = ToolContext {
        workspace_root: dir.path().to_path_buf(),
        task_id: Uuid::nil(),
        session_id: None,
        progress_tx: None,
        eva_workspace_root: None,
        self_development_profile: None,
        agent_depth: 1,
        self_development_test_gate: std::sync::Arc::new(tokio::sync::Mutex::new(
            crate::tools::self_development::TestGate::default(),
        )),
    };
    let error = registry
        .execute(
            &context,
            "bash",
            serde_json::json!({"command": "cd nested && rm -rf target"}),
        )
        .await
        .expect_err("policy deny must happen before approval or spawn");
    assert!(matches!(
        error,
        ToolError::PermissionDenied(Permission::ShellExecute)
    ));
}

#[test]
fn policy_denies_canonical_path_despite_relative_alias() {
    run_async_test_with_large_stack(policy_denies_canonical_path_despite_relative_alias_inner());
}

async fn policy_denies_canonical_path_despite_relative_alias_inner() {
    let permissions = evohime_permissions::PermissionEngine::new();
    let dir = tempfile::tempdir().expect("workspace");
    std::fs::create_dir(dir.path().join("secrets")).expect("secrets directory");
    std::fs::write(dir.path().join("secrets/token.txt"), "secret").expect("secret file");
    let canonical_root = dir.path().canonicalize().expect("canonical workspace");
    let canonical_pattern = format!("{}/secrets/*", canonical_root.display()).replace('\\', "/");
    let canonical_pattern = canonical_pattern
        .strip_prefix("//?/")
        .unwrap_or(&canonical_pattern)
        .to_string();
    permissions
        .set_policy_rules(evohime_permissions::PolicyRuleSet::new(vec![
            evohime_permissions::PolicyRule {
                permission: evohime_permissions::Permission::FilesystemRead,
                pattern: canonical_pattern,
                mode: evohime_permissions::PermissionMode::Deny,
            },
        ]))
        .await;
    let registry = ToolRegistry::bootstrap_with_permissions(permissions);
    let context = ToolContext {
        workspace_root: dir.path().to_path_buf(),
        task_id: Uuid::nil(),
        session_id: None,
        progress_tx: None,
        eva_workspace_root: None,
        self_development_profile: None,
        agent_depth: 1,
        self_development_test_gate: std::sync::Arc::new(tokio::sync::Mutex::new(
            crate::tools::self_development::TestGate::default(),
        )),
    };

    let error = registry
        .execute(
            &context,
            "read",
            serde_json::json!({ "path": "secrets/../secrets/token.txt" }),
        )
        .await
        .expect_err("canonical hard deny must happen before read");
    assert!(matches!(
        error,
        ToolError::PermissionDenied(Permission::FilesystemRead)
    ));
}

#[test]
fn policy_uses_a_separate_subject_for_git_push() {
    run_async_test_with_large_stack(policy_uses_a_separate_subject_for_git_push_inner());
}

async fn policy_uses_a_separate_subject_for_git_push_inner() {
    let permissions = evohime_permissions::PermissionEngine::new();
    permissions
        .set_policy_rules(evohime_permissions::PolicyRuleSet::new(vec![
            evohime_permissions::PolicyRule {
                permission: evohime_permissions::Permission::GitWrite,
                pattern: "git push*".into(),
                mode: evohime_permissions::PermissionMode::Deny,
            },
        ]))
        .await;
    let registry = ToolRegistry::bootstrap_with_permissions(permissions);
    let dir = tempfile::tempdir().expect("workspace");
    let context = ToolContext {
        workspace_root: dir.path().to_path_buf(),
        task_id: Uuid::nil(),
        session_id: None,
        progress_tx: None,
        eva_workspace_root: None,
        self_development_profile: None,
        agent_depth: 1,
        self_development_test_gate: std::sync::Arc::new(tokio::sync::Mutex::new(
            crate::tools::self_development::TestGate::default(),
        )),
    };
    let error = registry
        .execute(
            &context,
            "git_push",
            serde_json::json!({"remote": "origin", "branch": "main"}),
        )
        .await
        .expect_err("git subject policy must deny before git runs");
    assert!(matches!(
        error,
        ToolError::PermissionDenied(Permission::GitWrite)
    ));
}

#[test]
fn ask_mode_creates_scoped_approval() {
    run_async_test_with_large_stack(ask_mode_creates_scoped_approval_inner());
}

async fn ask_mode_creates_scoped_approval_inner() {
    let permissions = PermissionEngine::new();
    permissions
        .set_mode(
            evohime_permissions::Permission::FilesystemWrite,
            evohime_permissions::PermissionMode::Ask,
        )
        .await;
    let registry = ToolRegistry::bootstrap_with_permissions(permissions);
    let dir = tempfile::tempdir().expect("tempdir");
    let session_id = Uuid::new_v4();
    let context = ToolContext {
        workspace_root: dir.path().to_path_buf(),
        task_id: Uuid::nil(),
        session_id: Some(session_id),
        progress_tx: None,
        eva_workspace_root: None,
        self_development_profile: None,
        agent_depth: 1,
        self_development_test_gate: std::sync::Arc::new(tokio::sync::Mutex::new(
            crate::tools::self_development::TestGate::default(),
        )),
    };
    let err = registry
        .execute(
            &context,
            "write",
            serde_json::json!({ "path": "notes/todo.txt", "content": "x" }),
        )
        .await
        .expect_err("ask mode should require approval");
    match err {
        ToolError::NeedsApproval(details) => {
            assert_eq!(details.scope, "notes/todo.txt");
        }
        other => panic!("expected NeedsApproval, got {other:?}"),
    }
}

#[test]
fn approval_is_bound_to_exact_call_and_rechecks_deny() {
    run_async_test_with_large_stack(approval_is_bound_to_exact_call_and_rechecks_deny_inner());
}

async fn approval_is_bound_to_exact_call_and_rechecks_deny_inner() {
    let permissions = PermissionEngine::new();
    permissions
        .set_mode(
            evohime_permissions::Permission::FilesystemWrite,
            evohime_permissions::PermissionMode::Ask,
        )
        .await;
    let registry = ToolRegistry::bootstrap_with_permissions(permissions.clone());
    let dir = tempfile::tempdir().expect("tempdir");
    let context = ToolContext {
        workspace_root: dir.path().to_path_buf(),
        task_id: Uuid::new_v4(),
        session_id: Some(Uuid::new_v4()),
        progress_tx: None,
        eva_workspace_root: None,
        self_development_profile: None,
        agent_depth: 1,
        self_development_test_gate: std::sync::Arc::new(tokio::sync::Mutex::new(
            crate::tools::self_development::TestGate::default(),
        )),
    };
    let original = serde_json::json!({
        "path": "notes/todo.txt",
        "content": "approved"
    });
    let approval_id = match registry
        .execute(&context, "write", original.clone())
        .await
        .expect_err("ask mode should require approval")
    {
        ToolError::NeedsApproval(details) => details.approval_id,
        other => panic!("expected NeedsApproval, got {other:?}"),
    };
    permissions
        .resolve(approval_id, true)
        .await
        .expect("granted");

    let changed = serde_json::json!({
        "path": "notes/todo.txt",
        "content": "tampered"
    });
    assert!(matches!(
        registry
            .execute_after_approval(
                &context,
                "write",
                changed,
                approval_id,
                CancellationToken::new(),
            )
            .await,
        Err(ToolError::ApprovalMismatch)
    ));
    assert!(!dir.path().join("notes/todo.txt").exists());

    permissions
        .set_mode(
            evohime_permissions::Permission::FilesystemWrite,
            evohime_permissions::PermissionMode::Deny,
        )
        .await;
    assert!(matches!(
        registry
            .execute_after_approval(
                &context,
                "write",
                original,
                approval_id,
                CancellationToken::new(),
            )
            .await,
        Err(ToolError::PermissionDenied(
            evohime_permissions::Permission::FilesystemWrite
        ))
    ));
    assert!(!dir.path().join("notes/todo.txt").exists());
}

#[test]
fn denied_approval_is_rejected_when_rechecked() {
    run_async_test_with_large_stack(denied_approval_is_rejected_when_rechecked_inner());
}

async fn denied_approval_is_rejected_when_rechecked_inner() {
    let permissions = PermissionEngine::new();
    let input = serde_json::json!({ "path": "notes/todo.txt", "content": "x" });
    let request = permissions
        .create_approval_scoped_for_call(
            Uuid::new_v4(),
            None,
            "write",
            evohime_permissions::Permission::FilesystemWrite,
            "notes/todo.txt",
            &input,
        )
        .await;
    permissions
        .resolve(request.id, false)
        .await
        .expect("denied");
    let registry = ToolRegistry::bootstrap_with_permissions(permissions);
    let dir = tempfile::tempdir().expect("tempdir");
    let context = ToolContext {
        workspace_root: dir.path().to_path_buf(),
        task_id: request.task_id,
        session_id: request.session_id,
        progress_tx: None,
        eva_workspace_root: None,
        self_development_profile: None,
        agent_depth: 1,
        self_development_test_gate: std::sync::Arc::new(tokio::sync::Mutex::new(
            crate::tools::self_development::TestGate::default(),
        )),
    };

    assert!(matches!(
        registry
            .execute_after_approval(
                &context,
                "write",
                input,
                request.id,
                CancellationToken::new(),
            )
            .await,
        Err(ToolError::ApprovalDenied)
    ));
    assert!(!dir.path().join("notes/todo.txt").exists());
}

#[test]
fn granted_approval_is_consumed_before_execution_and_cannot_replay() {
    run_async_test_with_large_stack(
        granted_approval_is_consumed_before_execution_and_cannot_replay_inner(),
    );
}

async fn granted_approval_is_consumed_before_execution_and_cannot_replay_inner() {
    let permissions = PermissionEngine::new();
    permissions
        .set_mode(
            evohime_permissions::Permission::FilesystemWrite,
            evohime_permissions::PermissionMode::Ask,
        )
        .await;
    let registry = ToolRegistry::bootstrap_with_permissions(permissions.clone());
    let dir = tempfile::tempdir().expect("tempdir");
    let context = ToolContext {
        workspace_root: dir.path().to_path_buf(),
        task_id: Uuid::new_v4(),
        session_id: Some(Uuid::new_v4()),
        progress_tx: None,
        eva_workspace_root: None,
        self_development_profile: None,
        agent_depth: 1,
        self_development_test_gate: std::sync::Arc::new(tokio::sync::Mutex::new(
            crate::tools::self_development::TestGate::default(),
        )),
    };
    let input = serde_json::json!({
        "path": "notes/once.txt",
        "content": "written once"
    });
    let approval_id = match registry
        .execute(&context, "write", input.clone())
        .await
        .expect_err("ask mode should require approval")
    {
        ToolError::NeedsApproval(details) => details.approval_id,
        other => panic!("expected NeedsApproval, got {other:?}"),
    };
    permissions
        .resolve(approval_id, true)
        .await
        .expect("granted");

    let (first, second) = tokio::join!(
        registry.execute_after_approval(
            &context,
            "write",
            input.clone(),
            approval_id,
            CancellationToken::new(),
        ),
        registry.execute_after_approval(
            &context,
            "write",
            input,
            approval_id,
            CancellationToken::new(),
        )
    );
    let results = [first, second];
    assert_eq!(
        results.iter().filter(|result| result.is_ok()).count(),
        1,
        "one-shot approval must allow exactly one concurrent execution"
    );
    assert_eq!(
        results
            .iter()
            .filter(|result| matches!(result, Err(ToolError::ApprovalMismatch)))
            .count(),
        1,
        "replay must be rejected as an approval mismatch"
    );
    assert_eq!(
        std::fs::read_to_string(dir.path().join("notes/once.txt")).expect("written file"),
        "written once"
    );
}

#[test]
fn post_approval_path_revalidates_patch_input() {
    run_async_test_with_large_stack(post_approval_path_revalidates_patch_input_inner());
}

async fn post_approval_path_revalidates_patch_input_inner() {
    let permissions = PermissionEngine::new();
    let task_id = Uuid::new_v4();
    let malformed = serde_json::json!({ "path": "notes/todo.txt" });
    let request = permissions
        .create_approval_scoped_for_call(
            task_id,
            None,
            "edit",
            evohime_permissions::Permission::FilesystemWrite,
            "notes/todo.txt",
            &malformed,
        )
        .await;
    permissions
        .resolve(request.id, true)
        .await
        .expect("approval grants");
    let registry = ToolRegistry::bootstrap_with_permissions(permissions);
    let dir = tempfile::tempdir().expect("tempdir");
    let context = ToolContext {
        workspace_root: dir.path().to_path_buf(),
        task_id,
        session_id: None,
        progress_tx: None,
        eva_workspace_root: None,
        self_development_profile: None,
        agent_depth: 1,
        self_development_test_gate: std::sync::Arc::new(tokio::sync::Mutex::new(
            crate::tools::self_development::TestGate::default(),
        )),
    };

    assert!(matches!(
        registry
            .execute_after_approval(
                &context,
                "edit",
                malformed,
                request.id,
                CancellationToken::new(),
            )
            .await,
        Err(ToolError::InvalidInput { .. })
    ));
}

#[test]
fn oversized_patch_is_rejected_before_approval() {
    run_async_test_with_large_stack(oversized_patch_is_rejected_before_approval_inner());
}

async fn oversized_patch_is_rejected_before_approval_inner() {
    let permissions = PermissionEngine::new();
    permissions
        .set_mode(
            evohime_permissions::Permission::FilesystemWrite,
            evohime_permissions::PermissionMode::Ask,
        )
        .await;
    let registry = ToolRegistry::bootstrap_with_permissions(permissions);
    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::write(dir.path().join("file.txt"), "old\n").expect("write fixture");
    let context = ToolContext {
        workspace_root: dir.path().to_path_buf(),
        task_id: Uuid::nil(),
        session_id: Some(Uuid::new_v4()),
        progress_tx: None,
        eva_workspace_root: None,
        self_development_profile: None,
        agent_depth: 1,
        self_development_test_gate: std::sync::Arc::new(tokio::sync::Mutex::new(
            crate::tools::self_development::TestGate::default(),
        )),
    };

    let error = registry
        .execute(
            &context,
            "edit",
            serde_json::json!({
                "path": "file.txt",
                "patch": "a".repeat(tools::patch::MAX_PATCH_BYTES + 1)
            }),
        )
        .await
        .expect_err("preflight must reject oversized input");

    assert!(matches!(error, ToolError::InvalidInput { .. }));
}

#[test]
fn every_registered_tool_has_a_valid_non_permissive_manifest() {
    let registry = ToolRegistry::bootstrap();
    assert!(registry.list().len() >= 50);
    for manifest in registry.manifests() {
        manifest.validate().expect("registered manifest validates");
        assert_ne!(
            manifest.input_schema.get("additionalProperties"),
            Some(&serde_json::Value::Bool(true))
        );
        assert!(!manifest.canonical_hash().unwrap().is_empty());
    }
}

struct StubKernelHost {
    calls: std::sync::atomic::AtomicUsize,
}

impl crate::KernelHost for StubKernelHost {
    fn execute<'a>(
        &'a self,
        _task: crate::KernelTaskBinding,
        request: crate::KernelToolRequest,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<
                    Output = Result<crate::KernelToolResult, crate::KernelToolError>,
                > + Send
                + 'a,
        >,
    > {
        let calls = &self.calls;
        Box::pin(async move {
            calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(crate::KernelToolResult {
                kernel_id: "kernel-test".into(),
                inline_result: Some(
                    format!("{{\"op\":\"{}\"}}", request.operation.as_str()).into_bytes(),
                ),
                object_ref: None,
                sensitivity: "public".into(),
                provenance: "test".into(),
            })
        })
    }
}

#[test]
fn run_analysis_is_declared_once_with_a_closed_manifest() {
    let registry = ToolRegistry::bootstrap();
    let registered = registry
        .list()
        .into_iter()
        .filter(|tool| tool.name == "run_analysis")
        .count();
    assert_eq!(registered, 1, "run_analysis must be declared exactly once");

    let manifest = registry
        .manifest_for("run_analysis")
        .expect("run_analysis has a manifest");
    manifest
        .validate()
        .expect("run_analysis manifest validates");
    assert_eq!(manifest.capability_class, "local_computation");
    assert_eq!(manifest.side_effect, crate::SideEffectClass::ReadOnly);
    assert_eq!(manifest.approval, crate::ApprovalMode::Never);
    assert_eq!(manifest.workspace_scope, "task");
    assert!(manifest.required_permissions.is_empty());
    assert!(manifest.network_domains.is_empty());
    assert!(manifest.secret_references.is_empty());
    assert_eq!(
        manifest.input_schema.get("additionalProperties"),
        Some(&serde_json::Value::Bool(false))
    );
    let properties = manifest.input_schema["properties"]
        .as_object()
        .expect("run_analysis schema declares properties");
    assert!(
        !properties.contains_key("input"),
        "run_analysis must not fall back to the generic input stub"
    );
}

#[test]
fn workflow_mutation_tools_are_marked_mutating_in_the_manifest() {
    let registry = ToolRegistry::bootstrap();

    for name in ["workflow_start", "workflow_cancel"] {
        let manifest = registry.manifest_for(name).expect("workflow manifest");
        assert_eq!(manifest.side_effect, crate::SideEffectClass::Mutating);
        assert_eq!(manifest.workspace_scope, "task");
        assert_eq!(manifest.approval, crate::ApprovalMode::Never);
        assert!(
            manifest
                .description
                .contains("Core validates and authorizes"),
            "{name} must explain that Core authorizes the mutation"
        );
    }
}

#[test]
fn registry_without_kernel_host_fails_closed() {
    run_async_test_with_large_stack(async {
        let registry = ToolRegistry::bootstrap();
        assert!(registry.kernel_host().is_none());
        let dir = tempfile::tempdir().expect("tempdir");
        let context = ToolContext {
            workspace_root: dir.path().to_path_buf(),
            task_id: Uuid::nil(),
            session_id: None,
            progress_tx: None,
            eva_workspace_root: None,
            self_development_profile: None,
            agent_depth: 1,
            self_development_test_gate: std::sync::Arc::new(tokio::sync::Mutex::new(
                crate::tools::self_development::TestGate::default(),
            )),
        };
        let error = registry
            .execute(
                &context,
                "run_analysis",
                serde_json::json!({"operation": "json_parse", "args": "{}"}),
            )
            .await
            .expect_err("call without a kernel host must fail closed");
        match error {
            ToolError::Execution(message) => {
                assert_eq!(message, crate::kernel_host::KERNEL_UNAVAILABLE)
            }
            other => panic!("unexpected error: {other:?}"),
        }
    });
}

#[test]
fn kernel_host_survives_clone_and_receives_task_binding() {
    run_async_test_with_large_stack(async {
        let host = std::sync::Arc::new(StubKernelHost {
            calls: std::sync::atomic::AtomicUsize::new(0),
        });
        let registry = ToolRegistry::bootstrap().with_kernel_host(host.clone());
        let cloned = registry.clone();
        assert!(cloned.kernel_host().is_some());

        let dir = tempfile::tempdir().expect("tempdir");
        let task_id = Uuid::new_v4();
        let context = ToolContext {
            workspace_root: dir.path().to_path_buf(),
            task_id,
            session_id: None,
            progress_tx: None,
            eva_workspace_root: None,
            self_development_profile: None,
            agent_depth: 1,
            self_development_test_gate: std::sync::Arc::new(tokio::sync::Mutex::new(
                crate::tools::self_development::TestGate::default(),
            )),
        };
        let result = cloned
            .execute(
                &context,
                "run_analysis",
                serde_json::json!({"operation": "csv_summary", "args": "a,b\n1,2\n"}),
            )
            .await
            .expect("delegated kernel call succeeds");
        assert_eq!(result.structured["kernel_id"], "kernel-test");
        assert_eq!(result.structured["operation"], "csv_summary");
        assert_eq!(
            host.calls.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "the cloned registry must keep sharing the same host"
        );
    });
}

#[test]
fn run_analysis_rejects_invalid_shape_before_reaching_the_host() {
    run_async_test_with_large_stack(async {
        let host = std::sync::Arc::new(StubKernelHost {
            calls: std::sync::atomic::AtomicUsize::new(0),
        });
        let registry = ToolRegistry::bootstrap().with_kernel_host(host.clone());
        let dir = tempfile::tempdir().expect("tempdir");
        let context = ToolContext {
            workspace_root: dir.path().to_path_buf(),
            task_id: Uuid::nil(),
            session_id: None,
            progress_tx: None,
            eva_workspace_root: None,
            self_development_profile: None,
            agent_depth: 1,
            self_development_test_gate: std::sync::Arc::new(tokio::sync::Mutex::new(
                crate::tools::self_development::TestGate::default(),
            )),
        };
        let error = registry
            .execute(
                &context,
                "run_analysis",
                serde_json::json!({"operation": "filesystem"}),
            )
            .await
            .expect_err("unknown operation is rejected");
        assert!(matches!(error, ToolError::InvalidInput { .. }));
        assert_eq!(host.calls.load(std::sync::atomic::Ordering::SeqCst), 0);
    });
}

fn test_context(workspace: &std::path::Path) -> ToolContext {
    ToolContext {
        workspace_root: workspace.to_path_buf(),
        task_id: Uuid::nil(),
        session_id: None,
        progress_tx: None,
        eva_workspace_root: None,
        self_development_profile: None,
        agent_depth: 1,
        self_development_test_gate: std::sync::Arc::new(tokio::sync::Mutex::new(
            crate::tools::self_development::TestGate::default(),
        )),
    }
}

#[test]
fn post_approval_path_reaches_every_policy_dispatch_arm() {
    run_async_test_with_large_stack(async {
        let registry = ToolRegistry::bootstrap();
        let dir = tempfile::tempdir().expect("workspace");
        let context = test_context(dir.path());

        // `workflow_get_catalog` is allowed by policy but its adapter deliberately
        // refuses outside the Core workflow runtime. Before the shared
        // dispatcher the post-approval table had no workflow arm, so the same
        // call surfaced as `UnknownTool` and the model could not recover.
        let error = registry
            .execute_after_durable_approval(
                &context,
                "workflow_get_catalog",
                serde_json::json!({}),
                tokio_util::sync::CancellationToken::new(),
            )
            .await
            .expect_err("the workflow adapter cannot run without Core");
        assert!(
            !matches!(error, ToolError::UnknownTool(_)),
            "workflow call must reach the adapter, got {error:?}"
        );

        // Read-only git tools were the other arm missing from the
        // approval-flavoured table. Outside a repository the adapter still
        // reports its own failure, not an unknown tool.
        let error = registry
            .execute_after_durable_approval(
                &context,
                "git_list_changed_files",
                serde_json::json!({}),
                tokio_util::sync::CancellationToken::new(),
            )
            .await
            .expect_err("the temporary workspace is not a git repository");
        assert!(
            !matches!(error, ToolError::UnknownTool(_)),
            "git read call must reach the adapter, got {error:?}"
        );
    });
}

#[test]
fn run_script_preview_shows_the_exact_interpreter_invocation() {
    let preview = approval_preview(
        "run_script",
        "workspace",
        None,
        &serde_json::json!({
            "interpreter": "python",
            "script": "tools/check.py",
            "args": ["--fast"]
        }),
    );
    assert_eq!(preview.kind, "command");
    assert_eq!(
        preview.command.as_deref(),
        Some("python tools/check.py --fast")
    );
    assert_eq!(preview.path.as_deref(), Some("tools/check.py"));
}

#[test]
fn shell_preview_shows_the_whole_command_line_as_details() {
    let command = "Get-ChildItem -Recurse\n| Measure-Object\n| Select-Object -ExpandProperty Count";
    let preview = approval_preview(
        "shell",
        "crates/evohime-core",
        Some(command),
        &serde_json::json!({
            "command": command,
            "cwd": "crates/evohime-core"
        }),
    );

    assert_eq!(preview.kind, "command");
    assert_eq!(preview.cwd.as_deref(), Some("crates/evohime-core"));
    assert_eq!(preview.details.as_deref(), Some(command));
    assert!(preview.command.is_none());
    assert!(!preview.truncated);
}

#[test]
fn shell_preview_is_bounded_for_oversized_commands() {
    let command = "x".repeat(MAX_APPROVAL_PREVIEW_DETAILS + 32);
    let preview = approval_preview(
        "shell",
        "workspace",
        Some(command.as_str()),
        &serde_json::json!({ "command": command }),
    );

    assert!(preview.truncated);
    assert!(preview
        .details
        .as_deref()
        .is_some_and(|details| { details.len() <= MAX_APPROVAL_PREVIEW_DETAILS + 32 }));
}

#[test]
fn shell_policy_rule_matches_the_command_line_subject() {
    run_async_test_with_large_stack(shell_policy_rule_matches_the_command_line_subject_inner());
}

async fn shell_policy_rule_matches_the_command_line_subject_inner() {
    let permissions = evohime_permissions::PermissionEngine::new();
    permissions
        .set_policy_rules(evohime_permissions::PolicyRuleSet::new(vec![
            evohime_permissions::PolicyRule {
                permission: evohime_permissions::Permission::ShellExecute,
                pattern: "Remove-Item *".into(),
                mode: evohime_permissions::PermissionMode::Deny,
            },
        ]))
        .await;
    let registry = ToolRegistry::bootstrap_with_permissions(permissions);
    let dir = tempfile::tempdir().expect("workspace");
    let context = test_context(dir.path());
    let error = registry
        .execute(
            &context,
            "shell",
            serde_json::json!({ "command": "Remove-Item -Recurse -Force build" }),
        )
        .await
        .expect_err("policy deny must happen before approval or spawn");

    assert!(matches!(
        error,
        ToolError::PermissionDenied(Permission::ShellExecute)
    ));
}

#[test]
fn shell_policy_rules_apply_to_every_chained_statement() {
    run_async_test_with_large_stack(shell_policy_rules_apply_to_every_chained_statement_inner());
}

async fn shell_policy_rules_apply_to_every_chained_statement_inner() {
    let permissions = evohime_permissions::PermissionEngine::new();
    permissions
        .set_policy_rules(evohime_permissions::PolicyRuleSet::new(vec![
            evohime_permissions::PolicyRule {
                permission: evohime_permissions::Permission::ShellExecute,
                pattern: "cargo *".into(),
                mode: evohime_permissions::PermissionMode::Allow,
            },
            evohime_permissions::PolicyRule {
                permission: evohime_permissions::Permission::ShellExecute,
                pattern: "Remove-Item *".into(),
                mode: evohime_permissions::PermissionMode::Deny,
            },
        ]))
        .await;
    let registry = ToolRegistry::bootstrap_with_permissions(permissions);
    let dir = tempfile::tempdir().expect("workspace");
    let context = test_context(dir.path());

    // A rule written for one program allows that program alone.
    let allowed = registry
        .preflight(
            &context,
            "shell",
            &serde_json::json!({ "command": "cargo test" }),
        )
        .await
        .expect("preflight resolves");
    assert!(
        matches!(allowed, ToolPreflightDecision::Allowed { .. }),
        "{allowed:?}"
    );

    // Chaining a second statement behind it must not inherit the allowance.
    let chained = registry
        .preflight(
            &context,
            "shell",
            &serde_json::json!({ "command": "cargo test; Write-Output done" }),
        )
        .await
        .expect("preflight resolves");
    assert!(
        matches!(chained, ToolPreflightDecision::ApprovalRequired { .. }),
        "{chained:?}"
    );

    // A denied statement is refused wherever it appears in the chain, while
    // separators inside a quoted string do not create statements.
    let denied = registry
        .preflight(
            &context,
            "shell",
            &serde_json::json!({
                "command": "Write-Output \"a; b\"\ncargo test\nRemove-Item -Recurse build"
            }),
        )
        .await
        .expect("preflight resolves");
    assert!(
        matches!(
            denied,
            ToolPreflightDecision::Denied(Permission::ShellExecute)
        ),
        "{denied:?}"
    );
}

#[test]
fn retired_browser_tools_stay_registered_for_legacy_refusal() {
    let registry = ToolRegistry::bootstrap();
    let names = registry.list();
    for name in crate::RETIRED_TOOL_IDS {
        assert!(
            names.iter().any(|tool| tool.name == *name),
            "{name} must stay registered for stored legacy calls"
        );
    }
}

#[test]
fn bootstrap_registers_every_declared_id_exactly_once() {
    let registry = ToolRegistry::bootstrap();
    assert_eq!(registry.registration_count(), crate::BUILTIN_TOOL_COUNT);
    assert_eq!(
        registry.list().len(),
        registry.registration_count(),
        "a replaced registration would make the bootstrap surface smaller than its declaration count"
    );
}

#[test]
fn builtin_manifests_declare_platforms_routes_and_result_envelopes() {
    let registry = ToolRegistry::bootstrap();
    for manifest in registry.manifests() {
        assert!(
            !manifest.platforms.is_empty(),
            "{} declares no host platforms",
            manifest.tool_id
        );
        assert!(
            manifest.supports_platform(crate::HostPlatform::Windows),
            "{} must declare Windows support",
            manifest.tool_id
        );
        assert!(
            !manifest.supports_platform(crate::HostPlatform::Macos),
            "{} must not claim unsupported macOS support",
            manifest.tool_id
        );
        if manifest.tool_id.starts_with("app_") || manifest.tool_id == tools::browser_session::NAME
        {
            assert!(
                !manifest.supports_platform(crate::HostPlatform::Linux),
                "{} must not advertise unsupported Linux desktop execution",
                manifest.tool_id
            );
        } else {
            let linux_declared = manifest.platforms.iter().any(|declaration| {
                declaration.platform == crate::HostPlatform::Linux
                    && !matches!(declaration.support, crate::PlatformSupport::Unsupported)
            });
            assert!(
                linux_declared,
                "{} must declare Linux headless or unverified support",
                manifest.tool_id
            );
        }
        assert_eq!(
            manifest.output_schema["properties"]["output"]["maxLength"],
            serde_json::json!(manifest.output_size_limit),
            "{} output schema must name the enforced bound",
            manifest.tool_id
        );
        assert_eq!(
            manifest.output_schema["required"],
            serde_json::json!(["output", "structured"]),
            "{} output schema must describe the ToolResult envelope",
            manifest.tool_id
        );
        assert!(
            manifest
                .capability_class
                .chars()
                .all(|character| character.is_ascii_lowercase() || character == '_'),
            "{} capability class must be a stable snake_case token, got {}",
            manifest.tool_id,
            manifest.capability_class
        );
    }
}

#[test]
fn builtin_side_effect_and_retry_classifications_are_consistent() {
    let registry = ToolRegistry::bootstrap();
    for manifest in registry.manifests() {
        let has_write_permission = manifest.required_permissions.iter().any(|permission| {
            matches!(
                permission,
                evohime_permissions::Permission::FilesystemWrite
                    | evohime_permissions::Permission::ShellExecute
                    | evohime_permissions::Permission::ScriptExecute
                    | evohime_permissions::Permission::GitWrite
            )
        });
        if manifest.side_effect == crate::SideEffectClass::ReadOnly {
            assert!(
                !has_write_permission,
                "{} is read-only but requires a write permission",
                manifest.tool_id
            );
        }
        if manifest.retry_class == "idempotent" {
            assert_eq!(
                manifest.side_effect,
                crate::SideEffectClass::ReadOnly,
                "{} claims safe retry for a non-read-only effect",
                manifest.tool_id
            );
        }
        if manifest.lifecycle == crate::ToolLifecycleState::Retired {
            assert_eq!(
                manifest.side_effect,
                crate::SideEffectClass::ReadOnly,
                "{} is retired but declares an effect",
                manifest.tool_id
            );
            assert!(
                manifest.required_permissions.is_empty(),
                "{} is retired but still asks for permissions",
                manifest.tool_id
            );
            assert!(
                crate::RETIRED_TOOL_IDS.contains(&manifest.tool_id.as_str()),
                "{} is retired outside the declared legacy list",
                manifest.tool_id
            );
        }
        if manifest.side_effect == crate::SideEffectClass::Network {
            assert_ne!(
                manifest.network_access,
                crate::NetworkAccess::None,
                "{} performs network I/O without declaring its access mode",
                manifest.tool_id
            );
        }
    }
}

#[test]
fn network_tools_declare_how_destinations_are_authorized() {
    let registry = ToolRegistry::bootstrap();
    for (name, expected) in [
        ("web_fetch", crate::NetworkAccess::PolicyAllowlist),
        ("git_fetch", crate::NetworkAccess::PolicyAllowlist),
        ("browser_open_page", crate::NetworkAccess::PolicyAllowlist),
        ("browser_extract", crate::NetworkAccess::PolicyAllowlist),
        ("mcp_call", crate::NetworkAccess::ConfiguredServers),
        ("image_generate", crate::NetworkAccess::ProviderEndpoint),
        ("mcp_discover", crate::NetworkAccess::None),
        ("read", crate::NetworkAccess::None),
    ] {
        let manifest = registry.manifest_for(name).expect("manifest exists");
        assert_eq!(manifest.network_access, expected, "{name}");
        assert!(
            manifest.network_domains.is_empty(),
            "{name} has no fixed domains; policy owns the destination"
        );
    }
}

#[test]
fn registry_diagnostics_separate_available_degraded_and_retired_tools() {
    let registry = ToolRegistry::bootstrap();
    let mut environment =
        crate::AvailabilityEnvironment::for_platform(crate::HostPlatform::Windows, false)
            .with_programs(&[
                "git",
                "cargo",
                "tar",
                "zip",
                "unzip",
                "rg",
                "pwsh",
                "powershell",
                "sh",
                "python",
                "python3",
                "py",
                "node",
            ]);
    environment.kernel_host = false;
    let diagnostics = crate::evaluate_registry(&registry, &environment);

    assert_eq!(diagnostics.registered, crate::BUILTIN_TOOL_COUNT);
    assert_eq!(diagnostics.retired, crate::RETIRED_TOOL_IDS.len());
    assert_eq!(
        diagnostics.active + diagnostics.retired,
        diagnostics.registered,
        "every registered id must be active or explicitly retired"
    );
    assert!(
        diagnostics.unavailable.contains(&"run_analysis".to_owned()),
        "missing kernel host must surface as an unavailable tool"
    );
    assert!(
        !diagnostics
            .unavailable
            .iter()
            .any(|tool| crate::RETIRED_TOOL_IDS.contains(&tool.as_str())),
        "retired ids must not be reported as unavailable active tools"
    );
    assert!(diagnostics
        .tools
        .iter()
        .find(|tool| tool.tool_id == "browser_session_read")
        .is_some_and(|tool| tool.status == crate::ToolAvailabilityStatus::Retired));
}

#[test]
fn registry_diagnostics_mark_core_gateway_tools_unavailable_outside_core() {
    let registry = ToolRegistry::bootstrap();
    let mut environment =
        crate::AvailabilityEnvironment::for_platform(crate::HostPlatform::Linux, true)
            .with_programs(&["git", "cargo", "tar", "unzip", "sh"]);
    environment.core_gateway = false;
    let diagnostics = crate::evaluate_registry(&registry, &environment);
    for tool in [
        "sqlite_query",
        "tool_search",
        "memory_search",
        "workflow_start",
    ] {
        assert!(
            diagnostics.unavailable.contains(&tool.to_owned()),
            "{tool} must be unavailable without the Core gateway"
        );
    }
    assert!(
        !diagnostics.unavailable.contains(&"read".to_owned()),
        "registry-owned tools remain available outside the Core gateway"
    );
}

#[test]
fn builtin_execution_routes_match_the_declared_core_gateway_surface() {
    let registry = ToolRegistry::bootstrap();
    let mut declared = CORE_GATEWAY_TOOLS
        .iter()
        .map(|id| (*id).to_string())
        .collect::<Vec<_>>();
    declared.sort_unstable();
    let mut registered = registry
        .manifests()
        .into_iter()
        .filter(|manifest| manifest.execution_route == crate::ExecutionRoute::CoreGateway)
        .map(|manifest| manifest.tool_id)
        .collect::<Vec<_>>();
    registered.sort_unstable();
    assert_eq!(registered, declared);

    let mut retired = registry
        .manifests()
        .into_iter()
        .filter(|manifest| manifest.lifecycle == crate::ToolLifecycleState::Retired)
        .map(|manifest| manifest.tool_id)
        .collect::<Vec<_>>();
    retired.sort_unstable();
    let mut expected_retired = crate::RETIRED_TOOL_IDS
        .iter()
        .map(|id| (*id).to_string())
        .collect::<Vec<_>>();
    expected_retired.sort_unstable();
    assert_eq!(retired, expected_retired);
}

#[test]
fn result_bound_truncates_output_and_structured_representations() {
    let result = ToolResult {
        output: "x".repeat(4_096),
        structured: serde_json::json!({"payload": "y".repeat(4_096)}),
    };
    let bounded = bound_tool_result(result, 128);
    assert!(bounded.output.len() <= 128, "{}", bounded.output.len());
    assert!(bounded.output.contains("truncated"));
    assert_eq!(
        bounded.structured["truncated"],
        serde_json::Value::Bool(true)
    );
    let structured_len = serde_json::to_vec(&bounded.structured)
        .expect("structured json")
        .len();
    assert!(structured_len <= 128, "{structured_len}");
}

#[test]
fn result_bound_keeps_utf8_boundaries() {
    let result = ToolResult {
        output: "я".repeat(100),
        structured: serde_json::json!({}),
    };
    let bounded = bound_tool_result(result, 101);
    assert!(bounded.output.is_char_boundary(bounded.output.len()));
    assert!(bounded.output.len() <= 101);
    assert!(bounded.output.contains("truncated"));
}

#[test]
fn execute_rejects_arguments_outside_the_declared_input_schema() {
    run_async_test_with_large_stack(async {
        let registry = ToolRegistry::bootstrap();
        let dir = tempfile::tempdir().expect("workspace");
        let context = test_context(dir.path());
        let error = registry
            .execute(
                &context,
                "read",
                serde_json::json!({"path": "README.md", "start_line": 2}),
            )
            .await
            .expect_err("an undeclared field must be rejected before the adapter runs");
        match error {
            ToolError::InvalidInput { tool, message } => {
                assert_eq!(tool, "read");
                assert!(
                    message.contains("start_line"),
                    "unexpected message: {message}"
                );
            }
            other => panic!("expected invalid input, got {other:?}"),
        }
    });
}

#[test]
fn bash_missing_invocation_reports_required_alternative_without_echoing_arguments() {
    let registry = ToolRegistry::bootstrap();
    for input in [
        serde_json::json!({"args":["opaque-fixture"],"timeout_ms":1000}),
        serde_json::json!({"program":null,"command":null,"args":["opaque-fixture"]}),
    ] {
        let error = registry
            .validate_declared_input("bash", &input)
            .expect_err("missing invocation must fail the declared anyOf");
        match error {
            ToolError::InvalidInput { tool, message } => {
                assert_eq!(tool, "bash");
                assert_eq!(message, tools::shell::INVOCATION_REQUIRED_MESSAGE);
                assert_eq!(
                    tools::shell::input_recovery_code(&message),
                    Some(tools::shell::INVOCATION_REQUIRED_CODE)
                );
                assert!(!message.contains("opaque-fixture"));
            }
            other => panic!("expected invalid input, got {other:?}"),
        }
    }
    for input in [
        serde_json::json!({"program":"git","args":["status"]}),
        serde_json::json!({"command":"git status"}),
    ] {
        assert!(registry.validate_declared_input("bash", &input).is_ok());
    }
    let invalid = registry
        .validate_declared_input(
            "bash",
            &serde_json::json!({"program":"git","unsupported":1}),
        )
        .expect_err("additional fields remain rejected");
    assert!(
        matches!(invalid, ToolError::InvalidInput { message, .. } if tools::shell::input_recovery_code(&message).is_none())
    );
}

#[test]
fn post_approval_path_rejects_arguments_outside_the_declared_input_schema() {
    run_async_test_with_large_stack(async {
        let registry = ToolRegistry::bootstrap();
        let dir = tempfile::tempdir().expect("workspace");
        let context = test_context(dir.path());
        let error = registry
            .execute_after_durable_approval(
                &context,
                "git_status",
                serde_json::json!({"force": true}),
                tokio_util::sync::CancellationToken::new(),
            )
            .await
            .expect_err("the approval path must enforce the same schema");
        assert!(
            matches!(error, ToolError::InvalidInput { .. }),
            "expected invalid input, got {error:?}"
        );
    });
}

#[test]
fn a_preview_flag_is_not_validated_as_a_tool_argument() {
    run_async_test_with_large_stack(async {
        let registry = ToolRegistry::bootstrap();
        let dir = tempfile::tempdir().expect("workspace");
        std::fs::write(dir.path().join("notes.txt"), "hello").expect("write fixture");
        let context = test_context(dir.path());
        let result = registry
            .execute(
                &context,
                "read",
                serde_json::json!({"path": "notes.txt", "dry_run": true}),
            )
            .await
            .expect("dry_run is a registry flag, not an undeclared field");
        assert!(
            result.output.contains("hello"),
            "unexpected output: {}",
            result.output
        );
    });
}

#[test]
fn declared_arguments_drop_top_level_nulls_and_the_preview_flag() {
    let input = serde_json::json!({
        "path": "notes.txt",
        "offset": null,
        "dry_run": true,
        "params": {"keep": null}
    });
    assert_eq!(
        declared_arguments(&input),
        serde_json::json!({"path": "notes.txt", "params": {"keep": null}})
    );
    assert_eq!(
        declared_arguments(&serde_json::Value::Null),
        serde_json::json!({})
    );
}

#[test]
fn a_null_argument_envelope_means_an_empty_object() {
    run_async_test_with_large_stack(async {
        let registry = ToolRegistry::bootstrap();
        let dir = tempfile::tempdir().expect("workspace");
        std::fs::write(dir.path().join("note.txt"), "x").expect("write fixture");
        let context = test_context(dir.path());
        let result = registry
            .execute(&context, "list_dir", serde_json::Value::Null)
            .await
            .expect("a null envelope is an empty argument object");
        assert!(
            result.output.contains("note.txt"),
            "unexpected output: {}",
            result.output
        );

        let result = registry
            .execute(
                &context,
                "list_dir",
                serde_json::json!({"path": null, "limit": null}),
            )
            .await
            .expect("an omitted optional argument may be encoded as null");
        assert!(
            result.output.contains("note.txt"),
            "unexpected output: {}",
            result.output
        );
    });
}

#[test]
fn app_inspection_requires_an_attached_reader_and_valid_pid() {
    run_async_test_with_large_stack(async {
        let registry = ToolRegistry::bootstrap();
        assert!(registry.resolve_tool_id("app_inspect").is_none());
        let registry = registry.with_app_inspector(|input| async move {
            Ok(serde_json::json!({"pid": input["pid"], "controls": 3, "window_id":input["window_id"]}))
        });
        let name = "app_inspect";
        assert_eq!(registry.resolve_tool_id(name), Some(name));
        let context = ToolContext {
            workspace_root: PathBuf::new(),
            task_id: Uuid::nil(),
            session_id: None,
            progress_tx: None,
            eva_workspace_root: None,
            self_development_profile: None,
            agent_depth: 0,
            self_development_test_gate: Default::default(),
        };
        let cancel = CancellationToken::new();
        let invalid = serde_json::json!({"pid": 0});
        let result = registry
            .dispatch_builtin(&context, name, invalid, cancel.clone())
            .await;
        assert!(matches!(result, Err(ToolError::InvalidInput { .. })));
        let input = serde_json::json!({"pid": 42});
        let result = registry
            .dispatch_builtin(&context, name, input, cancel.clone())
            .await
            .expect("desktop summary");
        assert_eq!(result.structured["pid"], 42);
        let exact = serde_json::json!({"pid":42,"app":"Notepad","window_id":"dialog"});
        let result = registry
            .dispatch_builtin(&context, name, exact, cancel.clone())
            .await
            .expect("exact dialog");
        assert_eq!(result.structured["window_id"], "dialog");
        let incomplete = serde_json::json!({"pid":42,"window_id":"dialog"});
        assert!(matches!(
            registry
                .dispatch_builtin(&context, name, incomplete, cancel)
                .await,
            Err(ToolError::InvalidInput { .. })
        ));
    });
}

#[test]
fn desktop_actions_respect_allow_ask_deny_and_never_run_for_children() {
    run_async_test_with_large_stack(async {
        use evohime_permissions::PermissionMode;
        let registry =
            ToolRegistry::bootstrap().with_app_inspector(|_| async { Ok(serde_json::json!({})) });
        let mut context = ToolContext {
            workspace_root: PathBuf::new(),
            task_id: Uuid::new_v4(),
            session_id: None,
            progress_tx: None,
            eva_workspace_root: None,
            self_development_profile: None,
            agent_depth: 0,
            self_development_test_gate: Default::default(),
        };
        for (name, operation) in [
            ("app_control", Some("activate")),
            ("app_control", Some("hover")),
            ("app_snapshot", None),
        ] {
            let mut data = serde_json::json!({"pid":42,"app":"Editor","window_id":"sample"});
            if let Some(operation) = operation {
                data["operation"] = serde_json::json!(operation);
                if operation == "hover" {
                    data["x"] = serde_json::json!(10);
                    data["y"] = serde_json::json!(20);
                }
            }
            context.agent_depth = 0;
            if operation == Some("hover") {
                for invalid in [
                    serde_json::json!({"pid":42,"app":"Editor","window_id":"sample","operation":"hover","x":10}),
                    serde_json::json!({"pid":42,"app":"Editor","window_id":"sample","operation":"hover","x":-1,"y":20}),
                    serde_json::json!({"pid":42,"app":"Editor","window_id":"sample","operation":"hover","x":2147483648u64,"y":20}),
                ] {
                    assert!(registry.preflight(&context, name, &invalid).await.is_err());
                }
            }
            for mode in [
                PermissionMode::Deny,
                PermissionMode::Ask,
                PermissionMode::Allow,
            ] {
                registry
                    .permissions()
                    .set_mode(Permission::ShellExecute, mode)
                    .await;
                let decision = registry
                    .preflight(&context, name, &data)
                    .await
                    .expect("valid desktop request");
                assert!(matches!(
                    (mode, decision),
                    (PermissionMode::Deny, ToolPreflightDecision::Denied(_))
                        | (
                            PermissionMode::Ask,
                            ToolPreflightDecision::ApprovalRequired { .. }
                        )
                        | (PermissionMode::Allow, ToolPreflightDecision::Allowed { .. })
                ));
            }
            assert!(registry
                .preflight(&context, name, &serde_json::json!({}))
                .await
                .is_err());
            context.agent_depth = 1;
            assert!(matches!(
                registry.preflight(&context, name, &data).await,
                Ok(ToolPreflightDecision::Denied(_))
            ));
        }
    });
}

#[test]
fn managed_browser_has_one_typed_permission_gated_core_route() {
    let registry = ToolRegistry::bootstrap();
    let manifest = registry
        .manifest_for("browser_session")
        .expect("managed browser");
    assert_eq!(manifest.execution_route, crate::ExecutionRoute::CoreGateway);
    assert_eq!(
        manifest.required_permissions,
        vec![Permission::BrowserAccess]
    );
    assert_eq!(
        manifest.input_schema.get("additionalProperties"),
        Some(&serde_json::Value::Bool(false))
    );
    assert!(manifest.input_schema["properties"]
        .get("owner_scope")
        .is_none());
    assert!(manifest.input_schema["properties"]
        .get("selector")
        .is_none());
    for name in crate::RETIRED_TOOL_IDS {
        assert_eq!(
            registry.manifest_for(name).expect("legacy").lifecycle,
            crate::ToolLifecycleState::Retired
        );
    }
}

#[test]
fn local_assistant_ceiling_denies_even_global_and_path_grants_and_durable_approval() {
    run_async_test_with_large_stack(async {
        use evohime_permissions::PermissionMode;
        let registry = ToolRegistry::bootstrap();
        registry
            .permissions()
            .set_all_modes(PermissionMode::Allow)
            .await;
        let dir = tempfile::tempdir().unwrap();
        let external = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("inside.txt"), "unchanged").unwrap();
        std::fs::write(external.path().join("outside.txt"), "unrelated").unwrap();
        let session = Uuid::new_v4();
        registry
            .permissions()
            .set_path_grant(
                Permission::FilesystemWrite,
                dir.path().to_string_lossy(),
                PermissionMode::Allow,
                None,
                None,
            )
            .await;
        let context = ToolContext {
            workspace_root: dir.path().to_path_buf(),
            task_id: Uuid::new_v4(),
            session_id: Some(session),
            progress_tx: None,
            eva_workspace_root: None,
            self_development_profile: None,
            agent_depth: 0,
            self_development_test_gate: Default::default(),
        };
        let ceiling = registry
            .install_local_assistant_read_only_ceiling(session, dir.path())
            .unwrap();
        assert!(registry
            .install_local_assistant_read_only_ceiling(session, dir.path())
            .is_err());
        let other = ToolContext {
            session_id: Some(Uuid::new_v4()),
            ..context.clone()
        };
        let cloned = registry.clone();
        let write = serde_json::json!({"path":"inside.txt","content":"changed"});
        for name in [
            "write",
            "edit",
            "file_delete",
            "bash",
            "shell",
            "run_script",
            "git_commit",
            "git_push",
            "mcp_call",
            "memory_search",
            "memory_write",
            "agent_run",
            "run_agent",
            "workflow_start",
            "app_control",
            "browser_session",
            "sqlite_query",
            "archive_read",
            "tool_search",
            "unknown_tool",
        ] {
            assert!(
                matches!(
                    cloned
                        .preflight(&context, name, &serde_json::json!({}))
                        .await,
                    Ok(ToolPreflightDecision::Denied(_))
                ),
                "{name}"
            );
            assert!(
                matches!(
                    cloned.execute(&context, name, serde_json::json!({})).await,
                    Err(ToolError::PermissionDenied(_))
                ),
                "{name}"
            );
            assert!(
                matches!(
                    cloned
                        .execute_after_durable_approval(
                            &context,
                            name,
                            serde_json::json!({}),
                            CancellationToken::new()
                        )
                        .await,
                    Err(ToolError::PermissionDenied(_))
                ),
                "{name}"
            );
        }
        assert!(matches!(
            cloned.execute(&context, "write", write.clone()).await,
            Err(ToolError::PermissionDenied(_))
        ));
        assert_eq!(
            std::fs::read_to_string(dir.path().join("inside.txt")).unwrap(),
            "unchanged"
        );
        let read = cloned
            .execute(&context, "read", serde_json::json!({"path":"inside.txt"}))
            .await
            .unwrap();
        assert!(read.output.contains("unchanged"));
        assert!(cloned
            .execute(
                &context,
                "read",
                serde_json::json!({"path":external.path().join("outside.txt")})
            )
            .await
            .is_err());
        let changed_root = ToolContext {
            workspace_root: external.path().to_path_buf(),
            ..context.clone()
        };
        assert!(matches!(
            cloned
                .execute(
                    &changed_root,
                    "read",
                    serde_json::json!({"path":"outside.txt"})
                )
                .await,
            Err(ToolError::PermissionDenied(_))
        ));
        // The ceiling is exact to the fresh session, not a global permission change.
        assert!(!registry.local_assistant_read_only(&other).unwrap());
        drop(ceiling);
        assert!(!registry.local_assistant_read_only(&context).unwrap());
    });
}
