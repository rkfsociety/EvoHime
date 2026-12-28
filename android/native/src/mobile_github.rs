//! Scoped user-token GitHub adapter. Model calls can read and propose; only
//! the explicit Android review action can publish a commit.
use super::mobile_network as net;
use evohime_model_gateway::tools::{NativeToolCall, ToolSpec};
use futures_util::StreamExt;
use reqwest::{Method, Url};
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::net::IpAddr;
use std::sync::{Arc, Mutex};

#[path = "mobile_github_actions.rs"]
mod actions;

pub(super) use actions::{
    commit_status, scheduled_repair_evidence, scheduled_repair_spec, ScheduledRepairEvidence,
};
const API: &str = "https://api.github.com/";
const LIMIT: usize = 4 * 1024 * 1024;
#[cfg(test)]
use evohime_tools_workspace::remote_edit::{
    diff_lines, exact_edits, normalize_plan, MAX_REVIEW_LINES,
};
use evohime_tools_workspace::remote_edit::{
    merge_plans, safe_text, valid_path, MAX_FILES, MAX_FILE_CONTENT, MAX_PATCH_EDITS,
    MAX_PLAN_CONTENT, MAX_PLAN_JSON,
};
use evohime_tools_workspace::remote_publish::{self, previous_file, PublicationBackend};
const MAX_CONTENT: usize = 256 * 1024;
use evohime_core::portable_agent::{MAX_REMOTE_RANGE_CHARS, MAX_REMOTE_RANGE_TEXT_BYTES};
const MAX_STAGED_RANGE_CHARS: usize = 4000;
const READ_CACHE_BYTES: usize = 8 * 1024 * 1024;
type FileKey = (String, String, String);
#[derive(Default)]
struct ReadCache {
    files: VecDeque<(FileKey, Arc<str>)>,
    bytes: usize,
}
impl ReadCache {
    fn get(&self, key: &FileKey) -> Option<Arc<str>> {
        self.files
            .iter()
            .find(|(candidate, _)| candidate == key)
            .map(|(_, text)| Arc::clone(text))
    }
    fn insert(&mut self, key: FileKey, text: Arc<str>) {
        if self.get(&key).is_some() || text.len() > READ_CACHE_BYTES {
            return;
        }
        while self.files.len() >= 16 || self.bytes.saturating_add(text.len()) > READ_CACHE_BYTES {
            let Some((_, old)) = self.files.pop_front() else {
                break;
            };
            self.bytes = self.bytes.saturating_sub(old.len());
        }
        self.bytes += text.len();
        self.files.push_back((key, text));
    }
}

pub(super) struct Account {
    token: String,
    pub(super) repository: String,
    pub(super) branch: String,
    login: String,
    id: u64,
    read_cache: Arc<Mutex<ReadCache>>,
    tree_cache: Arc<tokio::sync::Mutex<VecDeque<(String, String, String, Vec<Value>)>>>,
}

fn sha(s: &str) -> bool {
    s.len() == 40 && s.bytes().all(|b| b.is_ascii_hexdigit())
}
// Accept the common ./ prefix while preserving traversal and absolute paths
// for the strict repository-relative validator to reject.
pub(super) fn relative_path(mut path: &str) -> &str {
    while let Some(rest) = path.strip_prefix("./") {
        path = rest;
    }
    path
}
// Directory filters are inside the already selected Git tree, not paths on
// the device. Only explicit root aliases and one trailing directory slash
// are normalized. File reads and write-plan validation remain strict.
pub(super) fn tree_prefix(raw: &str) -> Result<&str, &'static str> {
    if matches!(raw, "" | "." | "./" | "/") {
        return Ok("");
    }
    let relative = relative_path(raw);
    if matches!(relative, "" | ".") {
        return Ok("");
    }
    if relative.starts_with('/')
        || (relative.as_bytes().get(1) == Some(&b':')
            && relative.as_bytes()[0].is_ascii_alphabetic())
    {
        return Err("github_invalid_path");
    }
    let prefix = relative.strip_suffix('/').unwrap_or(relative);
    if !valid_path(prefix) {
        return Err("github_invalid_path");
    }
    Ok(prefix)
}
fn segment(s: &str, max: usize) -> bool {
    !s.is_empty()
        && s.len() <= max
        && !matches!(s, "." | "..")
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}
fn target(repository: &str, branch: &str) -> Result<(), &'static str> {
    let (owner, repo) = repository
        .split_once('/')
        .ok_or("github_invalid_repository")?;
    if !segment(owner, 39)
        || !segment(repo, 100)
        || branch.len() > 150
        || branch.contains("..")
        || branch.split('/').any(|s| {
            !segment(s, 100) || s.starts_with('.') || s.ends_with('.') || s.ends_with(".lock")
        })
    {
        return Err("github_invalid_scope");
    }
    Ok(())
}
fn next_page(page: u64, count: usize) -> u64 {
    if page < 10000 && count == 100 {
        page + 1
    } else {
        0
    }
}
fn token_valid(token: &str) -> bool {
    token.len() >= 20
        && token.len() <= 512
        && token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_')
        && (token.starts_with("github_pat_")
            || token.starts_with("ghp_")
            || token.starts_with("gho_")
            || token.starts_with("ghu_"))
}
fn string<'a>(v: &'a Value, k: &str) -> Result<&'a str, &'static str> {
    v.get(k)
        .and_then(Value::as_str)
        .ok_or("github_invalid_input")
}
impl Account {
    pub(super) fn parse(token: String, scope: &str) -> Result<Self, String> {
        let v: Value = serde_json::from_str(scope).map_err(|_| "github_invalid_scope")?;
        let repository = v["repository"].as_str().unwrap_or("").to_owned();
        let branch = v["branch"].as_str().unwrap_or("").to_owned();
        let login = string(&v, "login")?.to_owned();
        let id = v["id"].as_u64().ok_or("github_invalid_account")?;
        if !repository.is_empty() {
            target(&repository, &branch)?;
        } else if !branch.is_empty() {
            return Err("github_invalid_scope".into());
        }
        if !token_valid(&token) || !segment(&login, 39) || id == 0 {
            return Err("github_invalid_account".into());
        }
        Ok(Self {
            token,
            repository,
            branch,
            login,
            id,
            read_cache: Arc::new(Mutex::new(ReadCache::default())),
            tree_cache: Arc::new(tokio::sync::Mutex::new(VecDeque::new())),
        })
    }
    fn with_target(&self, repository: &str, branch: &str) -> Result<Self, &'static str> {
        target(repository, branch)?;
        Ok(Self {
            token: self.token.clone(),
            repository: repository.to_owned(),
            branch: branch.to_owned(),
            login: self.login.clone(),
            id: self.id,
            read_cache: Arc::clone(&self.read_cache),
            tree_cache: Arc::clone(&self.tree_cache),
        })
    }
}
async fn select_target(account: &Account, input: &Value) -> Result<Account, &'static str> {
    let repo = input["repository"].as_str().unwrap_or(&account.repository);
    if repo.is_empty() {
        return Err("github_repository_required");
    }
    let branch = input["branch"].as_str().filter(|s| !s.is_empty());
    if let Some(branch) = branch {
        return account.with_target(repo, branch);
    }
    if repo == account.repository && !account.branch.is_empty() {
        return account.with_target(repo, &account.branch);
    }
    let provisional = account.with_target(repo, "main")?;
    let info = get(&provisional, repo_route(&provisional, &[])?).await?;
    account.with_target(repo, string(&info, "default_branch")?)
}
fn route(parts: &[&str]) -> Result<Url, &'static str> {
    let mut url = Url::parse(API).map_err(|_| "github_invalid_url")?;
    {
        let mut p = url.path_segments_mut().map_err(|_| "github_invalid_url")?;
        p.pop_if_empty().extend(parts.iter().copied());
    }
    Ok(url)
}
fn repo_route(account: &Account, suffix: &[&str]) -> Result<Url, &'static str> {
    let (owner, repo) = account
        .repository
        .split_once('/')
        .ok_or("github_invalid_repository")?;
    let mut parts = vec!["repos", owner, repo];
    parts.extend_from_slice(suffix);
    route(&parts)
}
async fn request(
    token: &str,
    method: Method,
    url: Url,
    body: Option<Value>,
    raw: bool,
) -> Result<String, &'static str> {
    // Only reads are retried. A mutation may already have reached GitHub.
    let attempts = if method == Method::GET { 3 } else { 1 };
    for attempt in 0..attempts {
        let result = request_once(token, method.clone(), url.clone(), body.clone(), raw).await;
        if attempt + 1 < attempts
            && result
                .as_ref()
                .is_err_and(|code| retryable_read_error(code))
        {
            tokio::time::sleep(std::time::Duration::from_millis(250 << attempt)).await;
        } else {
            return result;
        }
    }
    Err("github_network_error")
}
fn retryable_read_error(code: &str) -> bool {
    matches!(
        code,
        "github_network_error" | "network_dns_timeout" | "network_dns_failed"
    )
}
async fn request_once(
    token: &str,
    method: Method,
    url: Url,
    body: Option<Value>,
    raw: bool,
) -> Result<String, &'static str> {
    if url.host_str() != Some("api.github.com") || !token_valid(token) {
        return Err("github_invalid_account");
    }
    let client = net::pinned_client(&url).await?;
    let mut req = client
        .request(method, url)
        .bearer_auth(token)
        .header(
            "Accept",
            if raw {
                "application/vnd.github.raw+json"
            } else {
                "application/vnd.github+json"
            },
        )
        .header("X-GitHub-Api-Version", "2022-11-28");
    if let Some(value) = body {
        req = req.json(&value);
    }
    let res = req.send().await.map_err(|_| "github_network_error")?;
    if !res
        .remote_addr()
        .is_some_and(|a| matches!(a.ip(),IpAddr::V4(ip) if net::public_ipv4(ip)))
    {
        return Err("github_peer_denied");
    }
    let status = res.status().as_u16();
    if matches!(status, 502 | 503 | 504) {
        return Err("github_network_error");
    }
    let rate_limited = res
        .headers()
        .get("x-ratelimit-remaining")
        .is_some_and(|v| v.as_bytes() == b"0")
        || res.headers().contains_key("retry-after");
    if status == 401 {
        return Err("github_auth_failed");
    }
    if status == 404 {
        return Err("github_not_found");
    }
    if status == 429 || (status == 403 && rate_limited) {
        return Err("github_rate_limit");
    }
    if !matches!(status, 200..=299 | 403 | 409 | 422) {
        return Err("github_http_error");
    }
    if res.content_length().is_some_and(|n| n > LIMIT as u64) {
        return Err("github_response_too_large");
    }
    let mut bytes = Vec::new();
    let mut stream = res.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|_| "github_network_error")?;
        if bytes.len().saturating_add(chunk.len()) > LIMIT {
            return Err("github_response_too_large");
        }
        bytes.extend_from_slice(&chunk);
    }
    if !matches!(status, 200..=299) {
        return Err(github_rejection(status, &bytes));
    }
    String::from_utf8(bytes).map_err(|_| "github_non_text")
}
// Classify only known signals; never persist GitHub's raw response or credentials.
fn github_rejection(status: u16, body: &[u8]) -> &'static str {
    if let Ok(value) = serde_json::from_slice::<Value>(body) {
        let denied = |message: &str| {
            let message = message.to_ascii_lowercase();
            message.contains("workflow")
                && (message.contains("scope")
                    || message.contains("permission")
                    || message.contains("refusing to allow"))
        };
        if value["message"].as_str().is_some_and(denied)
            || value["errors"].as_array().is_some_and(|errors| {
                errors.iter().any(|e| {
                    e.as_str()
                        .or_else(|| e["message"].as_str())
                        .is_some_and(denied)
                })
            })
        {
            return "github_workflow_permission";
        }
    }
    if status == 403 {
        "github_permission_or_rate_limit"
    } else {
        "github_conflict_or_validation"
    }
}
async fn get(account: &Account, url: Url) -> Result<Value, &'static str> {
    let text = request(&account.token, Method::GET, url, None, false).await?;
    serde_json::from_str(&text).map_err(|_| "github_invalid_response")
}
async fn mutate(
    account: &Account,
    method: Method,
    url: Url,
    body: Value,
) -> Result<Value, &'static str> {
    let text = request(&account.token, method, url, Some(body), false).await?;
    serde_json::from_str(&text).map_err(|_| "github_invalid_response")
}
async fn identity(token: &str) -> Result<Value, &'static str> {
    let text = request(token, Method::GET, route(&["user"])?, None, false).await?;
    let v: Value = serde_json::from_str(&text).map_err(|_| "github_invalid_response")?;
    if !segment(string(&v, "login")?, 39) || v["id"].as_u64().unwrap_or(0) == 0 {
        return Err("github_invalid_account");
    }
    Ok(v)
}
async fn head(account: &Account) -> Result<String, &'static str> {
    let mut parts = vec!["git", "ref", "heads"];
    parts.extend(account.branch.split('/'));
    let v = get(account, repo_route(account, &parts)?).await?;
    let value = string(&v["object"], "sha")?;
    if !sha(value) || v["ref"] != format!("refs/heads/{}", account.branch) {
        return Err("github_invalid_response");
    }
    Ok(value.to_owned())
}
pub(super) async fn validate_cached(account: &Account, raw: &str) -> Result<(), &'static str> {
    let value: Value = serde_json::from_str(raw).map_err(|_| "github_invalid_response")?;
    let output = if value["output"].is_object() {
        &value["output"]
    } else {
        &value
    };
    let Some(base) = output["base_sha"].as_str() else {
        return Ok(());
    };
    let repository = string(output, "repository")?;
    let branch = string(output, "branch")?;
    let selected = account.with_target(repository, branch)?;
    if head(&selected).await? != base {
        return Err("github_head_changed");
    }
    Ok(())
}
// A complete pinned Git tree can distinguish an empty Actions response from
// a repository with no workflow files. Malformed/truncated trees are unknown.
fn tree_has_workflow_files(entries: &[Value]) -> Result<bool, &'static str> {
    let mut configured = false;
    for row in entries {
        let path = row["path"]
            .as_str()
            .filter(|path| !path.is_empty())
            .ok_or("github_invalid_response")?;
        let kind = row["type"]
            .as_str()
            .filter(|kind| matches!(*kind, "blob" | "tree" | "commit"))
            .ok_or("github_invalid_response")?;
        if matches!(path, ".github" | ".github/workflows") && kind != "tree" {
            return Err("github_invalid_response");
        }
        if let Some(relative) = path.strip_prefix(".github/workflows/") {
            if kind == "commit" {
                return Err("github_invalid_response");
            }
            if kind == "blob" && (relative.ends_with(".yml") || relative.ends_with(".yaml")) {
                configured = true;
            }
        }
    }
    Ok(configured)
}

