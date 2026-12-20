use serde_json::Value;
use std::path::Path;

use crate::shell_command;

/// A project rule that denied a tool call, with recovery information.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RuleDenial {
    /// Stable rule identifier (`local_build`, `file_edits`, `publication`).
    pub rule: &'static str,
    /// Human-readable reason naming the rule and the blocked operation.
    pub reason: String,
    /// Permitted way to reach the same goal under the rule.
    pub allowed: String,
}

const FILE_EDIT_ALLOWED: &str = "Допустимо: чтение, поиск (grep, glob, list_dir), git status/diff/log и другие операции без изменения файлов. Изменения может внести только человек.";
const PUBLICATION_ALLOWED: &str = "Допустимо: подготовить коммит локально (git add, git commit) и сообщить хозяину, что публикация готова и ожидает его решения. Просмотр релизов (gh release view) разрешён.";
const LOCAL_BUILD_ALLOWED: &str = "Допустимо: чтение и поиск файлов, git status/diff/log/add/commit, gh run list/view для проверки CI, скрипт pre-push-check. Сборку и тесты выполняет CI после push; сообщи хозяину, если без локальной проверки не обойтись.";

fn file_edit_denial(scope: &str) -> RuleDenial {
    RuleDenial {
        rule: "file_edits",
        reason: format!("project_rule_denied: {scope}"),
        allowed: FILE_EDIT_ALLOWED.into(),
    }
}

fn publication_denial(reason: String) -> RuleDenial {
    RuleDenial {
        rule: "publication",
        reason,
        allowed: PUBLICATION_ALLOWED.into(),
    }
}

fn local_build_denial(reason: String) -> RuleDenial {
    RuleDenial {
        rule: "local_build",
        reason,
        allowed: LOCAL_BUILD_ALLOWED.into(),
    }
}

/// Applies explicit local validation restrictions in the workspace and working directory.
/// Other free-form instructions remain guidance until a structured policy exists.
pub(crate) fn denial(
    context: &crate::ToolContext,
    name: &str,
    input: &Value,
) -> Option<RuleDenial> {
    let root = if name.starts_with("eva_workspace_") {
        context
            .eva_workspace_root
            .as_deref()
            .unwrap_or(&context.workspace_root)
    } else {
        &context.workspace_root
    };
    if let Some(reason) = publication_policy_denial(root, name, input) {
        return Some(reason);
    }
    if let Some(reason) = file_policy_denial(root, name, input) {
        return Some(reason);
    }
    if file_edit_tool(name) {
        if forbids_file_edits(root) {
            return Some(file_edit_denial(
                "AGENTS.md explicitly prohibits file changes",
            ));
        }
        for key in ["path", "from", "to", "source", "destination"] {
            let Some(path) = input.get(key).and_then(Value::as_str) else {
                continue;
            };
            let Ok(base) = root.canonicalize() else {
                continue;
            };
            let mut target = base.join(path);
            // New files may not exist yet. Resolve their nearest existing parent.
            while !target.exists() && target.pop() {}
            let Ok(target) = target.canonicalize() else {
                continue;
            };
            if !target.starts_with(&base) {
                continue;
            }
            for ancestor in target.ancestors().take_while(|path| *path != base) {
                if ancestor.is_dir() && forbids_file_edits(ancestor) {
                    return Some(file_edit_denial(
                        "nested AGENTS.md explicitly prohibits file changes",
                    ));
                }
            }
        }
    }
    if let Some(reason) = denial_for_root(root, name, input) {
        return Some(reason);
    }
    // Resolve only the requested working directory inside the workspace.
    // The sandbox independently rejects paths outside it.
    let cwd = input.get("cwd").and_then(Value::as_str)?;
    let base = root.canonicalize().ok()?;
    let target = base.join(cwd).canonicalize().ok()?;
    if !target.starts_with(&base) {
        return None;
    }
    for ancestor in target.ancestors().take_while(|path| *path != base) {
        if let Some(reason) = publication_policy_denial(ancestor, name, input) {
            return Some(reason);
        }
        if let Some(reason) = file_policy_denial(ancestor, name, input) {
            return Some(reason);
        }
        if let Some(reason) = denial_for_root(ancestor, name, input) {
            return Some(reason);
        }
    }
    None
}

