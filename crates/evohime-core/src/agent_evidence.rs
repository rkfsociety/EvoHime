//! Shared, bounded evidence accounting for agent loops.

use serde_json::Value;
use std::collections::BTreeMap;
use std::collections::HashSet;

const MAX_EVIDENCE: usize = 8192;

/// Tracks distinct observations across calls, independent of request spelling.
#[derive(Debug, Default)]
pub(crate) struct EvidenceLedger {
    seen: HashSet<String>,
    idle: usize,
    files: BTreeMap<String, FileEvidence>,
    delegation_attempted: bool,
    window_progress: bool,
}

#[derive(Debug, Clone)]
struct FileEvidence {
    revision: String,
    ranges: Vec<(u64, u64)>,
    excerpt: Option<String>,
}

fn stable(value: &Value) -> Value {
    match value {
        Value::Object(fields) => {
            let mut out = serde_json::Map::new();
            for (key, value) in fields {
                if !matches!(
                    key.as_str(),
                    "score"
                        | "rank"
                        | "request_id"
                        | "elapsed_ms"
                        | "duration_ms"
                        | "timestamp"
                        | "next_offset"
                        | "next_page"
                        | "page"
                        | "cursor"
                        | "query"
                        | "total"
                        | "total_count"
                        | "truncated"
                ) {
                    out.insert(key.clone(), stable(value));
                }
            }
            Value::Object(out)
        }
        Value::Array(values) => Value::Array(values.iter().map(stable).collect()),
        other => other.clone(),
    }
}

/// A novel directory listing or catalog discovery locates candidates for a
/// later read or search, but alone does not confirm task progress.
pub(crate) fn observation_confirms_progress(tool: &str, novel: bool) -> bool {
    novel && !matches!(tool, "list_dir" | "tool_search" | "tool_describe")
}

/// Filename discovery can keep the evidence search window productive, but
/// it is not content evidence for the required-mutation idle credit pool.
/// In particular a glob followed by reading the same candidate must not
/// award two mutation credits merely for locating and opening one file.
pub(crate) fn observation_earns_research_credit(tool: &str, confirms: bool) -> bool {
    observation_confirms_progress(tool, confirms) && !matches!(tool, "glob" | "github_find_files")
}

/// Search tools can be withheld during a strategy change while other tools remain available.
pub(crate) fn is_search(tool: &str) -> bool {
    matches!(
        tool,
        "list_dir"
            | "grep"
            | "glob"
            | "github_search_file"
            | "github_find_files"
            | "search"
            | "workspace_search"
            | "search_files"
    )
}

impl EvidenceLedger {
    /// Whether this task has any confirmed evidence to pass to a helper.
    pub(crate) fn has_evidence(&self) -> bool {
        !self.seen.is_empty() || !self.files.is_empty()
    }
    /// Credits only previously unseen lines of a confirmed file revision.
    pub(crate) fn observe_file(
        &mut self,
        path: &str,
        revision: &str,
        start: u64,
        end: u64,
    ) -> bool {
        if start == 0 || end < start || path.is_empty() || revision.is_empty() {
            return false;
        }
        if !self.files.contains_key(path) && self.files.len() >= 2048 {
            return false;
        }
        let entry = self
            .files
            .entry(path.to_owned())
            .or_insert_with(|| FileEvidence {
                revision: revision.to_owned(),
                ranges: Vec::new(),
                excerpt: None,
            });
        if entry.revision != revision {
            entry.revision = revision.to_owned();
            entry.ranges.clear();
            entry.excerpt = None;
        }
        if entry
            .ranges
            .iter()
            .any(|&(lo, hi)| lo <= start && hi >= end)
        {
            return false;
        }
        if entry.ranges.len() >= 256 {
            return false;
        }
        entry.ranges.push((start, end));
        entry.ranges.sort_unstable();
        let mut merged: Vec<(u64, u64)> = Vec::new();
        for (lo, hi) in entry.ranges.drain(..) {
            if let Some(last) = merged.last_mut() {
                if lo <= last.1.saturating_add(1) {
                    last.1 = last.1.max(hi);
                    continue;
                }
            }
            merged.push((lo, hi));
        }
        // Forget excess disjoint ranges conservatively by refusing new evidence
        // once the per-file accounting capacity is reached.
        entry.ranges = merged;
        true
    }

    /// Bounded historical evidence for a same-dispatch continuation.
    /// Idle/window counters start fresh. This deliberately does not grant
    /// read-coverage or mutation preconditions in the next attempt.
    pub(crate) fn continuation_snapshot(&self) -> Self {
        let mut digests: Vec<_> = self.seen.iter().cloned().collect();
        digests.sort_unstable();
        let files = self
            .files
            .iter()
            .take(24)
            .map(|(path, file)| {
                let mut file = file.clone();
                file.ranges.truncate(8);
                (path.clone(), file)
            })
            .collect();
        Self {
            seen: digests.into_iter().take(512).collect(),
            files,
            delegation_attempted: self.delegation_attempted,
            ..Default::default()
        }
    }

