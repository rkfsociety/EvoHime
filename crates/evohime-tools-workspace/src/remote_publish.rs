//! Shared publication sequencing for an explicitly approved remote Git plan.
//!
//! The platform supplies an already authorized, repository-bound transport.
//! This module does not receive tokens, run a shell, or expose publication
//! as a model-callable service capability.

use crate::remote_edit::normalize_plan;
use serde_json::{json, Value};

fn sha(value: &str) -> bool {
    value.len() == 40 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn text<'a>(value: &'a Value, key: &str) -> Result<&'a str, &'static str> {
    value
        .get(key)
        .and_then(Value::as_str)
        .ok_or("github_invalid_input")
}

/// Finds an existing regular blob, rejecting conflicting ancestor paths.
pub fn previous_file<'a>(old: &'a [Value], path: &str) -> Result<Option<&'a Value>, &'static str> {
    for entry in old {
        if entry["type"] != "tree" {
            if let Some(parent) = entry["path"].as_str() {
                if path.starts_with(&format!("{parent}/")) {
                    return Err("github_path_conflict");
                }
            }
        }
    }
    let previous = old.iter().find(|entry| entry["path"] == path);
    if let Some(entry) = previous {
        if entry["type"] != "blob"
            || !matches!(text(entry, "mode")?, "100644" | "100755")
            || !sha(text(entry, "sha")?)
        {
            return Err("github_unsupported_file_type");
        }
    }
    Ok(previous)
}

fn tree_entries(plan: &Value, old: &[Value]) -> Result<Vec<Value>, &'static str> {
    let files = plan["files"].as_array().ok_or("github_invalid_plan")?;
    let mut entries = Vec::new();
    for file in files {
        let path = text(file, "path")?;
        let previous = previous_file(old, path)?;
        let mode = match previous {
            Some(entry) => text(entry, "mode")?,
            None => "100644",
        };
        if file["delete"] == true {
            if previous.is_none() {
                return Err("github_file_missing");
            }
            entries.push(json!({"path": path, "mode": mode, "type": "blob", "sha": null}));
        } else {
            entries.push(json!({
                "path": path,
                "mode": mode,
                "type": "blob",
                "content": text(file, "content")?
            }));
        }
    }
    Ok(entries)
}

/// Narrow transport for one authorized repository and branch.
///
/// Implementations must not change the selected account or target, must
/// validate the account identity, and must never retry a remote mutation.
/// The embedded runtime awaits these futures on its own thread.
#[allow(async_fn_in_trait)]
pub trait PublicationBackend {
    /// Reads the complete tree of the approved base after checking identity and HEAD.
    async fn checked_tree(&self, base: &str) -> Result<(String, Vec<Value>), &'static str>;

    /// Creates a tree based on the verified base tree.
    async fn create_tree(
        &self,
        base_tree: &str,
        entries: Vec<Value>,
    ) -> Result<String, &'static str>;

    /// Creates a commit with the single specified parent.
    async fn create_commit(
        &self,
        parent: &str,
        tree: &str,
        message: &str,
    ) -> Result<String, &'static str>;

    /// Reads the bound branch HEAD.
    async fn head(&self) -> Result<String, &'static str>;

    /// Advances the bound branch without force; there is no force option.
    async fn advance_non_force(&self, commit: &str) -> Result<(), &'static str>;
}

