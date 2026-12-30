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
const LOCAL_BUILD_ALLOWED: &str = "Допустимо: встроенные read/grep/glob для файлов; отдельные команды git status/diff/log/add/commit, git show HEAD:путь и git ls-remote origin refs/tags/префикс* через структурированные program/args, git ls-remote origin refs/heads/main, gh run list/view, журналы задания CI через bash program gh с args [api, repos/OWNER/REPO/actions/jobs/JOB_ID/logs] и expected_ci_sha (точный SHA), GET gh api repos/{owner}/{repo}/commits?sha=main&per_page=3 через bash с program и args (один элемент массива для endpoint), статический cargo_fmt с check=true (без сборки и тестов), run_script с interpreter=powershell и script=scripts/pre-push-check.ps1, без args. Не объединяй команды в shell. Сборку и тесты выполняет CI после push.";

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
    let direct_cwd = if name == "bash" {
        crate::shell::resolve_invocation(input).and_then(|(_, _, cwd)| cwd)
    } else {
        None
    };
    let cwd = direct_cwd
        .as_deref()
        .or_else(|| input.get("cwd").and_then(Value::as_str))?;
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
    if name == "bash" {
        if let Some((program, args, _)) = crate::shell::resolve_invocation(input) {
            let mut words = vec![program.as_str()];
            words.extend(args.iter().map(String::as_str));
            return command_matches(&words, &predicate, 2);
        }
        // A malformed legacy input cannot spawn. Keep the existing
        // conservative publication detection for its rejected shell-like text.
        if input.get("program").is_some() {
            return false;
        }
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
    } else if name == "cargo_fmt" {
        // Check-only is the default. Explicit formatting is a file mutation.
        input
            .get("check")
            .is_some_and(|check| check.as_bool() != Some(true))
    } else if matches!(
        name,
        "shell" | "bash" | "run_script" | "eva_workspace_run_command"
    ) {
        if name == "bash" {
            let exact = direct_invocation_allowed(input, |program, args| {
                allowed_direct_project_command(program, args)
                    && (program == "gh"
                        || (program == "git"
                            && args.first().is_some_and(|arg| {
                                matches!(
                                    *arg,
                                    "status"
                                        | "diff"
                                        | "log"
                                        | "rev-parse"
                                        | "ls-files"
                                        | "show"
                                        | "ls-remote"
                                )
                            })))
            });
            // Legacy strings keep their previous conservative restriction;
            // parsing quotes never widens the project allowlist.
            !exact
                || (input.get("program").is_none()
                    && !input
                        .get("command")
                        .and_then(Value::as_str)
                        .is_some_and(read_only_command))
        } else {
            !input
                .get("command")
                .and_then(Value::as_str)
                .is_some_and(read_only_command)
        }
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
            "status" | "diff" | "log" | "rev-parse" | "ls-files" | "show" | "ls-remote",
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
    let instructions = match std::fs::read_to_string(root.join("AGENTS.md")) {
        Ok(instructions) => instructions,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return false,
        // Invalid UTF-8, access errors, and transient filesystem failures cannot
        // be interpreted as permission to mutate an owner-authorized project.
        Err(_) => return true,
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
            !crate::shell::is_verified_ci_job_log(input)
                && (!direct_invocation_allowed(input, allowed_direct_project_command)
                    || (input.get("program").is_none()
                        && !input
                            .get("command")
                            .and_then(Value::as_str)
                            .is_some_and(allowed_project_command)))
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
    denied.then(|| local_build_denial("project_rule_denied: AGENTS.md prohibits local builds and tests; use authorized CI. Use one supported command per call. For remote read use bash program git with args [ls-remote, origin, refs/heads/main], or program gh with args [api, repos/OWNER/REPO/commits?sha=main&per_page=3]. No shell chaining or mutating API options".to_owned()))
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

// Match exactly the same direct argv that would be spawned, never a second
// parser's interpretation of quotes, whitespace or the legacy cwd prefix.
fn direct_invocation_allowed(input: &Value, allowed: impl FnOnce(&str, &[&str]) -> bool) -> bool {
    crate::shell::resolve_invocation(input).is_some_and(|(program, args, _)| {
        let words = args.iter().map(String::as_str).collect::<Vec<_>>();
        allowed(&program, &words)
    })
}

fn safe_ref_part(part: &str) -> bool {
    !part.is_empty()
        && !part.starts_with('-')
        && !part.starts_with('.')
        && !part.ends_with('.')
        && !part.contains("..")
        && part
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
}

fn read_only_remote_ref(words: &[&str]) -> bool {
    matches!(words,
        ["git", "ls-remote", "origin", name] if
            safe_ref_part(name)
            || name.strip_prefix("refs/heads/").is_some_and(safe_ref_part)
            || name.strip_prefix("refs/tags/").is_some_and(safe_ref_part))
}

// Only repository Git evidence endpoints, GET (no method, body, headers, or
// input flags). Raw shell text never accepts query delimiters.
fn read_only_git_api(endpoint: &str, structured: bool) -> bool {
    let (path, query) = match endpoint.split_once('?') {
        Some((path, query)) if structured => (path, Some(query)),
        Some(_) => return false,
        None => (endpoint, None),
    };
    let parts: Vec<_> = path.split('/').collect();
    if parts.len() < 4
        || parts[0] != "repos"
        || parts
            .iter()
            .any(|part| part.is_empty() || *part == "." || *part == "..")
    {
        return false;
    }
    let repo_part = |part: &str| safe_ref_part(part) || matches!(part, "{owner}" | "{repo}");
    if !repo_part(parts[1]) || !repo_part(parts[2]) {
        return false;
    }
    match (parts.get(3..), query) {
        (Some(["branches", branch]), None) => safe_ref_part(branch),
        (Some(["git", "ref", "heads", branch]), None) => safe_ref_part(branch),
        (Some(["git", "ref", "tags", tags @ ..]), None) => {
            !tags.is_empty() && tags.iter().all(|p| safe_ref_part(p))
        }
        (Some(["git", "tags", sha]), None) => {
            !sha.is_empty() && sha.chars().all(|c| c.is_ascii_hexdigit())
        }
        (Some(["commits"]), Some(query)) => {
            let mut sha_seen = false;
            let mut limit_seen = false;
            for pair in query.split('&') {
                let Some((key, value)) = pair.split_once('=') else {
                    return false;
                };
                match key {
                    "sha" if !sha_seen && safe_ref_part(value) => sha_seen = true,
                    "per_page"
                        if !limit_seen
                            && value.parse::<u8>().is_ok_and(|n| (1..=100).contains(&n)) =>
                    {
                        limit_seen = true;
                    }
                    _ => return false,
                }
            }
            sha_seen
        }
        _ => false,
    }
}

fn allowed_direct_project_command(program: &str, args: &[&str]) -> bool {
    let mut words = vec![program];
    words.extend_from_slice(args);
    if read_only_remote_ref(&words) {
        return true;
    }
    // Only structured argv can express literal path specs/patterns. No
    // options, shell expansion, external diff, or arbitrary refs are accepted.
    if let ["git", "show", object] = words.as_slice() {
        if let Some((revision, path)) = object.split_once(':') {
            let safe_revision = matches!(revision, "HEAD" | "origin/main")
                || (revision.len() == 40 && revision.chars().all(|c| c.is_ascii_hexdigit()));
            let safe_path = !path.is_empty()
                && path.split('/').all(|part| {
                    !part.is_empty()
                        && part != "."
                        && part != ".."
                        && !part.starts_with('-')
                        && part
                            .chars()
                            .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
                });
            return safe_revision && safe_path;
        }
    }
    if let ["git", "ls-remote", "origin", pattern] = words.as_slice() {
        if let Some(prefix) = pattern
            .strip_prefix("refs/tags/")
            .and_then(|tag| tag.strip_suffix('*'))
        {
            return safe_ref_part(prefix);
        }
    }
    if let ["gh", "api", endpoint] = words.as_slice() {
        return read_only_git_api(endpoint, true);
    }
    // A constrained JSON projection of branch HEAD is also read-only.
    if let ["gh", "api", endpoint, "--jq", "{sha: .commit.sha, url: .commit.html_url}"] =
        words.as_slice()
    {
        return read_only_git_api(endpoint, false) && endpoint.contains("/branches/");
    }
    if program == "git" && args.first() == Some(&"log") {
        return args[1..].iter().all(|arg| {
            if let Some(format) = arg.strip_prefix("--format=") {
                return !format.is_empty()
                    && format.len() <= 256
                    && format
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || "%-_. :|".contains(c));
            }
            if let Some(date) = arg.strip_prefix("--date=") {
                return matches!(date, "iso" | "iso-strict" | "short" | "relative" | "unix");
            }
            safe_word(arg) && !forbidden_git_option(arg)
        });
    }
    // Retain the previous conservative classifier for ordinary tokens.
    safe_word(program)
        && args.iter().all(|arg| argument_word(arg))
        && allowed_project_command(&words.join(" "))
}

fn forbidden_git_option(word: &str) -> bool {
    word.starts_with("--ext-diff")
        || word.starts_with("--textconv")
        || word.starts_with("--output")
        || word.starts_with("--exec")
        || word.starts_with("--config")
}

fn gh_read_command(words: &[&str]) -> bool {
    match words {
        ["gh", "api", endpoint] => read_only_git_api(endpoint, false),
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
    if read_only_remote_ref(&words) {
        return true;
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
        | ["git", "show", ..] => !words.iter().any(|word| forbidden_git_option(word)),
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
        assert!(
            denial_for_root(root.path(), "cargo_fmt", &serde_json::json!({"check":true})).is_none()
        );
        assert!(denial_for_root(root.path(), "bash", &serde_json::json!({"program":"pwsh","args":["-NoProfile","-File","scripts/pre-push-check.ps1"]})).is_some());
        // Generic cargo/PowerShell execution stays forbidden.
        std::fs::write(
            root.path().join("AGENTS.md"),
            "Do not build or test locally.\nDo not edit files.",
        )
        .unwrap();
        assert!(file_policy_denial(
            root.path(),
            "cargo_fmt",
            &serde_json::json!({"check":false})
        )
        .is_some());
        assert!(
            file_policy_denial(root.path(), "cargo_fmt", &serde_json::json!({"check":true}))
                .is_none()
        );
    }

    #[test]
    fn read_only_remote_evidence_is_not_a_local_build() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(
            root.path().join("AGENTS.md"),
            "Do not build or test locally.\nDo not edit files.",
        )
        .unwrap();
        for args in [
            serde_json::json!({"program":"git","args":["ls-remote","origin","main"]}),
            serde_json::json!({"program":"git","args":["ls-remote","origin","refs/heads/main"]}),
            serde_json::json!({"program":"git","args":["log","-n","3","--date=iso","--format=%H%n%an %ad%n%s%n"]}),
            serde_json::json!({"program":"gh","args":["api","repos/example/project/branches/main","--jq","{sha: .commit.sha, url: .commit.html_url}"]}),
            serde_json::json!({"program":"gh","args":["api","repos/example/project/commits?sha=main&per_page=3"]}),
            serde_json::json!({"program":"gh","args":["api","repos/example/project/git/ref/heads/main"]}),
        ] {
            assert!(
                denial_for_root(root.path(), "bash", &args).is_none(),
                "{args}"
            );
            assert!(
                file_policy_denial(root.path(), "bash", &args).is_none(),
                "{args}"
            );
        }
        for args in [
            serde_json::json!({"program":"git log","args":["-n","3"]}),
            serde_json::json!({"program":"git","args":["ls-remote","ext::evil","refs/heads/main"]}),
            serde_json::json!({"program":"git","args":["ls-remote","origin","--upload-pack=bad"]}),
            serde_json::json!({"program":"git","args":["log","--output=bad","--format=%H"]}),
            serde_json::json!({"program":"gh","args":["api","repos/example/project/branches/main","-X","DELETE"]}),
            serde_json::json!({"program":"gh","args":["api","repos/example/project/commits?sha=main&per_page=3&unexpected=true"]}),
            serde_json::json!({"program":"gh","args":["api","repos/example/project/actions/secrets"]}),
            serde_json::json!({"command":"git ls-remote origin main && cargo test"}),
            serde_json::json!({"command":"gh api repos/example/project/commits?sha=main&per_page=3"}),
        ] {
            assert!(
                denial_for_root(root.path(), "bash", &args).is_some(),
                "{args}"
            );
            assert!(
                file_policy_denial(root.path(), "bash", &args).is_some(),
                "{args}"
            );
        }
    }

    #[test]
    fn structured_git_evidence_accepts_only_safe_object_and_tag_patterns() {
        for args in [
            vec!["show", "HEAD:android/release-version.txt"],
            vec!["show", "origin/main:android/app/build.gradle"],
            vec!["ls-remote", "origin", "refs/tags/module-android-v*"],
        ] {
            assert!(allowed_direct_project_command("git", &args), "{args:?}");
        }
        for args in [
            vec!["show", "HEAD:../secret"],
            vec!["show", "HEAD:/etc/passwd"],
            vec!["show", "HEAD:android/build.gradle;cargo test"],
            vec!["show", "--textconv", "HEAD:android/app/build.gradle"],
            vec!["ls-remote", "origin", "refs/tags/*"],
            vec!["ls-remote", "origin", "refs/tags/module-*android*"],
            vec![
                "ls-remote",
                "https://example.com",
                "refs/tags/module-android-v*",
            ],
        ] {
            assert!(!allowed_direct_project_command("git", &args), "{args:?}");
        }
        assert!(!allowed_project_command(
            "git show HEAD:android/release-version.txt"
        ));
        assert!(!allowed_project_command(
            "git ls-remote origin refs/tags/module-android-v*"
        ));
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
    fn only_structured_verified_ci_job_logs_cross_local_build_gate() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(
            root.path().join("AGENTS.md"),
            "ЛОКАЛЬНО НИЧЕГО НЕ СОБИРАЕМ И НЕ ТЕСТИРУЕМ",
        )
        .unwrap();
        let endpoint = "repos/team/project/actions/jobs/123/logs";
        let sha = "1234567890abcdef1234567890abcdef12345678";
        assert!(denial_for_root(
            root.path(),
            "bash",
            &serde_json::json!({"program":"gh","args":["api",endpoint],"expected_ci_sha":sha})
        )
        .is_none());
        assert!(denial_for_root(
            root.path(),
            "bash",
            &serde_json::json!({"program":"gh","args":["api",endpoint]})
        )
        .is_some());
        assert!(denial_for_root(root.path(), "bash", &serde_json::json!({"program":"gh","args":["api",endpoint,"--method","POST"],"expected_ci_sha":sha})).is_some());
        assert!(denial_for_root(
            root.path(),
            "shell",
            &serde_json::json!({"command":format!("gh api {endpoint}")})
        )
        .is_some());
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
        let context = crate::ToolContext {
            workspace_root: root.path().to_path_buf(),
            task_id: uuid::Uuid::nil(),
            session_id: None,
            progress_tx: None,
            eva_workspace_root: None,
            self_development_profile: None,
            agent_depth: 0,
            self_development_test_gate: std::sync::Arc::new(tokio::sync::Mutex::new(
                crate::tools::self_development::TestGate::default(),
            )),
        };
        assert!(!crate::local_assistant_scoped_write_project_policy_allows(
            &context,
            "edit",
            &serde_json::json!({"path":"nested/note.txt"})
        ));
        assert!(crate::local_assistant_scoped_write_project_policy_allows(
            &context,
            "edit",
            &serde_json::json!({"path":"sibling.txt"})
        ));
    }

    #[test]
    fn invalid_utf8_agents_file_fails_closed_for_owner_file_effects() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("AGENTS.md"), [0xff, 0xfe]).unwrap();
        assert!(forbids_file_edits(root.path()));
    }

    #[test]
    fn bash_publication_policy_uses_exact_quoted_direct_argv() {
        assert!(is_git_push_call(
            "bash",
            &serde_json::json!({"command": r#""git" "push" origin main"#})
        ));
        assert!(is_git_push_call(
            "bash",
            &serde_json::json!({"command": r#"cd "some directory" && git push origin main"#})
        ));
        assert!(!is_git_push_call(
            "bash",
            &serde_json::json!({"command": r#"git commit -m "literal git push && text""#})
        ));
        let root = tempfile::tempdir().unwrap();
        std::fs::write(
            root.path().join("AGENTS.md"),
            "Do not build or test locally.",
        )
        .unwrap();
        // Exact parsing does not remove the earlier conservative raw form restriction.
        assert!(denial_for_root(
            root.path(),
            "bash",
            &serde_json::json!({"command": r#""cargo" "build""#})
        )
        .is_some());
        assert!(denial_for_root(
            root.path(),
            "bash",
            &serde_json::json!({"command": r#"git log --format="%H %P %s""#})
        )
        .is_some());
    }

    #[test]
    fn legacy_cd_is_subject_to_the_actual_nested_project_rule() {
        let root = tempfile::tempdir().unwrap();
        let nested = root.path().join("nested directory");
        std::fs::create_dir(&nested).unwrap();
        std::fs::write(nested.join("AGENTS.md"), "Do not build or test locally").unwrap();
        let context = crate::ToolContext {
            workspace_root: root.path().to_path_buf(),
            task_id: uuid::Uuid::nil(),
            session_id: None,
            progress_tx: None,
            eva_workspace_root: None,
            self_development_profile: None,
            agent_depth: 1,
            self_development_test_gate: std::sync::Arc::new(tokio::sync::Mutex::new(
                crate::tools::self_development::TestGate::default(),
            )),
        };
        let result = denial(
            &context,
            "bash",
            &serde_json::json!({"command": r#"cd "nested directory" && cargo test"#}),
        );
        assert_eq!(result.map(|denial| denial.rule), Some("local_build"));
        assert!(denial(
            &context,
            "bash",
            &serde_json::json!({"command": "cargo test"})
        )
        .is_none());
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
