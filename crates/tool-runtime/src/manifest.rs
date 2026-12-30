use evohime_permissions::Permission;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use thiserror::Error;

/// Discriminator identifying the supported tool manifest schema.
pub const MANIFEST_KIND: &str = "tool/manifest/v1";

/// Rewrites a historical dotted tool id to its canonical underscore form.
///
/// The rewrite is lexical: it does not check whether the id is registered.
/// Callers that need a real tool must resolve the result against
/// [`crate::ToolRegistry`], which fails closed for unknown names.
pub fn canonical_tool_id(name: &str) -> String {
    if name.contains('.') {
        name.replace('.', "_")
    } else {
        name.to_owned()
    }
}

/// Returns the namespace segment of a tool id.
///
/// Builtin ids are `<namespace>_<action>[_<detail>]` (`git_status`), and
/// historical records may still carry the dotted spelling (`git.status`).
/// Both forms split on the same boundary, so grouping and filtering by tool
/// family never depends on the separator that happens to be in the record.
///
/// The short agent-facing names (`read`, `write`, `edit`, `grep`, `glob`,
/// `list_dir`, `bash`, `web_fetch`, `file_*`, `mkdir`) carry no namespace
/// segment, so their family is declared explicitly: a tool keeps its
/// capability grouping no matter how short its canonical id becomes.
pub fn tool_namespace(tool_id: &str) -> &str {
    if let Some((family, _)) = NAMESPACED_TOOL_FAMILIES
        .iter()
        .find(|(_, id)| *id == tool_id)
    {
        return family;
    }
    let end = tool_id.find(['_', '.']).unwrap_or(tool_id.len());
    tool_id.get(..end).unwrap_or(tool_id)
}

/// Explicit capability family for tools whose canonical id has no namespace
/// prefix.
const NAMESPACED_TOOL_FAMILIES: &[(&str, &str)] = &[
    ("filesystem", "read_many"),
    ("filesystem", "read"),
    ("filesystem", "write"),
    ("filesystem", "edit"),
    ("filesystem", "grep"),
    ("filesystem", "glob"),
    ("filesystem", "list_dir"),
    ("analysis", "run_analysis"),
    ("script", "run_script"),
    ("filesystem", "file_delete"),
    ("filesystem", "file_move"),
    ("filesystem", "file_copy"),
    ("filesystem", "file_stat"),
    ("filesystem", "mkdir"),
    ("shell", "bash"),
    ("http", "web_fetch"),
    ("image_generation", "image_generate"),
    ("local_observation", "local_observation"),
];