/// Publishes an already approved plan and returns the verified commit SHA.
///
/// The caller is responsible for a valid user grant and commit attribution.
/// A failed or ambiguous ref update is checked exactly once rather than
/// retried. Only observing the expected HEAD counts as success.
pub async fn publish<B: PublicationBackend>(
    backend: &B,
    plan: &Value,
    attributed_message: &str,
) -> Result<String, String> {
    let plan = normalize_plan(plan)?;
    let base = text(&plan, "base_sha")?;
    let (base_tree, old) = backend.checked_tree(base).await?;
    if !sha(&base_tree) {
        return Err("github_invalid_response".into());
    }
    let entries = tree_entries(&plan, &old)?;
    let tree = backend.create_tree(&base_tree, entries).await?;
    if !sha(&tree) || tree == base_tree {
        return Err("github_no_changes".into());
    }
    let commit = backend
        .create_commit(base, &tree, attributed_message)
        .await?;
    if !sha(&commit) {
        return Err("github_invalid_response".into());
    }
    if backend.head().await? != base {
        return Err("github_head_changed".into());
    }
    let result = backend.advance_non_force(&commit).await;
    let actual = backend
        .head()
        .await
        .map_err(|_| format!("github_push_unconfirmed:{commit}"))?;
    if actual != commit {
        return Err(match result {
            Ok(()) => format!("github_push_unconfirmed:{commit}"),
            Err(error) => format!("{error}:{commit}"),
        });
    }
    Ok(commit)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};
    use std::future::Future;
    use std::task::{Context, Poll, Waker};

    struct Fake {
        events: RefCell<Vec<&'static str>>,
        head_reads: Cell<usize>,
        changed: bool,
        advance_error: bool,
        applied: bool,
    }

    impl Fake {
        fn new() -> Self {
            Self {
                events: RefCell::new(Vec::new()),
                head_reads: Cell::new(0),
                changed: false,
                advance_error: false,
                applied: true,
            }
        }
    }

    impl PublicationBackend for Fake {
        async fn checked_tree(&self, base: &str) -> Result<(String, Vec<Value>), &'static str> {
            self.events.borrow_mut().push("checked_tree");
            assert_eq!(base, "a".repeat(40));
            let old = vec![json!({
                "path": "script.sh",
                "type": "blob",
                "mode": "100755",
                "sha": "e".repeat(40)
            })];
            Ok(("b".repeat(40), old))
        }

        async fn create_tree(
            &self,
            base_tree: &str,
            entries: Vec<Value>,
        ) -> Result<String, &'static str> {
            self.events.borrow_mut().push("create_tree");
            assert_eq!(base_tree, "b".repeat(40));
            assert_eq!(entries[0]["mode"], "100755");
            assert_eq!(entries[0]["content"], "new");
            Ok("c".repeat(40))
        }

        async fn create_commit(
            &self,
            parent: &str,
            tree: &str,
            message: &str,
        ) -> Result<String, &'static str> {
            self.events.borrow_mut().push("create_commit");
            assert_eq!(parent, "a".repeat(40));
            assert_eq!(tree, "c".repeat(40));
            assert_eq!(message, "attributed message");
            Ok("d".repeat(40))
        }

        async fn head(&self) -> Result<String, &'static str> {
            self.events.borrow_mut().push("head");
            let index = self.head_reads.get();
            self.head_reads.set(index + 1);
            let value = if index == 0 {
                if self.changed {
                    "f"
                } else {
                    "a"
                }
            } else if self.applied {
                "d"
            } else {
                "a"
            };
            Ok(value.repeat(40))
        }

        async fn advance_non_force(&self, commit: &str) -> Result<(), &'static str> {
            self.events.borrow_mut().push("advance_non_force");
            assert_eq!(commit, "d".repeat(40));
            if self.advance_error {
                Err("github_network_error")
            } else {
                Ok(())
            }
        }
    }

    fn plan() -> Value {
        json!({
            "base_sha": "a".repeat(40),
            "message": "Edit",
            "files": [{"path": "script.sh", "content": "new"}]
        })
    }

    // All fake futures are immediately ready; no runtime or live network needed.
    fn finish<T>(future: impl Future<Output = T>) -> T {
        let mut future = std::pin::pin!(future);
        let mut context = Context::from_waker(Waker::noop());
        match future.as_mut().poll(&mut context) {
            Poll::Ready(value) => value,
            Poll::Pending => panic!("fake transport unexpectedly pending"),
        }
    }

    #[test]
    fn verifies_head_after_one_non_force_update_even_if_acknowledgment_is_lost() {
        let mut backend = Fake::new();
        backend.advance_error = true;
        let result = finish(publish(&backend, &plan(), "attributed message"));
        assert_eq!(result, Ok("d".repeat(40)));
        assert_eq!(
            *backend.events.borrow(),
            [
                "checked_tree",
                "create_tree",
                "create_commit",
                "head",
                "advance_non_force",
                "head",
            ]
        );
    }

    #[test]
    fn concurrent_branch_change_never_advances_ref() {
        let mut backend = Fake::new();
        backend.changed = true;
        let result = finish(publish(&backend, &plan(), "attributed message"));
        assert_eq!(result, Err("github_head_changed".into()));
        assert!(!backend.events.borrow().contains(&"advance_non_force"));
    }

    #[test]
    fn unverified_commit_is_not_success_or_retried() {
        let mut backend = Fake::new();
        backend.applied = false;
        let result = finish(publish(&backend, &plan(), "attributed message"));
        assert_eq!(
            result,
            Err(format!("github_push_unconfirmed:{}", "d".repeat(40)))
        );
        let events = backend.events.borrow();
        assert_eq!(
            events
                .iter()
                .filter(|event| **event == "advance_non_force")
                .count(),
            1
        );
    }

    #[test]
    fn invalid_plan_and_unsupported_blobs_cannot_be_published() {
        let backend = Fake::new();
        let mut invalid = plan();
        invalid["files"][0]["path"] = json!("../escape");
        assert!(finish(publish(&backend, &invalid, "attributed message")).is_err());
        assert!(backend.events.borrow().is_empty());
        let old = vec![json!({"path": "link", "type": "blob", "mode": "120000"})];
        assert_eq!(
            previous_file(&old, "link"),
            Err("github_unsupported_file_type")
        );
        assert_eq!(
            previous_file(&old, "link/child"),
            Err("github_path_conflict")
        );
    }
}