    /// Returns bounded task evidence for context projection and delegation.
    pub(crate) fn file_memory(&self) -> Value {
        Value::Array(self.files.iter().take(24).map(|(path, file)| {
            serde_json::json!({"path": path, "revision": file.revision, "lines": file.ranges.iter().take(8).collect::<Vec<_>>(), "excerpt": file.excerpt})
        }).collect())
    }

    /// Stores a bounded, already redacted excerpt for recovery after compaction.
    pub(crate) fn remember_excerpt(&mut self, path: &str, revision: &str, text: &str) {
        let path = path.replace('\\', "/");
        if let Some(file) = self.files.get_mut(path.trim_start_matches("./")) {
            if file.revision == revision {
                file.excerpt = Some(text.chars().take(512).collect());
            }
        }
    }

    /// Records file windows from either the single or batch workspace reader.
    pub(crate) fn observe_reads(&mut self, tool: &str, value: &Value) -> bool {
        let mut novel = false;
        let items = if tool == "read_many" {
            value["results"]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or(&[])
        } else {
            std::slice::from_ref(value)
        };
        for item in items {
            if item["truncated"].as_bool() == Some(true) && tool == "read_many" {
                continue;
            }
            let range = if tool == "read_many" {
                &item["range"]
            } else {
                item
            };
            if let (Some(path), Some(revision), Some(start), Some(end)) = (
                item["path"].as_str(),
                item["content_hash"].as_str(),
                range["start_line"].as_u64(),
                range["end_line"].as_u64(),
            ) {
                if revision.len() == 64 && revision.bytes().all(|b| b.is_ascii_hexdigit()) {
                    let path = path.replace('\\', "/");
                    let path = path.trim_start_matches("./");
                    novel |= self.observe_file(path, revision, start, end);
                }
            }
        }
        novel
    }

    /// A single delegated recovery is permitted per period without progress.
    pub(crate) fn should_delegate(&mut self) -> bool {
        if self.idle >= 4 && !self.delegation_attempted {
            self.delegation_attempted = true;
            true
        } else {
            false
        }
    }
    fn insert(&mut self, value: &Value) -> bool {
        let digest = crate::sha256_hex(stable(value).to_string().as_bytes());
        if self.seen.len() >= MAX_EVIDENCE {
            return false;
        }
        self.seen.insert(digest)
    }

    /// Records returned evidence. List entries are credited individually across pages.
    pub(crate) fn observe(&mut self, tool: &str, value: &Value) -> bool {
        let scope = serde_json::json!([
            value["repository"],
            value["branch"],
            value["base_sha"],
            value["path"]
        ]);
        for key in ["items", "matches", "results", "files", "entries", "hits"] {
            if let Some(items) = value.get(key).and_then(Value::as_array) {
                let mut novel = false;
                for item in items {
                    if tool == "github_search_file" {
                        // A literal search can return a different snippet for the same line.
                        if let Some(line) = item.get("line") {
                            novel |= self.insert(&serde_json::json!([scope, line]));
                            continue;
                        }
                    }
                    novel |= self.insert(&serde_json::json!([scope, item]));
                }
                return novel;
            }
        }
        if value.is_null() || value.as_object().is_some_and(|o| o.is_empty()) {
            return false;
        }
        self.insert(&serde_json::json!([tool, value]))
    }

    /// Records one model round after all its tool results have been processed.
    pub(crate) fn finish_round(&mut self, productive: bool) {
        self.window_progress |= productive;
        if productive {
            self.delegation_attempted = false;
        }
        self.idle = if productive {
            0
        } else {
            self.idle.saturating_add(1)
        };
    }

    /// Grants another step window only if the preceding window made progress.
    pub(crate) fn extend_window(&mut self) -> bool {
        std::mem::take(&mut self.window_progress)
    }

    /// Whether the next round must use a different approach.
    pub(crate) fn redirect(&self) -> bool {
        self.idle >= 3
    }

    /// Whether further tool calls would prolong an unproductive run.
    pub(crate) fn stalled(&self) -> bool {
        self.idle >= 7
    }