pub(super) async fn workflows_configured_at_head(
    account: &Account,
    base: &str,
) -> Result<bool, &'static str> {
    if !sha(base) || head(account).await? != base {
        return Err("github_head_changed");
    }
    let (_, entries) = read_tree(account, base).await?;
    let configured = tree_has_workflow_files(&entries)?;
    if head(account).await? != base {
        return Err("github_head_changed");
    }
    Ok(configured)
}

pub(super) async fn preflight_head_matches(
    account: &Account,
    base: &str,
) -> Result<(), &'static str> {
    if !sha(base) || head(account).await? != base {
        return Err("github_head_changed");
    }
    Ok(())
}

// Recovery is permitted only with a fresh authenticated identity and branch read.
pub(super) async fn recovery_scope(account: &Account) -> Result<Value, &'static str> {
    if account.repository.is_empty() {
        return Err("github_repository_required");
    }
    let user = identity(&account.token).await?;
    if user["id"] != account.id || user["login"] != account.login {
        return Err("github_account_changed");
    }
    Ok(
        json!({"account_id":account.id,"repository":account.repository,"branch":account.branch,"base_sha":head(account).await?}),
    )
}
// Persist only successful, commit-pinned observations from the bound repository.
// Never persist tool arguments wholesale, live issues/CI, other repositories or write results.
pub(super) fn recovery_observation(
    account: &Account,
    call: &NativeToolCall,
    result: &str,
) -> Option<Value> {
    if account.repository.is_empty() || result.len() > 32 * 1024 {
        return None;
    }
    let input: Value = serde_json::from_str(&call.arguments).ok()?;
    let data: Value = serde_json::from_str(result).ok()?;
    let output = &data["output"];
    if data["ok"] != true
        || output["repository"] != account.repository
        || output["branch"] != account.branch
    {
        return None;
    }
    let base = output["base_sha"].as_str().filter(|s| sha(s))?;
    // Avoid persisting commonly credential-bearing files, even if the user asked to read them.
    let path_hint = input["path"].as_str().unwrap_or("").to_ascii_lowercase();
    let leaf = path_hint.rsplit('/').next().unwrap_or("");
    if leaf == ".env"
        || leaf.starts_with(".env.")
        || leaf.ends_with(".pem")
        || leaf.ends_with(".key")
        || leaf.ends_with(".p12")
        || leaf.ends_with(".pfx")
        || leaf == "id_rsa"
        || leaf == "id_ed25519"
        || leaf == "credentials.json"
        || leaf == "secrets.json"
        || leaf == ".npmrc"
        || leaf == ".netrc"
    {
        return None;
    }
    let operation = match call.name.as_str() {
        "github_account_read" => match input["operation"].as_str()? {
            "file" => "file",
            "directory" => "directory",
            _ => return None,
        },
        "github_read_file_range" => "range",
        "github_find_files" if input["query"].as_str().unwrap_or("").is_empty() => "tree",
        _ => return None,
    };
    let path = if operation == "tree" {
        let prefix =
            tree_prefix(input.get("prefix").map(Value::as_str).unwrap_or(Some(""))?).ok()?;
        if output["prefix"].as_str() != Some(prefix) {
            return None;
        }
        prefix
    } else {
        input["path"].as_str().unwrap_or("")
    };
    if !path.is_empty() && (!valid_path(path) || path.len() > 512) {
        return None;
    }
    Some(
        json!({"scope":{"account_id":account.id,"repository":account.repository,"branch":account.branch,"base_sha":base},
        "operation":operation,"path":path,"output":output}),
    )
}
pub(super) async fn verify(token: String, scope: &str) -> Result<String, String> {
    let v: Value = serde_json::from_str(scope).map_err(|_| "github_invalid_scope")?;
    let repository = string(&v, "repository")?.to_owned();
    let branch = string(&v, "branch")?.to_owned();
    target(&repository, &branch)?;
    let user = identity(&token).await?;
    let cfg =
        json!({"repository":repository,"branch":branch,"login":user["login"],"id":user["id"]});
    let account = Account::parse(token, &cfg.to_string())?;
    let _ = head(&account).await?;
    Ok(cfg.to_string())
}
pub(super) async fn account_identity(token: &str) -> Result<String, String> {
    let user = identity(token).await?;
    Ok(json!({"login":user["login"],"id":user["id"]}).to_string())
}
pub(super) async fn repositories(token: &str, page: u64) -> Result<String, String> {
    if !(1..=10000).contains(&page) {
        return Err("github_invalid_page".into());
    }
    let mut url = route(&["user", "repos"])?;
    url.query_pairs_mut()
        .append_pair("per_page", "100")
        .append_pair("sort", "full_name")
        .append_pair("direction", "asc")
        .append_pair("page", &page.to_string());
    let text = request(token, Method::GET, url, None, false).await?;
    let value: Value = serde_json::from_str(&text).map_err(|_| "github_invalid_response")?;
    let rows = value.as_array().ok_or("github_invalid_response")?;
    let repos:Vec<Value>=rows.iter().take(100).filter_map(|row|{
        let name=row["full_name"].as_str()?;let branch=row["default_branch"].as_str()?;
        if target(name,branch).is_err(){return None;}
        Some(json!({"repository":name,"branch":branch,"private":row["private"].as_bool(),"archived":row["archived"].as_bool()}))
    }).collect();
    Ok(json!({"repositories":repos,"next_page":next_page(page,rows.len())}).to_string())
}
fn project_branches(repository: &str, rows: &[Value]) -> Vec<Value> {
    rows.iter()
        .take(100)
        .filter_map(|row| {
            let branch = row["name"].as_str()?;
            let commit = row["commit"]["sha"].as_str()?;
            if target(repository, branch).is_err() || !sha(commit) {
                return None;
            }
            Some(json!({"branch":branch,"sha":commit,"protected":row["protected"].as_bool()}))
        })
        .collect()
}
pub(super) async fn branches(
    account: &Account,
    repository: &str,
    page: u64,
) -> Result<String, String> {
    if !(1..=10000).contains(&page) {
        return Err("github_invalid_page".into());
    }
    let selected = account.with_target(repository, "main")?;
    let info = get(&selected, repo_route(&selected, &[])?).await?;
    let default = string(&info, "default_branch")?;
    target(repository, default)?;
    let mut url = repo_route(&selected, &["branches"])?;
    url.query_pairs_mut()
        .append_pair("per_page", "100")
        .append_pair("page", &page.to_string());
    let data = get(&selected, url).await?;
    let rows = data.as_array().ok_or("github_invalid_response")?;
    Ok(json!({"repository":repository,"default_branch":default,"branches":project_branches(repository,rows),"next_page":next_page(page,rows.len())}).to_string())
}
pub(super) async fn create_repository(account: &Account, raw: &str) -> Result<String, String> {
    let input: Value = serde_json::from_str(raw).map_err(|_| "github_invalid_input")?;
    let name = string(&input, "name")?;
    if !segment(name, 100) {
        return Err("github_invalid_repository".into());
    }
    let private = input["private"].as_bool().ok_or("github_invalid_input")?;
    let user = identity(&account.token).await?;
    if user["id"] != account.id || user["login"] != account.login {
        return Err("github_account_changed".into());
    }
    let created = mutate(
        account,
        Method::POST,
        route(&["user", "repos"])?,
        json!({"name":name,"private":private,"auto_init":true}),
    )
    .await?;
    let repo = string(&created, "full_name")?;
    let branch = string(&created, "default_branch")?;
    let selected = account.with_target(repo, branch)?;
    if created["owner"]["id"] != account.id || created["private"] != private {
        return Err("github_create_unconfirmed".into());
    }
    let _ = head(&selected).await?;
    Ok(json!({"repository":repo,"branch":branch}).to_string())
}
pub(super) fn is_tool(name: &str) -> bool {
    matches!(
        name,
        "github_account_read"
            | "github_propose_commit"
            | "github_list_repositories"
            | "github_list_branches"
            | "github_inspect"
            | "github_actions"
            | "github_find_files"
            | "github_search_file"
            | "github_read_file_range"
            | "github_propose_patch"
            | "github_staged"
            | "github_finalize_changes"
            | "gh_cli"
            | "git_cli"
    )
}
pub(super) fn specs() -> Vec<ToolSpec> {
    vec![
        ToolSpec::function("github_list_repositories","List repositories accessible to the signed-in user; use next_page for additional results.",json!({"type":"object","properties":{"page":{"type":"integer","minimum":1}},"additionalProperties":false})),
        ToolSpec::function("github_list_branches","List accessible branches and their HEADs for a repository. Use next_page for additional results.",json!({"type":"object","properties":{"repository":{"type":"string"},"page":{"type":"integer","minimum":1}},"additionalProperties":false})),
        actions::spec(),
        ToolSpec::function("github_inspect","Read issue or pull request details, paginated discussions and file changes, or commit details/files. Select repository explicitly or use project default. For issue/pull supply number; for commit supply full SHA. Results are bounded; follow next_page and patch_truncated markers. Read-only.",json!({"type":"object","properties":{"repository":{"type":"string"},"operation":{"type":"string","enum":["issue","issue_comments","pull","pull_comments","pull_reviews","pull_files","commit","commit_files"]},"number":{"type":"integer","minimum":1},"sha":{"type":"string"},"page":{"type":"integer","minimum":1}},"required":["operation"],"additionalProperties":false})),
        ToolSpec::function("gh_cli","Scoped GitHub CLI-style operations: auth status, repo view, issue list, pr list. No shell or arbitrary API calls.",json!({"type":"object","properties":{"repository":{"type":"string"},"branch":{"type":"string"},"command":{"type":"string","enum":["auth status","repo view","issue list","pr list"]}},"required":["command"],"additionalProperties":false})),
        ToolSpec::function("git_cli","Remote Git CLI-style operations: ls-remote, log, show (path), ls-tree (optional path). For commit/push use github_propose_commit, then user review.",json!({"type":"object","properties":{"repository":{"type":"string"},"branch":{"type":"string"},"command":{"type":"string","enum":["ls-remote","log","show","ls-tree"]},"path":{"type":"string"}},"required":["command"],"additionalProperties":false})),
        ToolSpec::function("github_account_read","Read an accessible repository. Specify owner/repo, or omit to use the project default. Omit branch to use its default. Use repo to obtain base_sha.",json!({"type":"object","properties":{"repository":{"type":"string"},"branch":{"type":"string"},"operation":{"type":"string","enum":["repo","directory","file","commits","issues","pulls"]},"path":{"type":"string"}},"required":["operation"],"additionalProperties":false})),
        ToolSpec::function("github_find_files","Find paths in the complete Git tree at the current branch HEAD. Filter by repository-relative directory prefix (omit or use empty string, . or / for the repository root), case-insensitive path substring and kind (file/directory/all). Returns the canonical prefix and up to 20 sorted entries with modes, SHA and size when available. Not a content search. Continue with next_offset, identical filters and base_sha. Fails if the tree is incomplete.",json!({"type":"object","properties":{"repository":{"type":"string"},"branch":{"type":"string"},"prefix":{"type":"string"},"query":{"type":"string"},"kind":{"type":"string","enum":["all","file","directory"]},"base_sha":{"type":"string"},"offset":{"type":"integer","minimum":0}},"additionalProperties":false})),
        ToolSpec::function("github_search_file","Find literal text within one existing UTF-8 file (up to 4 MiB). Returns numbered matching lines, up to 10 per page, with bounded snippets. Use next_offset (zero-based line index), same query and base_sha to continue. Case-sensitive by default; not a regex or repository-wide content search.",json!({"type":"object","properties":{"repository":{"type":"string"},"branch":{"type":"string"},"path":{"type":"string"},"query":{"type":"string","minLength":1,"maxLength":256},"case_sensitive":{"type":"boolean"},"base_sha":{"type":"string"},"offset":{"type":"integer","minimum":0}},"required":["path","query"],"additionalProperties":false})),
        ToolSpec::function("github_read_file_range","Read an exact UTF-8 character range from a file at the current branch HEAD. Offset is zero-based Unicode character index, not bytes. Continue at next_offset, passing returned base_sha to detect changes. A nonzero offset requires base_sha. Default and max 12000 characters; exact output is also byte-bounded, so follow returned next_offset. Omit length for a complete small file; specify a shorter length for an excerpt. Files up to 4 MiB are supported.",json!({"type":"object","properties":{"repository":{"type":"string"},"branch":{"type":"string"},"path":{"type":"string"},"base_sha":{"type":"string"},"offset":{"type":"integer","minimum":0},"length":{"type":"integer","minimum":1,"maximum":MAX_REMOTE_RANGE_CHARS}},"required":["path"],"additionalProperties":false})),
        ToolSpec::function("github_propose_patch","Required format: {\"base_sha\":\"...\",\"message\":\"...\",\"files\":[{\"path\":\"...\",\"edits\":[{\"old\":\"...\",\"new\":\"...\"}]}]}. Stage exact unique replacements in existing or already staged UTF-8 files, preserving other text. Read github_staged or the original first and use its base_sha. Every old fragment must be nonempty, occur exactly once in the original, and not overlap another edit. Empty new text deletes the fragment. All edits in a batch refer to the file as staged before that batch, not earlier replacements in the same batch. Never publishes.",json!({"type":"object","properties":{"repository":{"type":"string"},"branch":{"type":"string"},"base_sha":{"type":"string"},"message":{"type":"string"},"files":{"type":"array","minItems":1,"maxItems":16,"items":{"type":"object","properties":{"path":{"type":"string"},"edits":{"type":"array","minItems":1,"maxItems":200,"items":{"type":"object","properties":{"old":{"type":"string"},"new":{"type":"string"}},"required":["old","new"],"additionalProperties":false}}},"required":["path","edits"],"additionalProperties":false}}},"required":["base_sha","message","files"],"additionalProperties":false})),
        ToolSpec::function("github_propose_commit","Stage up to 16 complete UTF-8 files per batch, up to 100 total files and 384 KiB text across the turn. Multiple batches merge at the same base_sha. Never publishes. For deletion set delete=true instead of content. Use a message describing the entire staged change.",json!({"type":"object","properties":{"repository":{"type":"string"},"branch":{"type":"string"},"base_sha":{"type":"string"},"message":{"type":"string"},"files":{"type":"array","maxItems":16,"items":{"type":"object","properties":{"path":{"type":"string"},"content":{"type":"string"},"delete":{"type":"boolean"}},"required":["path"],"additionalProperties":false}}},"required":["base_sha","message","files"],"additionalProperties":false})),
        ToolSpec::function("github_staged","Inspect the accumulated unpublished plan. Omit path to list staged paths (20 per page, offset); supply path to read staged text (4000 Unicode characters per page). This is not remote HEAD.",json!({"type":"object","properties":{"path":{"type":"string"},"offset":{"type":"integer","minimum":0},"length":{"type":"integer","minimum":1,"maximum":4000}},"additionalProperties":false})),
        ToolSpec::function("github_finalize_changes","Mark the complete staged plan ready for application review and atomic publication. Call only after verifying all requested changes are staged; supply a message describing the complete change, not the last batch. A successful call ends the tool phase and hands off to the application. Use the exact base_sha from github_staged. The optional message is limited to 500 UTF-8 bytes; omit it to keep the valid staged message. Never pushes by itself.",json!({"type":"object","properties":{"base_sha":{"type":"string"},"message":{"type":"string","maxLength":500}},"required":["base_sha"],"additionalProperties":false})),
    ]
}
const INSPECT_PAGE_SIZE: usize = 5;
fn inspect_route(account: &Account, input: &Value) -> Result<Url, &'static str> {
    let op = string(input, "operation")?;
    let page = input
        .get("page")
        .map(|v| v.as_u64().ok_or("github_invalid_page"))
        .transpose()?
        .unwrap_or(1);
    if !(1..=1000).contains(&page) {
        return Err("github_invalid_page");
    }
    let mut url = match op {
        "issue" | "issue_comments" | "pull" | "pull_comments" | "pull_reviews" | "pull_files" => {
            let number = input["number"]
                .as_u64()
                .filter(|n| *n > 0)
                .ok_or("github_invalid_number")?
                .to_string();
            let parts = match op {
                "issue" => vec!["issues", number.as_str()],
                "issue_comments" => vec!["issues", number.as_str(), "comments"],
                "pull" => vec!["pulls", number.as_str()],
                // Pull request conversation comments are issue comments; reviews are separate.
                "pull_comments" => vec!["issues", number.as_str(), "comments"],
                "pull_reviews" => vec!["pulls", number.as_str(), "reviews"],
                "pull_files" => vec!["pulls", number.as_str(), "files"],
                _ => return Err("github_invalid_operation"),
            };
            repo_route(account, &parts)?
        }
        "commit" | "commit_files" => {
            let commit = string(input, "sha")?;
            if !sha(commit) {
                return Err("github_invalid_ref");
            }
            repo_route(account, &["commits", commit])?
        }
        _ => return Err("github_invalid_operation"),
    };
    if matches!(
        op,
        "issue_comments" | "pull_comments" | "pull_reviews" | "pull_files" | "commit_files"
    ) {
        url.query_pairs_mut()
            .append_pair("per_page", &INSPECT_PAGE_SIZE.to_string())
            .append_pair("page", &page.to_string());
    } else if op == "commit" {
        url.query_pairs_mut().append_pair("per_page", "1");
    }
    Ok(url)
}
fn bounded(value: &Value, key: &str, max: usize) -> Value {
    value[key]
        .as_str()
        .map(|s| json!(net::short(s, max)))
        .unwrap_or(Value::Null)
}
fn text_truncated(value: &Value, key: &str, max: usize) -> bool {
    value[key].as_str().is_some_and(|s| s.chars().count() > max)
}
fn inspect_file(v: &Value) -> Value {
    json!({"filename":bounded(v,"filename",512),"previous_filename":bounded(v,"previous_filename",512),
        "status":bounded(v,"status",32),"additions":v["additions"].as_u64(),"deletions":v["deletions"].as_u64(),
        "patch":bounded(v,"patch",2500),"patch_truncated":text_truncated(v,"patch",2500),
        "patch_available":v["patch"].is_string()})
}
fn inspect_projection(value: &Value, input: &Value) -> Result<Value, &'static str> {
    let op = string(input, "operation")?;
    let page = input["page"].as_u64().unwrap_or(1);
    match op {
        "issue" | "pull" => {
            if value["number"].as_u64() != input["number"].as_u64()
                || value["number"].as_u64().is_none()
            {
                return Err("github_invalid_response");
            }
            // The issues endpoint also exposes pull requests, so don't mislabel them.
            if op == "issue" && value.get("pull_request").is_some() {
                return Err("github_use_pull");
            }
            let mut out = json!({"number":value["number"],"title":bounded(value,"title",300),"state":bounded(value,"state",32),
                "body":bounded(value,"body",6000),"body_truncated":text_truncated(value,"body",6000),
                "author":bounded(&value["user"],"login",100),"url":bounded(value,"html_url",2048),
                "updated_at":bounded(value,"updated_at",64),"comments":value["comments"].as_u64()});
            if op == "pull" {
                out["head"] = bounded(&value["head"], "ref", 150);
                out["base"] = bounded(&value["base"], "ref", 150);
                out["head_sha"] = bounded(&value["head"], "sha", 40);
                out["base_sha"] = bounded(&value["base"], "sha", 40);
                out["draft"] = json!(value["draft"].as_bool());
                out["merged"] = json!(value["merged"].as_bool());
                out["changed_files"] = json!(value["changed_files"].as_u64());
                out["additions"] = json!(value["additions"].as_u64());
                out["deletions"] = json!(value["deletions"].as_u64());
            }
            Ok(out)
        }
        "commit" => {
            if value["sha"].as_str() != input["sha"].as_str() || value["sha"].as_str().is_none() {
                return Err("github_invalid_response");
            }
            Ok(
                json!({"sha":value["sha"],"message":bounded(&value["commit"],"message",4000),
                "message_truncated":text_truncated(&value["commit"],"message",4000),"author":bounded(&value["commit"]["author"],"name",160),
                "date":bounded(&value["commit"]["committer"],"date",64),"url":bounded(value,"html_url",2048),
                "additions":value["stats"]["additions"].as_u64(),"deletions":value["stats"]["deletions"].as_u64()}),
            )
        }
        "issue_comments" | "pull_comments" | "pull_reviews" | "pull_files" | "commit_files" => {
            if op == "commit_files" && value["sha"].as_str() != input["sha"].as_str() {
                return Err("github_invalid_response");
            }
            let rows = if op == "commit_files" {
                value["files"].as_array()
            } else {
                value.as_array()
            }
            .ok_or("github_invalid_response")?;
            let items:Vec<Value>=rows.iter().take(INSPECT_PAGE_SIZE).map(|v|{
                if matches!(op,"pull_files"|"commit_files"){inspect_file(v)}else{
                    json!({"author":bounded(&v["user"],"login",100),"body":bounded(v,"body",2500),
                        "body_truncated":text_truncated(v,"body",2500),"state":bounded(v,"state",32),
                        "created_at":bounded(v,"created_at",64),"submitted_at":bounded(v,"submitted_at",64),
                        "url":bounded(v,"html_url",2048)})
                }
            }).collect();
            // The API may cap file pagination; a full page is not proof more data exists.
            Ok(
                json!({"items":items,"page":page,"next_page":if rows.len()>=INSPECT_PAGE_SIZE&&page<1000{page+1}else{0},
                "page_limit":1000,"page_size":INSPECT_PAGE_SIZE}),
            )
        }
        _ => Err("github_invalid_operation"),
    }
}
async fn inspect(account: &Account, input: &Value) -> Result<Value, &'static str> {
    let repository = input["repository"].as_str().unwrap_or(&account.repository);
    if repository.is_empty() {
        return Err("github_repository_required");
    }
    // Repository-wide endpoints must not require a live project branch.
    let selected = account.with_target(repository, "main")?;
    let url = inspect_route(&selected, input)?;
    let source = url.as_str().to_owned();
    let value = get(&selected, url).await?;
    let mut output = inspect_projection(&value, input)?;
    output["repository"] = json!(repository);
    output["source"] = json!(source);
    Ok(output)
}
async fn read(account: &Account, input: &Value) -> Result<Value, &'static str> {
    let operation = string(input, "operation")?;
    let base = head(account).await?;
    let args = json!({"repository":account.repository,"operation":operation,"path":input.get("path").and_then(Value::as_str).unwrap_or(""),"ref":base});
    let (url, op) = net::github_url(&args)?;
    let source = url.as_str().to_owned();
    let raw = op == "file";
    let text = request(&account.token, Method::GET, url, None, raw).await?;
    let mut output = if raw {
        if text
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
        {
            return Err("github_non_text");
        }
        let truncated = text.chars().count() > 8000;
        json!({"text":net::short(&text,8000),"truncated":truncated})
    } else {
        let value: Value = serde_json::from_str(&text).map_err(|_| "github_invalid_response")?;
        net::github_project(&value, op)?
    };
    output["base_sha"] = json!(base);
    output["source"] = json!(source);
    output["repository"] = json!(account.repository);
    output["branch"] = json!(account.branch);
    Ok(output)
}
fn cli_operation(tool: &str, command: &str) -> Option<&'static str> {
    match (tool, command) {
        ("gh_cli", "repo view") => Some("repo"),
        ("gh_cli", "issue list") => Some("issues"),
        ("gh_cli", "pr list") => Some("pulls"),
        ("git_cli", "log") => Some("commits"),
        ("git_cli", "show") => Some("file"),
        ("git_cli", "ls-tree") => Some("directory"),
        _ => None,
    }
}
async fn cli(account: &Account, tool: &str, input: &Value) -> Result<Value, &'static str> {
    let command = string(input, "command")?;
    if tool == "gh_cli" && command == "auth status" {
        let user = identity(&account.token).await?;
        if user["id"] != account.id {
            return Err("github_account_changed");
        }
        return Ok(
            json!({"authenticated":true,"login":account.login,"repository":account.repository}),
        );
    }
    if tool == "git_cli" && command == "ls-remote" {
        return Ok(
            json!({"ref":format!("refs/heads/{}",account.branch),"sha":head(account).await?}),
        );
    }
    let op = cli_operation(tool, command).ok_or("github_cli_command_denied")?;
    read(
        account,
        &json!({"operation":op,"path":input["path"].as_str().unwrap_or("")}),
    )
    .await
}
const MAX_COMMIT_MESSAGE_BYTES: usize = 500;
// JSON Schema maxLength counts Unicode characters while the shared plan
// validator limits UTF-8 bytes. Normalize generated metadata before staging;
// the frozen path/base/content and strict shared plan validation are unchanged.
fn bounded_commit_message(value: &Value) -> Result<String, &'static str> {
    let message = value
        .as_str()
        .ok_or("github_invalid_commit_message")?
        .replace("\r\n", "\n");
    let message = message.trim();
    if message.is_empty() || message.chars().any(|c| c.is_control() && c != '\n') {
        return Err("github_invalid_commit_message");
    }
    let mut end = message.len().min(MAX_COMMIT_MESSAGE_BYTES);
    while !message.is_char_boundary(end) {
        end -= 1;
    }
    let bounded = message[..end].trim_end();
    if bounded.is_empty() {
        return Err("github_invalid_commit_message");
    }
    Ok(bounded.to_owned())
}
pub(super) async fn execute(
    account: &Account,
    call: &NativeToolCall,
    proposal: &mut Option<Value>,
) -> Result<String, &'static str> {
    if matches!(
        call.name.as_str(),
        "github_propose_commit" | "github_propose_patch" | "github_finalize_changes"
    ) {
        if let Some(plan) = proposal.as_mut() {
            plan["ready"] = json!(false);
        }
    }
    if call.arguments.len() > MAX_CONTENT + 8192 {
        return Err("github_plan_too_large");
    }
    let mut input: Value =
        serde_json::from_str(&call.arguments).map_err(|_| "github_invalid_input")?;
    if !input.is_object() {
        return Err("github_invalid_input");
    }
    if matches!(
        call.name.as_str(),
        "github_propose_commit" | "github_propose_patch" | "github_finalize_changes"
    ) {
        // Finalize may omit its optional message and reuse the exact validated
        // staged subject. A supplied message is bounded as UTF-8, not chars.
        if let Some(message) = input.get("message") {
            input["message"] = json!(bounded_commit_message(message)?);
        }
    }
    if matches!(
        call.name.as_str(),
        "github_propose_commit" | "github_propose_patch" | "github_finalize_changes"
    ) && input.get("base_sha").is_none()
    {
        if let Some(base) = proposal
            .as_ref()
            .and_then(|plan| plan.get("base_sha"))
            .and_then(Value::as_str)
        {
            input["base_sha"] = json!(base);
        }
    }
    if call.name == "github_find_files" {
        // Validate locally before resolving a target or making a tree request.
        let (prefix, _, _) = tree_filter(&input)?;
        input["prefix"] = json!(prefix.to_owned());
        let offset = usize::try_from(optional_uint(&input, "offset", 0)?)
            .map_err(|_| "github_invalid_range")?;
        let _ = expected_pinned_base(&input, offset)?;
    } else if matches!(
        call.name.as_str(),
        "github_account_read" | "github_read_file_range" | "github_search_file"
    ) {
        for key in ["path", "prefix"] {
            if let Some(path) = input.get(key).and_then(Value::as_str) {
                let normalized = relative_path(path).to_owned();
                input[key] = json!(normalized);
            }
        }
        if matches!(
            call.name.as_str(),
            "github_read_file_range" | "github_search_file"
        ) {
            // Reject invalid paths and missing pagination identity before
            // resolving a repository or reading its current branch HEAD.
            validate_read_location(&input)?;
        }
    }
    let output = match call.name.as_str() {
        "github_list_repositories" => serde_json::from_str(
            &repositories(&account.token, input["page"].as_u64().unwrap_or(1))
                .await
                .map_err(|_| "github_list_failed")?,
        )
        .map_err(|_| "github_invalid_response")?,
        "github_list_branches" => serde_json::from_str(
            &branches(
                account,
                input["repository"].as_str().unwrap_or(&account.repository),
                input["page"].as_u64().unwrap_or(1),
            )
            .await
            .map_err(|_| "github_branch_list_failed")?,
        )
        .map_err(|_| "github_invalid_response")?,
        "github_inspect" => inspect(account, &input).await?,
        "github_actions" => actions::execute(account, &input).await?,
        "github_find_files" => find_files(&select_target(account, &input).await?, &input).await?,
        "github_search_file" => search_file(&select_target(account, &input).await?, &input).await?,
        "github_read_file_range" => {
            read_range(&select_target(account, &input).await?, &input).await?
        }
        "github_propose_patch" => {
            let selected = select_write_target(account, &input)?;
            let plan = patch_plan(&selected, &input, proposal.as_ref()).await?;
            stage(&selected, proposal, plan).await?
        }
        "github_account_read" => read(&select_target(account, &input).await?, &input).await?,
        "gh_cli" if input["command"] == "auth status" => cli(account, &call.name, &input).await?,
        "gh_cli" | "git_cli" => {
            cli(&select_target(account, &input).await?, &call.name, &input).await?
        }
        "github_propose_commit" => {
            let selected = select_write_target(account, &input)?;
            if input["files"]
                .as_array()
                .is_none_or(|files| files.len() > 16)
            {
                return Err("github_invalid_plan");
            }
            let plan = workspace_edit("workspace.remote_plan", input).await?;
            stage(&selected, proposal, plan).await?
        }
        "github_staged" => {
            if let Some(plan) = proposal.as_ref() {
                validate_stage_scope(account, plan)?;
            }
            staged_projection(proposal.as_ref(), &input)?
        }
        "github_finalize_changes" => {
            let selected = select_write_target(account, &input)?;
            let plan = proposal.as_mut().ok_or("github_no_staged_plan")?;
            plan["ready"] = json!(false);
            validate_stage_scope(&selected, plan)?;
            if string(plan, "base_sha")? != string(&input, "base_sha")?
                || head(&selected).await? != string(plan, "base_sha")?
            {
                return Err("github_head_changed");
            }
            let mut candidate = plan.clone();
            if let Some(message) = input.get("message") {
                candidate["message"] = message.clone();
            }
            // Revalidate the canonical staged plan even when message is omitted.
            let mut validated = tag_plan(
                &selected,
                workspace_edit("workspace.remote_plan", candidate).await?,
            );
            validated["ready"] = json!(true);
            *plan = validated;
            json!({"status":"ready_for_review","files":plan["files"].as_array().map(Vec::len).unwrap_or(0),"base_sha":plan["base_sha"]})
        }
        _ => return Err("tool_not_allowed"),
    };
    Ok(json!({"ok":true,"output":output}).to_string())
}

