//! Core-owned bounded selection of tool manifests.
//!
//! The registry and permission engine remain authoritative. This module only
//! narrows an already authorized snapshot and never creates a capability.

use evohime_tool_runtime::ToolManifest;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

pub const CATALOG_REVISION: &str = "adaptive-tool-catalog/v1";
pub const DEFAULT_MAX_TOOLS: usize = 8;
pub const HARD_MAX_TOOLS: usize = 32;
pub const MAX_COMPACT_DESCRIPTION_CHARS: usize = 256;
pub const MAX_FULL_SCHEMA_BYTES: usize = 64 * 1024;
/// Maximum number of entries retained in process-local [`SelectionCache`].
pub const MAX_CACHE_ENTRIES: usize = 256;

/// Curated fallback tool set selected when a query is empty or matches zero
/// tools. Intersected with the already authorized [`ToolCatalogProjection`], so
/// fallback can never widen authority.
pub const CURATED_FALLBACK_CORE_SET: &[&str] = &[
    "list_dir",
    "glob",
    "read",
    "read_many",
    "grep",
    "git_status",
    "git_diff",
    "bash",
];

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SelectorKind {
    Deterministic,
    SemanticModel,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FallbackPolicy {
    DeterministicTopRanked,
    Empty,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CompactTool {
    pub tool_id: String,
    pub display_name: String,
    pub description: String,
    pub manifest_hash: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ToolCatalogProjection {
    pub revision: String,
    pub registry_hash: String,
    pub policy_hash: String,
    pub grant_hash: String,
    pub tools: Vec<CompactTool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SelectionResult {
    pub selector: SelectorKind,
    pub fallback: Option<FallbackPolicy>,
    pub selected_ids: Vec<String>,
    pub candidate_count: usize,
    pub cache_key: String,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum CatalogError {
    #[error("max_tools exceeds hard limit")]
    MaxToolsTooLarge,
    #[error("full tool schema exceeds limit: {0}")]
    SchemaTooLarge(String),
    #[error("unknown selected tool: {0}")]
    UnknownSelectedTool(String),
    #[error("duplicate selected tool: {0}")]
    DuplicateSelectedTool(String),
    #[error("invalid tool manifest hash: {0}")]
    InvalidManifestHash(String),
}

/// Process-local cache. The complete key is intentionally derived from every
/// authority and query input, so a policy/registry/grant change cannot reuse
/// an older loadout. It contains ids and hashes only, never schemas.
#[derive(Debug, Default)]
pub struct SelectionCache {
    entries: BTreeMap<String, SelectionResult>,
}

impl SelectionCache {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn get(&self, key: &str) -> Option<&SelectionResult> {
        self.entries.get(key)
    }

    pub fn insert(&mut self, result: SelectionResult) {
        if self.entries.len() >= MAX_CACHE_ENTRIES && !self.entries.contains_key(&result.cache_key)
        {
            self.entries.clear();
        }
        self.entries.insert(result.cache_key.clone(), result);
    }

    pub fn invalidate(&mut self) {
        self.entries.clear();
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

pub fn build_projection(
    manifests: &[ToolManifest],
    policy_hash: &str,
    grant_hash: &str,
) -> Result<ToolCatalogProjection, CatalogError> {
    let mut tools = Vec::new();
    for manifest in manifests {
        if !manifest.is_active()
            || evohime_tool_runtime::RETIRED_TOOL_IDS.contains(&manifest.tool_id.as_str())
        {
            continue;
        }
        let schema = serde_json::to_vec(&manifest.input_schema)
            .map_err(|_| CatalogError::SchemaTooLarge(manifest.tool_id.clone()))?;
        if schema.len() > MAX_FULL_SCHEMA_BYTES {
            return Err(CatalogError::SchemaTooLarge(manifest.tool_id.clone()));
        }
        let description = manifest
            .description
            .chars()
            .take(MAX_COMPACT_DESCRIPTION_CHARS)
            .collect::<String>();
        let manifest_hash = manifest.canonical_hash().map_err(|error| {
            tracing::error!(tool_id = %manifest.tool_id, %error, "tool manifest hash failed");
            CatalogError::InvalidManifestHash(manifest.tool_id.clone())
        })?;
        tools.push(CompactTool {
            tool_id: manifest.tool_id.clone(),
            display_name: manifest.display_name.clone(),
            description,
            manifest_hash,
        });
    }
    tools.sort_by(|a, b| a.tool_id.cmp(&b.tool_id));
    Ok(ToolCatalogProjection {
        revision: CATALOG_REVISION.into(),
        registry_hash: hash_json(&tools),
        policy_hash: bounded_hash(policy_hash),
        grant_hash: bounded_hash(grant_hash),
        tools,
    })
}

/// Resolves a model-supplied tool name to a canonical id from the active
/// allow-listed loadout.
///
/// A canonical id is returned unchanged. A dotted name is accepted only when
/// the same id with `_` separators is in the loadout, so a model that still
/// remembers the pre-rename spelling dispatches to that tool and cannot reach
/// anything outside the loadout. Everything else returns `None`.
pub(crate) fn resolve_tool_call_name(name: &str, allowed_tool_ids: &[String]) -> Option<String> {
    if allowed_tool_ids.iter().any(|tool_id| tool_id == name) {
        return Some(name.to_owned());
    }
    if !name.contains('.') {
        return None;
    }
    let legacy_rewritten = name.replace('.', "_");
    allowed_tool_ids
        .iter()
        .find(|tool_id| **tool_id == legacy_rewritten)
        .cloned()
}

pub(crate) fn desktop_tools(prompt: &str) -> &'static [&'static str] {
    let text = prompt.to_lowercase();
    let has = |markers: &[&str]| markers.iter().any(|marker| text.contains(marker));
    if has(&[
        "снимок окна",
        "скриншот окна",
        "снимок экрана",
        "скриншот экрана",
        "управляй окном",
        "управляй пк",
        "управляй компьютером",
        "кликни в",
        "наведи",
        "навести курсор",
        "перемести курсор",
        "передвинь курсор",
        "hover ",
        "move the cursor",
        "move the pointer",
        "нажми в",
        "нарисуй в",
        "напечатай в",
        "введи в",
        "window screenshot",
        "рабочего стола",
        "рабочем столе",
        "рабочий стол",
        "управление пк",
        "управления пк",
        "управления моим компьютером",
        "открытые окна",
        "открыты окна",
        "окна открыты",
        "окна сейчас открыты",
        "активное окно",
        "какое окно",
        "управление окнами",
        "мышью",
        "клавиатурой",
        "через интерфейс windows",
        "desktop control",
        "active window",
        "open windows",
        "using the mouse",
        "computer use",
    ]) || (has(&[
        "открой",
        "запусти",
        "переключи",
        "перемести",
        "open ",
        "launch ",
        "switch to ",
    ]) && has(&[
        "приложен",
        "блокнот",
        "калькулятор",
        "окно",
        "paint",
        "notepad",
        "calculator",
        "application",
        "window ",
    ])) {
        &[
            "app_list",
            "app_open",
            "app_inspect",
            "local_observation",
            "app_control",
            "app_snapshot",
        ]
    } else {
        &[]
    }
}

pub fn select_deterministic(
    projection: &ToolCatalogProjection,
    query: &str,
    max_tools: usize,
) -> Result<SelectionResult, CatalogError> {
    if max_tools > HARD_MAX_TOOLS {
        return Err(CatalogError::MaxToolsTooLarge);
    }
    let limit = if max_tools == 0 {
        DEFAULT_MAX_TOOLS
    } else {
        max_tools
    };
    let desktop = desktop_tools(query);
    let query_tokens = expand_query_tokens(query);
    let mut ranked = projection
        .tools
        .iter()
        .map(|tool| {
            let haystack = tokens(&format!(
                "{} {} {}",
                tool.tool_id, tool.display_name, tool.description
            ));
            let score = query_tokens
                .iter()
                .filter(|token| haystack.contains(*token))
                .count();
            // Rank only projected tools. An explicit desktop request can also
            // mention many unrelated tools in prohibitions.
            let priority = usize::from(desktop.contains(&tool.tool_id.as_str()));
            (
                score + priority * (query_tokens.len() + 1),
                tool.tool_id.clone(),
            )
        })
        .collect::<Vec<_>>();
    ranked.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    let fallback = if query_tokens.is_empty() || ranked.iter().all(|item| item.0 == 0) {
        Some(FallbackPolicy::DeterministicTopRanked)
    } else {
        None
    };
    let selected_ids = if fallback.is_some() {
        let curated = CURATED_FALLBACK_CORE_SET
            .iter()
            .filter(|id| projection.tools.iter().any(|tool| tool.tool_id == **id))
            .take(limit)
            .map(|id| (*id).to_owned())
            .collect::<Vec<_>>();
        if curated.is_empty() {
            ranked
                .into_iter()
                .take(limit)
                .map(|(_, id)| id)
                .collect::<Vec<_>>()
        } else {
            curated
        }
    } else {
        ranked
            .into_iter()
            .filter(|(score, _)| *score > 0)
            .take(limit)
            .map(|(_, id)| id)
            .collect::<Vec<_>>()
    };
    Ok(SelectionResult {
        selector: SelectorKind::Deterministic,
        fallback,
        selected_ids,
        candidate_count: projection.tools.len(),
        cache_key: cache_key(projection, query, SelectorKind::Deterministic, limit),
    })
}

/// Runs [`select_deterministic`] through a process-local [`SelectionCache`].
///
/// The cache key hashes registry, policy, grant, query, selector kind, and
/// limit, so any authority or registration change misses automatically.
pub fn select_deterministic_cached(
    cache: &mut SelectionCache,
    projection: &ToolCatalogProjection,
    query: &str,
    max_tools: usize,
) -> Result<(SelectionResult, bool), CatalogError> {
    if max_tools > HARD_MAX_TOOLS {
        return Err(CatalogError::MaxToolsTooLarge);
    }
    let limit = if max_tools == 0 {
        DEFAULT_MAX_TOOLS
    } else {
        max_tools
    };
    let key = cache_key(projection, query, SelectorKind::Deterministic, limit);
    if let Some(cached) = cache.get(&key) {
        return Ok((cached.clone(), true));
    }
    let result = select_deterministic(projection, query, max_tools)?;
    cache.insert(result.clone());
    Ok((result, false))
}

pub fn validate_model_ids(
    projection: &ToolCatalogProjection,
    ids: &[String],
    query: &str,
    max_tools: usize,
) -> Result<SelectionResult, CatalogError> {
    if max_tools > HARD_MAX_TOOLS {
        return Err(CatalogError::MaxToolsTooLarge);
    }
    let allowed = projection
        .tools
        .iter()
        .map(|tool| tool.tool_id.as_str())
        .collect::<BTreeSet<_>>();
    let mut seen = BTreeSet::new();
    for id in ids {
        if !allowed.contains(id.as_str()) {
            return Err(CatalogError::UnknownSelectedTool(id.clone()));
        }
        if !seen.insert(id) {
            return Err(CatalogError::DuplicateSelectedTool(id.clone()));
        }
    }
    let limit = if max_tools == 0 {
        DEFAULT_MAX_TOOLS
    } else {
        max_tools
    };
    let selected_ids = ids.iter().take(limit).cloned().collect::<Vec<_>>();
    Ok(SelectionResult {
        selector: SelectorKind::SemanticModel,
        fallback: None,
        selected_ids,
        candidate_count: projection.tools.len(),
        cache_key: cache_key(projection, query, SelectorKind::SemanticModel, limit),
    })
}

/// Optional model/semantic selector adapter. The adapter sees compact metadata
/// only; its output is validated against the same authorized projection. Any
/// unavailable, malformed or out-of-set answer falls back deterministically.
pub fn select_semantic_model<F>(
    projection: &ToolCatalogProjection,
    query: &str,
    max_tools: usize,
    selector: F,
) -> Result<SelectionResult, CatalogError>
where
    F: FnOnce(&[CompactTool], &str) -> Result<Vec<String>, String>,
{
    let ids = match selector(&projection.tools, query) {
        Ok(ids) => ids,
        Err(_) => return select_deterministic(projection, query, max_tools),
    };
    match validate_model_ids(projection, &ids, query, max_tools) {
        Ok(result) => Ok(result),
        Err(_) => select_deterministic(projection, query, max_tools),
    }
}

/// Bounded, turn-local loadout for already authorized portable ToolSpecs.
/// Uses the same lexical selector as desktop Core; the host retains authority.
pub(crate) struct PortableLoadout {
    compact: bool,
    primary: BTreeSet<String>,
    discovered: BTreeSet<String>,
    next_discovered: Option<BTreeSet<String>>,
}

impl PortableLoadout {
    pub(crate) fn new(
        specs: &[evohime_model_gateway::tools::ToolSpec],
        objective: &str,
        preferred: &[&str],
    ) -> Self {
        // Small catalogues do not need an additional model step. A host that
        // already owns tool_search keeps its existing protocol instead.
        let compact = specs.len() > DEFAULT_MAX_TOOLS
            && !specs.iter().any(|spec| spec.function.name == "tool_search");
        let mut primary = BTreeSet::new();
        if compact {
            for id in preferred
                .iter()
                .copied()
                .filter(|id| specs.iter().any(|spec| spec.function.name == *id))
                .take(DEFAULT_MAX_TOOLS)
            {
                primary.insert(id.to_owned());
            }
            if let Ok(selection) =
                select_deterministic(&portable_projection(specs), objective, DEFAULT_MAX_TOOLS)
            {
                for id in selection.selected_ids {
                    if primary.len() == DEFAULT_MAX_TOOLS {
                        break;
                    }
                    primary.insert(id);
                }
            }
            for spec in specs {
                if primary.len() == DEFAULT_MAX_TOOLS {
                    break;
                }
                primary.insert(spec.function.name.clone());
            }
        }
        Self {
            compact,
            primary,
            discovered: BTreeSet::new(),
            next_discovered: None,
        }
    }

    /// The caller supplies the currently authorized and strategy-filtered
    /// snapshot, not an earlier cached catalogue.
    pub(crate) fn advertise(
        &self,
        allowed: &[evohime_model_gateway::tools::ToolSpec],
    ) -> (Vec<evohime_model_gateway::tools::ToolSpec>, Option<String>) {
        use evohime_model_gateway::tools::ToolSpec;
        if !self.compact || allowed.len() <= DEFAULT_MAX_TOOLS {
            return (allowed.to_vec(), None);
        }
        let mut active: Vec<_> = allowed
            .iter()
            .filter(|spec| {
                self.primary.contains(&spec.function.name)
                    || self.discovered.contains(&spec.function.name)
            })
            .cloned()
            .collect();
        let hidden: Vec<_> = allowed
            .iter()
            .filter(|spec| {
                !active
                    .iter()
                    .any(|shown| shown.function.name == spec.function.name)
            })
            .map(|spec| spec.function.name.as_str())
            .collect();
        if hidden.is_empty() {
            return (active, None);
        }
        let hint = format!(
            "Portable tool catalogue: full schemas currently advertised are the callable tools of this request. Other authorized tool IDs (not callable until advertised): {}. For a needed hidden tool, call tool_search once with its exact ID as query, then use its schema only in a subsequent request when advertised. Catalogue listing and discovery are not execution or evidence; distinguish advertised tools, discoverable tools and actually tested tools. Tools may be temporarily withheld by current recovery or permissions; do not bypass them.",
            hidden.join(", ")
        );
        active.push(ToolSpec::function(
            "tool_search",
            "Find currently authorized hidden tools by exact ID or lexical query. Returned tool schemas become available in a subsequent request; does not execute them.",
            evohime_tool_runtime::builtin_input_schema("tool_search"),
        ));
        (active, Some(hint))
    }

    pub(crate) fn owns_search(&self) -> bool {
        self.compact
    }

    /// Discovery only changes the next round's loadout. Never execute a
    /// newly discovered tool in the same model response that found it.
    pub(crate) fn discover(
        &mut self,
        allowed: &[evohime_model_gateway::tools::ToolSpec],
        advertised: &[evohime_model_gateway::tools::ToolSpec],
        arguments: &str,
    ) -> Result<String, &'static str> {
        if arguments.len() > 4096 {
            return Err("tool_input_too_large");
        }
        let input = serde_json::from_str(arguments).map_err(|_| "tool_invalid_json")?;
        let query =
            evohime_tool_runtime::parse_tool_search(input).map_err(|_| "tool_invalid_json")?;
        let is_advertised = |id: &str| advertised.iter().any(|spec| spec.function.name == id);
        let exact = allowed.iter().find(|spec| spec.function.name == query);
        if exact.is_some() && is_advertised(&query) {
            return Ok(serde_json::json!({"ok":true,"output":{"results":[],"message":"This tool is already advertised in the current request."}}).to_string());
        }
        let candidates: Vec<_> = allowed
            .iter()
            .filter(|spec| {
                spec.function.name != "tool_search" && !is_advertised(&spec.function.name)
            })
            .cloned()
            .collect();
        let projection = portable_projection(&candidates);
        // Unknown/denied exact identifiers fail closed rather than returning
        // a vaguely related tool. Ordinary text queries use shared ranking.
        let exact_like = query.contains('_')
            && query
                .bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_');
        let ids = if query == "tool_search" {
            Vec::new()
        } else if exact.is_some() {
            vec![query.clone()]
        } else if exact_like {
            Vec::new()
        } else {
            select_deterministic(&projection, &query, DEFAULT_MAX_TOOLS)
                .map_err(|_| "tool_search_failed")?
                .selected_ids
        };
        let mut results = Vec::new();
        for id in ids {
            let Some(tool) = projection.tools.iter().find(|tool| tool.tool_id == id) else {
                continue;
            };
            let next = self.next_discovered.get_or_insert_with(BTreeSet::new);
            if next.len() == DEFAULT_MAX_TOOLS && !next.contains(&id) {
                continue;
            }
            next.insert(id);
            results.push(serde_json::json!({
                "id": tool.tool_id,
                "description": tool.description
            }));
        }
        Ok(serde_json::json!({
            "ok": true,
            "output": {
                "results": results,
                "message": if results.is_empty() {
                    "No currently available hidden match or the next-catalogue limit was reached. Do not retry unchanged."
                } else {
                    "Matched schemas are reserved for the next request, subject to current permissions and recovery. No listed tool has been executed."
                }
            }
        }).to_string())
    }

    pub(crate) fn finish_batch(&mut self) {
        if let Some(mut next) = self.next_discovered.take() {
            // New discoveries have priority, but keep previous schemas while
            // room remains. Evict old entries deterministically only at cap.
            for id in &self.discovered {
                if next.len() == DEFAULT_MAX_TOOLS {
                    break;
                }
                next.insert(id.clone());
            }
            self.discovered = next;
        }
    }
}

fn portable_projection(specs: &[evohime_model_gateway::tools::ToolSpec]) -> ToolCatalogProjection {
    let mut tools: Vec<_> = specs
        .iter()
        .map(|spec| CompactTool {
            tool_id: spec.function.name.clone(),
            display_name: spec.function.name.clone(),
            description: spec
                .function
                .description
                .chars()
                .take(MAX_COMPACT_DESCRIPTION_CHARS)
                .collect(),
            manifest_hash: spec
                .function
                .manifest_hash
                .clone()
                .unwrap_or_else(|| hash_json(&spec.function.parameters)),
        })
        .collect();
    tools.sort_by(|a, b| a.tool_id.cmp(&b.tool_id));
    ToolCatalogProjection {
        revision: CATALOG_REVISION.into(),
        registry_hash: hash_json(&tools),
        // No cache is shared: this view contains only the host-authorized
        // turn-local snapshot and never represents a process-wide grant.
        policy_hash: "portable-turn".into(),
        grant_hash: "portable-turn".into(),
        tools,
    }
}

fn cache_key(
    projection: &ToolCatalogProjection,
    query: &str,
    selector: SelectorKind,
    limit: usize,
) -> String {
    let mut hasher = Sha256::new();
    hasher.update(CATALOG_REVISION.as_bytes());
    hasher.update(projection.registry_hash.as_bytes());
    hasher.update(projection.policy_hash.as_bytes());
    hasher.update(projection.grant_hash.as_bytes());
    hasher.update(query.trim().as_bytes());
    hasher.update(format!("{selector:?}:{limit}").as_bytes());
    format!("sha256:{}", hex::encode(hasher.finalize()))
}

fn hash_json<T: Serialize>(value: &T) -> String {
    let bytes = serde_json::to_vec(value).unwrap_or_default();
    format!("sha256:{}", hex::encode(Sha256::digest(bytes)))
}

fn bounded_hash(value: &str) -> String {
    hash_json(&value.chars().take(256).collect::<String>())
}

fn tokens(value: &str) -> BTreeSet<String> {
    let mut result = BTreeSet::new();
    for token in value
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric() && c != '_')
        .filter(|token| !token.is_empty())
    {
        let normalized = normalize_yo(token);
        if normalized != token {
            result.insert(normalized.clone());
        }
        result.insert(token.to_owned());
        if token.contains('_') {
            for part in token.split('_').filter(|part| !part.is_empty()) {
                result.insert(part.to_owned());
            }
        }
    }
    result
}

fn normalize_yo(token: &str) -> String {
    if token.contains('ё') {
        token.replace('ё', "е")
    } else {
        token.to_owned()
    }
}

fn expand_query_tokens(query: &str) -> BTreeSet<String> {
    let base = tokens(query);
    let mut expanded = base.clone();
    for token in &base {
        let normalized = normalize_yo(token);
        for (prefix, targets) in CROSS_LINGUAL_PREFIXES {
            if normalized.starts_with(prefix) {
                for target in *targets {
                    expanded.insert((*target).to_owned());
                }
            }
        }
    }
    expanded
}

/// Prefix rules mapping Russian (and common stem) query tokens, plus English
/// discovery verbs, onto canonical English/tool_id tokens used in tool
/// manifests.
const CROSS_LINGUAL_PREFIXES: &[(&str, &[&str])] = &[
    // Filesystem
    ("файл", &["file", "files", "filesystem"]),
    ("прочит", &["read", "read_many"]),
    ("чита", &["read", "read_many"]),
    ("чтен", &["read", "read_many"]),
    ("содержим", &["read", "read_many"]),
    ("запи", &["write"]),
    ("пиш", &["write"]),
    ("созда", &["create", "write", "mkdir"]),
    ("сохран", &["write", "save"]),
    ("исправ", &["patch", "edit"]),
    ("редакт", &["patch", "edit"]),
    ("патч", &["patch", "edit"]),
    ("замен", &["patch", "replace", "edit"]),
    ("спис", &["list"]),
    ("покаж", &["show", "list"]),
    ("директор", &["directory", "directories", "list", "mkdir"]),
    ("папк", &["directory", "directories", "list", "mkdir"]),
    ("каталог", &["directory", "directories", "list", "catalog"]),
    ("дерев", &["list"]),
    ("структур", &["list"]),
    ("найд", &["search", "find", "grep"]),
    ("поиск", &["search", "find", "grep"]),
    ("поищ", &["search", "find", "grep"]),
    ("ищ", &["search", "find", "grep"]),
    // English discovery verbs must resolve to the same group: a prompt such
    // as "find needle" otherwise matches only `glob` by its description and
    // drops `grep` from the loadout.
    ("find", &["search", "grep"]),
    ("search", &["find", "grep"]),
    ("grep", &["find", "search"]),
    ("удал", &["delete", "remove", "file_delete"]),
    ("сотр", &["delete", "remove", "file_delete"]),
    ("перемест", &["move", "rename", "file_move"]),
    ("перенес", &["move", "rename", "file_move"]),
    ("переимен", &["move", "rename", "file_move"]),
    ("копир", &["copy", "file_copy"]),
    ("скопир", &["copy", "file_copy"]),
    ("размер", &["stat", "metadata", "file_stat"]),
    ("метадан", &["stat", "metadata", "file_stat"]),
    (
        "sqlite",
        &[
            "sqlite",
            "database",
            "inspect",
            "sqlite_inspect",
            "sqlite_schema",
            "sqlite_query",
        ],
    ),
    (
        "database",
        &[
            "sqlite",
            "database",
            "inspect",
            "sqlite_inspect",
            "sqlite_schema",
            "sqlite_query",
        ],
    ),
    (
        "баз",
        &[
            "sqlite",
            "database",
            "inspect",
            "sqlite_inspect",
            "sqlite_schema",
            "sqlite_query",
        ],
    ),
    (
        "таблиц",
        &["table", "schema", "sqlite_inspect", "sqlite_schema"],
    ),
    ("sql", &["query", "sqlite_query"]),
    // Git
    ("гит", &["git", "repository"]),
    ("репозитор", &["git", "repository"]),
    ("статус", &["status", "git_status"]),
    ("состоян", &["status", "git_status"]),
    ("дифф", &["diff", "git_diff"]),
    ("разниц", &["diff", "git_diff"]),
    ("отлич", &["diff", "git_diff"]),
    (
        "изменен",
        &["diff", "changed", "git_diff", "git_list_changed_files"],
    ),
    (
        "измен",
        &[
            "patch",
            "diff",
            "changed",
            "git_diff",
            "git_list_changed_files",
            "edit",
        ],
    ),
    (
        "коммит",
        &["commit", "commits", "git_commit", "git_log", "git_show"],
    ),
    ("закоммит", &["commit", "git_commit"]),
    ("истор", &["history", "log", "git_log"]),
    (
        "журнал",
        &["history", "log", "logs", "git_log", "logs_tail"],
    ),
    ("лог", &["log", "logs", "logs_tail", "logs_grep", "git_log"]),
    ("автор", &["blame", "ownership", "git_blame"]),
    ("блейм", &["blame", "git_blame"]),
    ("ветк", &["branch", "branches"]),
    ("веток", &["branch", "branches"]),
    ("переключ", &["switch", "checkout"]),
    ("слиян", &["merge", "git_merge"]),
    ("смерж", &["merge", "git_merge"]),
    ("мерж", &["merge", "git_merge"]),
    ("сброс", &["reset", "git_reset"]),
    ("откат", &["reset", "revert", "git_reset", "git_revert"]),
    ("ребейз", &["rebase", "git_rebase"]),
    ("перебаз", &["rebase", "git_rebase"]),
    ("тег", &["tag", "tags"]),
    ("стэш", &["stash", "stashes"]),
    ("стеш", &["stash", "stashes"]),
    ("спря", &["stash", "save", "push"]),
    ("пул", &["pull", "git_pull"]),
    ("подтян", &["pull", "git_pull"]),
    ("пуш", &["push", "git_push"]),
    ("запуш", &["push", "git_push"]),
    ("ремоут", &["remote", "remotes"]),
    (
        "ворктри",
        &[
            "worktree",
            "git_worktree_create",
            "git_worktree_remove",
            "git_worktree_preflight",
        ],
    ),
    // Shell / Script / Process / Cargo
    ("команд", &["shell", "execute", "command", "bash"]),
    ("терминал", &["shell", "execute", "bash"]),
    ("консол", &["shell", "execute", "bash"]),
    ("выполн", &["execute", "run", "bash"]),
    ("запуст", &["run", "execute", "start", "bash", "cargo_test"]),
    ("скрипт", &["script", "scripts", "run_script"]),
    ("пайтон", &["script", "python", "run_script"]),
    ("питон", &["script", "python", "run_script"]),
    ("процесс", &["process", "run", "bash"]),
    (
        "программ",
        &[
            "process",
            "app",
            "application",
            "bash",
            "app_open",
            "app_list",
        ],
    ),
    (
        "приложен",
        &["app", "applications", "open", "app_open", "app_list"],
    ),
    ("окн", &["app_inspect", "window"]),
    ("window", &["app_inspect"]),
    ("собери", &["build", "cargo", "cargo_build"]),
    ("сборк", &["build", "cargo", "cargo_build"]),
    (
        "скомпил",
        &["build", "check", "cargo", "cargo_build", "cargo_check"],
    ),
    ("тест", &["test", "tests", "cargo", "cargo_test"]),
    ("протест", &["test", "cargo", "cargo_test"]),
    (
        "провер",
        &[
            "check",
            "test",
            "cargo",
            "cargo_check",
            "cargo_test",
            "goal_verify",
        ],
    ),
    ("формат", &["fmt", "format", "cargo", "cargo_fmt"]),
    ("линт", &["clippy", "lint", "cargo", "cargo_clippy"]),
    // Browser / HTTP
    ("браузер", &["browser", "web", "page", "browser_open_page"]),
    (
        "сайт",
        &["browser", "web", "page", "url", "browser_open_page"],
    ),
    (
        "страниц",
        &[
            "browser",
            "web",
            "page",
            "browser_open_page",
            "browser_extract",
        ],
    ),
    ("откр", &["open", "read", "app_open", "browser_open_page"]),
    (
        "ссылк",
        &["url", "browser", "http", "browser_open_page", "web_fetch"],
    ),
    ("запрос", &["http", "request", "fetch", "web_fetch"]),
    (
        "скач",
        &["http", "request", "fetch", "pull", "web_fetch", "git_pull"],
    ),
    // Archive
    (
        "архив",
        &[
            "archive",
            "zip",
            "tar",
            "archive_create",
            "archive_extract",
            "archive_list",
            "archive_read",
        ],
    ),
    ("упак", &["archive", "create", "zip", "archive_create"]),
    ("сжа", &["archive", "create", "archive_create"]),
    ("сожм", &["archive", "create", "archive_create"]),
    ("распак", &["archive", "extract", "archive_extract"]),
    ("прочитай архив", &["archive", "entry", "archive_read"]),
    ("содержимое архива", &["archive", "entry", "archive_read"]),
    (
        "извлек",
        &["archive", "extract", "browser_extract", "archive_extract"],
    ),
    // Memory / Goal / Agent / Workflow / Analysis / MCP
    ("памят", &["memory", "search", "memory_search"]),
    ("запомн", &["memory", "memory_search"]),
    ("вспомн", &["memory", "search", "memory_search"]),
    ("цел", &["goal", "goals", "goal_create", "goal_verify"]),
    (
        "агент",
        &[
            "agent",
            "subagent",
            "hive",
            "run_agent",
            "hive_delegate_agent",
        ],
    ),
    ("субагент", &["agent", "subagent", "run_agent"]),
    ("делег", &["delegate", "hive", "hive_delegate_agent"]),
    (
        "улей",
        &["hive", "hive_delegate_agent", "hive_register_role"],
    ),
    ("рол", &["role", "hive", "hive_register_role"]),
    (
        "сценар",
        &[
            "workflow",
            "workflow_get_catalog",
            "workflow_start",
            "workflow_get_status",
            "workflow_cancel",
        ],
    ),
    (
        "воркфлоу",
        &[
            "workflow",
            "workflow_get_catalog",
            "workflow_start",
            "workflow_get_status",
            "workflow_cancel",
        ],
    ),
    (
        "составн",
        &["workflow", "workflow_get_catalog", "workflow_start"],
    ),
    ("шаблон", &["workflow", "template", "workflow_get_catalog"]),
    ("анализ", &["analysis", "computation", "run_analysis"]),
    ("вычисл", &["analysis", "computation", "run_analysis"]),
];

#[cfg(test)]
mod tests {
    use super::*;
    use evohime_permissions::Permission;
    use evohime_tool_runtime::{
        ApprovalMode, ExecutionRoute, HeadlessSupport, HostPlatform, NetworkAccess,
        PlatformBackend, SideEffectClass, ToolLifecycleState, ToolOrigin, MANIFEST_KIND,
    };

    #[test]
    fn explicit_hover_discovers_existing_desktop_tools() {
        for prompt in [
            "Наведи курсор в Paint на кнопку",
            "Hover over the Paint icon",
        ] {
            let loadout = desktop_tools(prompt);
            assert!(loadout.contains(&"app_control"));
            assert!(loadout.contains(&"local_observation"));
            assert!(loadout.contains(&"app_snapshot"));
        }
    }

    fn manifest(id: &str, description: &str) -> ToolManifest {
        ToolManifest {
            kind: MANIFEST_KIND.into(),
            tool_id: id.into(),
            version: "1".into(),
            display_name: id.into(),
            description: description.into(),
            input_schema: serde_json::json!({"type":"object","additionalProperties":false}),
            output_schema: serde_json::json!({"type":"object"}),
            capability_class: "read".into(),
            side_effect: SideEffectClass::ReadOnly,
            provider_identity: "builtin".into(),
            required_permissions: vec![Permission::FilesystemRead],
            approval: ApprovalMode::OnPermission,
            workspace_scope: "workspace".into(),
            lifecycle: ToolLifecycleState::Active,
            execution_route: ExecutionRoute::Registry,
            platforms: vec![evohime_tool_runtime::PlatformDeclaration {
                platform: HostPlatform::Windows,
                support: evohime_tool_runtime::PlatformSupport::Supported,
            }],
            platform_backend: PlatformBackend::Filesystem,
            external_dependencies: vec![],
            headless_support: HeadlessSupport::Full,
            network_access: NetworkAccess::None,
            network_domains: vec![],
            secret_references: vec![],
            timeout_ms: 1000,
            output_size_limit: 1024,
            retry_class: "none".into(),
            supports_cancellation: true,
            origin: ToolOrigin::Builtin,
            source_reference: "test".into(),
            package_hash: None,
            license: None,
            compatible_core: ">=0.1".into(),
            protocol_version: "1".into(),
        }
    }

    #[test]
    fn desktop_search_prioritizes_only_authorized_tools() {
        let projection = build_projection(
            &[
                manifest("git_status", "git script shell"),
                manifest("local_observation", "observe"),
                manifest("app_open", "launch"),
            ],
            "p",
            "g",
        )
        .unwrap();
        let selected =
            select_deterministic(&projection, "Открой Блокнот без git script shell", 2).unwrap();
        assert_eq!(selected.selected_ids, ["app_open", "local_observation"]);
    }

    #[test]
    fn deterministic_selection_is_bounded_and_stable() {
        let projection = build_projection(
            &[
                manifest("read", "read files"),
                manifest("git_status", "show status"),
            ],
            "p",
            "g",
        )
        .unwrap();
        let result = select_deterministic(&projection, "read file", 1).unwrap();
        assert_eq!(result.selected_ids, ["read"]);
        assert!(result.cache_key.starts_with("sha256:"));
    }

    #[test]
    fn resolve_tool_call_name_accepts_the_legacy_dotted_spelling_from_the_loadout() {
        let allowed = vec!["glob".to_string(), "git_status".to_string()];

        assert_eq!(
            resolve_tool_call_name("glob", &allowed).as_deref(),
            Some("glob")
        );
        // Pre-rename spelling from a cached prompt or an older model answer.
        assert_eq!(
            resolve_tool_call_name("git.status", &allowed).as_deref(),
            Some("git_status")
        );
        // A tool outside the loadout stays unknown; the alias never grants it.
        assert_eq!(resolve_tool_call_name("filesystem.read", &allowed), None);
        assert_eq!(resolve_tool_call_name("bash", &allowed), None);
    }

    #[test]
    fn resolve_tool_call_name_requires_a_dotted_legacy_form() {
        let allowed = vec!["glob".to_string()];
        assert_eq!(
            resolve_tool_call_name("glob", &allowed).as_deref(),
            Some("glob")
        );
        // Underscore names are matched exactly; no fuzzy rewriting happens.
        assert_eq!(resolve_tool_call_name("filesystem", &allowed), None);
        assert_eq!(
            resolve_tool_call_name("filesystem.list.extra", &allowed),
            None
        );
    }

    #[test]
    fn model_ids_cannot_escalate_or_duplicate() {
        let projection = build_projection(&[manifest("safe.read", "read")], "p", "g").unwrap();
        assert!(matches!(
            validate_model_ids(&projection, &["bash".into()], "x", 8),
            Err(CatalogError::UnknownSelectedTool(_))
        ));
        assert!(matches!(
            validate_model_ids(
                &projection,
                &["safe.read".into(), "safe.read".into()],
                "x",
                8
            ),
            Err(CatalogError::DuplicateSelectedTool(_))
        ));
    }

    #[test]
    fn semantic_selector_sees_metadata_and_falls_back_on_invalid_output() {
        let projection = build_projection(&[manifest("safe.read", "read")], "p", "g").unwrap();
        let result = select_semantic_model(&projection, "unrelated", 8, |metadata, query| {
            assert_eq!(metadata.len(), 1);
            assert_eq!(query, "unrelated");
            Ok(vec!["not-authorized".into()])
        })
        .unwrap();
        assert_eq!(result.selector, SelectorKind::Deterministic);
        assert_eq!(
            result.fallback,
            Some(FallbackPolicy::DeterministicTopRanked)
        );
    }

    #[test]
    fn empty_query_uses_explicit_fallback_without_persistence() {
        let projection =
            build_projection(&[manifest("a", "a"), manifest("b", "b")], "p", "g").unwrap();
        let result = select_deterministic(&projection, "", 0).unwrap();
        assert_eq!(
            result.fallback,
            Some(FallbackPolicy::DeterministicTopRanked)
        );
        assert_eq!(result.selected_ids.len(), 2);
    }

    #[test]
    fn cache_is_process_local_and_explicitly_invalidated() {
        let projection = build_projection(&[manifest("a", "a")], "p", "g").unwrap();
        let result = select_deterministic(&projection, "a", 8).unwrap();
        let mut cache = SelectionCache::new();
        cache.insert(result.clone());
        assert_eq!(cache.get(&result.cache_key), Some(&result));
        assert_eq!(cache.len(), 1);
        cache.invalidate();
        assert_eq!(cache.len(), 0);
    }

    fn realistic_catalog() -> ToolCatalogProjection {
        build_projection(
            &[
                manifest("run_analysis", "Run one bounded computation"),
                manifest("app_list", "List the applications that app_open can open"),
                manifest("app_open", "Open a desktop application"),
                manifest("archive_create", "Create a tar.gz or zip archive"),
                manifest("archive_extract", "Extract a tar.gz or zip archive"),
                manifest("archive_list", "List contents of an archive"),
                manifest("archive_read", "Read a bounded entry range from an archive"),
                manifest("sqlite_inspect", "List tables in a SQLite database"),
                manifest("sqlite_schema", "Show one SQLite table definition"),
                manifest("sqlite_query", "Run a bounded read-only SQLite query"),
                manifest("browser_extract", "Extract text from a web page"),
                manifest(
                    "browser_open_page",
                    "Open a page URL and summarize its main text",
                ),
                manifest("cargo_test", "Run cargo test in the workspace"),
                manifest("list_dir", "List entries of a workspace directory"),
                manifest("glob", "Find workspace files by glob pattern"),
                manifest("read", "Read UTF-8 files from the workspace"),
                manifest(
                    "read_many",
                    "Read multiple workspace files or line ranges in one call",
                ),
                manifest("grep", "Search workspace files by regex or substring"),
                manifest("git_branch_list", "List local and remote git branches"),
                manifest("git_branch_create", "Create a git branch"),
                manifest("git_branch_switch", "Switch to a git branch"),
                manifest("git_branch_delete", "Delete a local git branch"),
                manifest("git_commit", "Create a git commit"),
                manifest("git_diff", "Show repository diff"),
                manifest("git_log", "Show bounded repository history"),
                manifest("git_show", "Show a bounded commit or object diff"),
                manifest("git_status", "Show repository status"),
                manifest("logs_tail", "Read last N lines from a log file"),
                manifest("memory_search", "Search persistent memory entries"),
            ],
            "p",
            "g",
        )
        .unwrap()
    }

    #[test]
    fn russian_commit_history_query_selects_git_log_without_alphabetical_fallback() {
        let projection = realistic_catalog();
        let result = select_deterministic(&projection, "покажи историю коммитов", 8).unwrap();

        assert_eq!(result.fallback, None);
        assert_eq!(
            result.selected_ids.first().map(String::as_str),
            Some("git_log")
        );
        assert!(result.selected_ids.contains(&"git_show".to_string()));
        assert!(!result.selected_ids.contains(&"run_analysis".to_string()));
    }

    #[test]
    fn russian_queries_match_expected_tools_across_domains() {
        let projection = realistic_catalog();

        let cases = [
            ("прочитай файл конфига", "read"),
            ("покажи таблицы базы данных", "sqlite_inspect"),
            ("выполни запрос к базе данных", "sqlite_query"),
            ("прочитай файл внутри архива", "archive_read"),
            ("покажи содержимое папки", "list_dir"),
            ("найди все rust-файлы", "glob"),
            ("найди функцию в коде", "grep"),
            ("покажи ветки репозитория", "git_branch_list"),
            ("упакуй файлы в архив", "archive_create"),
            ("распакуй архив", "archive_extract"),
            ("посмотри последние строки логов", "logs_tail"),
            ("запусти тесты проекта", "cargo_test"),
            ("открой сайт в браузере", "browser_open_page"),
            ("извлеки текст со страницы", "browser_extract"),
            ("вспомни прошлые решения из памяти", "memory_search"),
        ];

        for (query, expected_tool) in cases {
            let result = select_deterministic(&projection, query, 8).unwrap();
            assert_eq!(result.fallback, None, "unexpected fallback for '{query}'");
            assert!(
                result.selected_ids.iter().any(|id| id == expected_tool),
                "expected '{expected_tool}' for '{query}', got {:?}",
                result.selected_ids
            );
        }
    }

    #[test]
    fn english_discovery_verbs_keep_search_tools_in_the_catalog() {
        let projection = realistic_catalog();
        let result = select_deterministic(&projection, "find needle", 8).unwrap();

        assert_eq!(result.fallback, None);
        assert!(
            result.selected_ids.iter().any(|id| id == "grep"),
            "discovery query must keep grep in the loadout; got {:?}",
            result.selected_ids
        );
    }

    #[test]
    fn unicode_descriptions_and_yo_match_directly() {
        let projection = build_projection(
            &[
                manifest("alpha_tool", "Unrelated tool"),
                manifest("weather_tool", "Погода и отчёт о температуре"),
            ],
            "p",
            "g",
        )
        .unwrap();

        let by_cyrillic = select_deterministic(&projection, "погода", 1).unwrap();
        assert_eq!(by_cyrillic.fallback, None);
        assert_eq!(by_cyrillic.selected_ids, ["weather_tool"]);

        let by_yo = select_deterministic(&projection, "отчет", 1).unwrap();
        assert_eq!(by_yo.fallback, None);
        assert_eq!(by_yo.selected_ids, ["weather_tool"]);
    }

    #[test]
    fn build_projection_excludes_retired_browser_session_tools() {
        let manifests = evohime_tool_runtime::ToolRegistry::bootstrap().manifests();
        let projection = build_projection(&manifests, "p", "g").unwrap();
        for retired in evohime_tool_runtime::RETIRED_TOOL_IDS {
            assert!(
                !projection.tools.iter().any(|tool| tool.tool_id == *retired),
                "retired tool {retired} must not enter catalog projection"
            );
        }
        assert!(projection
            .tools
            .iter()
            .any(|tool| tool.tool_id == "browser_open_page"));
        assert!(projection
            .tools
            .iter()
            .any(|tool| tool.tool_id == "browser_extract"));
    }

    #[test]
    fn empty_or_nonsense_query_selects_curated_core_set_within_projection() {
        let projection = realistic_catalog();
        for query in ["", "   ", "zzz_nonexistent_token_999"] {
            let result = select_deterministic(&projection, query, 8).unwrap();
            assert_eq!(
                result.fallback,
                Some(FallbackPolicy::DeterministicTopRanked),
                "query {query:?} should trigger curated fallback"
            );
            assert!(
                result.selected_ids.iter().any(|id| id == "list_dir")
                    && result.selected_ids.iter().any(|id| id == "read")
                    && result.selected_ids.iter().any(|id| id == "grep"),
                "query {query:?} must select curated core-set, got {:?}",
                result.selected_ids
            );
            assert!(
                !result
                    .selected_ids
                    .iter()
                    .any(|id| id == "app_list" || id == "app_open"),
                "query {query:?} must not fall back to alphabetical prefix, got {:?}",
                result.selected_ids
            );
            // Fallback must never widen authority beyond the authorized projection.
            for id in &result.selected_ids {
                assert!(
                    projection.tools.iter().any(|tool| &tool.tool_id == id),
                    "fallback selected unauthorized tool {id}"
                );
            }
        }
    }

    #[test]
    fn selection_cache_hits_and_invalidates_on_authority_change() {
        let projection = realistic_catalog();
        let mut cache = SelectionCache::new();
        let (first, hit_first) =
            select_deterministic_cached(&mut cache, &projection, "покажи историю коммитов", 8)
                .unwrap();
        assert!(!hit_first);
        let (second, hit_second) =
            select_deterministic_cached(&mut cache, &projection, "покажи историю коммитов", 8)
                .unwrap();
        assert!(hit_second);
        assert_eq!(first, second);

        // Changing grant_hash invalidates the cache key automatically.
        let mut changed_grant = projection.clone();
        changed_grant.grant_hash = bounded_hash("different-grant");
        let (_, hit_after_grant_change) =
            select_deterministic_cached(&mut cache, &changed_grant, "покажи историю коммитов", 8)
                .unwrap();
        assert!(!hit_after_grant_change);
    }
    fn portable_spec(id: &str) -> evohime_model_gateway::tools::ToolSpec {
        evohime_model_gateway::tools::ToolSpec::function(
            id,
            format!("Operation {id}"),
            serde_json::json!({"type":"object","properties":{},"additionalProperties":false}),
        )
    }

    #[test]
    fn portable_loadout_preserves_exact_discovery_without_same_batch_authority() {
        let authorized: Vec<_> = (0..20)
            .map(|index| portable_spec(&format!("read_{index:02}")))
            .collect();
        let mut loadout = PortableLoadout::new(&authorized, "read", &[]);
        let (initial, hint) = loadout.advertise(&authorized);
        assert_eq!(initial.len(), DEFAULT_MAX_TOOLS + 1);
        assert!(initial
            .iter()
            .any(|spec| spec.function.name == "tool_search"));
        let hint = hint.unwrap();
        assert!(hint.contains("read_19"));
        assert!(!hint.contains("github_propose_commit"));

        let denied = loadout
            .discover(
                &authorized,
                &initial,
                r#"{"query":"github_propose_commit"}"#,
            )
            .unwrap();
        assert!(
            serde_json::from_str::<serde_json::Value>(&denied).unwrap()["output"]["results"]
                .as_array()
                .unwrap()
                .is_empty()
        );
        let search_itself = loadout
            .discover(&authorized, &initial, r#"{"query":"tool_search"}"#)
            .unwrap();
        assert!(
            serde_json::from_str::<serde_json::Value>(&search_itself).unwrap()["output"]["results"]
                .as_array()
                .unwrap()
                .is_empty()
        );

        let result = loadout
            .discover(&authorized, &initial, r#"{"query":"read_19"}"#)
            .unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&result).unwrap()["output"]["results"][0]
                ["id"],
            "read_19"
        );
        assert!(!loadout
            .advertise(&authorized)
            .0
            .iter()
            .any(|spec| spec.function.name == "read_19"));
        loadout.finish_batch();
        let (next, _) = loadout.advertise(&authorized);
        assert_eq!(next.len(), DEFAULT_MAX_TOOLS + 2);
        assert!(next.iter().any(|spec| spec.function.name == "read_19"));

        loadout
            .discover(&authorized, &next, r#"{"query":"read_18"}"#)
            .unwrap();
        loadout.finish_batch();
        let (next, _) = loadout.advertise(&authorized);
        assert!(next.iter().any(|spec| spec.function.name == "read_19"));
        assert!(next.iter().any(|spec| spec.function.name == "read_18"));

        // The current policy/recovery snapshot can withhold an already
        // discovered tool. A later allowed snapshot restores it unchanged.
        let filtered: Vec<_> = authorized
            .iter()
            .filter(|spec| spec.function.name != "read_19")
            .cloned()
            .collect();
        let (restricted, hint) = loadout.advertise(&filtered);
        assert!(!restricted
            .iter()
            .any(|spec| spec.function.name == "read_19"));
        assert!(!hint.unwrap().contains("read_19"));
        let result = loadout
            .discover(&filtered, &restricted, r#"{"query":"read_19"}"#)
            .unwrap();
        assert!(
            serde_json::from_str::<serde_json::Value>(&result).unwrap()["output"]["results"]
                .as_array()
                .unwrap()
                .is_empty()
        );
        loadout.finish_batch();
        assert!(loadout
            .advertise(&authorized)
            .0
            .iter()
            .any(|spec| spec.function.name == "read_19"));
    }

    #[test]
    fn portable_loadout_keeps_small_catalogues_and_bounds_pending_selection() {
        let mut authorized: Vec<_> = (0..24)
            .map(|index| portable_spec(&format!("read_{index:02}")))
            .collect();
        let small = PortableLoadout::new(&authorized[..8], "read", &["denied"]);
        assert_eq!(small.advertise(&authorized[..8]).0.len(), 8);
        assert!(small.advertise(&authorized[..8]).1.is_none());
        let mut loadout = PortableLoadout::new(&authorized, "read", &["read_00", "denied"]);
        let (initial, _) = loadout.advertise(&authorized);
        for index in 12..24 {
            loadout
                .discover(
                    &authorized,
                    &initial,
                    &format!(r#"{{"query":"read_{index:02}"}}"#),
                )
                .unwrap();
        }
        loadout.finish_batch();
        assert_eq!(
            loadout.advertise(&authorized).0.len(),
            2 * DEFAULT_MAX_TOOLS + 1
        );
        authorized.truncate(8);
        let (visible, hint) = loadout.advertise(&authorized);
        assert_eq!(visible.len(), 8);
        assert!(hint.is_none());
        assert!(!visible
            .iter()
            .any(|spec| spec.function.name == "tool_search"));
    }
}
