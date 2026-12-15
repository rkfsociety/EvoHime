//! Bounded, credential-free public HTTPS access, shared by portable clients.
//! DNS addresses are pinned and redirects are independently revalidated.

use evohime_service_contract::{ServiceCapabilityDescriptor, ServiceContractError};
use futures_util::StreamExt;
use reqwest::{redirect::Policy, Client, Url};
use scraper::{Html, Selector};
use serde_json::{json, Value};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::Duration;

const LIMIT: usize = 256 * 1024;
const MAX_TEXT: usize = 8000;
const MAX_RESULTS: usize = 8;
const SEARCH: &str = "https://html.duckduckgo.com/html/";
const GITHUB: &str = "https://api.github.com/";

pub(crate) fn descriptor(
    name: &str,
    description: &str,
    permission: &str,
) -> ServiceCapabilityDescriptor {
    let schema = match name {
        "research.public_search" | "research.public_github_search" => json!({
            "type": "object",
            "properties": {"query": {"type": "string", "maxLength": 300}},
            "required": ["query"],
            "additionalProperties": false
        }),
        "research.public_open" => json!({
            "type": "object",
            "properties": {"url": {"type": "string", "maxLength": 2048}},
            "required": ["url"],
            "additionalProperties": false
        }),
        "research.public_github_read" => json!({
            "type": "object",
            "properties": {
                "repository": {"type": "string", "description": "owner/repository"},
                "operation": {"type": "string", "enum": ["repo", "directory", "file", "commits", "issues", "pulls"]},
                "path": {"type": "string", "description": "Relative repository path for directory or file"},
                "ref": {"type": "string", "description": "Optional branch, tag or commit"}
            },
            "required": ["repository", "operation"],
            "additionalProperties": false
        }),
        _ => json!({"type": "object"}),
    };
    ServiceCapabilityDescriptor {
        name: name.to_owned(),
        description: description.to_owned(),
        input_schema: schema,
        required_permissions: vec![permission.to_owned()],
        supports_streaming: false,
    }
}

/// Truncates public text at a character boundary.
pub fn short(s: &str, max: usize) -> String {
    s.chars().take(max).collect()
}

/// Rejects private, reserved, and non-routable IPv4 addresses.
pub fn public_ipv4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    if a == 0
        || a >= 224
        || (a == 192 && b == 0 && (c == 0 || c == 2))
        || (a == 198 && (b == 18 || b == 19 || (b == 51 && c == 100)))
        || (a == 203 && b == 0 && c == 113)
    {
        return false;
    }
    let _guard = evohime_tool_runtime::lock_private_override(Some(false));
    Url::parse(&format!("https://{ip}/"))
        .ok()
        .is_some_and(|url| evohime_tool_runtime::assert_safe_http_url(&url).is_ok())
}

fn validate_url(url: &Url) -> Result<(), &'static str> {
    let host = url.host_str().ok_or("network_invalid_url")?;
    if url.scheme() != "https"
        || url.port_or_known_default() != Some(443)
        || !url.username().is_empty()
        || url.password().is_some()
        || host.parse::<IpAddr>().is_ok()
        || host.contains(':')
        || !host.contains('.')
        || host.ends_with('.')
        || host.ends_with(".localhost")
        || host.ends_with(".local")
        || host.ends_with(".internal")
        || url.as_str().len() > 2048
    {
        return Err("network_target_denied");
    }
    Ok(())
}

