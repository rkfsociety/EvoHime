//! Typed admission boundary for local inference scheduling.
//!
//! The checkout has no versioned inference-stream adapter. Consequently this
//! module models durable intent and fail-closed admission, but never starts a
//! worker or reports measured execution.

use serde::{Deserialize, Serialize};

/// Current serialized scheduler contract version.
pub const SCHEMA_VERSION: u32 = 1;
/// Maximum UTF-8 byte length of a scheduler identifier.
pub const MAX_SCHEDULER_ID_BYTES: usize = 128;

/// Lifecycle or admission state of a local inference scheduler contract.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SchedulerStatus {
    /// Contract has been created but is not enabled.
    Draft,
    /// Contract is enabled for admission when an adapter is available.
    Active,
    /// Contract was replaced by a newer revision.
    Superseded,
    /// Contract failed validation.
    Invalid,
    /// No compatible inference adapter is currently available.
    Unavailable,
}

/// Versioned scheduler intent; this contract does not represent measured execution.
///
/// ```
/// use evohime_model_router::local_inference_scheduler::{SchedulerContract, SchedulerStatus, SCHEMA_VERSION};
/// let contract = SchedulerContract {
///     schema_version: SCHEMA_VERSION,
///     scheduler_id: "local-default".into(),
///     revision: 1,
///     priority: 10,
///     status: SchedulerStatus::Active,
///     contract_hash: "sha256:contract".into(),
/// };
/// assert!(contract.validate().is_ok());
/// assert_eq!(contract.admission_status(false), SchedulerStatus::Unavailable);
/// assert_eq!(contract.admission_status(true), SchedulerStatus::Active);
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SchedulerContract {
    /// Serialized schema version; must equal [`SCHEMA_VERSION`].
    pub schema_version: u32,
    /// Stable scheduler identifier, bounded by [`MAX_SCHEDULER_ID_BYTES`].
    pub scheduler_id: String,
    /// Positive revision used to order scheduler contract updates.
    pub revision: u64,
    /// Relative admission priority, with the meaning defined by the scheduler.
    pub priority: u8,
    /// Desired lifecycle state.
    pub status: SchedulerStatus,
    /// Digest of the canonical scheduler contract.
    pub contract_hash: String,
}

impl SchedulerContract {
    /// Validates the schema version, identifier, revision, and contract hash.
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.schema_version != SCHEMA_VERSION {
            return Err("unsupported_schema_version");
        }
        if self.scheduler_id.is_empty() || self.scheduler_id.len() > MAX_SCHEDULER_ID_BYTES {
            return Err("invalid_scheduler_id");
        }
        if self.revision == 0 || self.contract_hash.is_empty() {
            return Err("invalid_revision_or_hash");
        }
        Ok(())
    }

    /// Fails closed when the inference adapter is unavailable.
    pub const fn admission_status(&self, inference_adapter_available: bool) -> SchedulerStatus {
        if !inference_adapter_available {
            SchedulerStatus::Unavailable
        } else {
            self.status
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{SchedulerContract, SchedulerStatus, MAX_SCHEDULER_ID_BYTES, SCHEMA_VERSION};

    fn valid_contract() -> SchedulerContract {
        SchedulerContract {
            schema_version: SCHEMA_VERSION,
            scheduler_id: "local-default".into(),
            revision: 1,
            priority: 10,
            status: SchedulerStatus::Active,
            contract_hash: "sha256:contract".into(),
        }
    }

    #[test]
    fn rejects_unsupported_schema_and_invalid_identity_fields() {
        let mut contract = valid_contract();
        contract.schema_version += 1;
        assert_eq!(contract.validate(), Err("unsupported_schema_version"));

        let mut contract = valid_contract();
        contract.scheduler_id.clear();
        assert_eq!(contract.validate(), Err("invalid_scheduler_id"));

        let mut contract = valid_contract();
        contract.scheduler_id = "x".repeat(MAX_SCHEDULER_ID_BYTES + 1);
        assert_eq!(contract.validate(), Err("invalid_scheduler_id"));
    }

    #[test]
    fn rejects_zero_revision_and_missing_hash() {
        let mut contract = valid_contract();
        contract.revision = 0;
        assert_eq!(contract.validate(), Err("invalid_revision_or_hash"));

        let mut contract = valid_contract();
        contract.contract_hash.clear();
        assert_eq!(contract.validate(), Err("invalid_revision_or_hash"));
    }

    #[test]
    fn adapter_gate_is_fail_closed_without_overwriting_desired_status() {
        let mut contract = valid_contract();
        assert_eq!(
            contract.admission_status(false),
            SchedulerStatus::Unavailable
        );
        assert_eq!(contract.status, SchedulerStatus::Active);
        assert_eq!(contract.admission_status(true), SchedulerStatus::Active);

        contract.status = SchedulerStatus::Draft;
        assert_eq!(contract.admission_status(true), SchedulerStatus::Draft);
    }

    #[test]
    fn serialized_status_uses_stable_snake_case_values() {
        let encoded = serde_json::to_string(&SchedulerStatus::Unavailable).unwrap();
        assert_eq!(encoded, "\"unavailable\"");
        assert_eq!(
            serde_json::from_str::<SchedulerStatus>(&encoded).unwrap(),
            SchedulerStatus::Unavailable
        );
    }
}
