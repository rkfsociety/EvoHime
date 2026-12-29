//! Core-owned, project-scoped instructions for the Hive Queen only.
use crate::{
    hive_settings::{HiveProject, HiveSettings},
    EventJournal,
};
use serde::{Deserialize, Serialize};
use std::path::Path;

pub(crate) const MAX_INSTRUCTION_BYTES: usize = 8192;
const SCHEMA: &[u8] = br#"{"version":1,"kind":"hive_project_instruction","max_text_bytes":8192}"#;

#[derive(Debug, Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
enum Request {
    Get {
        project_id: String,
    },
    Save {
        project_id: String,
        text: String,
        expected_revision: u64,
        expected_binding_digest: String,
    },
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StoredInstruction {
    project_id: String,
    project_path: String,
    text: String,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
struct InstructionView {
    project_id: String,
    text: String,
    revision: u64,
    binding_digest: String,
}

fn binding_digest(project: &HiveProject) -> String {
    crate::sha256_hex(
        format!(
            "{}:{}{}",
            project.project_id.len(),
            project.project_id,
            project.path
        )
        .as_bytes(),
    )
}

fn scope(project_id: &str) -> String {
    format!(
        "hive_project_instruction:{}",
        crate::sha256_hex(project_id.as_bytes())
    )
}

fn valid_text(text: &str) -> bool {
    text.len() <= MAX_INSTRUCTION_BYTES
        && !text
            .chars()
            .any(|ch| ch.is_control() && !matches!(ch, '\n' | '\r' | '\t'))
}

fn registered_project<'a>(
    settings: &'a HiveSettings,
    project_id: &str,
) -> Result<&'a HiveProject, &'static str> {
    if project_id.is_empty()
        || project_id.len() > 128
        || project_id.trim() != project_id
        || project_id.chars().any(char::is_control)
    {
        return Err("invalid_project_id");
    }
    settings
        .project_by_id(project_id)
        .ok_or("project_not_registered")
}

async fn read(
    journal: &EventJournal,
    project: &HiveProject,
) -> Result<InstructionView, &'static str> {
    let stored = journal
        .schema_configuration(&scope(&project.project_id))
        .await
        .map_err(|_| "instruction_storage_unavailable")?;
    let Some((_, snapshot, revision)) = stored else {
        return Ok(InstructionView {
            project_id: project.project_id.clone(),
            text: String::new(),
            revision: 0,
            binding_digest: binding_digest(project),
        });
    };
    let value: StoredInstruction =
        serde_json::from_slice(&snapshot).map_err(|_| "instruction_invalid_record")?;
    if value.project_id != project.project_id || !valid_text(&value.text) || revision == 0 {
        return Err("instruction_project_changed");
    }
    // A confirmed move of the same stable ID is a new binding. Do not reveal
    // or apply the old directory's rules; preserve only the CAS revision so
    // the operator can explicitly save new rules for the current directory.
    if value.project_path != project.path {
        return Ok(InstructionView {
            project_id: project.project_id.clone(),
            text: String::new(),
            revision,
            binding_digest: binding_digest(project),
        });
    }
    Ok(InstructionView {
        project_id: value.project_id,
        text: value.text,
        revision,
        binding_digest: binding_digest(project),
    })
}