fn publication_policy_denial(root: &Path, name: &str, input: &Value) -> Option<RuleDenial> {
    let instructions = std::fs::read_to_string(root.join("AGENTS.md")).ok()?;
    let forbidden = instructions.lines().any(|line| {
        let line = line
            .trim()
            .trim_start_matches("- ")
            .trim_start_matches("* ")
            .trim()
            .trim_end_matches(['.', '!'])
            .to_lowercase();
        matches!(
            line.as_str(),
            "не публикуй релизы"
                | "не выполняй публикацию"
                | "do not publish releases"
                | "never publish releases"
        )
    });
    if !forbidden {
        return None;
    }
    (is_publication_call_with_push(name, input, false))
        .then(|| {
            publication_denial(
                "project_rule_denied: AGENTS.md explicitly prohibits publication; this command publishes a release or package".into(),
            )
        })
}

/// Identifies direct release and package publication calls in shell tools.
/// Script contents and arbitrary indirect commands cannot be classified here.
pub fn is_publication_call(name: &str, input: &Value) -> bool {
    is_publication_call_with_push(name, input, true)
}

/// Detects release and package publication independently of Git pushes.
pub fn is_release_publication_call(name: &str, input: &Value) -> bool {
    is_publication_call_with_push(name, input, false)
}

/// Detects direct Git pushes across the registered tool interfaces.
pub fn is_git_push_call(name: &str, input: &Value) -> bool {
    if matches!(name, "git_push" | "eva_workspace_git_push") {
        return true;
    }
    any_shell_command(name, input, is_git_push_words)
}

fn is_git_push_words(words: &[&str]) -> bool {
    let Some(program) = words.first() else {
        return false;
    };
    let program = program.rsplit(['/', '\\']).next().unwrap_or(program);
    if !program.eq_ignore_ascii_case("git") && !program.eq_ignore_ascii_case("git.exe") {
        return false;
    }
    let mut args = words.iter().skip(1);
    while let Some(arg) = args.next() {
        match *arg {
            "-C" | "-c" | "--git-dir" | "--work-tree" | "--namespace" => {
                if args.next().is_none() {
                    return false;
                }
            }
            flag if flag.starts_with("--git-dir=")
                || flag.starts_with("--work-tree=")
                || flag.starts_with("--namespace=") => {}
            command => return command.eq_ignore_ascii_case("push"),
        }
    }
    false
}

fn command_matches(words: &[&str], predicate: &impl Fn(&[&str]) -> bool, depth: u8) -> bool {
    if predicate(words) {
        return true;
    }
    if depth == 0 {
        return false;
    }
    let Some(program) = words.first() else {
        return false;
    };
    let program = program
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(program)
        .to_ascii_lowercase();
    let flag = match program.trim_end_matches(".exe") {
        "pwsh" | "powershell" => "-command",
        "bash" | "sh" => "-c",
        "cmd" => "/c",
        _ => return false,
    };
    let Some(index) = words
        .iter()
        .position(|word| word.eq_ignore_ascii_case(flag))
    else {
        return false;
    };
    let Some(script) = words.get(index + 1) else {
        return false;
    };
    shell_command::parse_command_line(script)
        .iter()
        .any(|command| {
            let nested: Vec<_> = command
                .words
                .iter()
                .map(|word| word.text.as_str())
                .collect();
            command_matches(&nested, predicate, depth - 1)
        })
}

