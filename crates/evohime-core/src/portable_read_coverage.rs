//! Turn-local coverage of immutable GitHub file ranges.

use super::{MAX_REMOTE_RANGE_CHARS, MAX_REMOTE_RANGE_TEXT_BYTES};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

type Key = (String, String, String, String);

#[derive(Default)]
pub(super) struct Coverage {
    pins: BTreeMap<(String, String), String>,
    ranges: BTreeMap<Key, Range>,
    chars: usize,
    // Legacy file reads and line-based searches identify a file, but cannot
    // establish exact character intervals. Withhold that file from delegates.
    opaque_files: BTreeSet<Key>,
}

#[derive(Default)]
struct Range {
    chars: BTreeMap<usize, char>,
    lines: BTreeMap<usize, usize>,
    intervals: Vec<(usize, usize)>,
    total: usize,
}

fn field<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key)?.as_str()
}

fn valid_sha(s: &str) -> bool {
    s.len() == 40 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

impl Coverage {
    pub(super) fn has_file_evidence(&self) -> bool {
        !self.ranges.is_empty()
    }

    // Bounded, revision-pinned excerpts for recovery and strategy changes.
    pub(super) fn memory(&self) -> Value {
        let files: Vec<_> = self.ranges.iter().take(16).map(|((repo, branch, sha, path), range)| {
            let excerpts: Vec<_> = range.intervals.iter().take(4).map(|&(start, end)| {
                let text: String = (start..end.min(start.saturating_add(400)))
                    .filter_map(|i| range.chars.get(&i).copied()).collect();
                json!({"offset":start,"end":end,"text":text})
            }).collect();
            json!({"repository":repo,"branch":branch,"base_sha":sha,"path":path,"ranges":excerpts})
        }).collect();
        json!(files)
    }
    // Pin implicit reads and writes to the observed branch revision. The host
    // still checks HEAD before remote operations and before publication.
    pub(super) fn prepare(&self, name: &str, args: &str, identity: &str) -> String {
        if !matches!(
            name,
            "github_find_files"
                | "github_read_file_range"
                | "github_search_file"
                | "github_propose_patch"
                | "github_propose_commit"
                | "github_finalize_changes"
        ) {
            return args.to_owned();
        }
        let Ok(mut value) = serde_json::from_str::<Value>(args) else {
            return args.to_owned();
        };
        let Ok(scope) = serde_json::from_str::<Value>(identity) else {
            return args.to_owned();
        };
        let (Some(repo), Some(branch)) = (field(&scope, "repository"), field(&scope, "branch"))
        else {
            return args.to_owned();
        };
        // Some providers emit null for optional fields. Normalize only optional
        // range fields; invalid offsets and explicit revisions remain errors.
        if name == "github_read_file_range" {
            if let Some(fields) = value.as_object_mut() {
                for key in ["base_sha", "offset", "length"] {
                    if fields.get(key).is_some_and(Value::is_null) {
                        fields.remove(key);
                    }
                }
                if let Some(length) = fields.get("length").and_then(Value::as_u64) {
                    if length > MAX_REMOTE_RANGE_CHARS as u64 {
                        fields.insert("length".into(), json!(MAX_REMOTE_RANGE_CHARS));
                    }
                }
            }
        }
        if value.get("base_sha").is_none() {
            if let Some(base) = self.pins.get(&(repo.to_owned(), branch.to_owned())) {
                value["base_sha"] = json!(base);
                return value.to_string();
            }
        }
        value.to_string()
    }

    // Returns true only for newly covered characters or a new revision.
    pub(super) fn record(&mut self, output: &Value) -> bool {
        let (Some(repo), Some(branch), Some(base)) = (
            field(output, "repository"),
            field(output, "branch"),
            field(output, "base_sha"),
        ) else {
            return false;
        };
        if !valid_sha(base) {
            return false;
        }
        let scope = (repo.to_owned(), branch.to_owned());
        let changed = self.pins.get(&scope).is_some_and(|old| old != base);
        if changed {
            self.ranges
                .retain(|(r, b, _, _), _| r != repo || b != branch);
            self.chars = self.ranges.values().map(|r| r.chars.len()).sum();
        }
        self.pins.insert(scope, base.to_owned());
        let (Some(path), Some(text), Some(start)) = (
            field(output, "path"),
            field(output, "text"),
            output["offset"]
                .as_u64()
                .and_then(|n| usize::try_from(n).ok()),
        ) else {
            return changed;
        };
        if start > 4 * 1024 * 1024 || text.chars().count() > MAX_REMOTE_RANGE_CHARS {
            return false;
        }
        let key = (
            repo.to_owned(),
            branch.to_owned(),
            base.to_owned(),
            path.to_owned(),
        );
        // Bound memory independently of the model's requested offsets.
        if !self.ranges.contains_key(&key) && self.ranges.len() >= 4096 {
            return false;
        }
        let Some(total) = output["total_chars"]
            .as_u64()
            .and_then(|n| usize::try_from(n).ok())
        else {
            return false;
        };
        let Some(line) = output["start_line"]
            .as_u64()
            .and_then(|n| usize::try_from(n).ok())
        else {
            return false;
        };
        let new_file = !self.ranges.contains_key(&key);
        let range = self.ranges.entry(key).or_default();
        range.total = total;
        range.lines.insert(start, line);
        let end = start.saturating_add(text.chars().count());
        let mut novel = end > start;
        if novel {
            novel = !range.intervals.iter().any(|&(a, b)| a <= start && b >= end);
            range.intervals.push((start, end));
            range.intervals.sort_unstable();
            let mut merged: Vec<(usize, usize)> = Vec::new();
            for &(a, b) in &range.intervals {
                if let Some(last) = merged.last_mut().filter(|last| a <= last.1) {
                    last.1 = last.1.max(b);
                } else {
                    merged.push((a, b));
                }
            }
            range.intervals = merged;
        }
        for (index, ch) in text.chars().enumerate() {
            if self.chars >= 256 * 1024 {
                break;
            }
            if let std::collections::btree_map::Entry::Vacant(entry) =
                range.chars.entry(start + index)
            {
                entry.insert(ch);
                self.chars += 1;
            }
        }
        novel || changed || new_file
    }

    // Do not use legacy text/search snippets for reconstruction or mutation
    // proof. Their exact revision/path may still conservatively exclude a file
    // from a specialist assignment; this is not a claim of full coverage.
    pub(super) fn note_opaque_file(&mut self, data: &Value, path: &str) {
        let path = path.trim_start_matches("./");
        let (Some(repo), Some(branch), Some(base)) = (
            field(data, "repository"),
            field(data, "branch"),
            field(data, "base_sha"),
        ) else {
            return;
        };
        if path.is_empty() || !valid_sha(base) || self.opaque_files.len() >= 4096 {
            return;
        }
        self.opaque_files.insert((
            repo.to_owned(),
            branch.to_owned(),
            base.to_owned(),
            path.to_owned(),
        ));
    }

    // Reject any intersection with already observed exact ranges, including
    // ranges whose text was evicted from the bounded reconstruction cache.
    pub(super) fn overlaps(&self, v: &Value) -> bool {
        let Some(key) = (|| {
            Some((
                field(v, "repository")?.to_owned(),
                field(v, "branch")?.to_owned(),
                field(v, "base_sha")?.to_owned(),
                field(v, "path")?.to_owned(),
            ))
        })() else {
            return true;
        };
        let Some(start) = v["offset"].as_u64().and_then(|n| usize::try_from(n).ok()) else {
            return true;
        };
        let Some(end) = v["length"]
            .as_u64()
            .and_then(|n| usize::try_from(n).ok())
            .filter(|n| *n > 0)
            .and_then(|n| start.checked_add(n))
        else {
            return true;
        };
        self.opaque_files.contains(&key)
            || self
                .ranges
                .get(&key)
                .is_some_and(|range| range.intervals.iter().any(|&(a, b)| a < end && start < b))
    }

    // Reconstruct only fully covered requests at the same immutable revision.
    pub(super) fn lookup(&self, args: &str) -> Option<String> {
        let v: Value = serde_json::from_str(args).ok()?;
        let (repo, branch, base, path) = (
            field(&v, "repository")?,
            field(&v, "branch")?,
            field(&v, "base_sha")?,
            field(&v, "path")?,
        );
        let start = usize::try_from(v["offset"].as_u64().unwrap_or(0)).ok()?;
        let length = usize::try_from(
            v["length"]
                .as_u64()
                .unwrap_or(MAX_REMOTE_RANGE_CHARS as u64),
        )
        .ok()?;
        if !(1..=MAX_REMOTE_RANGE_CHARS).contains(&length) {
            return None;
        }
        let range = self.ranges.get(&(
            repo.to_owned(),
            branch.to_owned(),
            base.to_owned(),
            path.to_owned(),
        ))?;
        if start > range.total {
            return None;
        }
        let end = start.checked_add(length)?.min(range.total);
        let text: String = (start..end)
            .map(|i| range.chars.get(&i).copied())
            .collect::<Option<String>>()?;
        // A reconstruction spanning multiple pages must obey the same byte bound.
        if serde_json::to_string(&text).ok()?.len() > MAX_REMOTE_RANGE_TEXT_BYTES + 2 {
            return None;
        }
        let (&anchor, &line) = range.lines.range(..=start).next_back()?;
        let preceding: String = (anchor..start)
            .map(|i| range.chars.get(&i).copied())
            .collect::<Option<String>>()?;
        let line = line + preceding.chars().filter(|c| *c == '\n').count();
        Some(json!({"ok":true,"output":{"text":text,"offset":start,"end_offset":end,
            "total_chars":range.total,"start_line":line,"next_offset":if end < range.total { Some(end) } else { None },
            "truncated":end < range.total,"repository":repo,"branch":branch,"base_sha":base,"path":path}}).to_string())
    }

    // Trim an already covered leading portion before the remote read.
    pub(super) fn missing(&self, args: &str) -> Option<String> {
        let v: Value = serde_json::from_str(args).ok()?;
        let key = (
            field(&v, "repository")?.to_owned(),
            field(&v, "branch")?.to_owned(),
            field(&v, "base_sha")?.to_owned(),
            field(&v, "path")?.to_owned(),
        );
        let range = self.ranges.get(&key)?;
        let start = usize::try_from(v["offset"].as_u64().unwrap_or(0)).ok()?;
        let length = usize::try_from(
            v["length"]
                .as_u64()
                .unwrap_or(MAX_REMOTE_RANGE_CHARS as u64),
        )
        .ok()?;
        if !(1..=MAX_REMOTE_RANGE_CHARS).contains(&length) || start >= range.total {
            return None;
        }
        let end = start.checked_add(length)?.min(range.total);
        let mut next = start;
        while next < end && range.chars.contains_key(&next) {
            next += 1;
        }
        if next == start || next == end {
            return None;
        }
        let mut request = v;
        request["offset"] = json!(next);
        request["length"] = json!(end - next);
        Some(request.to_string())
    }

    // A reference is sufficient when the requested text is still in the prompt.
    pub(super) fn reference(
        args: &str,
        messages: &[evohime_model_gateway::providers::ChatMessage],
    ) -> Option<String> {
        use evohime_model_gateway::providers::ChatRole;
        let v: Value = serde_json::from_str(args).ok()?;
        let (repo, branch, base, path) = (
            field(&v, "repository")?,
            field(&v, "branch")?,
            field(&v, "base_sha")?,
            field(&v, "path")?,
        );
        let start = usize::try_from(v["offset"].as_u64().unwrap_or(0)).ok()?;
        let length = usize::try_from(
            v["length"]
                .as_u64()
                .unwrap_or(MAX_REMOTE_RANGE_CHARS as u64),
        )
        .ok()?;
        if !(1..=MAX_REMOTE_RANGE_CHARS).contains(&length) {
            return None;
        }
        let mut spans = Vec::new();
        let mut total = None;
        for message in messages.iter().filter(|m| m.role == ChatRole::Tool) {
            let Ok(value) = serde_json::from_str::<Value>(&message.content) else {
                continue;
            };
            let out = &value["output"];
            if field(out, "repository") != Some(repo)
                || field(out, "branch") != Some(branch)
                || field(out, "base_sha") != Some(base)
                || field(out, "path") != Some(path)
            {
                continue;
            }
            if let (Some(text), Some(offset), Some(size)) = (
                field(out, "text"),
                out["offset"].as_u64(),
                out["total_chars"].as_u64(),
            ) {
                let offset = usize::try_from(offset).ok()?;
                spans.push((offset, offset.checked_add(text.chars().count())?));
                total = usize::try_from(size).ok();
            }
        }
        let end = start.checked_add(length)?.min(total?);
        if start > end {
            return None;
        }
        spans.sort_unstable();
        let mut cursor = start;
        for (a, b) in spans {
            if a <= cursor && b > cursor {
                cursor = b;
            }
            if cursor >= end {
                return Some(
                    json!({"ok":true,"reused":true,"repository":repo,"branch":branch,
                    "base_sha":base,"path":path,"offset":start,"end_offset":end,
                    "message":"This range is already present in earlier tool results."})
                    .to_string(),
                );
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auxiliary_scope_detects_any_exact_range_overlap() {
        let mut coverage = Coverage::default();
        let base = "a".repeat(40);
        let scope = json!({"repository":"o/r","branch":"main","base_sha":base,"path":"x",
            "offset":10,"start_line":1,"total_chars":30,"text":"abcde"});
        assert!(coverage.record(&scope));
        for (start, length, expected) in
            [(0, 10, false), (9, 2, true), (12, 1, true), (15, 2, false)]
        {
            let mut query = scope.clone();
            query["offset"] = json!(start);
            query["length"] = json!(length);
            assert_eq!(coverage.overlaps(&query), expected);
        }
        let mut query = scope;
        query["offset"] = json!(10);
        query["length"] = json!(2);
        query["base_sha"] = json!("b".repeat(40));
        assert!(!coverage.overlaps(&query));
        query["length"] = json!(0);
        assert!(coverage.overlaps(&query));
    }

    #[test]
    fn opaque_file_observation_excludes_same_revision_without_claiming_coverage() {
        let mut coverage = Coverage::default();
        let data = json!({"repository":"o/r","branch":"main","base_sha":"a".repeat(40),
            "text":"prefix","truncated":true});
        coverage.note_opaque_file(&data, "./src/x");
        let query = json!({"repository":"o/r","branch":"main","base_sha":"a".repeat(40),
            "path":"src/x","offset":9000,"length":10});
        assert!(coverage.overlaps(&query));
        assert!(coverage.lookup(&query.to_string()).is_none());
        assert!(!coverage.has_file_evidence());
        let mut other = query;
        other["base_sha"] = json!("b".repeat(40));
        assert!(!coverage.overlaps(&other));
        other["base_sha"] = data["base_sha"].clone();
        other["path"] = json!("src/y");
        assert!(!coverage.overlaps(&other));
    }

    #[test]
    fn range_defaults_and_oversized_lengths_are_normalized() {
        let coverage = Coverage::default();
        let raw = r#"{"repository":"o/r","branch":"main","path":"x","base_sha":null,"offset":null,"length":13000}"#;
        let prepared: Value =
            serde_json::from_str(&coverage.prepare("github_read_file_range", raw, raw)).unwrap();
        assert_eq!(prepared["length"], MAX_REMOTE_RANGE_CHARS);
        assert!(prepared.get("offset").is_none());
        assert!(prepared.get("base_sha").is_none());
    }

    #[test]
    fn larger_range_is_reused_without_losing_revision_or_unicode_offsets() {
        let mut coverage = Coverage::default();
        let base = "a".repeat(40);
        let text = "я".repeat(8877);
        assert!(
            coverage.record(&json!({"repository":"o/r","branch":"main","base_sha":base,
            "path":"AGENTS.md","offset":0,"start_line":1,"total_chars":8877,"text":text}))
        );
        let args = json!({"repository":"o/r","branch":"main","base_sha":base,"path":"AGENTS.md"})
            .to_string();
        let result: Value = serde_json::from_str(&coverage.lookup(&args).unwrap()).unwrap();
        assert_eq!(result["output"]["text"], text);
        assert_eq!(result["output"]["end_offset"], 8877);
        assert!(result["output"]["next_offset"].is_null());
    }

    #[test]
    fn overlapping_unicode_and_revision_invalidation() {
        let mut coverage = Coverage::default();
        let a = "a".repeat(40);
        let b = "b".repeat(40);
        assert!(coverage.record(&json!({"repository":"o/r","branch":"main","base_sha":a,"path":"x","offset":0,"start_line":1,"total_chars":5,"text":"a猫bc"})));
        assert!(!coverage.record(&json!({"repository":"o/r","branch":"main","base_sha":a,"path":"x","offset":1,"start_line":1,"total_chars":5,"text":"猫b"})));
        assert!(coverage.record(&json!({"repository":"o/r","branch":"main","base_sha":a,"path":"x","offset":3,"start_line":1,"total_chars":5,"text":"cd"})));
        let raw = r#"{"repository":"o/r","branch":"main","path":"x"}"#;
        let prepared = coverage.prepare("github_read_file_range", raw, raw);
        assert_eq!(
            serde_json::from_str::<Value>(&prepared).unwrap()["base_sha"],
            a
        );
        assert!(coverage.record(&json!({"repository":"o/r","branch":"main","base_sha":b})));
        assert!(coverage.ranges.is_empty());
    }

    #[test]
    fn overlapping_requests_reuse_text_and_trim_the_remote_prefix() {
        use evohime_model_gateway::providers::ChatMessage;
        let mut coverage = Coverage::default();
        let base = "a".repeat(40);
        let output = json!({"repository":"o/r","branch":"main","base_sha":base,"path":"x",
            "offset":0,"start_line":1,"total_chars":6,"text":"a猫\nb"});
        assert!(coverage.record(&output));
        let request = json!({"repository":"o/r","branch":"main","base_sha":base,"path":"x","offset":2,"length":4}).to_string();
        let missing: Value = serde_json::from_str(&coverage.missing(&request).unwrap()).unwrap();
        assert_eq!(missing["offset"], 4);
        assert_eq!(missing["length"], 2);
        assert!(coverage.lookup(&request).is_none());
        assert!(coverage.record(
            &json!({"repository":"o/r","branch":"main","base_sha":base,"path":"x",
            "offset":4,"start_line":2,"total_chars":6,"text":"cd"})
        ));
        let full: Value = serde_json::from_str(&coverage.lookup(&request).unwrap()).unwrap();
        assert_eq!(full["output"]["text"], "\nbcd");
        assert_eq!(full["output"]["start_line"], 1);
        let messages = vec![
            ChatMessage::tool_observation("1", json!({"ok":true,"output":output}).to_string()),
            ChatMessage::tool_observation("2", full.to_string()),
        ];
        let reference: Value =
            serde_json::from_str(&Coverage::reference(&request, &messages).unwrap()).unwrap();
        assert_eq!(reference["reused"], true);
        assert!(reference.get("output").is_none());
    }
}
