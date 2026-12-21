//! Shared, bounded evidence accounting for agent loops.

use serde_json::Value;
use std::collections::HashSet;

const MAX_EVIDENCE: usize = 8192;

/// Tracks distinct observations across calls, independent of request spelling.
#[derive(Default)]
pub(crate) struct EvidenceLedger {
    seen: HashSet<String>,
    idle: usize,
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

/// Search tools can be withheld during a strategy change while other tools remain available.
pub(crate) fn is_search(tool: &str) -> bool {
    matches!(
        tool,
        "grep"
            | "glob"
            | "github_search_file"
            | "github_find_files"
            | "search"
            | "workspace_search"
            | "search_files"
    )
}

impl EvidenceLedger {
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
        self.idle = if productive {
            0
        } else {
            self.idle.saturating_add(1)
        };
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
        self.idle = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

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