fn any_shell_command(name: &str, input: &Value, predicate: impl Fn(&[&str]) -> bool) -> bool {
    if !matches!(name, "shell" | "bash" | "eva_workspace_run_command") {
        return false;
    }
    if name == "bash" && input.get("program").is_some() {
        let Some(program) = input.get("program").and_then(Value::as_str) else {
            return false;
        };
        let mut words = vec![program];
        words.extend(
            input
                .get("args")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(Value::as_str),
        );
        return command_matches(&words, &predicate, 2);
    }
    let Some(command) = input.get("command").and_then(Value::as_str) else {
        return false;
    };
    shell_command::parse_command_line(command)
        .iter()
        .any(|command| {
            let Some((program, args)) = shell_command::program_and_args(command) else {
                return false;
            };
            let mut words = vec![program.as_str()];
            words.extend(args.iter().map(String::as_str));
            command_matches(&words, &predicate, 2)
        })
}

fn is_publication_call_with_push(name: &str, input: &Value, include_push: bool) -> bool {
    if matches!(name, "git_push" | "eva_workspace_git_push") {
        return include_push;
    }
    any_shell_command(name, input, |words| {
        is_release_publication(words, include_push)
    })
}

fn is_release_publication(command: &[&str], include_push: bool) -> bool {
    if is_git_push_words(command) {
        return include_push;
    }
    let words: Vec<_> = command
        .iter()
        .enumerate()
        .map(|(index, word)| {
            if index == 0 {
                word.rsplit(['/', '\\'])
                    .next()
                    .unwrap_or(word)
                    .trim_end_matches(".exe")
                    .to_ascii_lowercase()
            } else {
                word.to_ascii_lowercase()
            }
        })
        .collect();
    let words: Vec<_> = words.iter().map(String::as_str).collect();
    match words.as_slice() {
        ["gh", "release", "create" | "edit" | "upload", ..]
        | ["cargo" | "npm" | "pnpm" | "yarn", "publish", ..]
        | ["npm" | "pnpm" | "yarn", "run", "publish", ..]
        | ["docker", "push", ..]
        | ["dotnet", "nuget", "push", ..] => true,
        ["gh", "api", rest @ ..] => {
            rest.iter().any(|arg| arg.contains("/releases"))
                && rest.iter().any(|arg| {
                    matches!(
                        *arg,
                        "post"
                            | "patch"
                            | "put"
                            | "delete"
                            | "-f"
                            | "--field"
                            | "--raw-field"
                            | "--input"
                    )
                })
        }
        _ => false,
    }
}

fn file_policy_denial(root: &Path, name: &str, input: &Value) -> Option<RuleDenial> {
    if !forbids_file_edits(root) {
        return None;
    }
    let blocked = if file_edit_tool(name) {
        true
    } else if matches!(
        name,
        "shell" | "bash" | "run_script" | "eva_workspace_run_command"
    ) {
        let command = input.get("command").and_then(Value::as_str);
        let direct = input
            .get("program")
            .and_then(Value::as_str)
            .and_then(|program| {
                let args = input.get("args").and_then(Value::as_array)?;
                let words: Option<Vec<_>> = args.iter().map(Value::as_str).collect();
                let words = words?;
                if !safe_word(program) || words.iter().any(|word| !argument_word(word)) {
                    return None;
                }
                Some(format!("{program} {}", words.join(" ")))
            });
        let resolved = if name == "bash" && input.get("program").is_some() {
            direct.as_deref()
        } else {
            command
        };
        !resolved.map(read_only_command).unwrap_or(false)
    } else {
        false
    };
    blocked.then(|| file_edit_denial("AGENTS.md explicitly prohibits file changes"))
}

fn read_only_command(command: &str) -> bool {
    let words: Vec<_> = command.split_whitespace().collect();
    if words.first() == Some(&"gh") {
        return gh_read_command(&words);
    }
    matches!(
        words.as_slice(),
        [
            "git",
            "status" | "diff" | "log" | "rev-parse" | "ls-files" | "show",
            ..
        ]
    ) && allowed_project_command(command)
}

fn file_edit_tool(name: &str) -> bool {
    matches!(
        name,
        "write"
            | "edit"
            | "file_delete"
            | "file_move"
            | "file_copy"
            | "mkdir"
            | "archive_create"
            | "archive_extract"
            | "eva_workspace_write_file"
            | "git_reset"
            | "git_merge"
            | "git_cherry_pick"
            | "git_stash_apply"
    )
}

