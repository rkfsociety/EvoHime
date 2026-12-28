//! Read-only inventory of native-registered ordinary project identities.
//! Called only after signed full-grant authentication. A Core registration is
//! not evidence of live Shell sidebar membership and cannot authorize dispatch.

use super::IpcBridge;
use rusqlite::Connection;
use serde_json::{json, Value};

const MAX_PROJECTS: usize = 64;

fn shell_project_id(value: &str) -> bool {
    value.strip_prefix("shell-project-").is_some_and(|digest| {
        digest.len() == 64
            && digest
                .bytes()
                .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
    })
}

/// The backend supplies an authenticated recheck of the exact full-grant revision.
/// Returns only Core native registration metadata, never a path or a live chat
/// list. Missing/moved directories are excluded; forgotten Shell projects may
/// still have a durable Core record, so this projection is not an admission gate.
pub(super) async fn project_inventory<F>(
    bridge: &IpcBridge,
    authorize: F,
) -> Result<Value, &'static str>
where
    F: Fn(&Connection) -> Result<(), &'static str>,
{
    let database = bridge.journal.database().lock().await;
    authorize(database.connection())?;
    let mut statement = database
        .connection()
        .prepare("SELECT id FROM projects WHERE id LIKE 'shell-project-%' ORDER BY id LIMIT 65")
        .map_err(|_| "storage_failed")?;
    let mut ids = statement
        .query_map([], |row| row.get::<_, String>(0))
        .map_err(|_| "storage_failed")?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| "storage_failed")?;
    let truncated = ids.len() > MAX_PROJECTS;
    ids.truncate(MAX_PROJECTS);
    let mut projects = Vec::new();
    for id in ids {
        if !shell_project_id(&id) {
            continue;
        }
        let Some(project) = database.get_project(&id).map_err(|_| "storage_failed")? else {
            continue;
        };
        let Ok(identity) = crate::typed_agent_handoff_contract::resolve_project_identity(&project)
        else {
            continue;
        };
        let label: String = identity
            .project_title
            .chars()
            .filter(|ch| !ch.is_control())
            .take(80)
            .collect();
        projects.push(json!({"project_id":identity.project_id,"label":label,"identity_digest":identity.identity_digest}));
    }
    Ok(json!({"schema_version":1,"projects":projects,"truncated":truncated}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_native_shell_registration_ids_are_eligible() {
        assert!(!shell_project_id("project-name"));
        assert!(!shell_project_id("shell-project-../../repo"));
        assert!(shell_project_id(&format!(
            "shell-project-{}",
            "a".repeat(64)
        )));
        assert!(!shell_project_id(&format!(
            "shell-project-{}",
            "A".repeat(64)
        )));
    }

    #[tokio::test]
    async fn inventory_rechecks_authorization_and_excludes_stale_or_generic_records() {
        let dir = tempfile::tempdir().unwrap();
        let good = dir.path().join("good");
        let stale = dir.path().join("stale");
        let generic = dir.path().join("generic");
        for path in [&good, &stale, &generic] {
            std::fs::create_dir(path).unwrap();
        }
        let journal = crate::EventJournal::open(&dir.path().join("events.db")).unwrap();
        let good_path = good.to_str().unwrap();
        let stale_path = stale.to_str().unwrap();
        let good_id = format!(
            "shell-project-{}",
            crate::task_memory::project_scope_id(good_path)
        );
        let stale_id = format!(
            "shell-project-{}",
            crate::task_memory::project_scope_id(stale_path)
        );
        {
            let database = journal.database().lock().await;
            for (id, path, title) in [
                (&good_id, good_path, "Available"),
                (&stale_id, stale_path, "Missing"),
            ] {
                let request =
                    serde_json::from_value(json!({"title":title,"workspace_path":path})).unwrap();
                crate::typed_agent_handoff_contract::register_shell_project(
                    &database, id, 0, request,
                )
                .unwrap();
            }
            database
                .create_project("generic-id", "Not native", generic.to_str().unwrap(), None)
                .unwrap();
        }
        std::fs::remove_dir(&stale).unwrap();
        let bridge = IpcBridge::new(journal);
        assert_eq!(
            project_inventory(&bridge, |_| Err("permission_denied")).await,
            Err("permission_denied")
        );
        let result = project_inventory(&bridge, |_| Ok(())).await.unwrap();
        let projects = result["projects"].as_array().unwrap();
        assert_eq!(projects.len(), 1);
        assert_eq!(projects[0]["project_id"].as_str(), Some(good_id.as_str()));
        assert_eq!(projects[0]["label"], "Available");
        assert_eq!(projects[0]["identity_digest"].as_str().unwrap().len(), 64);
        assert!(!result.to_string().contains(good_path));
        assert!(!result.to_string().contains(stale_path));
        assert!(!result.to_string().contains("generic-id"));
    }
}