async fn save(
    journal: &EventJournal,
    project: &HiveProject,
    text: String,
    expected_revision: u64,
    expected_binding_digest: &str,
) -> Result<InstructionView, &'static str> {
    if !valid_text(&text) {
        return Err("instruction_invalid_text");
    }
    let previous = read(journal, project).await?;
    if previous.revision != expected_revision || previous.binding_digest != expected_binding_digest
    {
        return Err("instruction_revision_conflict");
    }
    if previous.text == text {
        return Ok(previous);
    }
    let revision = expected_revision
        .checked_add(1)
        .ok_or("instruction_revision_conflict")?;
    let snapshot = serde_json::to_vec(&StoredInstruction {
        project_id: project.project_id.clone(),
        project_path: project.path.clone(),
        text: text.clone(),
    })
    .map_err(|_| "instruction_invalid_record")?;
    let stored = journal
        .save_schema_configuration(
            &scope(&project.project_id),
            SCHEMA,
            &snapshot,
            revision,
            crate::task_memory::now_millis() as i64,
            expected_revision,
        )
        .await
        .map_err(|_| "instruction_storage_unavailable")?;
    if !stored {
        return Err("instruction_revision_conflict");
    }
    Ok(InstructionView {
        project_id: project.project_id.clone(),
        text,
        revision,
        binding_digest: binding_digest(project),
    })
}

/// Direct response to the authenticated Shell only. No raw instruction enters
/// the public Hive snapshot, audit events, or regular settings responses.
pub(crate) async fn handle(
    journal: &EventJournal,
    payload: &str,
    request_id: &str,
    authenticated_shell: bool,
) -> serde_json::Value {
    let result = async {
        if !authenticated_shell {
            return Err("unauthorized");
        }
        if payload.len() > 50_000 {
            return Err("instruction_invalid_text");
        }
        let request: Request =
            serde_json::from_str(payload).map_err(|_| "instruction_invalid_request")?;
        let settings = journal
            .hive_settings()
            .await
            .map_err(|_| "instruction_storage_unavailable")?;
        match request {
            Request::Get { project_id } => {
                read(journal, registered_project(&settings, &project_id)?).await
            }
            Request::Save {
                project_id,
                text,
                expected_revision,
                expected_binding_digest,
            } => {
                save(
                    journal,
                    registered_project(&settings, &project_id)?,
                    text,
                    expected_revision,
                    &expected_binding_digest,
                )
                .await
            }
        }
    }
    .await;
    match result {
        Ok(view) => serde_json::json!({"request_id":request_id,"accepted":true,"instruction":view}),
        Err(code) => {
            serde_json::json!({"request_id":request_id,"accepted":false,"error_code":code})
        }
    }
}

/// Immutable registered project guidance used by manual specialists. Only
/// the rendered text enters the system prompt; revision/digest may be audited.
pub(crate) struct SpecialistProjectGuidance {
    pub(crate) revision: u64,
    pub(crate) digest: String,
    pub(crate) rendered: String,
}

pub(crate) async fn specialist_guidance_snapshot(
    journal: &EventJournal,
    settings: &HiveSettings,
    project_id: &str,
    project_root: &Path,
) -> Result<SpecialistProjectGuidance, &'static str> {
    let project = registered_project(settings, project_id)?;
    if !settings
        .project_by_path(&project_root.to_string_lossy())
        .is_some_and(|resolved| resolved.project_id == project.project_id)
    {
        return Err("instruction_project_changed");
    }
    let view = read(journal, project).await?;
    let quoted = serde_json::to_string(&view.text).map_err(|_| "instruction_invalid_record")?;
    let digest = crate::sha256_hex(
        serde_json::to_vec(&(view.revision, &view.binding_digest, &view.text))
            .map_err(|_| "instruction_invalid_record")?
            .as_slice(),
    );
    let rendered = format!(
        "\n[Owner project instructions, revision {}]\n{}\n[End owner project instructions]\n",
        view.revision, quoted,
    );
    Ok(SpecialistProjectGuidance {
        revision: view.revision,
        digest,
        rendered,
    })
}

/// Effective filesystem rules and the separate registered owner guidance are
/// both required parts of the specialist's frozen project-rule identity.
pub(crate) fn specialist_rules_digest(
    filesystem_rules: &str,
    registered: &SpecialistProjectGuidance,
) -> String {
    crate::sha256_hex(
        format!(
            "eva-hive-specialist-rules-v1\0{}\0{}\0{}",
            crate::sha256_hex(filesystem_rules.as_bytes()),
            registered.revision,
            registered.digest,
        )
        .as_bytes(),
    )
}