/// Creates a direct, no-proxy HTTPS client with validated, pinned IPv4 DNS.
///
/// Callers must also verify the connected peer and validate any redirect.
pub async fn pinned_client(url: &Url) -> Result<Client, &'static str> {
    validate_url(url)?;
    let host = url.host_str().ok_or("network_invalid_url")?;
    let addresses: Vec<SocketAddr> = tokio::time::timeout(
        Duration::from_secs(5),
        tokio::net::lookup_host((host, 443)),
    )
    .await
    .map_err(|_| "network_dns_timeout")?
    .map_err(|_| "network_dns_failed")?
    .collect();
    if addresses.iter().any(|a| match a.ip() {
        IpAddr::V4(ip) => !public_ipv4(ip),
        IpAddr::V6(ip) => {
            ip.is_loopback()
                || ip.is_unspecified()
                || ip.is_multicast()
                || ip.is_unique_local()
                || ip.is_unicast_link_local()
                || ip.to_ipv4_mapped().is_some_and(|v| !public_ipv4(v))
        }
    }) {
        return Err("network_target_denied");
    }
    let public: Vec<_> = addresses
        .into_iter()
        .filter(|a| matches!(a.ip(), IpAddr::V4(_)))
        .collect();
    if public.is_empty() {
        return Err("network_no_public_ipv4");
    }
    Client::builder()
        .no_proxy()
        .redirect(Policy::none())
        .timeout(Duration::from_secs(18))
        .user_agent("EvoHime/0.1 research.public")
        .resolve_to_addrs(host, &public)
        .build()
        .map_err(|_| "network_client_failed")
}

struct Page {
    url: Url,
    kind: String,
    text: String,
}

async fn fetch(mut url: Url, fixed_host: Option<&str>, accept: &str) -> Result<Page, &'static str> {
    for step in 0..=3 {
        validate_url(&url)?;
        if fixed_host.is_some_and(|host| url.host_str() != Some(host)) {
            return Err("network_redirect_denied");
        }
        let client = pinned_client(&url).await?;
        let mut request = client.get(url.clone()).header("Accept", accept);
        if fixed_host == Some("api.github.com") {
            request = request.header("X-GitHub-Api-Version", "2022-11-28");
        }
        let response = request.send().await.map_err(|_| "network_request_failed")?;
        if !response
            .remote_addr()
            .is_some_and(|a| matches!(a.ip(), IpAddr::V4(ip) if public_ipv4(ip)))
        {
            return Err("network_peer_denied");
        }
        let status = response.status();
        if status.is_redirection() {
            if step == 3 {
                return Err("network_redirect_limit");
            }
            let target = response
                .headers()
                .get(reqwest::header::LOCATION)
                .and_then(|v| v.to_str().ok())
                .ok_or("network_redirect_denied")?;
            url = url.join(target).map_err(|_| "network_redirect_denied")?;
            continue;
        }
        if status.as_u16() == 429
            || (fixed_host == Some("api.github.com") && status.as_u16() == 403)
        {
            return Err("network_rate_limited");
        }
        if status.as_u16() == 404 {
            return Err("network_not_found");
        }
        if !status.is_success() {
            return Err("network_http_error");
        }
        let kind = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_ascii_lowercase();
        let raw_github_file =
            fixed_host == Some("api.github.com") && accept == "application/vnd.github.raw+json";
        if !(kind.starts_with("text/")
            || kind.contains("json")
            || kind.contains("xml")
            || (raw_github_file && kind.starts_with("application/octet-stream")))
        {
            return Err("network_non_text_response");
        }
        if response.content_length().is_some_and(|n| n > LIMIT as u64) {
            return Err("network_response_too_large");
        }
        let mut bytes = Vec::new();
        let mut stream = response.bytes_stream();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|_| "network_read_failed")?;
            if bytes.len().saturating_add(chunk.len()) > LIMIT {
                return Err("network_response_too_large");
            }
            bytes.extend_from_slice(&chunk);
        }
        let text = if raw_github_file {
            let text = String::from_utf8(bytes).map_err(|_| "network_non_text_response")?;
            if text
                .chars()
                .any(|ch| ch.is_control() && !matches!(ch, '\n' | '\r' | '\t'))
            {
                return Err("network_non_text_response");
            }
            text
        } else {
            String::from_utf8_lossy(&bytes).into_owned()
        };
        return Ok(Page { url, kind, text });
    }
    Err("network_redirect_limit")
}

fn checked_query(input: &Value) -> Result<&str, &'static str> {
    let q = input
        .get("query")
        .and_then(Value::as_str)
        .ok_or("network_invalid_query")?
        .trim();
    if q.is_empty()
        || q.len() > 1200
        || q.chars().count() > 300
        || q.chars().any(char::is_control)
    {
        return Err("network_invalid_query");
    }
    Ok(q)
}