fn forbids_file_edits(root: &Path) -> bool {
    let Ok(instructions) = std::fs::read_to_string(root.join("AGENTS.md")) else {
        return false;
    };
    instructions.lines().any(|line| {
        let line = line
            .trim()
            .trim_start_matches("- ")
            .trim_start_matches("* ")
            .trim()
            .trim_end_matches(['.', '!'])
            .to_lowercase();
        matches!(
            line.as_str(),
            "не изменяй файлы"
                | "не редактируй файлы"
                | "do not modify files"
                | "do not edit files"
        )
    })
}

fn denial_for_root(root: &Path, name: &str, input: &Value) -> Option<RuleDenial> {
    let instructions = std::fs::read_to_string(root.join("AGENTS.md")).ok()?;
    let lower = instructions.to_lowercase();
    let forbidden = lower.contains("локально ничего не собираем и не тестируем")
        || lower.contains("do not build or test locally")
        || lower.contains("do not run builds or tests locally");
    if !forbidden {
        return None;
    }
    let denied = match name {
        "cargo_build" | "cargo_test" | "cargo_check" | "cargo_clippy" => true,
        "shell" | "eva_workspace_run_command" => input
            .get("command")
            .and_then(Value::as_str)
            .map(|command| !allowed_project_command(command))
            .unwrap_or(true),
        "bash" => {
            if let Some(program) = input.get("program").and_then(Value::as_str) {
                let args = input.get("args").and_then(Value::as_array);
                let words = args
                    .map(|args| args.iter().map(Value::as_str).collect::<Option<Vec<_>>>())
                    .unwrap_or_else(|| Some(Vec::new()));
                match words {
                    Some(words)
                        if words.iter().all(|word| argument_word(word)) && safe_word(program) =>
                    {
                        !allowed_project_command(&format!("{program} {}", words.join(" ")))
                    }
                    _ => true,
                }
            } else {
                input
                    .get("command")
                    .and_then(Value::as_str)
                    .map(|command| !allowed_project_command(command))
                    .unwrap_or(true)
            }
        }
        "run_script" => {
            let script = input
                .get("script")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let interpreter = input
                .get("interpreter")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let no_args = input
                .get("args")
                .map(|a| a.as_array().map(Vec::is_empty).unwrap_or(false))
                .unwrap_or(true);
            !(script.replace('\\', "/").trim_start_matches("./") == "scripts/pre-push-check.ps1"
                && interpreter.eq_ignore_ascii_case("powershell")
                && no_args)
        }
        _ => false,
    };
    denied.then(|| local_build_denial("project_rule_denied: AGENTS.md prohibits local builds and tests; use authorized CI. Use supported Git and GitHub commands or the documented pre-push script under this restriction".to_owned()))
}

fn safe_word(word: &str) -> bool {
    !word.is_empty()
        && word
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._/-".contains(c))
}

fn argument_word(word: &str) -> bool {
    !word.is_empty()
        && word
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._/-,{}".contains(c))
}

fn read_only_git_api(endpoint: &str) -> bool {
    let parts: Vec<_> = endpoint.split('/').collect();
    if parts.len() < 6
        || parts[0] != "repos"
        || parts
            .iter()
            .any(|part| part.is_empty() || *part == "." || *part == "..")
    {
        return false;
    }
    let repo_part = |part: &str| safe_word(part) || matches!(part, "{owner}" | "{repo}");
    if !repo_part(parts[1]) || !repo_part(parts[2]) || parts[3] != "git" {
        return false;
    }
    match parts[4] {
        "ref" => parts.len() >= 7 && parts[5] == "tags" && parts[6..].iter().all(|p| safe_word(p)),
        "tags" => parts.len() == 6 && parts[5].chars().all(|c| c.is_ascii_hexdigit()),
        _ => false,
    }
}