/// Canonical input-schema catalog for builtin tools.  The registry and Core
/// both consume this function; tool implementations remain responsible for
/// semantic validation after the structural contract has been checked.
pub fn builtin_input_schema(tool_id: &str) -> Value {
    let string = |description: &str| serde_json::json!({"type":"string","description":description});
    let integer = || serde_json::json!({"type":"integer","minimum":1});
    let object = |properties: Value, required: &[&str]| serde_json::json!({"type":"object","properties":properties,"required":required,"additionalProperties":false});
    let mut schema = match tool_id {
        // Declared kernel surface keeps one source of truth: the tool module
        // owns the schema, and the manifest derives it instead of a stub.
        "run_analysis" => crate::tools::analysis::input_schema(),
        "image_generate" => crate::tools::image_generation::input_schema(),
        "local_observation" => crate::tools::local_observation::input_schema(),
        "sqlite_inspect" => {
            crate::tools::sqlite_inspect::input_schema(crate::tools::sqlite_inspect::Action::Tables)
        }
        "sqlite_schema" => {
            crate::tools::sqlite_inspect::input_schema(crate::tools::sqlite_inspect::Action::Schema)
        }
        "sqlite_query" => {
            crate::tools::sqlite_inspect::input_schema(crate::tools::sqlite_inspect::Action::Query)
        }
        "eva_workspace_read_file" => object(
            serde_json::json!({"path":string("Path relative to the project self-development workspace")}),
            &["path"],
        ),
        "eva_workspace_write_file" => object(
            serde_json::json!({"path":string("Path relative to the project self-development workspace"),"content":string("Complete UTF-8 file contents")}),
            &["path", "content"],
        ),
        "eva_workspace_run_command" => object(
            serde_json::json!({"command":string("Single allow-listed command; shell composition is forbidden")}),
            &["command"],
        ),
        "eva_workspace_git_status" | "eva_workspace_git_diff" | "eva_workspace_git_push" => {
            object(serde_json::json!({}), &[])
        }
        "eva_workspace_git_commit" => object(
            serde_json::json!({"message":string("Commit message of 1..256 bytes")}),
            &["message"],
        ),
        "workflow_get_catalog" => object(serde_json::json!({}), &[]),
        "tool_search" => object(
            serde_json::json!({"query":string("Lexical search query")}),
            &["query"],
        ),
        "tool_describe" => object(
            serde_json::json!({"id":string("Authorized tool identifier")}),
            &["id"],
        ),
        "skill_load" => object(
            serde_json::json!({"skill_id":string("Trusted workspace skill identifier from metadata discovery")}),
            &["skill_id"],
        ),
        "workflow_start" => object(
            serde_json::json!({
                "template_id": string("Stable ID of a fixed Core-owned workflow template"),
                "inputs": {
                    "type": "object",
                    "description": "Template-declared string inputs",
                    "additionalProperties": {"type": "string"}
                },
                "idempotency_key": string("Optional key to deduplicate this request")
            }),
            &["template_id", "inputs"],
        ),
        "workflow_get_status" | "workflow_cancel" => object(
            serde_json::json!({"run_id":string("Durable workflow run ID in the current workspace")}),
            &["run_id"],
        ),
        "utility_base64_encode"
        | "utility_base64_decode"
        | "utility_hash_sha256"
        | "utility_hash_sha512"
        | "utility_json_format"
        | "utility_json_minify" => object(
            serde_json::json!({"text":string("Bounded UTF-8 input")}),
            &["text"],
        ),
        "utility_uuid_v4" => object(serde_json::json!({}), &[]),
        "utility_token_generate" => object(
            serde_json::json!({"bytes":{"type":"integer","minimum":1,"maximum":128}}),
            &[],
        ),
        "utility_text_case_convert" => object(
            serde_json::json!({"text":string("Bounded UTF-8 input"),"mode":{"type":"string","enum":["lower","upper","snake","kebab","camel"]}}),
            &["text"],
        ),
        "read" => object(
            serde_json::json!({"path":string("Workspace-relative file path"),"root_id":string("Optional read-only reference root ID explicitly listed by Core; omit offset and limit when using it"),"offset":{"type":"integer","minimum":1,"description":"1-based first line to return (default 1)"},"limit":{"type":"integer","minimum":1,"maximum":2000,"description":"Maximum lines to return (default 200)"}}),
            &["path"],
        ),
        "read_many" => object(
            serde_json::json!({
                "files": {
                    "type": "array",
                    "minItems": 1,
                    "maxItems": 16,
                    "description": "Workspace-relative files to read in request order",
                    "items": {
                        "type": "object",
                        "properties": {
                            "path": string("Workspace-relative file path"),
                            "offset": {"type":"integer","minimum":1,"description":"1-based first line to return (default 1)"},
                            "limit": {"type":"integer","minimum":1,"maximum":2000,"description":"Maximum lines to return (default 200)"}
                        },
                        "required": ["path"],
                        "additionalProperties": false
                    }
                }
            }),
            &["files"],
        ),
        "write" => object(
            serde_json::json!({
                "path": string("Logical namespace/path"),
                "content": string("Complete UTF-8 content"),
                "expected_hash": string("Required when overwriting an existing file (SHA-256 content_hash from read); omit when creating a new file")
            }),
            &["path", "content"],
        ),
        "edit" => object(
            serde_json::json!({
                "path": string("Logical namespace/path"),
                "patch": string("Unified diff (optional if old_text and new_text are provided)"),
                "old_text": string("Exact text snippet to replace (simpler alternative to unified diff patch)"),
                "new_text": string("Replacement text for old_text"),
                "expected_hash": string("SHA-256 hash from read")
            }),
            &["path", "expected_hash"],
        ),
        "file_delete" => serde_json::json!({
            "type": "object",
            "properties": {
                "path": string("Logical namespace/path"),
                "recursive": {
                    "type": "boolean",
                    "description": "Required (true) when deleting a directory; omit or false for files"
                },
                "expected_hash": string("Required when deleting a file (SHA-256 content_hash from read); omit when deleting a directory")
            },
            "required": ["path"],
            "anyOf": [
                {"required": ["expected_hash"]},
                {"required": ["recursive"]}
            ],
            "additionalProperties": false
        }),
        "git_worktree_create" => object(
            serde_json::json!({"worktree_id":string("Core-generated task worktree identity"),"base_commit":string("Validated Git commit/ref")}),
            &["worktree_id", "base_commit"],
        ),
        "git_worktree_remove" => object(
            serde_json::json!({"worktree_id":string("Core-generated task worktree identity")}),
            &["worktree_id"],
        ),
        "git_worktree_preflight" => object(
            serde_json::json!({"worktree_id":string("Core-generated task worktree identity"),"base_commit":string("Pinned base commit")}),
            &["worktree_id", "base_commit"],
        ),
        "file_move" => object(
            serde_json::json!({
                "from": string("Logical namespace/path"),
                "to": string("Logical namespace/path"),
                "expected_hash": string("Required when moving a file (SHA-256 content_hash from read); omit when moving a directory")
            }),
            &["from", "to"],
        ),
        "file_copy" => serde_json::json!({
            "type": "object",
            "properties": {
                "from": string("Logical namespace/path"),
                "to": string("Logical namespace/path"),
                "recursive": {
                    "type": "boolean",
                    "description": "Required (true) when copying a directory; omit or false for files"
                },
                "expected_hash": string("Required when copying a file (SHA-256 content_hash from read); omit when copying a directory")
            },
            "required": ["from", "to"],
            "anyOf": [
                {"required": ["expected_hash"]},
                {"required": ["recursive"]}
            ],
            "additionalProperties": false
        }),
        "grep" => object(
            serde_json::json!({
                "query": {
                    "description": "Literal substring or list of literal substrings to match (any matches). Searches are literal by default, so regex syntax such as |, parentheses, or . is matched as ordinary text. Set regex=true to interpret query as ripgrep regular expression.",
                    "anyOf": [
                        {"type": "string"},
                        {"type": "array", "items": {"type": "string"}, "minItems": 1}
                    ]
                },
                "path": string("Optional workspace path"),
                "glob": {
                    "description": "Optional glob or list of globs to filter files (e.g. '*.rs' or ['*.rs', '*.toml'])",
                    "anyOf": [
                        {"type": "string"},
                        {"type": "array", "items": {"type": "string"}}
                    ]
                },
                "limit": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": 1000,
                    "description": "Maximum matches to return (default 100, max 1000)"
                },
                "regex": {
                    "type": "boolean",
                    "description": "Set true whenever query contains regular-expression syntax or alternation such as |. Without this flag the query is a literal substring. Supported with ripgrep or the built-in fallback; default false."
                },
                "ignore_case": {
                    "type": "boolean",
                    "description": "Case-insensitive match; default false"
                }
            }),
            &["query"],
        ),
        "glob" => object(
            serde_json::json!({
                "path": string("Workspace-relative directory to search from (default `.`)"),
                "pattern": {
                    "description": "One glob mask or a list of masks (for example '**/*.rs' or ['crates/*/Cargo.toml'])",
                    "anyOf": [
                        {"type": "string"},
                        {"type": "array", "items": {"type": "string"}, "minItems": 1}
                    ]
                },
                "limit": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": 4096,
                    "description": "Maximum matches to return (default 200)"
                }
            }),
            &["pattern"],
        ),
        "list_dir" => object(
            serde_json::json!({
                "path": string("Workspace-relative directory to list (default `.`)"),
                "limit": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": 4096,
                    "description": "Maximum directory entries to return (default 4096)"
                }
            }),
            &[],
        ),
        "file_stat" | "mkdir" => object(
            serde_json::json!({"path":string("Workspace-relative path")}),
            &["path"],
        ),
        "run_agent" => object(
            serde_json::json!({
                "prompt": string("Task prompt"),
                "max_steps": {
                    "type": "integer",
                    "minimum": 1,
                    "description": "Step budget chosen from the task scope (default 8); no fixed upper cap"
                },
                "timeout_ms": integer(),
                "model_route": string("Optional model route")
            }),
            &["prompt"],
        ),
        "hive_delegate_agent" => object(
            serde_json::json!({
                "role": string("Worker role (researcher, planner, implementer, tester, reviewer, releaser, architect, or custom role)"),
                "prompt": string("Clear task instructions for the worker"),
                "specialist_id": string("Exact owner-configured specialist ID from the Queen's project catalog; supply with specialist_binding_revision"),
                "specialist_binding_revision": {"type": "integer", "minimum": 1, "description": "Exact current membership revision from the Queen's project specialist catalog; supply with specialist_id"},
                "agent_name": string("Unique short Russian name of 2-4 words, at most 28 characters, stating this agent's role and responsibility (e.g. 'Исследователь зависимостей')"),
                "department": string("Optional sector/department identifier"),
                "plan_summary": string("User-facing summary of the plan required before mutating/test steps"),
                "scope": string("For implementer: exactly one workspace-relative file or existing directory, no trailing slash, glob, semicolon or list; separate assignments for independent paths. A missing path is one new file, not a directory. Correct invalid scope; never omit it to bypass rejection."),
                "acceptance_criteria": {"type": "array", "items": string("Verifiable completion criterion")},
                "max_steps": integer(),
                "timeout_ms": integer(),
                "model_route": string("Optional model route")
            }),
            &["role", "prompt"],
        ),
        "hive_register_role" => object(
            serde_json::json!({
                "role": string("Lowercase role id [a-z0-9_-]"),
                "display_name": string("Human-readable sector/role name"),
                "department": string("Department or sector id"),
                "objective": string("Role objective"),
                "capabilities": {"type": "array", "items": string("Requested capability (workspace.read, workspace.search, workspace.write, test.execute, git_status, git_diff, git_commit)")},
                "strategy": string("Optional strategy description")
            }),
            &["role", "display_name", "department", "objective"],
        ),
        "memory_search" => object(
            serde_json::json!({"query":string("Search query"),"limit":integer()}),
            &["query"],
        ),
        "goal_create" => object(
            serde_json::json!({
                "objective": {
                    "type": "string",
                    "minLength": 1,
                    "maxLength": crate::tools::goal::MAX_GOAL_TEXT_CHARS,
                    "description": "Clear, measurable goal objective"
                },
                "success_criteria": {
                    "type": "array",
                    "maxItems": crate::tools::goal::MAX_SUCCESS_CRITERIA,
                    "items": {
                        "type": "string",
                        "minLength": 1,
                        "maxLength": crate::tools::goal::MAX_GOAL_TEXT_CHARS,
                        "description": "Group related requirements by section. Include checks and report fields."
                    }
                },
                "continuation_budget": {"type":"integer","minimum":1,"maximum":50}
            }),
            &["objective"],
        ),
        "goal_verify" => object(
            serde_json::json!({"goal_id":string("Active Core Goal ID"),"criterion_id":string("Criterion ID to mark verified"),"evidence_ref":string("ID of a Core-confirmed tool observation from this task"),"evidence_summary":string("Concise summary of how the referenced tool output proves the criterion")}),
            &[
                "goal_id",
                "criterion_id",
                "evidence_ref",
                "evidence_summary",
            ],
        ),
        "git_commit" => object(
            serde_json::json!({
                "message": string("Commit message"),
                "paths": {
                    "type": "array",
                    "items": string("Workspace-relative file path to stage and commit"),
                    "description": "Explicit task-only workspace-relative paths to stage and commit. If omitted, commits only already staged changes."
                }
            }),
            &["message"],
        ),
        // Each Git tool declares its own closed schema. A shared superset used
        // to promise `reference`/`stat_only` on `git_diff`, so a model could
        // build a call the executor then rejected.
        "git_status" | "git_list_changed_files" => object(serde_json::json!({}), &[]),
        "git_diff" => object(
            serde_json::json!({"path":string("Optional workspace path to limit the diff"), "staged":{"type":"boolean","description":"Show index changes instead of working-tree changes"}}),
            &[],
        ),
        "git_log" => object(
            serde_json::json!({"max_count":integer(),"path":string("Optional workspace path")}),
            &[],
        ),
        "git_show" => object(
            serde_json::json!({"reference":string("Optional revision, defaults to HEAD"),"stat_only":{"type":"boolean"}}),
            &[],
        ),
        "git_blame" => object(
            serde_json::json!({"path":string("Workspace-relative file path"),"start_line":{"type":"integer","minimum":1,"description":"First line (with end_line); omit both to start at line 1"},"end_line":{"type":"integer","minimum":1,"description":"Last requested line; results include at most 100 lines and next_start_line/next_end_line when more remain"}}),
            &["path"],
        ),
        "git_fetch" => object(
            serde_json::json!({"remote":string("Configured remote name"),"branch":string("Remote branch name")}),
            &["remote", "branch"],
        ),
        "git_pull" => object(
            serde_json::json!({"remote":string("Optional configured remote"),"branch":string("Optional branch")}),
            &[],
        ),
        "git_push" => object(
            serde_json::json!({"remote":string("Configured remote name, for example origin"),"branch":string("Single local branch to the same remote branch (main), or exactly HEAD:refs/heads/BRANCH from a verified linked worktree to an existing authorized remote branch; no other refspecs"),"force":{"type":"boolean","description":"Must be false if specified; force push is not allowed"}}),
            &["remote", "branch"],
        ),
        "git_branch_list" => object(serde_json::json!({}), &[]),
        "git_branch_create" => object(
            serde_json::json!({"name":string("Branch name"),"from":string("Optional base reference")}),
            &["name"],
        ),
        "git_branch_switch" | "git_branch_delete" => {
            object(serde_json::json!({"name":string("Branch name")}), &["name"])
        }
        "git_merge" => object(
            serde_json::json!({"branch":string("Branch to merge"),"strategy":string("Optional merge strategy"),"no_ff":{"type":"boolean"}}),
            &["branch"],
        ),
        "git_reset" => object(
            serde_json::json!({"commit":string("Target revision"),"mode":string("soft, mixed, or hard")}),
            &["commit"],
        ),
        "git_revert" => object(
            serde_json::json!({"commit":string("Commit to revert"),"message":string("Optional commit message")}),
            &["commit"],
        ),
        "git_cherry_pick" => object(
            serde_json::json!({"commit":string("Commit to apply")}),
            &["commit"],
        ),
        "git_rebase" => object(
            serde_json::json!({"onto":string("Base revision to rebase onto"),"interactive":{"type":"boolean"}}),
            &["onto"],
        ),
        "git_tag_list" => object(serde_json::json!({}), &[]),
        "git_tag_create" => object(
            serde_json::json!({"name":string("Tag name"),"commit":string("Optional target revision"),"message":string("Optional annotated tag message")}),
            &["name"],
        ),
        "git_tag_delete" => object(serde_json::json!({"name":string("Tag name")}), &["name"]),
        "git_stash_list" => object(serde_json::json!({}), &[]),
        "git_stash_push" => object(
            serde_json::json!({"message":string("Optional stash message"),"include_untracked":{"type":"boolean"}}),
            &[],
        ),
        "git_stash_pop" | "git_stash_apply" | "git_stash_drop" => object(
            serde_json::json!({"index":string("Optional stash index")}),
            &[],
        ),
        "git_remote_list" => object(serde_json::json!({}), &[]),
        "git_remote_add" => object(
            serde_json::json!({"name":string("Remote name"),"url":string("Remote URL")}),
            &["name", "url"],
        ),
        "git_remote_remove" => object(serde_json::json!({"name":string("Remote name")}), &["name"]),
        "mcp_call" => object(
            serde_json::json!({"server_id":string("Core-owned MCP server identity"),"tool_name":string("Allowlisted MCP tool"),"params":{},"timeout_ms":integer()}),
            &["server_id", "tool_name"],
        ),
        "mcp_discover" => object(
            serde_json::json!({"server_id":string("Optional configured server id"),"max_tools":integer()}),
            &[],
        ),
        "browser_session" => object(
            serde_json::json!({
                "operation":{"type":"string","enum":["create","status","navigate","snapshot","click","fill","select","scroll","back","forward","reload","close"]},
                "session_id":string("Session identity returned by create/status"),
                "expected_revision":integer(),
                "page_ref":string("Fresh page token returned by snapshot"),
                "element_ref":string("Visible element reference from that snapshot"),
                "url":string("Public HTTP(S) URL for navigate"),
                "text":string("Plain text for fill; never credentials"),
                "value":string("Existing option value for select"),
                "delta":integer()
            }),
            &["operation"],
        ),
        "browser_open_page" | "web_fetch" => object(
            serde_json::json!({"url":string("URL resolved by policy"),"max_chars":integer(),"timeout_ms":integer()}),
            &["url"],
        ),
        "browser_extract" => object(
            serde_json::json!({"url":string("URL"),"selector":string("CSS selector"),"attribute":string("Optional attribute"),"limit":integer(),"timeout_ms":integer()}),
            &["url", "selector"],
        ),
        "app_open" => object(
            serde_json::json!({"app":string("Application name or alias from the local catalog")}),
            &["app"],
        ),
        "app_snapshot" => object(
            serde_json::json!({"app":string("Exact process name"),"pid":integer(),"window_id":string("Fresh window identifier")}),
            &["app", "pid", "window_id"],
        ),
        "app_control" => object(
            serde_json::json!({
                "app":string("Exact app name"),"pid":integer(),"window_id":string("Fresh window identifier"),
                "operation":{"type":"string","enum":["activate","left","right","hover","click","drag","type","enter","type_document","save_as_document","verify_document_file"]},
                "x":{"type":"integer","minimum":0,"description":"Required window-relative horizontal pixel offset for hover, click and drag."},"y":{"type":"integer","minimum":0,"description":"Required window-relative vertical pixel offset for hover, click and drag."},
                "end_x":{"type":"integer","minimum":0},"end_y":{"type":"integer","minimum":0},
                "text":{"type":"string","minLength":1,"maxLength":256,"description":"type: single line. type_document: complete explicitly supplied plain text of a new blank writable Document, LF allowed. save_as_document and verify_document_file: same exact previously confirmed text."},
                "filename":{"type":"string","minLength":5,"maxLength":100,"description":"Explicit Desktop .txt basename (no directory) for document operations, and type/enter in a confirmed Save As dialog."}
            }),
            &["app", "pid", "window_id", "operation"],
        ),
        "app_inspect" => object(
            serde_json::json!({"pid":integer(),"app":string("Exact app name from fresh windows"),"window_id":string("Exact fresh window identifier; required with app when PID has several windows")}),
            &["pid"],
        ),
        "app_list" => object(
            serde_json::json!({"query":string("Optional substring filter"),"limit":integer()}),
            &[],
        ),
        "bash" => serde_json::json!({
            "type": "object",
            "properties": {
                "program": string("Required unless command is supplied. Direct executable name only (no path or interpreter); for an existing authorized workspace script or test use run_script, not bash or inline code"),
                "command": string("Required unless program is supplied. Legacy single direct command string; prefer program + args. No shell/interpreter or inline code"),
                "args": {"type": "array", "items": {"type": "string"}, "description":"Optional arguments for program; args alone do not form an invocation"},
                "cwd": string("Working directory"),
                "expected_ci_sha": string("Full 40-character commit SHA for read-only CI diagnostics; use with program gh and args [api, repos/OWNER/REPO/actions/jobs/JOB_ID/logs], no cwd override"),
                "timeout_ms": integer()
            },
            "required": [],
            "anyOf": [
                {"required": ["program"]},
                {"required": ["command"]}
            ],
            "additionalProperties": false
        }),
        "shell" => object(
            serde_json::json!({
                "command": string("Command line for the platform shell: PowerShell on Windows, sh on Unix. Pipelines, variables and loops use that shell's syntax"),
                "cwd": string("Optional workspace-relative working directory"),
                "timeout_ms": {"type":"integer","minimum":1,"maximum":crate::execution_policy_profiles::MAX_TIMEOUT_MS,"description":"Execution deadline in milliseconds (default 60000, maximum 300000)"}
            }),
            &["command"],
        ),
        "run_script" => object(
            serde_json::json!({
                "interpreter": {"type":"string","enum":crate::tools::script::interpreter_ids(),"description":"Allow-listed interpreter for an existing approved workspace script; all execution permissions still apply"},
                "script": string("Existing workspace-relative script or test file; no inline code or wrapper to bypass rejected execution"),
                "args": {"type":"array","items":{"type":"string"},"description":"Extra arguments passed to the script"},
                "cwd": string("Optional workspace-relative working directory"),
                "timeout_ms": integer()
            }),
            &["interpreter", "script"],
        ),
        "logs_tail" => object(
            serde_json::json!({"path":string("Workspace-relative log path"),"lines":integer()}),
            &["path"],
        ),
        "logs_grep" => object(
            serde_json::json!({
                "pattern": string("Literal text to find"),
                "path": string("Optional file or directory"),
                "case_insensitive": {"type": "boolean"},
                "invert_match": {"type": "boolean"}
            }),
            &["pattern"],
        ),
        "cargo_build" => object(
            serde_json::json!({"release":{"type":"boolean"},"package":string("Optional package"),"features":string("Optional comma-separated features")}),
            &[],
        ),
        "cargo_test" => object(
            serde_json::json!({"test_name":string("Optional test filter"),"package":string("Optional package"),"lib":{"type":"boolean"},"doc":{"type":"boolean"}}),
            &[],
        ),
        "cargo_fmt" => object(
            serde_json::json!({"check":{"type":"boolean","default":true,"description":"Check the entire Rust workspace without modifying files (default). False explicitly formats the whole workspace."}}),
            &[],
        ),
        "cargo_clippy" => object(
            serde_json::json!({"package":string("Optional package"),"all_targets":{"type":"boolean"}}),
            &[],
        ),
        "cargo_check" => object(
            serde_json::json!({"package":string("Optional package")}),
            &[],
        ),
        "archive_create" => object(
            serde_json::json!({"source":string("Workspace path to archive"),"destination":string("Output archive path"),"format":string("tar, gz, tar.gz, or zip")}),
            &["source", "destination"],
        ),
        "archive_extract" => object(
            serde_json::json!({"archive":string("Workspace archive path"),"destination":string("Optional output directory")}),
            &["archive"],
        ),
        "archive_list" => object(
            serde_json::json!({"archive":string("Workspace archive path")}),
            &["archive"],
        ),
        "archive_read" => object(
            serde_json::json!({"archive":string("Workspace ZIP, TAR, TAR.GZ, or TGZ path"),"entry":{"type":"string","maxLength":4096,"description":"Exact entry path returned by archive_list"},"offset_bytes":{"type":"integer","minimum":0,"description":"Byte offset in the entry (default 0)"},"limit_bytes":{"type":"integer","minimum":1,"maximum":65536,"description":"Maximum entry bytes returned (default 32768)"}}),
            &["archive", "entry"],
        ),
        // Retired raw CDP names stay registered for diagnostics only: the
        // executor always fails closed with `legacy_disabled`, and the typed
        // Core IPC browser surface is the supported path.
        "browser_session_navigate"
        | "browser_session_read"
        | "browser_session_click"
        | "browser_session_screenshot"
        | "browser_session_type"
        | "browser_session_close" => object(serde_json::json!({}), &[]),
        _ => object(
            serde_json::json!({"input":{"type":"object","description":"Tool-specific structured input"}}),
            &[],
        ),
    };
    if matches!(
        tool_id,
        "write"
            | "edit"
            | "file_delete"
            | "file_move"
            | "file_copy"
            | "bash"
            | "shell"
            | "run_script"
            | "git_commit"
            | "git_reset"
            | "git_rebase"
            | "git_push"
            | "git_merge"
            | "archive_create"
            | "archive_extract"
    ) {
        if let Some(properties) = schema.get_mut("properties").and_then(Value::as_object_mut) {
            properties.insert(
                "dry_run".into(),
                serde_json::json!({
                    "type": "boolean",
                    "default": false,
                    "description": "Preview the operation without approval or side effects"
                }),
            );
        }
    }
    schema
}