fn search_results(html: &str, base: &Url) -> Result<Vec<Value>, &'static str> {
    let document = Html::parse_document(html);
    let selector = Selector::parse(".result:not(.result--ad) .result__a")
        .map_err(|_| "network_parse_failed")?;
    let mut results = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for element in document.select(&selector) {
        let Some(href) = element.value().attr("href") else {
            continue;
        };
        let Ok(link) = base.join(href) else {
            continue;
        };
        let target = if matches!(link.host_str(), Some("duckduckgo.com" | "html.duckduckgo.com"))
            && link.path().starts_with("/l/")
        {
            link.query_pairs()
                .find(|(k, _)| k == "uddg")
                .and_then(|(_, v)| Url::parse(&v).ok())
        } else {
            Some(link)
        };
        let Some(target) = target else {
            continue;
        };
        if validate_url(&target).is_err() || !seen.insert(target.as_str().to_owned()) {
            continue;
        }
        let title = element.text().collect::<Vec<_>>().join(" ");
        if title.trim().is_empty() {
            continue;
        }
        results.push(json!({"title": short(title.trim(), 240), "url": target.as_str()}));
        if results.len() == MAX_RESULTS {
            break;
        }
    }
    Ok(results)
}

fn page_text(page: Page) -> Result<Value, &'static str> {
    if !page.kind.contains("html") {
        return Ok(json!({
            "source": page.url.as_str(),
            "text": short(&page.text, MAX_TEXT),
            "truncated": page.text.chars().count() > MAX_TEXT
        }));
    }
    let document = Html::parse_document(&page.text);
    let title_selector = Selector::parse("title").map_err(|_| "network_parse_failed")?;
    let body_selector =
        Selector::parse("h1,h2,h3,h4,p,li,pre,td").map_err(|_| "network_parse_failed")?;
    let title = document
        .select(&title_selector)
        .next()
        .map(|e| e.text().collect::<Vec<_>>().join(" "))
        .unwrap_or_default();
    let mut text = String::new();
    'body: for element in document.select(&body_selector) {
        for part in element.text() {
            for ch in part.chars() {
                if text.len() >= MAX_TEXT * 4 {
                    break 'body;
                }
                text.push(ch);
            }
            text.push(' ');
        }
        text.push('\n');
    }
    Ok(json!({
        "source": page.url.as_str(),
        "title": short(&title, 240),
        "text": short(&text, MAX_TEXT),
        "truncated": text.chars().count() > MAX_TEXT
    }))
}

fn valid_segment(value: &str, max: usize) -> bool {
    !value.is_empty()
        && value.len() <= max
        && !matches!(value, "." | "..")
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

/// Constructs a fixed-origin, read-only GitHub API route from validated input.
pub fn github_url(input: &Value) -> Result<(Url, &str), &'static str> {
    let repo = input
        .get("repository")
        .and_then(Value::as_str)
        .ok_or("github_invalid_repository")?;
    let (owner, name) = repo.split_once('/').ok_or("github_invalid_repository")?;
    if !valid_segment(owner, 39) || !valid_segment(name, 100) {
        return Err("github_invalid_repository");
    }
    let operation = input
        .get("operation")
        .and_then(Value::as_str)
        .ok_or("github_invalid_operation")?;
    let mut url = Url::parse(GITHUB).map_err(|_| "network_invalid_url")?;
    {
        let mut segments = url
            .path_segments_mut()
            .map_err(|_| "network_invalid_url")?;
        segments.pop_if_empty().extend(["repos", owner, name]);
        match operation {
            "repo" => {}
            "commits" | "issues" | "pulls" => {
                segments.push(operation);
            }
            "directory" | "file" => {
                segments.push("contents");
                let path = input.get("path").and_then(Value::as_str).unwrap_or("");
                if path.len() > 512 || (operation == "file" && path.is_empty()) {
                    return Err("github_invalid_path");
                }
                if !path.is_empty() {
                    for segment in path.split('/') {
                        if segment.is_empty()
                            || matches!(segment, "." | "..")
                            || segment.contains(['\\', '%', '\0'])
                            || segment.chars().any(char::is_control)
                        {
                            return Err("github_invalid_path");
                        }
                        segments.push(segment);
                    }
                }
            }
            _ => return Err("github_invalid_operation"),
        }
    }
    if matches!(operation, "commits" | "issues" | "pulls") {
        url.query_pairs_mut().append_pair("per_page", "8");
    }
    if matches!(operation, "issues" | "pulls") {
        url.query_pairs_mut().append_pair("state", "open");
    }
    if let Some(reference) = input.get("ref").and_then(Value::as_str) {
        if reference.is_empty()
            || reference.len() > 200
            || reference.chars().any(char::is_control)
        {
            return Err("github_invalid_ref");
        }
        if matches!(operation, "file" | "directory" | "commits") {
            url.query_pairs_mut().append_pair(
                if operation == "commits" { "sha" } else { "ref" },
                reference,
            );
        }
    }
    Ok((url, operation))
}

