//! Thin SQLite facade over the workflow package contract.
//!
//! Pure package logic lives in the isolated `workflow-engine` service crate
//! and is re-exported here transitionally; only the persistence-coupled
//! commit/rebind entry points stay in the Core.

use evohime_local_storage::{workflow_package_store, LocalDatabase};
use std::path::Path;

pub use evohime_workflow::workflow_package::*;

/// Validates, rebinds credential slots and durably stores the binding.
pub fn persist_rebind(
    database: &LocalDatabase,
    package: &WorkflowPackage,
    slot_id: &str,
    local_credential_reference: &str,
    now_ms: i64,
) -> Result<serde_json::Value, WorkflowPackageError> {
    let result = rebind_package(package, slot_id, local_credential_reference)?;
    workflow_package_store::save_binding(
        database.connection(),
        &package.content_hash,
        slot_id,
        local_credential_reference,
        now_ms,
    )
    .map_err(|error| WorkflowPackageError::Io(error.to_string()))?;
    Ok(result)
}

/// Commits only metadata. The source package stays outside SQLite and is
/// re-read/revalidated on every import attempt.
pub fn commit_import(
    database: &LocalDatabase,
    source_path: &Path,
    package: &WorkflowPackage,
    idempotency_key: &str,
    now_ms: i64,
) -> Result<workflow_package_store::PackageImportRecord, WorkflowPackageError> {
    validate_import(package)?;
    bounded("idempotency_key", idempotency_key, MAX_ID_CHARS, true)?;
    let source_path = validate_package_path(source_path)?;
    let source_package = read_package(&source_path)?;
    if source_package.content_hash != package.content_hash {
        return Err(WorkflowPackageError::SourceMismatch);
    }
    if let Some(existing) =
        workflow_package_store::find_committed_by_hash(database.connection(), &package.content_hash)
            .map_err(|error| WorkflowPackageError::Io(error.to_string()))?
    {
        return Ok(existing);
    }
    let record = workflow_package_store::PackageImportRecord {
        import_id: uuid::Uuid::new_v4().to_string(),
        package_hash: package.content_hash.clone(),
        source_fingerprint: source_fingerprint(&source_path),
        local_workflow_id: format!("{}-imported", package.workflow_id),
        local_workflow_version: package.workflow_version,
        phase: workflow_package_store::ImportPhase::Pending,
        provenance_json: serde_json::to_string(&package.provenance)
            .map_err(|error| WorkflowPackageError::Json(error.to_string()))?,
        redaction_summary_json: serde_json::json!({"credential_slots": package.credential_slots.len()})
            .to_string(),
        updated_at_ms: now_ms,
    };
    workflow_package_store::insert_pending(database.connection(), &record)
        .map_err(|error| WorkflowPackageError::Io(error.to_string()))?;
    workflow_package_store::finish(
        database.connection(),
        &record.import_id,
        workflow_package_store::ImportPhase::Committed,
        now_ms,
    )
    .map_err(|error| WorkflowPackageError::Io(error.to_string()))?;
    Ok(workflow_package_store::PackageImportRecord {
        phase: workflow_package_store::ImportPhase::Committed,
        ..record
    })
}