/// Canonical output-schema envelope for builtin tools.
///
/// Every registered adapter returns [`crate::ToolResult`], which carries a
/// bounded human-readable `output` plus a tool-specific `structured` object.
/// The generic `{"type":"object"}` schema used to say nothing about that
/// contract; this envelope names both fields and ties the text bound to the
/// manifest's enforced output limit.
pub fn builtin_output_schema(tool_id: &str, output_size_limit: u64) -> Value {
    serde_json::json!({
        "type": "object",
        "title": "ToolResult",
        "description": format!(
            "Bounded result envelope for `{tool_id}`: `output` is the human-readable rendering and `structured` is the tool-specific JSON object."
        ),
        "properties": {
            "output": {
                "type": "string",
                "maxLength": output_size_limit,
                "description": "Human-readable result, bounded by the manifest output limit"
            },
            "structured": {
                "type": "object",
                "description": "Machine-readable tool-specific result; schema varies by tool"
            }
        },
        "required": ["output", "structured"],
        "additionalProperties": false
    })
}

/// Host platform named by a tool manifest declaration.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum HostPlatform {
    /// Microsoft Windows.
    Windows,
    /// Linux.
    Linux,
    /// Apple macOS.
    Macos,
}

/// Level of product support a tool declares for one host platform.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PlatformSupport {
    /// Supported by the packaged desktop product or documented headless Core CLI.
    Supported,
    /// Supported only by the headless Core CLI, not by a desktop UI.
    HeadlessOnly,
    /// The Rust implementation is expected to work but the product does not
    /// verify it; live availability must report a degraded state.
    Unverified,
    /// Not supported by the product on this platform.
    Unsupported,
}