async fn stage(
    account: &Account,
    proposal: &mut Option<Value>,
    batch: Value,
) -> Result<Value, &'static str> {
    if head(account).await? != string(&batch, "base_sha")? {
        return Err("github_head_changed");
    }
    let merged = if let Some(current) = proposal.as_ref() {
        validate_stage_scope(account, current)?;
        merge_plans(current, &batch)?
    } else {
        batch
    };
    let plan = workspace_edit("workspace.remote_plan", merged).await?;
    let count = plan["files"].as_array().map(Vec::len).unwrap_or(0);
    let mut tagged = tag_plan(account, plan);
    tagged["ready"] = json!(false);
    *proposal = Some(tagged);
    Ok(
        json!({"status":"staged_not_published","files":count,"base_sha":proposal.as_ref().and_then(|p|p["base_sha"].as_str()),"next":"Continue staging remaining files, inspect github_staged, then github_finalize_changes."}),
    )
}
fn staged_projection(plan: Option<&Value>, input: &Value) -> Result<Value, &'static str> {
    let Some(plan) = plan else {
        return Ok(json!({"status":"empty","files":[]}));
    };
    let files = plan["files"].as_array().ok_or("github_invalid_plan")?;
    let offset =
        usize::try_from(optional_uint(input, "offset", 0)?).map_err(|_| "github_invalid_range")?;
    let mut result = if let Some(path) = input["path"].as_str() {
        let file = files
            .iter()
            .find(|f| f["path"] == path)
            .ok_or("github_file_missing")?;
        if file["delete"] == true {
            return Err("github_file_missing");
        }
        let length = usize::try_from(optional_uint(
            input,
            "length",
            MAX_STAGED_RANGE_CHARS as u64,
        )?)
        .map_err(|_| "github_invalid_range")?;
        if !(1..=MAX_STAGED_RANGE_CHARS).contains(&length) {
            return Err("github_invalid_range");
        }
        let mut out = text_range(string(file, "content")?, offset, length)?;
        out["path"] = json!(path);
        out
    } else {
        if offset > files.len() {
            return Err("github_invalid_range");
        }
        let rows: Vec<_> = files
            .iter()
            .skip(offset)
            .take(20)
            .map(|f| json!({"path":f["path"],"delete":f["delete"]}))
            .collect();
        let end = offset + rows.len();
        json!({"files":rows,"total":files.len(),"next_offset":if end<files.len(){Some(end)}else{None}})
    };
    result["base_sha"] = plan["base_sha"].clone();
    result["ready"] = plan["ready"].clone();
    result["staged"] = json!(true);
    result["repository"] = plan["repository"].clone();
    result["branch"] = plan["branch"].clone();
    Ok(result)
}
pub(super) fn publication_scope_matches(account: &Account, plan: &Value) -> bool {
    validate_stage_scope(account, plan).is_ok()
}
fn validate_stage_scope(account: &Account, plan: &Value) -> Result<(), &'static str> {
    if plan["account_id"] != account.id
        || plan["login"] != account.login
        || plan["repository"].as_str() != Some(account.repository.as_str())
        || plan["branch"].as_str() != Some(account.branch.as_str())
        || !plan["base_sha"].as_str().is_some_and(sha)
    {
        return Err("github_scope_changed");
    }
    Ok(())
}
// A staged read is local transaction state, not a remote observation. Recompute
// the exact projection from the current bound plan. HEAD is checked separately
// before every stage/finalize/publication, never inferred from this cache.
pub(super) fn validate_staged_cached(
    account: &Account,
    plan: Option<&Value>,
    call: &NativeToolCall,
    raw: &str,
) -> Result<(), &'static str> {
    if let Some(plan) = plan {
        validate_stage_scope(account, plan)?;
    }
    let input: Value = serde_json::from_str(&call.arguments).map_err(|_| "github_invalid_input")?;
    let cached: Value = serde_json::from_str(raw).map_err(|_| "github_stage_changed")?;
    let current = staged_projection(plan, &input)?;
    if cached != json!({"ok":true,"output":current}) {
        return Err("github_stage_changed");
    }
    Ok(())
}
fn tag_plan(account: &Account, mut plan: Value) -> Value {
    plan["repository"] = json!(account.repository);
    plan["branch"] = json!(account.branch);
    plan["login"] = json!(account.login);
    plan["account_id"] = json!(account.id);
    plan
}
fn select_write_target(account: &Account, input: &Value) -> Result<Account, &'static str> {
    if account.repository.is_empty() || account.branch.is_empty() {
        return Err("github_project_binding_required");
    }
    let repository = input["repository"].as_str().unwrap_or(&account.repository);
    let branch = input["branch"].as_str().unwrap_or(&account.branch);
    if !repository.eq_ignore_ascii_case(&account.repository) || branch != account.branch {
        return Err("github_project_target_mismatch");
    }
    account.with_target(&account.repository, &account.branch)
}
fn bound_plan(account: &Account, raw: &str) -> Result<(Account, Value), String> {
    if raw.len() > MAX_PLAN_JSON + 16384 {
        return Err("github_plan_too_large".into());
    }
    let value: Value = serde_json::from_str(raw).map_err(|_| "github_invalid_plan")?;
    if value["login"] != account.login || value["account_id"] != account.id {
        return Err("github_scope_changed".into());
    }
    string(&value, "repository")?;
    string(&value, "branch")?;
    let selected = select_write_target(account, &value)?;
    Ok((selected, value))
}
// A checkpoint is never an approval. Revalidate account, target and HEAD,
// then reset the readiness marker before allowing additional staging.
pub(super) async fn restore_plan(account: &Account, raw: &str) -> Result<Value, String> {
    let (selected, value) = bound_plan(account, raw)?;
    let user = identity(&selected.token).await?;
    if user["id"] != selected.id || user["login"] != selected.login {
        return Err("github_account_changed".into());
    }
    if head(&selected).await? != string(&value, "base_sha")? {
        return Err("github_head_changed".into());
    }
    let mut plan = tag_plan(
        &selected,
        workspace_edit("workspace.remote_plan", value).await?,
    );
    plan["ready"] = json!(false);
    Ok(plan)
}
// Recovery is read-only and requires the original account and project binding.
pub(super) async fn recover_ready(account: &Account, raw: &str) -> Result<String, String> {
    let (selected, value) = bound_plan(account, raw)?;
    if value["ready"] != true {
        return Err("github_plan_not_finalized".into());
    }
    let user = identity(&selected.token).await?;
    if user["id"] != selected.id || user["login"] != selected.login {
        return Err("github_account_changed".into());
    }
    let _ = workspace_edit("workspace.remote_plan", value.clone()).await?;
    Ok(value.to_string())
}
async fn approved_target(account: &Account, raw: &str) -> Result<(Account, Value), String> {
    let (selected, value) = bound_plan(account, raw)?;
    if value["ready"] != true {
        return Err("github_plan_not_finalized".into());
    }
    let plan = workspace_edit("workspace.remote_plan", value).await?;
    Ok((selected, plan))
}
// Only these pure transformations are permitted. Credentials, account grants
// and actual GitHub mutations never enter the service payload.
async fn workspace_edit(capability: &str, payload: Value) -> Result<Value, &'static str> {
    if !matches!(
        capability,
        "workspace.remote_plan" | "workspace.remote_patch" | "workspace.remote_diff"
    ) {
        return Err("tool_not_allowed");
    }
    let payload = if capability == "workspace.remote_plan" {
        json!({"base_sha":payload["base_sha"],"message":payload["message"],"files":payload["files"]})
    } else {
        payload
    };
    // Bound serialized input as well as raw file lengths before the service frame.
    if payload.to_string().len() > MAX_PLAN_JSON {
        return Err(if capability == "workspace.remote_diff" {
            "github_review_too_large"
        } else {
            "github_plan_too_large"
        });
    }
    let registry = super::linked_registry().map_err(|_| "workspace_unavailable")?;
    registry
        .invoke(
            uuid::Uuid::new_v4().to_string(),
            capability,
            payload,
            None,
            |permissions| {
                if permissions.len() == 1 && permissions[0] == "git.read" {
                    Ok(())
                } else {
                    Err("Workspace permission denied".into())
                }
            },
        )
        .await
        .map_err(|error| match error.message.as_str() {
            "github_invalid_input" => "github_invalid_input",
            "github_invalid_plan" => "github_invalid_plan",
            "github_invalid_path" => "github_invalid_path",
            "github_plan_too_large" => "github_plan_too_large",
            "github_invalid_patch" => "github_invalid_patch",
            "github_patch_not_found" => "github_patch_not_found",
            "github_patch_ambiguous" => "github_patch_ambiguous",
            "github_patch_overlap" => "github_patch_overlap",
            "github_no_changes" => "github_no_changes",
            "github_review_too_large" => "github_review_too_large",
            _ => "workspace_unavailable",
        })
}
async fn checked_tree(
    account: &Account,
    plan: &Value,
) -> Result<(String, Vec<Value>), &'static str> {
    let user = identity(&account.token).await?;
    if user["id"] != account.id || user["login"] != account.login {
        return Err("github_account_changed".into());
    }
    let base = string(plan, "base_sha")?;
    if head(account).await? != base {
        return Err("github_head_changed".into());
    }
    let commit = get(account, repo_route(account, &["git", "commits", base])?).await?;
    let base_tree = string(&commit["tree"], "sha")?.to_owned();
    if !sha(&base_tree) {
        return Err("github_invalid_response".into());
    }
    let mut url = repo_route(account, &["git", "trees", &base_tree])?;
    url.query_pairs_mut().append_pair("recursive", "1");
    let existing = get(account, url).await?;
    if existing["truncated"] != false {
        return Err("github_tree_truncated".into());
    }
    let old = existing["tree"]
        .as_array()
        .ok_or("github_invalid_response")?
        .clone();
    Ok((base_tree, old))
}
// The caller has already checked the current HEAD. Git trees are immutable
// at a commit SHA. Serialize cache misses so parallel reads share one tree.
async fn read_tree(account: &Account, base: &str) -> Result<(String, Vec<Value>), &'static str> {
    let mut cache = account.tree_cache.lock().await;
    if let Some((_, _, tree, entries)) = cache
        .iter()
        .find(|(repo, sha, _, _)| repo == &account.repository && sha == base)
    {
        return Ok((tree.clone(), entries.clone()));
    }
    let (tree, entries) = checked_tree(account, &json!({"base_sha":base})).await?;
    if cache.len() >= 4 {
        cache.pop_front();
    }
    cache.push_back((
        account.repository.clone(),
        base.to_owned(),
        tree.clone(),
        entries.clone(),
    ));
    Ok((tree, entries))
}
fn review_original_text(value: String) -> Result<String, &'static str> {
    if value.len() > MAX_FILE_CONTENT {
        return Err("github_review_too_large");
    }
    Ok(value)
}
async fn original_text(account: &Account, base: &str, path: &str) -> Result<String, &'static str> {
    review_original_text(fetch_text(account, base, path).await?)
}
// Scoped to this account instance/turn. Callers validate HEAD on each read. File mode is
// immutable for the validated repository, commit and path.
async fn readable_text(
    account: &Account,
    base: &str,
    path: &str,
) -> Result<Arc<str>, &'static str> {
    let key = (account.repository.clone(), base.to_owned(), path.to_owned());
    if let Some(text) = account
        .read_cache
        .lock()
        .ok()
        .and_then(|cache| cache.get(&key))
    {
        return Ok(text);
    }
    let (_, tree) = read_tree(account, base).await?;
    if previous_file(&tree, path)?.is_none() {
        return Err("github_file_missing");
    }
    let text: Arc<str> = Arc::from(fetch_text(account, base, path).await?);
    if let Ok(mut cache) = account.read_cache.lock() {
        cache.insert(key, Arc::clone(&text));
    }
    Ok(text)
}
async fn fetch_text(account: &Account, base: &str, path: &str) -> Result<String, &'static str> {
    let input = json!({"repository":account.repository,"operation":"file","path":path,"ref":base});
    let (url, _) = net::github_url(&input)?;
    let value = request(&account.token, Method::GET, url, None, true).await?;
    if value
        .chars()
        .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
    {
        return Err("github_non_text".into());
    }
    Ok(value)
}
fn optional_uint(input: &Value, key: &str, default: u64) -> Result<u64, &'static str> {
    input
        .get(key)
        .map(|v| v.as_u64().ok_or("github_invalid_range"))
        .transpose()
        .map(|v| v.unwrap_or(default))
}
fn expected_pinned_base(input: &Value, offset: usize) -> Result<Option<&str>, &'static str> {
    match input.get("base_sha") {
        Some(v) => v
            .as_str()
            .filter(|s| sha(s))
            .map(Some)
            .ok_or("github_invalid_ref"),
        None if offset > 0 => Err("github_base_required"),
        None => Ok(None),
    }
}
fn validate_read_location(input: &Value) -> Result<(), &'static str> {
    let path = string(input, "path")?;
    if !valid_path(path) {
        return Err("github_invalid_path");
    }
    let offset =
        usize::try_from(optional_uint(input, "offset", 0)?).map_err(|_| "github_invalid_range")?;
    let _ = expected_pinned_base(input, offset)?;
    Ok(())
}
fn validate_pinned_base(input: &Value, base: &str, offset: usize) -> Result<(), &'static str> {
    if expected_pinned_base(input, offset)?.is_some_and(|expected| expected != base) {
        return Err("github_head_changed");
    }
    Ok(())
}
const TREE_PAGE_SIZE: usize = 20;
fn tree_filter(input: &Value) -> Result<(&str, &str, &str), &'static str> {
    let prefix = tree_prefix(
        input
            .get("prefix")
            .map(|v| v.as_str().ok_or("github_invalid_path"))
            .transpose()?
            .unwrap_or(""),
    )?;
    let query = input
        .get("query")
        .map(|v| v.as_str().ok_or("github_invalid_query"))
        .transpose()?
        .unwrap_or("");
    if query.len() > 256 || query.chars().any(char::is_control) {
        return Err("github_invalid_query");
    }
    let filter = input
        .get("kind")
        .map(|v| v.as_str().ok_or("github_invalid_kind"))
        .transpose()?
        .unwrap_or("all");
    if !matches!(filter, "all" | "file" | "directory") {
        return Err("github_invalid_kind");
    }
    Ok((prefix, query, filter))
}
fn tree_page(tree: &[Value], input: &Value, offset: usize) -> Result<Value, &'static str> {
    let (prefix, query, filter) = tree_filter(input)?;
    let query = query.to_lowercase();
    let descendant = format!("{prefix}/");
    let mut matched = Vec::new();
    let mut skipped = 0usize;
    for entry in tree {
        let Some(path) = entry["path"].as_str().filter(|p| valid_path(p)) else {
            skipped += 1;
            continue;
        };
        let Some(mode) = entry["mode"].as_str() else {
            skipped += 1;
            continue;
        };
        let Some(oid) = entry["sha"].as_str().filter(|v| sha(v)) else {
            skipped += 1;
            continue;
        };
        let kind = match (entry["type"].as_str(), mode) {
            (Some("tree"), "040000") => "directory",
            (Some("blob"), "100644" | "100755") => "file",
            (Some("blob"), "120000") => "symlink",
            (Some("commit"), "160000") => "submodule",
            _ => {
                skipped += 1;
                continue;
            }
        };
        if !prefix.is_empty() && path != prefix && !path.starts_with(descendant.as_str()) {
            continue;
        }
        if !query.is_empty() && !path.to_lowercase().contains(query.as_str()) {
            continue;
        }
        if filter != "all" && filter != kind {
            continue;
        }
        matched.push((path, kind, mode, oid, entry["size"].as_u64()));
    }
    matched.sort_unstable_by(|a, b| a.0.cmp(b.0));
    if offset > matched.len() {
        return Err("github_invalid_range");
    }
    let end = offset.saturating_add(TREE_PAGE_SIZE).min(matched.len());
    let items: Vec<Value> = matched[offset..end]
        .iter()
        .map(|(path, kind, mode, oid, size)| {
            json!({
                "path":path,"kind":kind,"mode":mode,"sha":oid,"size":size
            })
        })
        .collect();
    Ok(json!({"items":items,"total":matched.len(),"offset":offset,
        "next_offset":if end<matched.len(){Some(end)}else{None},
        "skipped_unsupported":skipped,"prefix":prefix,"query":input["query"].as_str().unwrap_or(""),"kind":filter}))
}
async fn find_files(account: &Account, input: &Value) -> Result<Value, &'static str> {
    let offset =
        usize::try_from(optional_uint(input, "offset", 0)?).map_err(|_| "github_invalid_range")?;
    tree_filter(input)?;
    let _ = expected_pinned_base(input, offset)?;
    let base = head(account).await?;
    validate_pinned_base(input, &base, offset)?;
    let (_, tree) = read_tree(account, &base).await?;
    let mut output = tree_page(&tree, input, offset)?;
    output["base_sha"] = json!(base);
    output["repository"] = json!(account.repository);
    output["branch"] = json!(account.branch);
    Ok(output)
}
const SEARCH_PAGE_SIZE: usize = 10;
const SEARCH_SNIPPET_CHARS: usize = 600;
fn file_search_options(input: &Value) -> Result<(&str, bool), &'static str> {
    let query = string(input, "query")?;
    if query.is_empty() || query.chars().count() > 256 || query.chars().any(char::is_control) {
        return Err("github_invalid_query");
    }
    let sensitive = input
        .get("case_sensitive")
        .map(|v| v.as_bool().ok_or("github_invalid_query"))
        .transpose()?
        .unwrap_or(true);
    Ok((query, sensitive))
}
fn search_file_page(
    text: &str,
    query: &str,
    sensitive: bool,
    offset: usize,
) -> Result<Value, &'static str> {
    let lines: Vec<&str> = text.lines().collect();
    if offset > lines.len() {
        return Err("github_invalid_range");
    }
    let needle = if sensitive {
        query.to_owned()
    } else {
        query.to_lowercase()
    };
    let mut items = Vec::new();
    let mut next = None;
    for (index, line) in lines.iter().enumerate().skip(offset) {
        let matches = if sensitive {
            line.contains(&needle)
        } else {
            line.to_lowercase().contains(&needle)
        };
        if !matches {
            continue;
        }
        if items.len() == SEARCH_PAGE_SIZE {
            next = Some(index);
            break;
        }
        // Preserve original text and do not claim a bounded snippet contains the whole match.
        let count = line.chars().count();
        let start = if sensitive {
            line.find(&needle)
                .map(|byte| line[..byte].chars().count().saturating_sub(100))
                .unwrap_or(0)
        } else {
            0
        };
        let snippet: String = line
            .chars()
            .skip(start)
            .take(SEARCH_SNIPPET_CHARS)
            .collect();
        let truncated = start > 0 || start + snippet.chars().count() < count;
        items.push(json!({"line":index+1,"text":snippet,"snippet_offset":start,
            "truncated":truncated,"match_visible":if sensitive{snippet.contains(&needle)}else{snippet.to_lowercase().contains(&needle)}}));
    }
    Ok(
        json!({"items":items,"offset":offset,"next_offset":next,"total_lines":lines.len(),
        "query":query,"case_sensitive":sensitive}),
    )
}
async fn search_file(account: &Account, input: &Value) -> Result<Value, &'static str> {
    let path = string(input, "path")?;
    if !valid_path(path) {
        return Err("github_invalid_path");
    }
    let (query, sensitive) = file_search_options(input)?;
    let offset =
        usize::try_from(optional_uint(input, "offset", 0)?).map_err(|_| "github_invalid_range")?;
    let base = head(account).await?;
    validate_pinned_base(input, &base, offset)?;
    let content = readable_text(account, &base, path).await?;
    let mut output = search_file_page(&content, query, sensitive, offset)?;
    output["base_sha"] = json!(base);
    output["repository"] = json!(account.repository);
    output["branch"] = json!(account.branch);
    output["path"] = json!(path);
    Ok(output)
}
fn text_range(text: &str, offset: usize, length: usize) -> Result<Value, &'static str> {
    if !(1..=MAX_REMOTE_RANGE_CHARS).contains(&length) {
        return Err("github_invalid_range");
    }
    let total = text.chars().count();
    if offset > total {
        return Err("github_invalid_range");
    }
    let start_line = text.chars().take(offset).filter(|c| *c == '\n').count() + 1;
    // Count JSON escaping as well as UTF-8 bytes; the observation must fit the
    // existing 32 KiB Core bound even for dense Unicode or quoted source.
    let mut encoded_bytes = 0usize;
    let chunk: String = text
        .chars()
        .skip(offset)
        .take(length)
        .take_while(|ch| {
            let bytes = match *ch {
                '\"' | '\\' | '\n' | '\r' | '\t' | '\u{8}' | '\u{c}' => 2,
                c if c <= '\u{1f}' => 6,
                c => c.len_utf8(),
            };
            if encoded_bytes + bytes > MAX_REMOTE_RANGE_TEXT_BYTES {
                return false;
            }
            encoded_bytes += bytes;
            true
        })
        .collect();
    let end = offset + chunk.chars().count();
    Ok(
        json!({"text":chunk,"offset":offset,"end_offset":end,"total_chars":total,
        "start_line":start_line,"next_offset":if end<total{Some(end)}else{None},
        "truncated":end<total}),
    )
}
async fn read_range(account: &Account, input: &Value) -> Result<Value, &'static str> {
    let path = string(input, "path")?;
    if !valid_path(path) {
        return Err("github_invalid_path");
    }
    let offset =
        usize::try_from(optional_uint(input, "offset", 0)?).map_err(|_| "github_invalid_range")?;
    let length = usize::try_from(optional_uint(
        input,
        "length",
        MAX_REMOTE_RANGE_CHARS as u64,
    )?)
    .map_err(|_| "github_invalid_range")?;
    if !(1..=MAX_REMOTE_RANGE_CHARS).contains(&length) || offset > LIMIT {
        return Err("github_invalid_range");
    }
    let base = head(account).await?;
    validate_pinned_base(input, &base, offset)?;
    let content = readable_text(account, &base, path).await?;
    let mut output = text_range(&content, offset, length)?;
    output["base_sha"] = json!(base);
    output["repository"] = json!(account.repository);
    output["branch"] = json!(account.branch);
    output["path"] = json!(path);
    Ok(output)
}
fn validate_patch(input: &Value) -> Result<(), &'static str> {
    let base = string(input, "base_sha").map_err(|_| "github_patch_base_required")?;
    let message = string(input, "message").map_err(|_| "github_patch_message_required")?;
    if !sha(base)
        || message.trim().is_empty()
        || message.len() > 500
        || message.chars().any(|c| c.is_control() && c != '\n')
    {
        return Err("github_invalid_plan");
    }
    let files = input["files"].as_array().ok_or("github_invalid_plan")?;
    if files.is_empty() || files.len() > 16 || files.len() > MAX_FILES {
        return Err("github_invalid_plan");
    }
    let mut seen = std::collections::HashSet::new();
    let mut count = 0usize;
    for file in files {
        let path = string(file, "path").map_err(|_| "github_patch_path_required")?;
        if !valid_path(path) || !seen.insert(path) {
            return Err("github_invalid_path");
        }
        let edits = file["edits"]
            .as_array()
            .ok_or("github_patch_edits_required")?;
        count = count.saturating_add(edits.len());
        if edits.is_empty() || count > MAX_PATCH_EDITS {
            return Err("github_invalid_patch");
        }
        for e in edits {
            let old = string(e, "old").map_err(|_| "github_patch_old_required")?;
            let new = string(e, "new").map_err(|_| "github_patch_new_required")?;
            if old.is_empty() || old == new || !safe_text(old) || !safe_text(new) {
                return Err("github_invalid_patch");
            }
        }
    }
    Ok(())
}
async fn patch_plan(
    account: &Account,
    input: &Value,
    staged: Option<&Value>,
) -> Result<Value, &'static str> {
    validate_patch(input)?;
    let base = string(input, "base_sha")?;
    let message = string(input, "message")?;
    let files = input["files"].as_array().ok_or("github_invalid_plan")?;

    let (_, tree) = checked_tree(account, &json!({"base_sha":base})).await?;
    let mut rows = Vec::new();
    let (mut before_total, mut after_total) = (0usize, 0usize);
    for file in files {
        let path = string(file, "path")?;
        let prior = staged
            .and_then(|plan| plan["files"].as_array())
            .and_then(|files| files.iter().find(|file| file["path"] == path));
        let original = if let Some(file) = prior {
            if staged.and_then(|p| p["base_sha"].as_str()) != Some(base) {
                return Err("github_head_changed");
            }
            if file["delete"] == true {
                return Err("github_file_missing");
            }
            string(file, "content")?.to_owned()
        } else {
            if previous_file(&tree, path)?.is_none() {
                return Err("github_file_missing");
            }
            original_text(account, base, path).await?
        };
        before_total = before_total.saturating_add(original.len());
        if before_total > MAX_PLAN_CONTENT {
            return Err("github_review_too_large");
        }
        let patched = workspace_edit(
            "workspace.remote_patch",
            json!({"original":original,"edits":file["edits"]}),
        )
        .await?;
        let changed = string(&patched, "content")?;
        after_total = after_total.saturating_add(changed.len());
        if after_total > MAX_PLAN_CONTENT {
            return Err("github_plan_too_large");
        }
        rows.push(json!({"path":path,"content":changed}));
    }
    if head(account).await? != base {
        return Err("github_head_changed");
    }
    workspace_edit(
        "workspace.remote_plan",
        json!({"base_sha":base,"message":message,"files":rows}),
    )
    .await
}
// Both preview and publication derive the same attributed message from the
// validated proposal. Attribution does not change the authenticated author.
fn attributed_commit_message(plan: &Value) -> Result<String, &'static str> {
    Ok(evohime_tool_runtime::with_evohime_co_author(string(
        plan, "message",
    )?))
}
pub(super) async fn preview(account: &Account, raw: &str) -> Result<String, String> {
    let (account, plan) = approved_target(account, raw).await?;
    let (_, old) = checked_tree(&account, &plan).await?;
    let base = string(&plan, "base_sha")?;
    let files = plan["files"].as_array().ok_or("github_invalid_plan")?;
    let mut rows = Vec::new();
    let mut total = 0usize;
    let mut changed = false;
    for file in files {
        let path = string(file, "path")?;
        let previous = previous_file(&old, path)?;
        let delete = file["delete"] == true;
        if delete && previous.is_none() {
            return Err("github_file_missing".into());
        }
        let before = if previous.is_some() {
            original_text(&account, base, path).await?
        } else {
            String::new()
        };
        total = total.saturating_add(before.len());
        if total > MAX_PLAN_CONTENT {
            return Err("github_review_too_large".into());
        }
        let after = if delete { "" } else { string(file, "content")? };
        let status = if delete {
            "delete"
        } else if previous.is_none() {
            "create"
        } else if before == after {
            "unchanged"
        } else {
            "modify"
        };
        changed |= status != "unchanged";
        let mut diff = workspace_edit(
            "workspace.remote_diff",
            json!({"before":before,"after":after}),
        )
        .await?;
        diff["path"] = json!(path);
        diff["status"] = json!(status);
        rows.push(diff);
    }
    if !changed {
        return Err("github_no_changes".into());
    }
    if head(&account).await? != base {
        return Err("github_head_changed".into());
    }
    let result=json!({"repository":account.repository,"branch":account.branch,"base_sha":base,"message":attributed_commit_message(&plan)?,"files":rows}).to_string();
    if result.len() > 4 * 1024 * 1024 {
        return Err("github_review_too_large".into());
    }
    Ok(result)
}
// The only platform-specific part of publication is the credential-bound HTTP
// transport. The shared workspace module owns sequencing and verification.
impl PublicationBackend for Account {
    async fn checked_tree(&self, base: &str) -> Result<(String, Vec<Value>), &'static str> {
        checked_tree(self, &json!({"base_sha":base})).await
    }
    async fn create_tree(
        &self,
        base_tree: &str,
        entries: Vec<Value>,
    ) -> Result<String, &'static str> {
        let result = mutate(
            self,
            Method::POST,
            repo_route(self, &["git", "trees"])?,
            json!({"base_tree":base_tree,"tree":entries}),
        )
        .await?;
        Ok(string(&result, "sha")?.to_owned())
    }
    async fn create_commit(
        &self,
        parent: &str,
        tree: &str,
        message: &str,
    ) -> Result<String, &'static str> {
        let result = mutate(
            self,
            Method::POST,
            repo_route(self, &["git", "commits"])?,
            json!({"message":message,"tree":tree,"parents":[parent]}),
        )
        .await?;
        Ok(string(&result, "sha")?.to_owned())
    }
    async fn head(&self) -> Result<String, &'static str> {
        head(self).await
    }
    async fn advance_non_force(&self, commit: &str) -> Result<(), &'static str> {
        let mut parts = vec!["git", "refs", "heads"];
        parts.extend(self.branch.split('/'));
        mutate(
            self,
            Method::PATCH,
            repo_route(self, &parts)?,
            json!({"sha":commit,"force":false}),
        )
        .await?;
        Ok(())
    }
}
// Independent immutable-commit readback, not the pre-publication cache.
async fn immutable_tree(
    account: &Account,
    commit: &str,
) -> Result<(Value, Vec<Value>), &'static str> {
    if !sha(commit) {
        return Err("github_invalid_ref");
    }
    let metadata = get(account, repo_route(account, &["git", "commits", commit])?).await?;
    if metadata["sha"] != commit {
        return Err("github_invalid_response");
    }
    let tree_sha = string(&metadata["tree"], "sha")?;
    if !sha(tree_sha) {
        return Err("github_invalid_response");
    }
    let mut url = repo_route(account, &["git", "trees", tree_sha])?;
    url.query_pairs_mut().append_pair("recursive", "1");
    let tree = get(account, url).await?;
    if tree["sha"] != tree_sha || tree["truncated"] != false {
        return Err("github_tree_truncated");
    }
    let entries = tree["tree"]
        .as_array()
        .ok_or("github_invalid_response")?
        .clone();
    Ok((metadata, entries))
}
fn leaf_identity(
    tree: &[Value],
) -> Result<std::collections::BTreeMap<&str, (&str, &str, &str)>, &'static str> {
    let mut result = std::collections::BTreeMap::new();
    for entry in tree {
        if entry["type"] == "tree" {
            continue;
        }
        let path = string(entry, "path")?;
        let kind = string(entry, "type")?;
        let mode = string(entry, "mode")?;
        let oid = string(entry, "sha")?;
        if path.is_empty() || !sha(oid) || result.insert(path, (kind, mode, oid)).is_some() {
            return Err("github_invalid_response");
        }
    }
    Ok(result)
}
fn verify_tree_scope(plan: &Value, before: &[Value], after: &[Value]) -> Result<(), &'static str> {
    let old = leaf_identity(before)?;
    let new = leaf_identity(after)?;
    let files = plan["files"].as_array().ok_or("github_invalid_plan")?;
    let planned: std::collections::BTreeSet<&str> = files
        .iter()
        .map(|f| string(f, "path"))
        .collect::<Result<_, _>>()?;
    let changed: std::collections::BTreeSet<&str> = old
        .keys()
        .chain(new.keys())
        .copied()
        .filter(|path| old.get(path) != new.get(path))
        .collect();
    if changed.is_empty() || !changed.is_subset(&planned) {
        return Err("github_publication_scope_mismatch");
    }
    for file in files {
        let path = string(file, "path")?;
        let previous = previous_file(before, path)?;
        let current = previous_file(after, path)?;
        if file["delete"] == true {
            if previous.is_none() || current.is_some() {
                return Err("github_publication_scope_mismatch");
            }
        } else {
            let current = current.ok_or("github_publication_scope_mismatch")?;
            let mode = previous
                .map(|f| string(f, "mode"))
                .transpose()?
                .unwrap_or("100644");
            if current["mode"] != mode {
                return Err("github_publication_scope_mismatch");
            }
        }
    }
    Ok(())
}
/// Independently verify the committed parent, changed path scope, modes and
/// exact approved text at a published immutable SHA. No remote writes.
pub(super) async fn verify_published_plan(
    account: &Account,
    raw: &str,
    commit: &str,
) -> Result<usize, String> {
    let (selected, plan) = approved_target(account, raw).await?;
    let base = string(&plan, "base_sha")?;
    let identity = identity(&selected.token).await?;
    if identity["id"] != selected.id || identity["login"] != selected.login {
        return Err("github_account_changed".into());
    }
    let (metadata, after) = immutable_tree(&selected, commit).await?;
    let parents = metadata["parents"]
        .as_array()
        .ok_or("github_invalid_response")?;
    if parents.len() != 1 || parents[0]["sha"] != base {
        return Err("github_publication_scope_mismatch".into());
    }
    let (_, before) = immutable_tree(&selected, base).await?;
    verify_tree_scope(&plan, &before, &after)?;
    let files = plan["files"].as_array().ok_or("github_invalid_plan")?;
    // The total approved file length and file count are bounded by the plan
    // normalizer. Read exact bytes by commit SHA, not HEAD or the turn cache.
    for file in files {
        if file["delete"] != true {
            let path = string(file, "path")?;
            if original_text(&selected, commit, path).await? != string(file, "content")? {
                return Err("github_publication_content_mismatch".into());
            }
        }
    }
    Ok(files.len())
}