    /// Clears evidence after a confirmed mutation changes the workspace.
    pub(crate) fn invalidate(&mut self) {
        self.seen.clear();
        self.files.clear();
        self.delegation_attempted = false;
        self.idle = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn overlapping_reads_and_batch_aliases_do_not_earn_progress() {
        let mut ledger = EvidenceLedger::default();
        let revision = "a".repeat(64);
        assert!(ledger.observe_file("src/lib.rs", &revision, 1, 20));
        assert!(!ledger.observe_reads(
            "read_many",
            &json!({"results":[{
                "path":"./src/lib.rs", "content_hash":revision,
                "range":{"start_line":5,"end_line":15},"truncated":false
            }]})
        ));
        assert!(ledger.observe_file("src/lib.rs", &revision, 15, 25));
        assert!(!ledger.observe_file("src/lib.rs", &revision, 1, 25));
        assert!(ledger.observe_file("src/lib.rs", &"b".repeat(64), 1, 20));
        for _ in 0..4 {
            ledger.finish_round(false);
        }
        assert!(ledger.should_delegate());
        assert!(!ledger.should_delegate());
        assert!(!ledger.extend_window());
        ledger.finish_round(true);
        assert!(ledger.extend_window());
        assert!(!ledger.extend_window());
    }

    #[test]
    fn lib_search_pages_and_rewording_cannot_extend_a_stalled_run() {
        let mut ledger = EvidenceLedger::default();
        for round in 0..48 {
            let result = json!({"repository":"o/r","branch":"main","base_sha":"abc",
                "query":format!("lib.rs {round}"),"page":round,"next_offset":round * 10,
                "items":[{"path":"src/lib.rs","line":42,"text":"fn run()","rank":round}]});
            let novel = ledger.observe("github_search_file", &result);
            assert_eq!(novel, round == 0);
            ledger.finish_round(novel);
            if round == 3 {
                assert!(ledger.redirect());
            }
            if ledger.stalled() {
                assert_eq!(round, 7);
                return;
            }
        }
        panic!("repeated search did not stop");
    }

    #[test]
    fn different_queries_in_one_file_do_not_recredit_the_same_line() {
        let mut ledger = EvidenceLedger::default();
        let first = json!({"repository":"o/r","branch":"main","base_sha":"a","path":"src/lib.rs",
            "items":[{"line":4,"text":"first snippet","snippet_offset":0}]});
        let second = json!({"repository":"o/r","branch":"main","base_sha":"a","path":"src/lib.rs",
            "items":[{"line":4,"text":"another snippet","snippet_offset":12}]});
        assert!(ledger.observe("github_search_file", &first));
        assert!(!ledger.observe("github_search_file", &second));
        let mut other = second;
        other["path"] = json!("src/other.rs");
        assert!(ledger.observe("github_search_file", &other));
    }

    #[test]
    fn directory_listing_and_tool_discovery_do_not_confirm_progress() {
        let mut ledger = EvidenceLedger::default();
        let root = json!({"path":".","entries":[{"name":"src"},{"name":"Cargo.toml"}]});
        let subdir = json!({"path":"src","entries":[{"name":"main.rs"}]});
        assert!(ledger.observe("list_dir", &root));
        assert!(ledger.observe("list_dir", &subdir));
        assert!(!observation_confirms_progress("list_dir", true));
        assert!(!observation_confirms_progress("tool_search", true));
        assert!(!observation_confirms_progress("tool_describe", true));
        assert!(is_search("list_dir"));
        for _ in 0..3 {
            ledger.finish_round(false);
        }
        assert!(ledger.redirect());
        assert!(!ledger.extend_window());
        let glob = json!({"pattern":"**/*.rs","matches":["src/main.rs"]});
        let novel = ledger.observe("glob", &glob);
        assert!(novel);
        assert!(observation_confirms_progress("glob", novel));
        assert!(!observation_earns_research_credit("glob", novel));
        assert!(!observation_earns_research_credit(
            "github_find_files",
            true
        ));
        assert!(observation_earns_research_credit("read", true));
        assert!(observation_earns_research_credit("read_many", true));
        assert!(observation_earns_research_credit("grep", true));
        assert!(!observation_earns_research_credit("read", false));
        ledger.finish_round(true);
        assert!(ledger.extend_window());
        assert!(!ledger.extend_window());
    }

    #[test]
    fn new_locations_and_revisions_are_progress() {
        let mut ledger = EvidenceLedger::default();
        let first = json!({"base_sha":"a","items":[{"path":"lib.rs","line":1}]});
        assert!(ledger.observe("search", &first));
        assert!(!ledger.observe("search", &first));
        assert!(ledger.observe(
            "search",
            &json!({"base_sha":"a","items":[{"path":"lib.rs","line":2}]})
        ));
        assert!(ledger.observe(
            "search",
            &json!({"base_sha":"b","items":[{"path":"lib.rs","line":1}]})
        ));
        assert!(!ledger.observe("search", &json!({"items":[],"next_page":2})));
    }
}