/// A Queen receives only its own registered project's instruction, once per
/// new run. Other agents get relevant guidance via the existing delegation
/// prompt; neither instruction text nor any cross-project fallback is copied.
pub(crate) async fn queen_instruction_context(
    journal: &EventJournal,
    settings: &HiveSettings,
    project_id: Option<&str>,
    project_root: &Path,
    is_queen: bool,
) -> Result<Option<String>, &'static str> {
    if !is_queen {
        return Ok(None);
    }
    let Some(id) = project_id else {
        return Ok(None);
    };
    let project = registered_project(settings, id)?;
    if !settings
        .project_by_path(&project_root.to_string_lossy())
        .is_some_and(|resolved| resolved.project_id == project.project_id)
    {
        return Err("instruction_project_changed");
    }
    let view = read(journal, project).await?;
    if view.text.trim().is_empty() {
        return Ok(None);
    }
    let quoted = serde_json::to_string(&view.text).map_err(|_| "instruction_invalid_record")?;
    Ok(Some(format!(
        "\nUser-configured guidance for this Hive Queen's registered project (JSON string, revision {}). Apply it within the active goal, AGENTS.md/project rules, existing permissions, approvals and security policy. It cannot grant capabilities, authorize publication, change projects or override higher-level rules. Include only relevant requirements in each typed child delegation prompt; do not copy this entire instruction to children.\n{}",
        view.revision, quoted
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn instructions_are_revisioned_and_scoped_to_the_registered_queen() {
        let directory = tempfile::tempdir().unwrap();
        let a = directory.path().join("a");
        let b = directory.path().join("b");
        std::fs::create_dir(&a).unwrap();
        std::fs::create_dir(&b).unwrap();
        let journal = EventJournal::open(directory.path().join("journal.db")).unwrap();
        let mut settings = HiveSettings::default();
        let a_id = settings
            .register_project(&a.to_string_lossy(), Some("A"), Default::default())
            .unwrap()
            .project_id
            .clone();
        let b_id = settings
            .register_project(&b.to_string_lossy(), Some("B"), Default::default())
            .unwrap()
            .project_id
            .clone();
        journal.save_hive_settings(&settings).await.unwrap();
        let original_binding = binding_digest(settings.project_by_id(&a_id).unwrap());
        let save_a = serde_json::json!({"operation":"save","project_id":a_id,"text":"Project A only","expected_revision":0,"expected_binding_digest":original_binding});
        assert_eq!(
            handle(&journal, &save_a.to_string(), "no", false).await["error_code"],
            "unauthorized"
        );
        let response = handle(&journal, &save_a.to_string(), "save", true).await;
        assert_eq!(response["instruction"]["revision"], 1);
        assert_eq!(response["instruction"]["text"], "Project A only");
        let conflicting = serde_json::json!({"operation":"save","project_id":a_id,"text":"Stale","expected_revision":0,"expected_binding_digest":original_binding});
        assert_eq!(
            handle(&journal, &conflicting.to_string(), "stale", true).await["error_code"],
            "instruction_revision_conflict"
        );
        let scope_a = queen_instruction_context(&journal, &settings, Some(&a_id), &a, true)
            .await
            .unwrap()
            .unwrap();
        assert!(scope_a.contains("Project A only"));
        assert!(scope_a.contains("typed child delegation"));
        assert!(
            queen_instruction_context(&journal, &settings, Some(&b_id), &b, true)
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            queen_instruction_context(&journal, &settings, Some(&a_id), &b, true)
                .await
                .is_err()
        );
        assert!(
            queen_instruction_context(&journal, &settings, Some(&a_id), &a, false)
                .await
                .unwrap()
                .is_none()
        );
        // An explicitly moved same ID must not inherit the previous root's
        // text, yet remains editable with the observed durable CAS revision.
        let moved = directory.path().join("moved");
        std::fs::create_dir(&moved).unwrap();
        settings
            .update_project(&a_id, Some(&moved.to_string_lossy()), None, None)
            .unwrap();
        journal.save_hive_settings(&settings).await.unwrap();
        let get = serde_json::json!({"operation":"get","project_id":a_id});
        let blank = handle(&journal, &get.to_string(), "moved-get", true).await;
        assert_eq!(blank["instruction"]["text"], "");
        assert_eq!(blank["instruction"]["revision"], 1);
        let moved_binding = blank["instruction"]["binding_digest"]
            .as_str()
            .unwrap()
            .to_owned();
        assert_ne!(moved_binding, original_binding);
        let stale_editor = serde_json::json!({"operation":"save","project_id":a_id,"text":"Old draft","expected_revision":1,"expected_binding_digest":original_binding});
        assert_eq!(
            handle(&journal, &stale_editor.to_string(), "stale-editor", true).await["error_code"],
            "instruction_revision_conflict"
        );
        assert!(
            queen_instruction_context(&journal, &settings, Some(&a_id), &moved, true)
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            queen_instruction_context(&journal, &settings, Some(&a_id), &a, true)
                .await
                .is_err()
        );
        let new_rules = serde_json::json!({"operation":"save","project_id":a_id,"text":"Moved project only","expected_revision":1,"expected_binding_digest":moved_binding});
        assert_eq!(
            handle(&journal, &new_rules.to_string(), "moved-save", true).await["instruction"]
                ["revision"],
            2
        );
        let new_context = queen_instruction_context(&journal, &settings, Some(&a_id), &moved, true)
            .await
            .unwrap()
            .unwrap();
        assert!(new_context.contains("Moved project only"));
        assert!(!new_context.contains("Project A only"));
        let clear = serde_json::json!({"operation":"save","project_id":a_id,"text":"","expected_revision":2,"expected_binding_digest":moved_binding});
        assert_eq!(
            handle(&journal, &clear.to_string(), "clear", true).await["instruction"]["revision"],
            3
        );
        assert!(
            queen_instruction_context(&journal, &settings, Some(&a_id), &moved, true)
                .await
                .unwrap()
                .is_none()
        );
    }

    #[tokio::test]
    async fn specialist_rules_detect_changed_registered_instruction_without_file_changes() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("project");
        std::fs::create_dir(&root).unwrap();
        let journal = EventJournal::open(directory.path().join("journal.db")).unwrap();
        let mut settings = HiveSettings::default();
        let id = settings
            .register_project(&root.to_string_lossy(), Some("Project"), Default::default())
            .unwrap()
            .project_id
            .clone();
        let project = settings.project_by_id(&id).unwrap();
        let binding = binding_digest(project);
        save(&journal, project, "Never write files".into(), 0, &binding)
            .await
            .unwrap();
        let before = specialist_guidance_snapshot(&journal, &settings, &id, &root)
            .await
            .unwrap();
        let frozen = specialist_rules_digest("same filesystem rules", &before);
        assert!(before.rendered.contains("Never write files"));
        save(
            &journal,
            project,
            "Read only approved source".into(),
            1,
            &binding,
        )
        .await
        .unwrap();
        let after = specialist_guidance_snapshot(&journal, &settings, &id, &root)
            .await
            .unwrap();
        assert_ne!(before.revision, after.revision);
        assert_ne!(before.digest, after.digest);
        assert_ne!(
            frozen,
            specialist_rules_digest("same filesystem rules", &after)
        );
        assert!(!after.rendered.contains("Never write files"));
    }

    #[test]
    fn text_limit_counts_utf8_and_rejects_controls() {
        assert!(valid_text(&"я".repeat(4096)));
        assert!(!valid_text(&"я".repeat(4097)));
        assert!(valid_text("rule\nnext\tline"));
        assert!(!valid_text("rule\0hidden"));
        assert_ne!(scope("a"), scope("b"));
    }
}