pub(super) async fn publish(account: &Account, raw: &str) -> Result<String, String> {
    let (selected, plan) = approved_target(account, raw).await?;
    let message = attributed_commit_message(&plan)?;
    let commit_sha = remote_publish::publish(&selected, &plan, &message).await?;
    Ok(json!({"sha":commit_sha,"url":format!("https://github.com/{}/commit/{commit_sha}",selected.repository),"branch":selected.branch}).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preflight_workflow_presence_requires_a_valid_complete_tree() {
        let row = |path: &str, kind: &str| json!({"path":path,"type":kind});
        assert_eq!(
            tree_has_workflow_files(&[row("README.md", "blob")]),
            Ok(false)
        );
        assert_eq!(
            tree_has_workflow_files(&[
                row(".github", "tree"),
                row(".github/workflows", "tree"),
                row(".github/workflows/README.md", "blob")
            ]),
            Ok(false)
        );
        assert_eq!(
            tree_has_workflow_files(&[row(".github/workflows/check.yml", "blob")]),
            Ok(true)
        );
        assert_eq!(
            tree_has_workflow_files(&[row(".github/workflows/check.yaml", "blob")]),
            Ok(true)
        );
        assert!(tree_has_workflow_files(&[row(".github", "commit")]).is_err());
        assert!(tree_has_workflow_files(&[row(".github/workflows", "blob")]).is_err());
        assert!(tree_has_workflow_files(&[json!({"type":"blob"})]).is_err());
    }

    #[test]
    fn large_github_original_uses_the_shared_edit_limit() {
        let source = format!("{}needle\n", "x".repeat(104_482));
        let original = review_original_text(source.clone()).expect("large review source");
        let patched = exact_edits(&original, &[json!({"old":"needle\n","new":"updated\n"})])
            .expect("small unique edit");
        let plan=normalize_plan(&json!({"base_sha":"a".repeat(40),"message":"Tiny change","files":[{"path":"src/settings.rs","content":patched}]})).expect("stage large file");
        assert_eq!(
            plan["files"][0]["content"],
            source.replace("needle\n", "updated\n")
        );
        assert_eq!(
            diff_lines(&original, &patched).expect("review")["additions"],
            1
        );
        assert_eq!(
            review_original_text("x".repeat(MAX_FILE_CONTENT + 1)),
            Err("github_review_too_large")
        );
    }
    #[test]
    fn safe_read_recovery_and_paths() {
        assert!(retryable_read_error("github_network_error"));
        assert!(retryable_read_error("network_dns_timeout"));
        assert!(!retryable_read_error("github_auth_failed"));
        assert!(!retryable_read_error("github_head_changed"));
        assert_eq!(relative_path("././src/lib.rs"), "src/lib.rs");
        assert!(!valid_path(relative_path("./../secret")));
        assert!(!valid_path(relative_path("/absolute")));
    }
    #[test]
    fn recovery_observations_only_include_bound_immutable_reads() {
        let account = Account::parse(
            "gho_abcdefghijklmnopqrstuvwxyz123456".to_owned(),
            r#"{"login":"owner","id":123,"repository":"owner/repo","branch":"main"}"#,
        )
        .unwrap();
        let call = |name: &str, args: &str| NativeToolCall {
            id: "1".into(),
            name: name.into(),
            arguments: args.into(),
        };
        let result=json!({"ok":true,"output":{"repository":"owner/repo","branch":"main","base_sha":"a".repeat(40),"text":"source"}}).to_string();
        let saved = recovery_observation(
            &account,
            &call(
                "github_account_read",
                r#"{"operation":"file","path":"a.js"}"#,
            ),
            &result,
        )
        .unwrap();
        assert_eq!(saved["scope"]["account_id"], 123);
        assert_eq!(saved["path"], "a.js");
        assert!(recovery_observation(
            &account,
            &call(
                "github_account_read",
                r#"{"operation":"file","path":"config/.env.local"}"#
            ),
            &result
        )
        .is_none());
        assert!(recovery_observation(
            &account,
            &call("github_account_read", r#"{"operation":"issues"}"#),
            &result
        )
        .is_none());
        assert!(recovery_observation(
            &account,
            &call("github_find_files", r#"{"query":"private"}"#),
            &result
        )
        .is_none());
        let tree_result=json!({"ok":true,"output":{"repository":"owner/repo","branch":"main","base_sha":"a".repeat(40),"prefix":"","items":[]}}).to_string();
        let root = recovery_observation(
            &account,
            &call("github_find_files", r#"{"prefix":"/"}"#),
            &tree_result,
        )
        .unwrap();
        assert_eq!(root["path"], "");
        assert!(recovery_observation(
            &account,
            &call("github_find_files", r#"{"prefix":"/src"}"#),
            &tree_result
        )
        .is_none());
        assert!(recovery_observation(
            &account,
            &call("github_find_files", r#"{"prefix":"src"}"#),
            &tree_result
        )
        .is_none());
        assert!(
            recovery_observation(&account, &call("github_propose_patch", "{}"), &result).is_none()
        );
        assert!(recovery_observation(
            &account,
            &call(
                "github_account_read",
                r#"{"operation":"file","path":"a.js"}"#
            ),
            &result.replace("owner/repo", "owner/other")
        )
        .is_none());
    }
    #[test]
    fn workflow_permission_errors_are_distinguished() {
        assert_eq!(github_rejection(403,br#"{"message":"refusing to allow an OAuth App to create workflow without workflow scope"}"#),"github_workflow_permission");
        assert_eq!(github_rejection(422,br#"{"message":"Reference update failed","errors":[{"message":"workflow permission required"}]}"#),"github_workflow_permission");
        assert_eq!(
            github_rejection(403, br#"{"message":"denied"}"#),
            "github_permission_or_rate_limit"
        );
        assert_eq!(
            github_rejection(422, b"invalid"),
            "github_conflict_or_validation"
        );
    }
    #[test]
    fn verified_publication_scope_rejects_unplanned_change_and_modes() {
        let blob = |path: &str, oid: char, mode: &str| json!({"path":path,"type":"blob","sha":oid.to_string().repeat(40),"mode":mode});
        let before = vec![blob("a.js", 'a', "100644"), blob("other.js", 'b', "100644")];
        let plan = json!({"files":[{"path":"a.js","content":"new","delete":false},{"path":"test.js","content":"test","delete":false}]});
        let after = vec![
            blob("a.js", 'c', "100644"),
            blob("other.js", 'b', "100644"),
            blob("test.js", 'd', "100644"),
        ];
        assert!(verify_tree_scope(&plan, &before, &after).is_ok());
        let mut extra = after.clone();
        extra[1] = blob("other.js", 'e', "100644");
        assert_eq!(
            verify_tree_scope(&plan, &before, &extra),
            Err("github_publication_scope_mismatch")
        );
        let mut mode = after.clone();
        mode[0] = blob("a.js", 'c', "100755");
        assert_eq!(
            verify_tree_scope(&plan, &before, &mode),
            Err("github_publication_scope_mismatch")
        );
        let deleted = vec![blob("other.js", 'b', "100644")];
        assert!(verify_tree_scope(
            &json!({"files":[{"path":"a.js","delete":true}]}),
            &before,
            &deleted
        )
        .is_ok());
    }
    #[test]
    fn commit_message_respects_utf8_byte_bound_without_touching_files() {
        let multibyte = "Исправление ".repeat(35);
        assert!(multibyte.chars().count() <= 500 && multibyte.len() > 500);
        let bounded = bounded_commit_message(&json!(multibyte)).unwrap();
        assert!(bounded.len() <= 500);
        assert!(multibyte.starts_with(&bounded));
        let short = bounded_commit_message(&json!(" Исправление\r\nПроверка ")).unwrap();
        assert_eq!(short, "Исправление\nПроверка");
        assert_eq!(
            bounded_commit_message(&json!("   ")),
            Err("github_invalid_commit_message")
        );
        assert_eq!(
            bounded_commit_message(&json!("bad\tmessage")),
            Err("github_invalid_commit_message")
        );
        assert_eq!(
            bounded_commit_message(&json!(42)),
            Err("github_invalid_commit_message")
        );
        let plan=normalize_plan(&json!({"base_sha":"a".repeat(40),"message":bounded,"files":[{"path":"one.js","content":"new1"},{"path":"two.js","content":"new2"}]})).unwrap();
        assert_eq!(plan["files"][0]["content"], "new1");
        assert_eq!(plan["files"][1]["content"], "new2");
    }
    #[test]
    fn staged_cache_checks_exact_local_projection_and_bound_scope() {
        let account = Account::parse(
            "gho_abcdefghijklmnopqrstuvwxyz123456".to_owned(),
            r#"{"login":"owner","id":123,"repository":"owner/repo","branch":"main"}"#,
        )
        .unwrap();
        let mut plan = tag_plan(
            &account,
            json!({"base_sha":"a".repeat(40),"message":"one","ready":false,"files":[{"path":"a.js","content":"changed","delete":false},{"path":"b.js","content":"test","delete":false}]}),
        );
        let call = NativeToolCall {
            id: "1".into(),
            name: "github_staged".into(),
            arguments: r#"{"path":"a.js"}"#.into(),
        };
        let value = staged_projection(Some(&plan), &json!({"path":"a.js"})).unwrap();
        assert_eq!(value["repository"], "owner/repo");
        assert_eq!(value["branch"], "main");
        let raw = json!({"ok":true,"output":value}).to_string();
        assert!(validate_staged_cached(&account, Some(&plan), &call, &raw).is_ok());
        plan["files"][0]["content"] = json!("newer");
        assert_eq!(
            validate_staged_cached(&account, Some(&plan), &call, &raw),
            Err("github_stage_changed")
        );
        plan["repository"] = json!("owner/other");
        assert_eq!(
            validate_staged_cached(&account, Some(&plan), &call, &raw),
            Err("github_scope_changed")
        );
    }
    #[test]
    fn staged_projection_reads_unpublished_files_and_paginates() {
        let plan = json!({"base_sha":"a".repeat(40),"ready":false,"files":(0..23).map(|i|json!({"path":format!("f{i}.js"),"content":"aé\n猫"})).collect::<Vec<_>>()});
        assert_eq!(
            staged_projection(Some(&plan), &json!({})).unwrap()["next_offset"],
            20
        );
        assert_eq!(
            staged_projection(Some(&plan), &json!({"offset":20})).unwrap()["files"]
                .as_array()
                .unwrap()
                .len(),
            3
        );
        let text =
            staged_projection(Some(&plan), &json!({"path":"f0.js","offset":1,"length":2})).unwrap();
        assert_eq!(text["text"], "é\n");
        assert_eq!(text["staged"], true);
        assert!(staged_projection(Some(&plan), &json!({"path":"missing"})).is_err());
    }
    #[test]
    fn cli_is_allowlisted() {
        assert_eq!(cli_operation("gh_cli", "repo view"), Some("repo"));
        assert_eq!(cli_operation("git_cli", "show"), Some("file"));
        assert_eq!(cli_operation("git_cli", "push --force"), None);
        assert_eq!(cli_operation("gh_cli", "api"), None);
        assert_eq!(cli_operation("gh_cli", "auth token"), None);
        assert!(token_valid("gho_abcdefghijklmnopqrstuvwxyz123456"));
        assert!(token_valid("ghu_abcdefghijklmnopqrstuvwxyz123456"));
    }
    #[test]
    fn account_can_be_unbound_and_select_multiple_targets() {
        let account = Account::parse(
            "gho_abcdefghijklmnopqrstuvwxyz123456".to_owned(),
            r#"{"login":"owner","id":123}"#,
        )
        .unwrap();
        assert!(account.repository.is_empty());
        assert_eq!(
            account.with_target("owner/one", "main").unwrap().repository,
            "owner/one"
        );
        assert_eq!(account.with_target("owner/two", "dev").unwrap().id, 123);
        assert!(account.with_target("owner/../bad", "main").is_err());
    }
    #[test]
    fn write_target_requires_exact_project_binding() {
        let token = "gho_abcdefghijklmnopqrstuvwxyz123456";
        let a = Account::parse(
            token.to_owned(),
            r#"{"login":"owner","id":123,"repository":"owner/test","branch":"main"}"#,
        )
        .unwrap();
        assert_eq!(
            select_write_target(&a, &json!({})).unwrap().repository,
            "owner/test"
        );
        assert_eq!(
            select_write_target(&a, &json!({"repository":"OWNER/TEST","branch":"main"}))
                .unwrap()
                .repository,
            "owner/test"
        );
        assert!(
            select_write_target(&a, &json!({"repository":"owner/EvoHime","branch":"main"}))
                .is_err()
        );
        assert!(select_write_target(&a, &json!({"branch":"dev"})).is_err());
        let unbound = Account::parse(token.to_owned(), r#"{"login":"owner","id":123}"#).unwrap();
        assert!(select_write_target(
            &unbound,
            &json!({"repository":"owner/test","branch":"main"})
        )
        .is_err());
        let wrong =
            json!({"login":"owner","account_id":123,"repository":"owner/EvoHime","branch":"main"});
        assert!(bound_plan(&a, &wrong.to_string()).is_err());
    }
    #[test]
    fn branch_projection_validates_names_and_head() {
        let rows = vec![
            json!({"name":"feature/mobile","commit":{"sha":"a".repeat(40)},"protected":true}),
            json!({"name":"../main","commit":{"sha":"b".repeat(40)}}),
            json!({"name":"dev","commit":{"sha":"invalid"}}),
        ];
        let result = project_branches("owner/repo", &rows);
        assert_eq!(result.len(), 1);
        assert_eq!(result[0]["branch"], "feature/mobile");
        assert_eq!(result[0]["protected"], true);
        assert_eq!(next_page(1, 100), 2);
        assert_eq!(next_page(1, 99), 0);
        assert_eq!(next_page(10000, 100), 0);
    }
    #[test]
    fn inspect_routes_are_read_only_and_validated() {
        let a = Account::parse(
            "gho_abcdefghijklmnopqrstuvwxyz123456".to_owned(),
            r#"{"login":"owner","id":123,"repository":"owner/repo","branch":"main"}"#,
        )
        .unwrap();
        let url = inspect_route(
            &a,
            &json!({"operation":"pull_comments","number":42,"page":2}),
        )
        .unwrap();
        assert_eq!(url.host_str(), Some("api.github.com"));
        assert_eq!(url.path(), "/repos/owner/repo/issues/42/comments");
        assert!(url.query_pairs().any(|(k, v)| k == "page" && v == "2"));
        assert!(inspect_route(&a, &json!({"operation":"commit_files","sha":"../main"})).is_err());
        assert!(inspect_route(&a, &json!({"operation":"pull","number":0})).is_err());
        assert!(inspect_route(&a, &json!({"operation":"pull_files","number":1,"page":0})).is_err());
        assert!(inspect_route(&a, &json!({"operation":"merge","number":1})).is_err());
    }
    #[test]
    fn inspect_projection_limits_patch_and_body() {
        let data = json!([{"filename":"src/a.rs","patch":"x".repeat(3000),"additions":3},{"filename":"image.png"}]);
        let result =
            inspect_projection(&data, &json!({"operation":"pull_files","number":1})).unwrap();
        assert_eq!(result["items"][0]["patch_truncated"], true);
        assert!(
            result["items"][0]["patch"]
                .as_str()
                .unwrap()
                .chars()
                .count()
                <= 2500
        );
        assert_eq!(result["items"][1]["patch_available"], false);
        assert_eq!(result["next_page"], 0);
        assert_eq!(
            inspect_projection(
                &json!({"number":1,"pull_request":{}}),
                &json!({"operation":"issue","number":1})
            ),
            Err("github_use_pull")
        );
        let issue = inspect_projection(
            &json!({"number":1,"body":"x".repeat(7000)}),
            &json!({"operation":"issue","number":1}),
        )
        .unwrap();
        assert_eq!(issue["body_truncated"], true);
        assert_eq!(issue["body"].as_str().unwrap().chars().count(), 6000);
    }
    #[test]
    fn review_diff_keeps_exact_changed_lines_and_numbers() {
        let d = diff_lines("a\nold\nkeep\nlast\n", "a\nnew\nkeep\nlast").unwrap();
        assert_eq!(d["additions"], 2);
        assert_eq!(d["deletions"], 2);
        let rows = d["lines"].as_array().unwrap();
        assert_eq!(rows[0]["old"], 2);
        assert_eq!(rows[0]["text"], "old\n");
        assert_eq!(rows[1]["new"], 2);
        assert_eq!(rows[1]["text"], "new\n");
        assert_eq!(rows[3]["text"], "last");
        assert_eq!(diff_lines("same", "same").unwrap()["lines"], json!([]));
        assert_eq!(diff_lines("a\r\n", "a\n").unwrap()["deletions"], 1);
    }
    #[test]
    fn review_diff_bounds_work_and_never_omits_changed_lines() {
        let before = "a\n".repeat(600);
        let after = "b\n".repeat(600);
        let d = diff_lines(&before, &after).unwrap();
        assert_eq!(d["coarse"], true);
        assert_eq!(d["lines"].as_array().unwrap().len(), 1200);
        assert!(diff_lines(&"a\n".repeat(MAX_REVIEW_LINES + 1), "").is_err());
        let tree = vec![json!({"path":"x","mode":"120000","type":"blob","sha":"a".repeat(40)})];
        assert_eq!(
            previous_file(&tree, "x"),
            Err("github_unsupported_file_type")
        );
        assert_eq!(previous_file(&tree, "x/y"), Err("github_path_conflict"));
    }
    #[test]
    fn tree_search_filters_sorts_and_paginates() {
        let oid = "a".repeat(40);
        let mut tree:Vec<Value>=(0..23).rev().map(|i|json!({"path":format!("src/File{i:02}.rs"),"type":"blob","mode":"100644","sha":oid,"size":12})).collect();
        tree.push(json!({"path":"src","type":"tree","mode":"040000","sha":oid}));
        tree.push(json!({"path":"src-other/File00.rs","type":"blob","mode":"100644","sha":oid}));
        tree.push(json!({"path":"src/link","type":"blob","mode":"120000","sha":oid}));
        tree.push(json!({"path":"../unsafe","type":"blob","mode":"100644","sha":oid}));
        let filter = json!({"prefix":"src","query":"FILE","kind":"file"});
        let page = tree_page(&tree, &filter, 0).unwrap();
        assert_eq!(page["total"], 23);
        assert_eq!(page["next_offset"], 20);
        assert_eq!(page["items"][0]["path"], "src/File00.rs");
        assert_eq!(page["skipped_unsupported"], 1);
        let tail = tree_page(&tree, &filter, 20).unwrap();
        assert_eq!(tail["items"].as_array().unwrap().len(), 3);
        assert_eq!(tail["items"][0]["path"], "src/File20.rs");
        assert!(tail["next_offset"].is_null());
        assert_eq!(
            tree_page(&tree, &json!({"prefix":"src","kind":"directory"}), 0).unwrap()["total"],
            1
        );
        assert_eq!(
            tree_page(&tree, &json!({"prefix":"src","query":"link"}), 0).unwrap()["items"][0]
                ["kind"],
            "symlink"
        );
        assert!(tree_page(&tree, &filter, 24).is_err());
        assert!(tree_page(&tree, &json!({"prefix":"../"}), 0).is_err());
        let root = tree_page(&tree, &json!({}), 0).unwrap();
        for alias in ["", ".", "./", "/"] {
            assert_eq!(tree_page(&tree, &json!({"prefix":alias}), 0).unwrap(), root);
        }
        assert_eq!(
            tree_page(
                &tree,
                &json!({"prefix":"./src/","query":"FILE","kind":"file"}),
                0
            )
            .unwrap(),
            page
        );
        for invalid in [
            "../",
            "/src",
            "src//",
            "./../src",
            ".//",
            "C:/src",
            "src/.git/",
        ] {
            assert_eq!(
                tree_filter(&json!({"prefix":invalid})),
                Err("github_invalid_path")
            );
        }
        assert_eq!(
            tree_filter(&json!({"prefix":42})),
            Err("github_invalid_path")
        );
        assert_eq!(
            expected_pinned_base(&json!({}), 20),
            Err("github_base_required")
        );
        assert_eq!(
            validate_read_location(&json!({"path":"../outside","offset":0})),
            Err("github_invalid_path")
        );
        assert_eq!(
            validate_read_location(&json!({"path":"src/lib.rs","offset":20})),
            Err("github_base_required")
        );
        assert!(validate_read_location(
            &json!({"path":"src/lib.rs","offset":20,"base_sha":"a".repeat(40)})
        )
        .is_ok());
        assert!(validate_read_location(&json!({"path":"src/lib.rs"})).is_ok());
    }
    #[test]
    fn literal_search_is_numbered_bounded_and_resumable() {
        let text = (0..23)
            .map(|i| format!("item {i}: needle\r\n"))
            .collect::<String>();
        let first = search_file_page(&text, "needle", true, 0).unwrap();
        assert_eq!(first["items"].as_array().unwrap().len(), 10);
        assert_eq!(first["items"][0]["line"], 1);
        assert_eq!(first["next_offset"], 10);
        let second = search_file_page(&text, "needle", true, 10).unwrap();
        assert_eq!(second["items"][0]["line"], 11);
        assert_eq!(second["next_offset"], 20);
        let last = search_file_page(&text, "needle", true, 20).unwrap();
        assert_eq!(last["items"].as_array().unwrap().len(), 3);
        assert!(last["next_offset"].is_null());
        assert_eq!(
            search_file_page("ÉVA\n", "éva", false, 0).unwrap()["items"][0]["text"],
            "ÉVA"
        );
        assert_eq!(
            search_file_page("ÉVA\n", "éva", true, 0).unwrap()["items"],
            json!([])
        );
        let long = format!("{}needle", "x".repeat(900));
        let line = search_file_page(&long, "needle", true, 0).unwrap();
        assert_eq!(line["items"][0]["truncated"], true);
        assert_eq!(line["items"][0]["match_visible"], true);
        assert!(search_file_page("a", "a", true, 2).is_err());
        assert!(file_search_options(&json!({"query":""})).is_err());
        assert!(file_search_options(&json!({"query":"x","case_sensitive":5})).is_err());
    }
    #[test]
    fn continuation_requires_same_base() {
        let base = "a".repeat(40);
        assert!(validate_pinned_base(&json!({}), &base, 0).is_ok());
        assert_eq!(
            validate_pinned_base(&json!({}), &base, 1),
            Err("github_base_required")
        );
        assert!(validate_pinned_base(&json!({"base_sha":base}), &base, 1).is_ok());
        assert_eq!(
            validate_pinned_base(&json!({"base_sha":"b".repeat(40)}), &base, 1),
            Err("github_head_changed")
        );
        assert_eq!(
            validate_pinned_base(&json!({"base_sha":"wrong"}), &base, 0),
            Err("github_invalid_ref")
        );
    }
    #[test]
    fn patch_reports_missing_fields_before_network() {
        let mut input = json!({"base_sha":"a".repeat(40),"message":"fix","files":[{"path":"a.rs","edits":[{"old":"a"}]}]});
        assert_eq!(validate_patch(&input), Err("github_patch_new_required"));
        input["files"][0]["edits"][0]["new"] = json!("");
        assert_eq!(validate_patch(&input), Ok(()));
        input["files"][0]["path"] = Value::Null;
        assert_eq!(validate_patch(&input), Err("github_patch_path_required"));
    }
    #[test]
    fn read_cache_is_bounded_and_commit_scoped() {
        let mut cache = ReadCache::default();
        let key =
            |base: &str, path: &str| ("owner/repo".to_owned(), base.to_owned(), path.to_owned());
        cache.insert(key("a", "file"), Arc::from("first"));
        assert_eq!(cache.get(&key("a", "file")).as_deref(), Some("first"));
        assert!(cache.get(&key("b", "file")).is_none());
        for index in 0..17 {
            cache.insert(key("b", &index.to_string()), Arc::from("x"));
        }
        assert!(cache.get(&key("a", "file")).is_none());
        assert_eq!(cache.files.len(), 16);
        assert!(cache.bytes <= READ_CACHE_BYTES);
    }
    #[test]
    fn large_read_offsets_are_not_limited_by_edit_review_size() {
        let text = "я".repeat(MAX_FILE_CONTENT + 20);
        let range = text_range(&text, MAX_FILE_CONTENT + 5, 10).unwrap();
        assert_eq!(range["text"], "я".repeat(10));
        assert_eq!(range["end_offset"], MAX_FILE_CONTENT + 15);
        assert!(search_file_page(
            &format!("{}\nneedle", "x".repeat(MAX_FILE_CONTENT)),
            "needle",
            true,
            0
        )
        .unwrap()["items"]
            .as_array()
            .is_some_and(|items| items.len() == 1));
    }
    #[test]
    fn range_preserves_unicode_and_continues_exactly() {
        let text = "aé\n猫🦊z";
        let a = text_range(text, 0, 3).unwrap();
        assert_eq!(a["text"], "aé\n");
        assert_eq!(a["next_offset"], 3);
        let b = text_range(text, 3, 3).unwrap();
        assert_eq!(b["text"], "猫🦊z");
        assert_eq!(b["start_line"], 2);
        assert!(b["next_offset"].is_null());
        assert_eq!(text_range(text, 6, 1).unwrap()["text"], "");
        assert!(text_range(text, 7, 1).is_err());
        assert!(text_range(text, 0, MAX_REMOTE_RANGE_CHARS + 1).is_err());
    }
    #[test]
    fn small_documents_fit_and_large_utf8_reads_keep_exact_continuation() {
        let rules = "я".repeat(8877);
        let whole = text_range(&rules, 0, MAX_REMOTE_RANGE_CHARS).unwrap();
        assert_eq!(whole["text"], rules);
        assert!(whole["next_offset"].is_null());
        let dense = "🦊\n\"\\".repeat(12000);
        let mut cursor = 0usize;
        let mut rebuilt = String::new();
        loop {
            let page = text_range(&dense, cursor, MAX_REMOTE_RANGE_CHARS).unwrap();
            let text = page["text"].as_str().unwrap();
            assert!(serde_json::to_string(text).unwrap().len() <= MAX_REMOTE_RANGE_TEXT_BYTES + 2);
            rebuilt.push_str(text);
            let Some(next) = page["next_offset"].as_u64() else {
                break;
            };
            assert!(next as usize > cursor);
            cursor = next as usize;
        }
        assert_eq!(rebuilt, dense);
        let catalogue = specs();
        let remote = catalogue
            .iter()
            .find(|spec| spec.function.name == "github_read_file_range")
            .unwrap();
        let staged = catalogue
            .iter()
            .find(|spec| spec.function.name == "github_staged")
            .unwrap();
        assert_eq!(
            remote.function.parameters["properties"]["length"]["maximum"],
            MAX_REMOTE_RANGE_CHARS
        );
        assert_eq!(
            staged.function.parameters["properties"]["length"]["maximum"],
            MAX_STAGED_RANGE_CHARS
        );
    }
    #[test]
    fn patches_use_original_offsets_and_preserve_unedited_text() {
        let original = "α\r\nfirst\r\nsecond\r\n";
        let edits = vec![
            json!({"old":"second","new":"last"}),
            json!({"old":"first","new":"first plus"}),
        ];
        assert_eq!(
            exact_edits(original, &edits).unwrap(),
            "α\r\nfirst plus\r\nlast\r\n"
        );
        assert_eq!(
            exact_edits("a\nb\n", &[json!({"old":"b\n","new":""})]).unwrap(),
            "a\n"
        );
        assert_eq!(
            exact_edits("abc", &[json!({"old":"missing","new":"x"})]),
            Err("github_patch_not_found")
        );
        assert_eq!(
            exact_edits("aaa", &[json!({"old":"aa","new":"x"})]),
            Err("github_patch_ambiguous")
        );
        assert_eq!(
            exact_edits(
                "abcdef",
                &[
                    json!({"old":"abc","new":"x"}),
                    json!({"old":"cde","new":"y"})
                ]
            ),
            Err("github_patch_overlap")
        );
        assert_eq!(
            exact_edits("abc", &[json!({"old":"","new":"x"})]),
            Err("github_invalid_patch")
        );
        assert_eq!(
            exact_edits("abc", &[json!({"old":"abc","new":"abc"})]),
            Err("github_invalid_patch")
        );
        assert_eq!(
            exact_edits(
                "abc",
                &[json!({"old":"abc","new":"x".repeat(MAX_PLAN_CONTENT+1)})]
            ),
            Err("github_plan_too_large")
        );
    }
    #[test]
    fn rejects_unsafe_targets() {
        assert!(target("owner/repo", "main").is_ok());
        assert!(target("owner/repo", "feature/mobile").is_ok());
        assert!(target("owner/repo", "../main").is_err());
        assert!(target("owner/repo/other", "main").is_err());
        assert!(!valid_path("../file"));
        assert!(!valid_path(".git/config"));
        assert!(!valid_path("a/%2e%2e/b"));
    }
    #[test]
    fn attributed_commit_message_matches_desktop_and_is_idempotent() {
        let trailer = evohime_tool_runtime::EVOHIME_CO_AUTHOR_TRAILER;
        let plain = attributed_commit_message(&json!({"message":"Add page"})).unwrap();
        assert_eq!(plain, format!("Add page\n\n{trailer}"));
        assert_eq!(
            attributed_commit_message(&json!({"message":plain})).unwrap(),
            plain
        );
        let signed = "Add page\n\nSigned-off-by: Dev <dev@example.com>";
        assert_eq!(
            attributed_commit_message(&json!({"message":signed})).unwrap(),
            format!("{signed}\n{trailer}")
        );
        assert!(attributed_commit_message(&json!({})).is_err());
    }
    #[test]
    fn proposal_is_bounded_and_normalized() {
        let base = "a".repeat(40);
        let v = json!({"base_sha":base,"message":"Edit","files":[{"path":"src/a.rs","content":"new"},{"path":"old.txt","delete":true}]});
        let p = normalize_plan(&v).unwrap();
        assert_eq!(p["files"][0]["delete"], false);
        assert_eq!(p["files"][1]["delete"], true);
        assert!(normalize_plan(&json!({"base_sha":"a".repeat(40),"message":"x","files":[{"path":"a","content":"1"},{"path":"a/b","content":"2"}]})).is_err());
        assert!(normalize_plan(&json!({"base_sha":"a".repeat(40),"message":"x","files":[{"path":"a","content":"x".repeat(MAX_PLAN_CONTENT+1)}]})).is_err());
    }
}