fn field(value: &Value, key: &str, max: usize) -> Value {
    match value.get(key) {
        Some(Value::String(s)) => json!(short(s, max)),
        Some(v @ (Value::Number(_) | Value::Bool(_))) => v.clone(),
        _ => Value::Null,
    }
}

/// Projects GitHub API data to a bounded, model-visible read result.
pub fn github_project(value: &Value, operation: &str) -> Result<Value, &'static str> {
    if operation == "repo" {
        return Ok(json!({
            "name": field(value, "full_name", 160),
            "description": field(value, "description", 500),
            "url": field(value, "html_url", 2048),
            "default_branch": field(value, "default_branch", 200),
            "language": field(value, "language", 80),
            "stars": field(value, "stargazers_count", 0),
            "forks": field(value, "forks_count", 0)
        }));
    }
    let items = if operation == "search" {
        value.get("items").and_then(Value::as_array)
    } else {
        value.as_array()
    }
    .ok_or("github_invalid_response")?;
    let rows: Vec<Value> = items
        .iter()
        .take(MAX_RESULTS)
        .filter_map(|v| {
            if operation == "issues" && v.get("pull_request").is_some() {
                return None;
            }
            Some(match operation {
                "search" => json!({
                    "name": field(v, "full_name", 160),
                    "description": field(v, "description", 400),
                    "url": field(v, "html_url", 2048),
                    "stars": field(v, "stargazers_count", 0)
                }),
                "directory" => json!({
                    "name": field(v, "name", 256),
                    "path": field(v, "path", 512),
                    "type": field(v, "type", 24),
                    "size": field(v, "size", 0),
                    "url": field(v, "html_url", 2048)
                }),
                "commits" => json!({
                    "sha": field(v, "sha", 64),
                    "message": field(&v["commit"], "message", 600),
                    "date": field(&v["commit"]["committer"], "date", 64),
                    "url": field(v, "html_url", 2048)
                }),
                _ => json!({
                    "number": field(v, "number", 0),
                    "title": field(v, "title", 300),
                    "state": field(v, "state", 32),
                    "url": field(v, "html_url", 2048)
                }),
            })
        })
        .collect();
    Ok(json!({"items": rows, "limited": items.len() >= MAX_RESULTS}))
}

async fn run(name: &str, input: Value) -> Result<Value, &'static str> {
    match name {
        "research.public_search" => {
            let mut url = Url::parse(SEARCH).map_err(|_| "network_invalid_url")?;
            url.query_pairs_mut().append_pair("q", checked_query(&input)?);
            let page = fetch(url, Some("html.duckduckgo.com"), "text/html").await?;
            let results = search_results(&page.text, &page.url)?;
            if results.is_empty() {
                return Err("search_no_results_or_blocked");
            }
            Ok(json!({"engine": "DuckDuckGo HTML", "results": results}))
        }
        "research.public_open" => {
            let raw = input
                .get("url")
                .and_then(Value::as_str)
                .ok_or("network_invalid_url")?;
            let url = Url::parse(raw).map_err(|_| "network_invalid_url")?;
            page_text(
                fetch(
                    url,
                    None,
                    "text/html, text/plain, application/json, application/xml",
                )
                .await?,
            )
        }
        "research.public_github_search" => {
            let mut url = Url::parse(GITHUB).map_err(|_| "network_invalid_url")?;
            url.set_path("/search/repositories");
            url.query_pairs_mut()
                .append_pair("q", checked_query(&input)?)
                .append_pair("per_page", "8");
            let page = fetch(url, Some("api.github.com"), "application/vnd.github+json").await?;
            let data = serde_json::from_str(&page.text).map_err(|_| "github_invalid_response")?;
            let mut result = github_project(&data, "search")?;
            result["source"] = json!(page.url.as_str());
            Ok(result)
        }
        "research.public_github_read" => {
            let (url, operation) = github_url(&input)?;
            let accept = if operation == "file" {
                "application/vnd.github.raw+json"
            } else {
                "application/vnd.github+json"
            };
            let page = fetch(url, Some("api.github.com"), accept).await?;
            if operation == "file" {
                return Ok(json!({
                    "source": page.url.as_str(),
                    "text": short(&page.text, MAX_TEXT),
                    "truncated": page.text.chars().count() > MAX_TEXT
                }));
            }
            let data = serde_json::from_str(&page.text).map_err(|_| "github_invalid_response")?;
            let mut result = github_project(&data, operation)?;
            result["source"] = json!(page.url.as_str());
            Ok(result)
        }
        _ => Err("tool_not_allowed"),
    }
}