/// One host-platform support declaration.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PlatformDeclaration {
    /// Platform the declaration applies to.
    pub platform: HostPlatform,
    /// Product support level on that platform.
    pub support: PlatformSupport,
}

/// Whether a tool remains usable without a desktop session.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum HeadlessSupport {
    /// The tool works the same way in headless Core.
    Full,
    /// The tool works with documented limitations in headless Core.
    #[default]
    Limited,
    /// The tool requires a desktop session.
    Unsupported,
}

/// Where the registered implementation is actually executed.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum ExecutionRoute {
    /// The tool-runtime registry dispatcher owns the implementation.
    #[default]
    Registry,
    /// Core intercepts the call before the registry and owns the effect.
    CoreGateway,
}

/// Stable code for the platform integration point a tool depends on.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum PlatformBackend {
    /// No platform integration beyond in-process computation.
    #[default]
    None,
    /// Workspace file operations through the sandbox.
    Filesystem,
    /// Direct process execution without a shell.
    Process,
    /// Platform shell (`PowerShell` on Windows, `sh` on Unix).
    PlatformShell,
    /// Allow-listed script interpreters.
    ScriptInterpreters,
    /// Git command-line client.
    GitCli,
    /// Cargo command-line client.
    CargoCli,
    /// External archive command-line client.
    ArchiveCli,
    /// In-process ZIP/TAR extraction and inspection.
    ArchiveInProcess,
    /// HTTP client with SSRF policy.
    HttpClient,
    /// Configured MCP server call.
    McpCall,
    /// In-memory MCP server registry.
    McpRegistry,
    /// Windows application catalog and process launcher.
    WindowsAppCatalog,
    /// Core-owned analysis kernel host.
    CoreKernelHost,
    /// Core-owned workflow runtime.
    CoreWorkflowRuntime,
    /// Core-owned agent and Hive runtime.
    CoreAgentRuntime,
    /// Core-owned project memory store.
    CoreMemoryStore,
    /// Core-owned goal store.
    CoreGoalStore,
    /// Core-owned read-only SQLite boundary.
    CoreSqliteBoundary,
    /// Core-owned image runtime.
    CoreImageRuntime,
    /// Core-owned tool catalog and skill catalog.
    CoreMetaCatalog,
}

/// Whether a tool can reach the network and how destinations are authorized.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum NetworkAccess {
    /// The tool never performs network I/O.
    #[default]
    None,
    /// Destinations are checked against the process-wide policy allow-list.
    PolicyAllowlist,
    /// Destinations come from user-configured MCP servers.
    ConfiguredServers,
    /// Destinations come from the configured model provider endpoint.
    ProviderEndpoint,
}

/// Lifecycle state of a registered tool.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum ToolLifecycleState {
    /// The tool is part of the active model catalog.
    #[default]
    Active,
    /// The id stays registered only so old conversations fail closed with a
    /// typed refusal; it must never be offered to the model.
    Retired,
}

/// One external program a tool may need at execution time.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ExternalDependency {
    /// Executable name resolved on `PATH`.
    pub program: String,
    /// Short purpose shown in diagnostics.
    pub purpose: String,
    /// Whether the tool still works without this program.
    pub optional: bool,
}