fn gh_read_command(words: &[&str]) -> bool {
    match words {
        ["gh", "api", endpoint] => read_only_git_api(endpoint),
        ["gh", "run", "list" | "view", rest @ ..] | ["gh", "release", "view", rest @ ..] => {
            let mut args = rest.iter();
            while let Some(arg) = args.next() {
                if arg.starts_with("--") {
                    if !matches!(
                        *arg,
                        "--json" | "--limit" | "--branch" | "--workflow" | "--repo" | "--commit"
                    ) {
                        return false;
                    }
                    let Some(value) = args.next() else {
                        return false;
                    };
                    if value.starts_with('-')
                        || !argument_word(value)
                        || value.contains('{')
                        || value.contains('}')
                    {
                        return false;
                    }
                } else if !safe_word(arg) || arg.starts_with('-') {
                    return false;
                }
            }
            true
        }
        _ => false,
    }
}

// Arbitrary shell text, interpreters, redirection and command composition cannot
// be reliably classified without executing them. Keep this allowlist narrow.
fn allowed_project_command(command: &str) -> bool {
    let words: Vec<_> = command.split_whitespace().collect();
    if words.first() == Some(&"gh") {
        return gh_read_command(&words);
    }
    if !words.iter().all(|word| safe_word(word)) {
        return false;
    }
    match words.as_slice() {
        ["git", "add", ..]
        | ["git", "commit", ..]
        | ["git", "status", ..]
        | ["git", "diff", ..]
        | ["git", "log", ..]
        | ["git", "rev-parse", ..]
        | ["git", "ls-files", ..]
        | ["git", "show", ..] => !words.iter().any(|word| {
            word.starts_with("--ext-diff")
                || word.starts_with("--textconv")
                || word.starts_with("--output")
                || word.starts_with("--exec")
                || word.starts_with("--config")
        }),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_workspace_rule_blocks_builds_and_ambiguous_execution() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(
            root.path().join("AGENTS.md"),
            "ЛОКАЛЬНО НИЧЕГО НЕ СОБИРАЕМ И НЕ ТЕСТИРУЕМ",
        )
        .unwrap();
        for (tool, input) in [
            ("cargo_test", serde_json::json!({})),
            (
                "shell",
                serde_json::json!({"command":"git status; cargo test"}),
            ),
            (
                "bash",
                serde_json::json!({"program":"cargo","args":["build"]}),
            ),
            (
                "bash",
                serde_json::json!({"program":"python","args":["-c","run()"]}),
            ),
            (
                "run_script",
                serde_json::json!({"interpreter":"powershell","script":"scripts/test.ps1"}),
            ),
            (
                "eva_workspace_run_command",
                serde_json::json!({"command":"npm run build"}),
            ),
        ] {
            assert!(
                denial_for_root(root.path(), tool, &input).is_some(),
                "{tool}"
            );
        }
        for command in [
            "git diff --check",
            "git add src/lib.rs",
            "git commit -m fix",
            "gh run view 123",
            "gh run list",
            "gh release view",
        ] {
            assert!(
                denial_for_root(
                    root.path(),
                    "shell",
                    &serde_json::json!({"command":command})
                )
                .is_none(),
                "{command}"
            );
        }
        assert!(denial_for_root(
            root.path(),
            "run_script",
            &serde_json::json!({"interpreter":"powershell","script":"scripts/pre-push-check.ps1"})
        )
        .is_none());
    }

    #[test]
    fn publication_classifier_covers_typed_and_shell_calls() {
        assert!(is_git_push_call(
            "shell",
            &serde_json::json!({"command":"pwsh -NoProfile -Command \"git -C repo push origin main\""})
        ));
        assert!(is_release_publication_call(
            "bash",
            &serde_json::json!({"program":"bash","args":["-c","npm publish"]})
        ));
        assert!(is_release_publication_call(
            "shell",
            &serde_json::json!({"command":"git push origin main && npm publish"})
        ));
        assert!(!is_release_publication_call(
            "shell",
            &serde_json::json!({"command":"git push origin main"})
        ));
        assert!(is_publication_call(
            "shell",
            &serde_json::json!({"command":"git status && git push origin main"})
        ));
        assert!(is_publication_call(
            "bash",
            &serde_json::json!({"program":"git","args":["push","origin","main"]})
        ));
        assert!(is_publication_call("git_push", &serde_json::json!({})));
        assert!(is_publication_call(
            "eva_workspace_git_push",
            &serde_json::json!({})
        ));
        assert!(is_publication_call(
            "bash",
            &serde_json::json!({"program":"gh","args":["release","create","v1"]})
        ));
        assert!(is_publication_call(
            "shell",
            &serde_json::json!({"command":"git status; npm publish"})
        ));
        assert!(!is_publication_call(
            "shell",
            &serde_json::json!({"command":"gh release view v1"})
        ));
        assert!(!is_publication_call(
            "run_script",
            &serde_json::json!({"script":"release.ps1"})
        ));
    }

    #[test]
    fn explicit_publication_ban_allows_release_inspection() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("AGENTS.md"), "Do not publish releases.").unwrap();
        assert!(publication_policy_denial(
            root.path(),
            "shell",
            &serde_json::json!({"command":"gh release create v1"})
        )
        .is_some());
        assert!(publication_policy_denial(
            root.path(),
            "bash",
            &serde_json::json!({"program":"npm", "args":["publish"]})
        )
        .is_some());
        assert!(publication_policy_denial(
            root.path(),
            "shell",
            &serde_json::json!({"command":"gh api -X POST repos/a/b/releases"})
        )
        .is_some());
        assert!(publication_policy_denial(
            root.path(),
            "shell",
            &serde_json::json!({"command":"npm run publish"})
        )
        .is_some());
        assert!(publication_policy_denial(
            root.path(),
            "shell",
            &serde_json::json!({"command":"gh release view v1"})
        )
        .is_none());
        assert!(publication_policy_denial(
            root.path(),
            "shell",
            &serde_json::json!({"command":"gh api repos/a/b/releases/latest"})
        )
        .is_none());
    }

    #[test]
    fn permits_only_read_only_github_evidence_requests() {
        for command in [
            "gh run list --json databaseId,status,conclusion --limit 10",
            "gh run view 123 --json status,conclusion",
            "gh api repos/{owner}/{repo}/git/ref/tags/module-core-v1",
            "gh api repos/example/project/git/tags/0123456789abcdef",
        ] {
            assert!(allowed_project_command(command), "{command}");
        }
        for command in [
            "gh api repos/example/project/git/ref/tags/v1 --method POST",
            "gh api repos/example/project/git/refs",
            "gh api repos/example/project/git/tags/../refs",
            "gh run view 123 --log > output",
            "gh run list --template arbitrary",
            "gh release create v1",
            "gh api repos/example/project/git/tags/abc -f body=bad",
        ] {
            assert!(!allowed_project_command(command), "{command}");
        }
    }

    #[test]
    fn explicit_file_edit_prohibition_is_scoped_to_directory() {
        let root = tempfile::tempdir().unwrap();
        let nested = root.path().join("nested");
        std::fs::create_dir(&nested).unwrap();
        std::fs::write(nested.join("AGENTS.md"), "Do not edit files.").unwrap();
        assert!(forbids_file_edits(&nested));
        assert!(!forbids_file_edits(root.path()));
        assert!(file_edit_tool("edit"));
        assert!(!file_edit_tool("read"));
    }

    #[test]
    fn nested_working_directory_rules_do_not_apply_to_siblings() {
        let root = tempfile::tempdir().unwrap();
        let nested = root.path().join("nested");
        std::fs::create_dir(&nested).unwrap();
        std::fs::write(nested.join("AGENTS.md"), "Do not build or test locally").unwrap();
        assert!(denial_for_root(&nested, "cargo_test", &serde_json::json!({})).is_some());
        assert!(denial_for_root(root.path(), "cargo_test", &serde_json::json!({})).is_none());
    }

    #[test]
    fn restriction_is_scoped_to_workspace() {
        let root = tempfile::tempdir().unwrap();
        assert!(denial_for_root(root.path(), "cargo_test", &serde_json::json!({})).is_none());
    }
}