pub(crate) fn invoke(name: &str, input: Value) -> Result<Value, ServiceContractError> {
    if !input.is_object() || input.to_string().len() > 4096 {
        return Err(ServiceContractError::invalid_input("tool_invalid_json"));
    }
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| ServiceContractError::unavailable("research_unavailable"))?;
    runtime.block_on(async {
        tokio::time::timeout(Duration::from_secs(25), run(name, input))
            .await
            .map_err(|_| ServiceContractError::unavailable("network_timeout"))?
            .map_err(ServiceContractError::invalid_input)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn public_network_gate_denies_private_and_unusual_urls() {
        for value in [
            "http://example.com",
            "https://127.0.0.1",
            "https://[::1]",
            "https://user@example.com",
            "https://example.com:8443",
            "https://printer.local",
        ] {
            assert!(validate_url(&Url::parse(value).unwrap()).is_err());
        }
        assert!(!public_ipv4("10.0.0.1".parse().unwrap()));
        assert!(!public_ipv4("100.64.0.1".parse().unwrap()));
        assert!(public_ipv4("8.8.8.8".parse().unwrap()));
        assert!(validate_url(&Url::parse("https://example.com").unwrap()).is_ok());
    }

    #[test]
    fn github_routes_cannot_escape_fixed_api() {
        let input = json!({
            "repository": "rkfsociety/EvoHime",
            "operation": "file",
            "path": "android/README.md",
            "ref": "feature/a"
        });
        let (url, op) = github_url(&input).unwrap();
        assert_eq!(url.host_str(), Some("api.github.com"));
        assert_eq!(
            url.path(),
            "/repos/rkfsociety/EvoHime/contents/android/README.md"
        );
        assert_eq!(op, "file");
        assert_eq!(
            url.query_pairs().find(|(k, _)| k == "ref").unwrap().1,
            "feature/a"
        );
        assert!(github_url(&json!({
            "repository": "x/y",
            "operation": "file",
            "path": "../secret"
        }))
        .is_err());
        assert!(github_url(&json!({"repository": "x/y", "operation": "push"})).is_err());
    }

    #[test]
    fn search_projects_only_real_https_results() {
        let base = Url::parse(SEARCH).unwrap();
        let html = concat!(
            r#"<div class="result"><a class="result__a" href="//duckduckgo.com/l/?uddg=https%3A%2F%2Fexample.com%2Fdoc">Example</a></div>"#,
            r#"<div class="result result--ad"><a class="result__a" href="https://ads.example.com/">Ad</a></div>"#,
            r#"<div class="result"><a class="result__a" href="http://127.0.0.1">Bad</a></div>"#
        );
        let rows = search_results(html, &base).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["url"], "https://example.com/doc");
    }

    #[test]
    fn real_service_rejects_unsafe_requests_before_io() {
        let err = invoke("research.public_open", json!({"url": "https://127.0.0.1"}))
            .expect_err("private target");
        assert_eq!(err.message, "network_target_denied");
        assert!(invoke("research.public_search", json!({"query": " "})).is_err());
        assert!(invoke(
            "research.public_github_read",
            json!({"repository": "x/y", "operation": "push"})
        )
        .is_err());
    }
}