/// Where the tool implementation comes from.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ToolOrigin {
    /// Tool shipped with this runtime.
    Builtin,
    /// Tool exposed by a configured Model Context Protocol server.
    Mcp,
    /// Tool discovered from an installed catalog package.
    Catalog,
}

/// Declared class of effects a tool may cause.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SideEffectClass {
    /// The tool reads or computes without changing external state.
    ReadOnly,
    /// The tool may change workspace or application state.
    Mutating,
    /// The tool may remove or irreversibly replace data.
    Destructive,
    /// The tool communicates with a network service.
    Network,
}

/// Approval requirement applied before a tool call is dispatched.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalMode {
    /// The tool never requires a separate approval.
    Never,
    /// Approval is required when permission policy requests it.
    OnPermission,
    /// Every invocation requires an approval decision.
    Always,
}

/// Versioned description of a tool's interface and execution constraints.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ToolManifest {
    /// Schema discriminator; must equal [`MANIFEST_KIND`].
    pub kind: String,
    /// Stable identifier used to select this tool.
    pub tool_id: String,
    /// Version of the tool interface. Builtin manifests use
    /// [`crate::BUILTIN_TOOL_VERSION`].
    pub version: String,
    /// Display label for user-facing surfaces.
    pub display_name: String,
    /// Human-readable description of the tool's purpose.
    pub description: String,
    /// JSON Schema for accepted input; must be an object.
    pub input_schema: Value,
    /// JSON Schema for produced output; must be an object.
    pub output_schema: Value,
    /// Capability category used by policy and discovery.
    pub capability_class: String,
    /// Broad class of effects the tool may perform.
    pub side_effect: SideEffectClass,
    /// Identity of the provider that supplies the implementation.
    pub provider_identity: String,
    /// Permissions required before invocation.
    pub required_permissions: Vec<Permission>,
    /// Approval policy declared by the tool.
    pub approval: ApprovalMode,
    /// Workspace boundary applied to the tool.
    pub workspace_scope: String,
    /// Whether the tool is active or kept only for legacy refusal.
    #[serde(default)]
    pub lifecycle: ToolLifecycleState,
    /// Where the implementation is actually executed.
    #[serde(default)]
    pub execution_route: ExecutionRoute,
    /// Declared product support per host operating system.
    #[serde(default)]
    pub platforms: Vec<PlatformDeclaration>,
    /// Platform integration point the tool depends on.
    #[serde(default)]
    pub platform_backend: PlatformBackend,
    /// External programs the tool may need at execution time.
    #[serde(default)]
    pub external_dependencies: Vec<ExternalDependency>,
    /// Whether the tool remains usable in headless Core.
    #[serde(default)]
    pub headless_support: HeadlessSupport,
    /// Network reach and destination authorization mode.
    #[serde(default)]
    pub network_access: NetworkAccess,
    /// Fixed network hosts the tool may contact.
    ///
    /// Network tools whose destinations come from runtime policy, configured
    /// MCP servers, or the provider endpoint leave this empty and declare the
    /// mode in [`NetworkAccess`] instead; an empty list never means "no
    /// network" when `network_access` is not `None`.
    pub network_domains: Vec<String>,
    /// Secret identifiers the tool may reference.
    ///
    /// Provider credentials resolved by Core are not tool-level secrets and do
    /// not appear here; an empty list means the tool itself references no
    /// configured secret id.
    pub secret_references: Vec<String>,
    /// Maximum call duration in milliseconds.
    pub timeout_ms: u64,
    /// Maximum bytes emitted in each result representation.
    ///
    /// The registry truncates `ToolResult.output` and replaces an oversized
    /// serialized `structured` value with a bounded marker, so this value is an
    /// enforced per-field bound rather than an advisory hint.
    pub output_size_limit: u64,
    /// Retry behaviour category: `idempotent` (safe to repeat), `bounded`
    /// (read-only but expensive or externally variable), or `never` (mutating,
    /// destructive, or retired).
    pub retry_class: String,
    /// Whether the implementation observes the registry cancellation token.
    ///
    /// A tool that only stops because its future is dropped is not counted as
    /// cooperative: in-process or blocking work may continue after the caller
    /// has already received a cancellation error.
    pub supports_cancellation: bool,
    /// Origin category of the implementation.
    pub origin: ToolOrigin,
    /// Reference identifying the source of the implementation.
    pub source_reference: String,
    /// Optional package digest for catalog-provided tools.
    pub package_hash: Option<String>,
    /// Optional license identifier for the implementation package.
    pub license: Option<String>,
    /// Core version range supported by this tool.
    pub compatible_core: String,
    /// Tool manifest protocol version.
    pub protocol_version: String,
}

/// Validation failures for a tool manifest.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum ManifestError {
    /// The discriminator does not match the supported manifest schema.
    #[error("manifest kind must be {MANIFEST_KIND}")]
    WrongKind,
    /// A required string field is empty.
    #[error("manifest field is empty: {0}")]
    EmptyField(&'static str),
    /// An input or output schema is not a JSON object.
    #[error("schema must be a JSON object: {0}")]
    InvalidSchema(&'static str),
    /// A schema allows undeclared properties.
    #[error("manifest contains permissive additionalProperties schema")]
    PermissiveSchema,
    /// Timeout or maximum output size is zero.
    #[error("invalid timeout or output limit")]
    InvalidLimits,
    /// A host platform is declared more than once.
    #[error("duplicate platform declaration")]
    DuplicatePlatform,
    /// A retired tool declares an effect it can still perform.
    #[error("retired tools must be read-only")]
    RetiredToolHasEffect,
    /// An external dependency entry is empty or duplicated.
    #[error("invalid external dependency")]
    InvalidDependency,
}

impl ToolManifest {
    /// Checks required fields, object schemas, strict properties, and limits.
    pub fn validate(&self) -> Result<(), ManifestError> {
        if self.kind != MANIFEST_KIND {
            return Err(ManifestError::WrongKind);
        }
        for (n, v) in [
            ("tool_id", &self.tool_id),
            ("version", &self.version),
            ("provider_identity", &self.provider_identity),
            ("compatible_core", &self.compatible_core),
            ("protocol_version", &self.protocol_version),
            ("capability_class", &self.capability_class),
            ("workspace_scope", &self.workspace_scope),
            ("retry_class", &self.retry_class),
        ] {
            if v.trim().is_empty() {
                return Err(ManifestError::EmptyField(n));
            }
        }
        for (name, schema) in [
            ("input", &self.input_schema),
            ("output", &self.output_schema),
        ] {
            if !schema.is_object() {
                return Err(ManifestError::InvalidSchema(name));
            }
            if schema.get("additionalProperties") == Some(&Value::Bool(true)) {
                return Err(ManifestError::PermissiveSchema);
            }
        }
        if self.timeout_ms == 0 || self.output_size_limit == 0 {
            return Err(ManifestError::InvalidLimits);
        }
        let mut seen = std::collections::BTreeSet::new();
        for declaration in &self.platforms {
            if !seen.insert(declaration.platform) {
                return Err(ManifestError::DuplicatePlatform);
            }
        }
        let mut programs = std::collections::BTreeSet::new();
        for dependency in &self.external_dependencies {
            if dependency.program.trim().is_empty() || dependency.purpose.trim().is_empty() {
                return Err(ManifestError::InvalidDependency);
            }
            if !programs.insert(dependency.program.as_str()) {
                return Err(ManifestError::InvalidDependency);
            }
        }
        if self.lifecycle == ToolLifecycleState::Retired
            && self.side_effect != SideEffectClass::ReadOnly
        {
            return Err(ManifestError::RetiredToolHasEffect);
        }
        Ok(())
    }

    /// Returns the declared network mode, with a compatibility fallback for
    /// older manifests that listed fixed domains without the additive field.
    pub fn effective_network_access(&self) -> NetworkAccess {
        if self.network_access == NetworkAccess::None && !self.network_domains.is_empty() {
            NetworkAccess::PolicyAllowlist
        } else {
            self.network_access
        }
    }

    /// Returns whether the manifest declares product support on `platform`.
    ///
    /// `HeadlessOnly` counts as supported because the packaged Linux surface is
    /// the headless Core CLI; callers that need desktop support must inspect
    /// [`PlatformSupport`] themselves.
    pub fn supports_platform(&self, platform: HostPlatform) -> bool {
        self.platforms.iter().any(|declaration| {
            declaration.platform == platform
                && matches!(
                    declaration.support,
                    PlatformSupport::Supported | PlatformSupport::HeadlessOnly
                )
        })
    }

    /// Returns whether this tool may be offered to the model.
    pub fn is_active(&self) -> bool {
        self.lifecycle == ToolLifecycleState::Active
    }

    /// Serializes this manifest to JSON bytes.
    pub fn canonical_json(&self) -> Result<Vec<u8>, serde_json::Error> {
        serde_json::to_vec(self)
    }

    /// Computes a SHA-256 digest over the serialized manifest.
    pub fn canonical_hash(&self) -> Result<String, serde_json::Error> {
        let mut h = Sha256::new();
        h.update(self.canonical_json()?);
        Ok(format!("sha256:{}", hex::encode(h.finalize())))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn manifest() -> ToolManifest {
        ToolManifest {
            kind: MANIFEST_KIND.into(),
            tool_id: "test.read".into(),
            version: "1.0.0".into(),
            display_name: "Read".into(),
            description: "Read".into(),
            input_schema: serde_json::json!({"type":"object","properties":{"path":{"type":"string"}},"required":["path"]}),
            output_schema: serde_json::json!({"type":"object"}),
            capability_class: "read".into(),
            side_effect: SideEffectClass::ReadOnly,
            provider_identity: "builtin".into(),
            required_permissions: vec![Permission::FilesystemRead],
            approval: ApprovalMode::OnPermission,
            workspace_scope: "workspace".into(),
            lifecycle: ToolLifecycleState::Active,
            execution_route: ExecutionRoute::Registry,
            platforms: vec![
                PlatformDeclaration {
                    platform: HostPlatform::Windows,
                    support: PlatformSupport::Supported,
                },
                PlatformDeclaration {
                    platform: HostPlatform::Linux,
                    support: PlatformSupport::HeadlessOnly,
                },
            ],
            platform_backend: PlatformBackend::Filesystem,
            external_dependencies: vec![],
            headless_support: HeadlessSupport::Full,
            network_access: NetworkAccess::None,
            network_domains: vec![],
            secret_references: vec![],
            timeout_ms: 1000,
            output_size_limit: 1024,
            retry_class: "idempotent".into(),
            supports_cancellation: true,
            origin: ToolOrigin::Builtin,
            source_reference: "builtin".into(),
            package_hash: None,
            license: Some("MIT".into()),
            compatible_core: ">=0.1".into(),
            protocol_version: "1".into(),
        }
    }

    #[test]
    fn bounded_sqlite_and_archive_read_schemas_are_closed() {
        let sqlite_tables = builtin_input_schema("sqlite_inspect");
        assert_eq!(sqlite_tables["additionalProperties"], Value::Bool(false));
        assert_eq!(sqlite_tables["required"], serde_json::json!(["path"]));
        assert!(jsonschema::validator_for(&sqlite_tables)
            .expect("SQLite tables schema")
            .validate(&serde_json::json!({"path":"data.sqlite"}))
            .is_ok());

        let sqlite_schema = builtin_input_schema("sqlite_schema");
        assert_eq!(
            sqlite_schema["required"],
            serde_json::json!(["path", "table"])
        );
        assert!(sqlite_schema["properties"].get("action").is_none());

        let sqlite_query = builtin_input_schema("sqlite_query");
        let query_validator =
            jsonschema::validator_for(&sqlite_query).expect("SQLite query schema");
        assert!(query_validator
            .validate(&serde_json::json!({"path":"data.sqlite","query":"SELECT 1","limit":100}))
            .is_ok());
        assert!(query_validator
            .validate(&serde_json::json!({"path":"data.sqlite","query":"SELECT 1","limit":101}))
            .is_err());

        let archive = builtin_input_schema("archive_read");
        assert_eq!(archive["additionalProperties"], Value::Bool(false));
        assert_eq!(archive["required"], serde_json::json!(["archive", "entry"]));
        let archive_validator = jsonschema::validator_for(&archive).expect("archive read schema");
        assert!(archive_validator
            .validate(&serde_json::json!({"archive":"backup.zip","entry":"docs/readme.txt","offset_bytes":0,"limit_bytes":65536}))
            .is_ok());
        assert!(archive_validator
            .validate(&serde_json::json!({"archive":"backup.zip","entry":"docs/readme.txt","limit_bytes":65537}))
            .is_err());
    }

    #[test]
    fn round_trip_and_hash_are_stable() {
        let m = manifest();
        m.validate().unwrap();
        assert_eq!(m.canonical_hash().unwrap(), m.canonical_hash().unwrap());
        assert_eq!(
            serde_json::from_slice::<ToolManifest>(&m.canonical_json().unwrap()).unwrap(),
            m
        );
    }
    #[test]
    fn permissive_schema_is_rejected() {
        let mut m = manifest();
        m.input_schema = serde_json::json!({"type":"object","additionalProperties":true});
        assert_eq!(m.validate(), Err(ManifestError::PermissiveSchema));
    }

    #[test]
    fn bash_schema_declares_the_direct_executor_input() {
        let schema = builtin_input_schema("bash");

        assert_eq!(schema["required"], serde_json::json!([]));
        assert_eq!(
            schema["anyOf"],
            serde_json::json!([
                {"required": ["program"]},
                {"required": ["command"]}
            ])
        );
        assert_eq!(schema["properties"]["program"]["type"], "string");
        assert!(schema["properties"]["program"]["description"]
            .as_str()
            .is_some_and(|description| description.contains("run_script")));
        assert_eq!(schema["properties"]["command"]["type"], "string");
        assert_eq!(schema["properties"]["args"]["type"], "array");
        assert_eq!(schema["properties"]["cwd"]["type"], "string");
        assert!(schema["properties"].get("input").is_none());
    }

    #[test]
    fn glob_schema_requires_a_single_mask_or_a_list() {
        let schema = builtin_input_schema("glob");
        let validator = jsonschema::validator_for(&schema).expect("glob schema compiles");

        for valid in [
            serde_json::json!({"pattern": "**/*.rs"}),
            serde_json::json!({"path": "crates", "pattern": "**/*.rs"}),
            serde_json::json!({"pattern": ["*.rs", "*.toml"], "limit": 50}),
        ] {
            assert!(
                validator.validate(&valid).is_ok(),
                "expected valid glob input to pass schema: {valid}"
            );
        }
        for invalid in [
            serde_json::json!({}),
            serde_json::json!({"path": "crates"}),
            serde_json::json!({"pattern": []}),
        ] {
            assert!(
                validator.validate(&invalid).is_err(),
                "glob input without a mask must be rejected: {invalid}"
            );
        }

        let list_schema = builtin_input_schema("list_dir");
        let list_validator =
            jsonschema::validator_for(&list_schema).expect("list_dir schema compiles");
        for valid in [
            serde_json::json!({}),
            serde_json::json!({"path": "crates"}),
            serde_json::json!({"path": "crates", "limit": 50}),
        ] {
            assert!(
                list_validator.validate(&valid).is_ok(),
                "expected valid list_dir input to pass schema: {valid}"
            );
        }
        assert!(
            list_validator
                .validate(&serde_json::json!({"pattern": "**/*.rs"}))
                .is_err(),
            "list_dir must not accept a glob mask"
        );
        assert!(
            validator
                .validate(&serde_json::json!({"limit": 4097}))
                .is_err(),
            "limit above 4096 must be rejected by schema"
        );
    }

    #[test]
    fn workflow_tool_schemas_are_explicit_and_closed() {
        for (tool, required) in [
            ("workflow_get_catalog", serde_json::json!([])),
            (
                "workflow_start",
                serde_json::json!(["template_id", "inputs"]),
            ),
            ("workflow_get_status", serde_json::json!(["run_id"])),
            ("workflow_cancel", serde_json::json!(["run_id"])),
        ] {
            let schema = builtin_input_schema(tool);
            assert_eq!(schema["type"], "object");
            assert_eq!(schema["additionalProperties"], false);
            assert_eq!(schema["required"], required);
        }
        let start = builtin_input_schema("workflow_start");
        assert_eq!(
            start["properties"]["inputs"]["additionalProperties"]["type"],
            "string"
        );
    }

    #[test]
    fn self_development_schemas_are_explicit_and_closed() {
        for (tool, required) in [
            ("eva_workspace_read_file", serde_json::json!(["path"])),
            (
                "eva_workspace_write_file",
                serde_json::json!(["path", "content"]),
            ),
            ("eva_workspace_run_command", serde_json::json!(["command"])),
            ("eva_workspace_git_status", serde_json::json!([])),
            ("eva_workspace_git_diff", serde_json::json!([])),
            ("eva_workspace_git_commit", serde_json::json!(["message"])),
            ("eva_workspace_git_push", serde_json::json!([])),
            ("git_fetch", serde_json::json!(["remote", "branch"])),
            ("git_push", serde_json::json!(["remote", "branch"])),
        ] {
            let schema = builtin_input_schema(tool);
            assert_eq!(schema["type"], "object");
            assert_eq!(schema["additionalProperties"], false);
            assert_eq!(schema["required"], required);
            assert!(
                schema["properties"].get("action").is_none(),
                "{tool} must name its action in the tool id, not in the input"
            );
        }
    }

    #[test]
    fn read_many_schema_exposes_ordered_workspace_files_and_line_ranges() {
        let schema = builtin_input_schema("read_many");
        assert_eq!(schema["required"], serde_json::json!(["files"]));
        assert_eq!(schema["properties"]["files"]["type"], "array");
        assert_eq!(
            schema["properties"]["files"]["items"]["properties"]["path"]["type"],
            "string"
        );
        assert_eq!(
            schema["properties"]["files"]["items"]["properties"]["offset"]["minimum"],
            1
        );
        assert_eq!(
            schema["properties"]["files"]["items"]["properties"]["limit"]["maximum"],
            2000
        );
        assert_eq!(schema["additionalProperties"], false);
        assert_eq!(
            schema["properties"]["files"]["items"]["additionalProperties"],
            false
        );
    }

    #[test]
    fn patch_schema_requires_the_revision_precondition_the_executor_reads() {
        // tools/patch.rs deserializes expected_hash as a required field. The
        // declared schema must say the same, otherwise the catalog probe is
        // rejected and edit silently leaves the model catalog.
        let schema = builtin_input_schema("edit");

        assert_eq!(
            schema["required"],
            serde_json::json!(["path", "expected_hash"])
        );
        assert_eq!(schema["properties"]["expected_hash"]["type"], "string");
        assert_eq!(schema["properties"]["old_text"]["type"], "string");
        assert_eq!(schema["properties"]["new_text"]["type"], "string");
    }

    #[test]
    fn no_registered_builtin_tool_falls_back_to_the_generic_input_schema() {
        // The fallback advertises a lone `input` field, so a model faithfully
        // sends `{"input":{}}` to a tool whose executor expects `path` or no
        // arguments at all. Every registered tool must declare its own schema.
        let fallback = builtin_input_schema("__no_such_tool__");
        assert!(fallback["properties"].get("input").is_some());

        for manifest in crate::ToolRegistry::bootstrap().manifests() {
            assert_ne!(
                manifest.input_schema, fallback,
                "{} declares no explicit input schema and would advertise a generic `input` field",
                manifest.tool_id
            );
        }
    }

    #[test]
    fn no_registered_tool_asks_for_an_action_discriminator() {
        // The action belongs to the tool id: a model must be able to pick the
        // operation by name without reading a per-tool `action` enum.
        for manifest in crate::ToolRegistry::bootstrap().manifests() {
            assert!(
                manifest.input_schema["properties"].get("action").is_none(),
                "{} still advertises an action property",
                manifest.tool_id
            );
            let required = manifest.input_schema["required"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            assert!(
                !required.iter().any(|field| field == "action"),
                "{} still requires an action field",
                manifest.tool_id
            );
        }
    }

    #[test]
    fn canonical_tool_id_rewrites_only_the_historical_separator() {
        assert_eq!(canonical_tool_id("git.status"), "git_status");
        assert_eq!(
            canonical_tool_id("git.worktree.create"),
            "git_worktree_create"
        );
        assert_eq!(canonical_tool_id("git_status"), "git_status");
        assert_eq!(canonical_tool_id("plain"), "plain");
    }

    #[test]
    fn tool_namespace_splits_both_canonical_and_historical_ids() {
        // Historical and dotted spellings keep their family.
        assert_eq!(tool_namespace("filesystem.read"), "filesystem");
        assert_eq!(tool_namespace("git_worktree_create"), "git");
        assert_eq!(tool_namespace("git.worktree.create"), "git");
        // Short agent-facing ids carry no namespace segment, so their family is
        // declared explicitly instead of being read off the id.
        assert_eq!(tool_namespace("read"), "filesystem");
        assert_eq!(tool_namespace("read_many"), "filesystem");
        assert_eq!(tool_namespace("write"), "filesystem");
        assert_eq!(tool_namespace("edit"), "filesystem");
        assert_eq!(tool_namespace("grep"), "filesystem");
        assert_eq!(tool_namespace("glob"), "filesystem");
        assert_eq!(tool_namespace("list_dir"), "filesystem");
        assert_eq!(tool_namespace("run_analysis"), "analysis");
        assert_eq!(tool_namespace("run_script"), "script");
        assert_eq!(tool_namespace("file_move"), "filesystem");
        assert_eq!(tool_namespace("mkdir"), "filesystem");
        assert_eq!(tool_namespace("bash"), "shell");
        assert_eq!(tool_namespace("web_fetch"), "http");
        // An id without a separator is its own namespace.
        assert_eq!(tool_namespace("plain"), "plain");
    }

    #[test]
    fn git_readers_declare_exactly_the_fields_their_executors_accept() {
        let status = builtin_input_schema("git_status");
        assert_eq!(status["additionalProperties"], false);
        assert!(
            status["properties"]
                .as_object()
                .is_none_or(|properties| properties.is_empty()),
            "git_status takes no arguments"
        );

        let diff = builtin_input_schema("git_diff");
        assert_eq!(diff["properties"]["path"]["type"], "string");
        assert!(
            diff["properties"].get("reference").is_none(),
            "git_diff must not advertise the git_show `reference` field"
        );

        let show = builtin_input_schema("git_show");
        assert_eq!(show["properties"]["reference"]["type"], "string");
        assert_eq!(show["properties"]["stat_only"]["type"], "boolean");

        let commit = builtin_input_schema("git_commit");
        assert_eq!(commit["additionalProperties"], false);
        assert_eq!(commit["required"], serde_json::json!(["message"]));
        assert_eq!(commit["properties"]["message"]["type"], "string");
        assert_eq!(commit["properties"]["paths"]["type"], "array");
        assert_eq!(commit["properties"]["paths"]["items"]["type"], "string");
    }

    #[test]
    fn grep_schema_accepts_single_and_array_queries_and_globs() {
        let schema = builtin_input_schema("grep");
        let validator = jsonschema::validator_for(&schema).expect("grep schema compiles");

        assert!(schema["properties"]["query"]["description"]
            .as_str()
            .is_some_and(
                |description| description.contains("literal") && description.contains("regex=true")
            ));
        assert!(schema["properties"]["regex"]["description"]
            .as_str()
            .is_some_and(|description| description.contains("Set true")
                && description.contains("|")
                && description.contains("built-in fallback")));

        for valid in [
            serde_json::json!({"query": "needle"}),
            serde_json::json!({"query": ["one", "two"], "glob": ["*.rs", "*.toml"], "limit": 50}),
            serde_json::json!({"query": "needle", "glob": "*.md", "regex": true, "ignore_case": true}),
        ] {
            assert!(
                validator.validate(&valid).is_ok(),
                "expected valid grep input to pass schema: {valid}"
            );
        }

        assert!(
            validator
                .validate(&serde_json::json!({"query": []}))
                .is_err(),
            "empty query array must be rejected by schema"
        );
        assert!(
            validator
                .validate(&serde_json::json!({"query": "needle", "limit": 1001}))
                .is_err(),
            "limit above 1000 must be rejected by schema"
        );
    }

    #[test]
    fn goal_creation_advertises_the_executor_budget_limits() {
        let schema = builtin_input_schema("goal_create");
        let criteria = &schema["properties"]["success_criteria"];
        assert_eq!(
            criteria["maxItems"],
            crate::tools::goal::MAX_SUCCESS_CRITERIA
        );
        let budget = &schema["properties"]["continuation_budget"];
        assert_eq!(budget["minimum"], 1);
        assert_eq!(budget["maximum"], 50);
    }

    #[test]
    fn goal_create_schema_matches_core_owned_progress() {
        let schema = builtin_input_schema("goal_create");
        let validator = jsonschema::validator_for(&schema).expect("goal schema compiles");
        for input in [
            serde_json::json!({"objective": "Ship"}),
            serde_json::json!({"objective": "Ship", "success_criteria": ["Done"], "continuation_budget": 50}),
        ] {
            assert!(validator.validate(&input).is_ok());
            assert!(crate::tools::goal::parse_create_input(&input).is_ok());
        }
        assert!(validator.validate(&serde_json::json!({})).is_err());
        assert!(validator
            .validate(&serde_json::json!({"objective": "Ship", "progress_summary": "Done"}))
            .is_err());
        assert!(validator
            .validate(&serde_json::json!({"objective": "Ship", "continuation_budget": 51}))
            .is_err());
    }

    #[test]
    fn goal_verify_schema_requires_core_evidence_reference() {
        let schema = builtin_input_schema("goal_verify");
        let validator = jsonschema::validator_for(&schema).expect("goal schema compiles");

        assert!(validator
            .validate(&serde_json::json!({
                "goal_id": "goal-1",
                "criterion_id": "criterion-1",
                "evidence_summary": "The tool output confirms the criterion"
            }))
            .is_err());
        assert!(validator
            .validate(&serde_json::json!({
                "goal_id": "goal-1",
                "criterion_id": "criterion-1",
                "evidence_ref": "task-1/read/uuid",
                "evidence_summary": "The tool output confirms the criterion"
            }))
            .is_ok());
    }

    #[test]
    fn bash_schema_accepts_program_or_legacy_command() {
        let schema = builtin_input_schema("bash");
        let validator = jsonschema::validator_for(&schema).expect("bash schema compiles");

        assert!(validator
            .validate(&serde_json::json!({"program": "git", "args": ["--version"]}))
            .is_ok());
        assert!(validator
            .validate(&serde_json::json!({"command": "git --version"}))
            .is_ok());
        assert!(
            validator.validate(&serde_json::json!({})).is_err(),
            "bash must require either program or command"
        );
    }

    #[test]
    fn shell_schema_requires_the_command_line() {
        let schema = builtin_input_schema("shell");
        let validator = jsonschema::validator_for(&schema).expect("shell schema compiles");

        assert!(validator
            .validate(&serde_json::json!({
                "command": "Get-ChildItem | Sort-Object Length -Descending | Select-Object -First 5",
                "cwd": "crates",
                "timeout_ms": 120_000,
                "dry_run": true
            }))
            .is_ok());
        assert!(
            validator.validate(&serde_json::json!({})).is_err(),
            "shell must require a command"
        );
        assert!(
            validator
                .validate(&serde_json::json!({"command": "ls", "program": "x"}))
                .is_err(),
            "shell must reject unknown fields"
        );
        assert_eq!(tool_namespace("shell"), "shell");
    }

    #[test]
    fn file_move_copy_delete_schemas_match_executor_contracts() {
        let move_schema = builtin_input_schema("file_move");
        assert!(
            move_schema["properties"].get("recursive").is_none(),
            "file_move must not advertise ignored recursive parameter"
        );
        let move_validator =
            jsonschema::validator_for(&move_schema).expect("file_move schema compiles");
        assert!(move_validator
            .validate(&serde_json::json!({"from": "a.txt", "to": "b.txt", "expected_hash": "abc"}))
            .is_ok());
        assert!(move_validator
            .validate(&serde_json::json!({"from": "dir_a", "to": "dir_b"}))
            .is_ok());
        assert!(move_validator
            .validate(&serde_json::json!({"from": "dir_a", "to": "dir_b", "recursive": true}))
            .is_err());

        let copy_schema = builtin_input_schema("file_copy");
        let copy_validator =
            jsonschema::validator_for(&copy_schema).expect("file_copy schema compiles");
        assert!(copy_validator
            .validate(&serde_json::json!({"from": "a.txt", "to": "b.txt", "expected_hash": "abc"}))
            .is_ok());
        assert!(copy_validator
            .validate(&serde_json::json!({"from": "dir_a", "to": "dir_b", "recursive": true}))
            .is_ok());
        assert!(
            copy_validator
                .validate(&serde_json::json!({"from": "a.txt", "to": "b.txt"}))
                .is_err(),
            "file_copy must require expected_hash (file) or recursive (directory)"
        );

        let delete_schema = builtin_input_schema("file_delete");
        let delete_validator =
            jsonschema::validator_for(&delete_schema).expect("file_delete schema compiles");
        assert!(delete_validator
            .validate(&serde_json::json!({"path": "a.txt", "expected_hash": "abc"}))
            .is_ok());
        assert!(delete_validator
            .validate(&serde_json::json!({"path": "dir_a", "recursive": true}))
            .is_ok());
        assert!(
            delete_validator
                .validate(&serde_json::json!({"path": "a.txt"}))
                .is_err(),
            "file_delete must require expected_hash (file) or recursive (directory)"
        );
    }

    #[test]
    fn logs_grep_schema_omits_ignored_context_lines_field() {
        let schema = builtin_input_schema("logs_grep");
        assert!(
            schema["properties"].get("context_lines").is_none(),
            "logs_grep must not advertise ignored context_lines parameter"
        );
    }

    #[test]
    fn output_envelope_names_both_tool_result_fields_and_the_bound() {
        let schema = builtin_output_schema("read", 4096);
        assert_eq!(schema["type"], "object");
        assert_eq!(
            schema["required"],
            serde_json::json!(["output", "structured"])
        );
        assert_eq!(schema["properties"]["output"]["type"], "string");
        assert_eq!(schema["properties"]["output"]["maxLength"], 4096);
        assert_eq!(schema["properties"]["structured"]["type"], "object");
        assert_eq!(schema["additionalProperties"], false);
        assert!(schema["description"]
            .as_str()
            .is_some_and(|description| description.contains("read")));
    }

    #[test]
    fn added_manifest_fields_keep_old_json_readable_with_defaults() {
        // Older catalog records and receipts contain manifests without the
        // platform/lifecycle additions. Deserialization must stay additive.
        let mut value = serde_json::to_value(manifest()).expect("manifest json");
        let object = value.as_object_mut().expect("manifest object");
        for field in [
            "lifecycle",
            "execution_route",
            "platforms",
            "platform_backend",
            "external_dependencies",
            "headless_support",
            "network_access",
        ] {
            object.remove(field);
        }
        let restored: ToolManifest = serde_json::from_value(value).expect("old manifest shape");
        assert_eq!(restored.lifecycle, ToolLifecycleState::Active);
        assert_eq!(restored.execution_route, ExecutionRoute::Registry);
        assert!(restored.platforms.is_empty());
        assert_eq!(restored.platform_backend, PlatformBackend::None);
        assert!(restored.external_dependencies.is_empty());
        assert_eq!(restored.network_access, NetworkAccess::None);
        assert!(restored.is_active());
    }

    #[test]
    fn platform_declarations_are_unique_and_retired_tools_are_read_only() {
        let mut value = manifest();
        value.platforms.push(PlatformDeclaration {
            platform: HostPlatform::Windows,
            support: PlatformSupport::Supported,
        });
        assert_eq!(value.validate(), Err(ManifestError::DuplicatePlatform));

        let mut retired = manifest();
        retired.lifecycle = ToolLifecycleState::Retired;
        retired.side_effect = SideEffectClass::Mutating;
        assert_eq!(retired.validate(), Err(ManifestError::RetiredToolHasEffect));
    }

    #[test]
    fn fixed_domains_keep_old_manifests_readable_as_policy_allowlists() {
        let mut value = manifest();
        value.network_domains = vec!["example.com".into()];
        assert_eq!(
            value.effective_network_access(),
            NetworkAccess::PolicyAllowlist
        );
        value.network_access = NetworkAccess::ConfiguredServers;
        assert_eq!(
            value.effective_network_access(),
            NetworkAccess::ConfiguredServers
        );
        value.validate().expect("declared network mode is valid");
    }

    #[test]
    fn platform_support_distinguishes_desktop_and_headless() {
        let mut value = manifest();
        value.platforms = vec![
            PlatformDeclaration {
                platform: HostPlatform::Windows,
                support: PlatformSupport::Supported,
            },
            PlatformDeclaration {
                platform: HostPlatform::Linux,
                support: PlatformSupport::HeadlessOnly,
            },
            PlatformDeclaration {
                platform: HostPlatform::Macos,
                support: PlatformSupport::Unsupported,
            },
        ];
        assert!(value.supports_platform(HostPlatform::Windows));
        assert!(value.supports_platform(HostPlatform::Linux));
        assert!(!value.supports_platform(HostPlatform::Macos));
    }
}
