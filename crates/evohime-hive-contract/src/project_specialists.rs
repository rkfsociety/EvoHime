//! Typed, project-scoped manual specialist bindings and immutable assignment evidence.
//!
//! This module validates shape and equality against trusted Core inputs. It does
//! not load project paths, choose credentials, grant tools, check live catalog
//! availability, reserve slots, or dispatch models. Those remain Core-owned.

use crate::settings::HiveExecutionBackend;
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Version of these additive contracts; existing profile/agent hashes are unchanged.
pub const CONTRACT_VERSION: u32 = 1;
/// Maximum byte length of an opaque identifier.
pub const MAX_ID_BYTES: usize = 128;
/// Maximum byte length of a canonical stored role profile identifier.
pub const MAX_PROFILE_ID_BYTES: usize = 96;
/// Maximum byte length of a model identifier.
pub const MAX_MODEL_BYTES: usize = 256;
/// Maximum byte length of a backend-specific reasoning effort identifier.
pub const MAX_EFFORT_BYTES: usize = 64;
/// Maximum byte length of specialist instructions (UTF-8, no truncation).
pub const MAX_TEXT_BYTES: usize = 8 * 1024;
/// Length of a canonical lowercase SHA-256 digest in hexadecimal.
pub const HASH_BYTES: usize = 64;

/// Validation failure without echoing untrusted input.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ContractValidationError {
    /// An unsupported serialized contract version was supplied.
    #[error("unsupported project specialist schema version {0}")]
    UnsupportedVersion(u32),
    /// An input field failed structural validation.
    #[error("invalid project specialist field: {0}")]
    Invalid(&'static str),
    /// An identity, revision, or resolved setting disagrees with trusted input.
    #[error("project specialist binding mismatch: {0}")]
    Mismatch(&'static str),
}

fn version(value: u32) -> Result<(), ContractValidationError> {
    if value != CONTRACT_VERSION {
        return Err(ContractValidationError::UnsupportedVersion(value));
    }
    Ok(())
}

fn id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_ID_BYTES
        && value.as_bytes()[0].is_ascii_alphanumeric()
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':'))
}

fn stored_revision(value: u64) -> bool {
    (1..=i64::MAX as u64).contains(&value)
}

fn hash(value: &str) -> bool {
    value.len() == HASH_BYTES
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}

fn role_slug(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_EFFORT_BYTES
        && value
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && value.as_bytes()[0].is_ascii_alphanumeric()
        && value.as_bytes()[value.len() - 1].is_ascii_alphanumeric()
}

fn model_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_MODEL_BYTES
        && value.as_bytes()[0].is_ascii_alphanumeric()
        && !value.contains("://")
        && !(value.as_bytes().get(1) == Some(&b':') && value.as_bytes().get(2) == Some(&b'/'))
        && value.split('/').all(|part| {
            !part.is_empty()
                && part != "."
                && part != ".."
                && part.bytes().all(|b| {
                    b.is_ascii_alphanumeric()
                        || matches!(b, b'-' | b'_' | b'.' | b':' | b'@' | b'+')
                })
        })
}

fn effort_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_EFFORT_BYTES
        && value.as_bytes()[0].is_ascii_alphanumeric()
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

/// Lifecycle of a manually registered membership, not the current run's state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MembershipState {
    /// Eligible for new assignments, subject to current Core policy.
    Active,
    /// Temporarily ineligible; history and stable identity are retained.
    Paused,
    /// Reversibly excluded from new assignments; history and identity retained.
    /// Storage keeps the canonical agent paused, not terminally retired.
    Archived,
}

/// Model choice within the selected route. Inheritance is explicit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ModelSelection {
    /// Use the trusted configured model of this route.
    Inherit,
    /// Select an exact model, subject to the live catalog and owner policy.
    Pinned {
        /// Exact backend model identifier; syntax is not catalog authorization.
        model: String,
    },
}

impl ModelSelection {
    /// Validates explicit model syntax without approving any provider call.
    pub fn validate(&self) -> Result<(), ContractValidationError> {
        if matches!(self, Self::Pinned { model } if !model_id(model)) {
            return Err(ContractValidationError::Invalid("model"));
        }
        Ok(())
    }
}

/// Reasoning effort selection. Backend-specific supported values are checked by Core.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ReasoningPolicy {
    /// Use the trusted configured effort (which may be the backend default).
    Inherit,
    /// Select an explicit backend-specific effort.
    Pinned {
        /// Exact bounded effort identifier.
        effort: String,
    },
}

impl ReasoningPolicy {
    /// Validates explicit effort syntax; Core decides backend support.
    pub fn validate(&self) -> Result<(), ContractValidationError> {
        if matches!(self, Self::Pinned { effort } if !effort_id(effort)) {
            return Err(ContractValidationError::Invalid("reasoning_effort"));
        }
        Ok(())
    }
}

/// A secret-free identity of one configured route, not a routing authorization.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelRouteRef {
    /// Existing Hive execution backend.
    pub backend: HiveExecutionBackend,
    /// Opaque configured route identifier, never a URL, endpoint, or path.
    pub route_ref: String,
    /// Gateway provider kind; absent for the Codex backend.
    pub provider: Option<String>,
    /// Configured gateway vendor profile, if applicable; absent for Codex.
    pub provider_profile: Option<String>,
}

impl ModelRouteRef {
    /// Checks identifier syntax and backend/provider coherence, not availability.
    pub fn validate(&self) -> Result<(), ContractValidationError> {
        if !id(&self.route_ref)
            || self.provider.as_deref().is_some_and(|v| !id(v))
            || self.provider_profile.as_deref().is_some_and(|v| !id(v))
            || match self.backend {
                HiveExecutionBackend::ModelGateway => self.provider.is_none(),
                HiveExecutionBackend::CodexCli => {
                    self.provider.is_some() || self.provider_profile.is_some()
                }
            }
        {
            return Err(ContractValidationError::Invalid("route"));
        }
        Ok(())
    }
}

/// Manual model policy; never changes the global Hive defaults or credentials.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ModelPolicy {
    /// Inherit the trusted current Hive route, model and effort.
    Inherit,
    /// Pin one route with independent explicit model/effort choices.
    Pinned {
        /// Exact owner-configured route.
        route: ModelRouteRef,
        /// Model selection within that route.
        model: ModelSelection,
        /// Reasoning selection within that route.
        reasoning_effort: ReasoningPolicy,
    },
}

impl ModelPolicy {
    /// Validates structural syntax, not the live provider's model catalog.
    pub fn validate(&self) -> Result<(), ContractValidationError> {
        if let Self::Pinned {
            route,
            model,
            reasoning_effort,
        } = self
        {
            route.validate()?;
            model.validate()?;
            reasoning_effort.validate()?;
        }
        Ok(())
    }

    /// Resolves only against the exact trusted configured route defaults.
    ///
    /// For an inherited policy the caller supplies the currently authorized Hive
    /// defaults. For a pinned policy it supplies defaults of that exact route,
    /// never a replacement route. Core still validates catalog, cost/access
    /// policy, quota and a current route generation before admitting the task.
    pub fn resolve(
        &self,
        defaults: &ResolvedModelConfig,
    ) -> Result<ResolvedModelConfig, ContractValidationError> {
        self.validate()?;
        defaults.validate()?;
        let mut resolved = defaults.clone();
        if let Self::Pinned {
            route,
            model,
            reasoning_effort,
        } = self
        {
            if route != &defaults.route {
                return Err(ContractValidationError::Mismatch("route"));
            }
            if let ModelSelection::Pinned { model } = model {
                resolved.model = model.clone();
            }
            if let ReasoningPolicy::Pinned { effort } = reasoning_effort {
                resolved.reasoning_effort = Some(effort.clone());
            }
        }
        resolved.validate()?;
        Ok(resolved)
    }
}

/// Exact intended tuple resolved at admission; no implicit model substitution.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResolvedModelConfig {
    /// Exact resolved configured route.
    pub route: ModelRouteRef,
    /// Nonempty exact model identifier.
    pub model: String,
    /// Resolved effort; None explicitly means the backend's default, not unknown.
    pub reasoning_effort: Option<String>,
}

impl ResolvedModelConfig {
    /// Validates the exact resolved tuple.
    pub fn validate(&self) -> Result<(), ContractValidationError> {
        self.route.validate()?;
        if !model_id(&self.model) {
            return Err(ContractValidationError::Invalid("model"));
        }
        if self
            .reasoning_effort
            .as_deref()
            .is_some_and(|v| !effort_id(v))
        {
            return Err(ContractValidationError::Invalid("reasoning_effort"));
        }
        Ok(())
    }
}

/// Version-pinned manual project membership of an existing persistent agent.
///
/// A membership is manual by construction of its separate owner-authorized
/// registry. Legacy transient agents are not converted by deserializing this DTO.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectSpecialistMembership {
    /// Version of this membership contract.
    pub schema_version: u32,
    /// Exact registered project ID (never a worktree path).
    pub project_id: String,
    /// Digest of the trusted registered project binding, including its canonical root.
    pub project_binding_digest: String,
    /// Stable existing PersistentAgent ID, independent of display name or role.
    pub specialist_id: String,
    /// Monotonically increasing membership revision.
    pub binding_revision: u64,
    /// Pinned revision of that agent.
    pub agent_revision: u64,
    /// Canonical existing agent digest at that revision.
    pub agent_hash: String,
    /// Exact existing AgentRoleProfile ID.
    pub profile_id: String,
    /// Pinned revision of the role profile.
    pub profile_revision: u64,
    /// Canonical existing role profile digest at that revision.
    pub profile_hash: String,
    /// Canonical owner-defined role slug, not the display name.
    pub role_slug: String,
    /// Rank 1 through 100 inclusive; 1 is highest, ties by stable specialist ID.
    pub priority: u8,
    /// Lifecycle of this membership.
    pub state: MembershipState,
    /// Explicit inherited or pinned model policy.
    pub model_policy: ModelPolicy,
}

/// Independently verified Core references, never accepted from an untrusted
/// projection or persisted as an additional registry.
#[derive(Debug, Clone, Copy)]
pub struct TrustedMembershipRefs<'a> {
    /// Current exact registered project ID.
    pub project_id: &'a str,
    /// Current trusted project binding digest.
    pub project_binding_digest: &'a str,
    /// Existing stable agent ID.
    pub specialist_id: &'a str,
    /// Verified agent revision.
    pub agent_revision: u64,
    /// Recomputed canonical agent digest.
    pub agent_hash: &'a str,
    /// Exact profile ID from the independently validated agent reference.
    pub profile_id: &'a str,
    /// Independently loaded profile revision.
    pub profile_revision: u64,
    /// Recomputed canonical profile digest.
    pub profile_hash: &'a str,
}

impl ProjectSpecialistMembership {
    /// Validates membership metadata without claiming project authorization.
    pub fn validate(&self) -> Result<(), ContractValidationError> {
        version(self.schema_version)?;
        if !id(&self.project_id)
            || !hash(&self.project_binding_digest)
            || !id(&self.specialist_id)
            || !id(&self.profile_id)
            || self.profile_id.len() > MAX_PROFILE_ID_BYTES
            || !stored_revision(self.binding_revision)
            || !stored_revision(self.agent_revision)
            || !stored_revision(self.profile_revision)
            || !hash(&self.agent_hash)
            || !hash(&self.profile_hash)
            || !role_slug(&self.role_slug)
            || !(1..=100).contains(&self.priority)
        {
            return Err(ContractValidationError::Invalid("membership"));
        }
        self.model_policy.validate()
    }

    /// Requires exact equality with the trusted project, agent and profile.
    pub fn validate_against(
        &self,
        expected: &TrustedMembershipRefs<'_>,
    ) -> Result<(), ContractValidationError> {
        self.validate()?;
        if self.project_id != expected.project_id
            || self.project_binding_digest != expected.project_binding_digest
        {
            return Err(ContractValidationError::Mismatch("project"));
        }
        if self.specialist_id != expected.specialist_id
            || self.agent_revision != expected.agent_revision
            || self.agent_hash != expected.agent_hash
        {
            return Err(ContractValidationError::Mismatch("agent"));
        }
        if self.profile_id != expected.profile_id
            || self.profile_revision != expected.profile_revision
            || self.profile_hash != expected.profile_hash
        {
            return Err(ContractValidationError::Mismatch("profile"));
        }
        Ok(())
    }
}

/// Immutable intended assignment binding. It deliberately contains no actual
/// execution results, prompts, raw instructions, workspace paths or credentials.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SpecialistAssignmentPin {
    /// Version of this assignment contract.
    pub schema_version: u32,
    /// Durable unique assignment identifier.
    pub assignment_id: String,
    /// Root Hive task ID owning this assignment.
    pub root_task_id: String,
    /// Exact child task ID admitted under the root.
    pub child_id: String,
    /// Frozen registered project ID.
    pub project_id: String,
    /// Frozen registered project binding digest.
    pub project_binding_digest: String,
    /// Frozen manual membership revision.
    pub binding_revision: u64,
    /// Stable selected specialist ID.
    pub specialist_id: String,
    /// Frozen canonical agent revision.
    pub agent_revision: u64,
    /// Frozen canonical agent digest.
    pub agent_hash: String,
    /// Frozen profile ID.
    pub profile_id: String,
    /// Frozen exact role profile revision.
    pub profile_revision: u64,
    /// Frozen canonical role profile digest.
    pub profile_hash: String,
    /// Exact effective project rules digest, not raw project instructions.
    pub project_rules_digest: String,
    /// Exact intended resolved model route/model/effort.
    pub selected_config: ResolvedModelConfig,
}

/// Trusted admission-time expectations, not a serialized caller request.
#[derive(Debug, Clone, Copy)]
pub struct AssignmentExpectation<'a> {
    /// Exact independently verified membership references.
    pub membership_refs: TrustedMembershipRefs<'a>,
    /// Exact expected current membership revision (CAS).
    pub binding_revision: u64,
    /// Expected durable assignment ID.
    pub assignment_id: &'a str,
    /// Exact expected owning root task.
    pub root_task_id: &'a str,
    /// Exact expected child task, distinct from its parent.
    pub child_id: &'a str,
    /// Exact current project rules digest.
    pub project_rules_digest: &'a str,
    /// Independently captured configured defaults of the intended route.
    pub route_defaults: &'a ResolvedModelConfig,
}

impl SpecialistAssignmentPin {
    /// Validates the whole intended pin, not runtime availability or execution.
    pub fn validate(&self) -> Result<(), ContractValidationError> {
        version(self.schema_version)?;
        if !id(&self.assignment_id)
            || !id(&self.root_task_id)
            || !id(&self.child_id)
            || self.root_task_id == self.child_id
            || !id(&self.project_id)
            || !hash(&self.project_binding_digest)
            || !id(&self.specialist_id)
            || !id(&self.profile_id)
            || self.profile_id.len() > MAX_PROFILE_ID_BYTES
            || !stored_revision(self.binding_revision)
            || !stored_revision(self.agent_revision)
            || !stored_revision(self.profile_revision)
            || !hash(&self.agent_hash)
            || !hash(&self.profile_hash)
            || !hash(&self.project_rules_digest)
        {
            return Err(ContractValidationError::Invalid("assignment_pin"));
        }
        self.selected_config.validate()
    }

    /// Rechecks exact membership, assignment identities and resolved intended settings
    /// against trusted admission-time inputs. Does not reserve slots or grant access.
    pub fn validate_against(
        &self,
        membership: &ProjectSpecialistMembership,
        expected: &AssignmentExpectation<'_>,
    ) -> Result<(), ContractValidationError> {
        self.validate()?;
        membership.validate_against(&expected.membership_refs)?;
        if membership.state != MembershipState::Active {
            return Err(ContractValidationError::Mismatch("membership_state"));
        }
        if self.project_id != membership.project_id
            || self.project_binding_digest != membership.project_binding_digest
            || self.binding_revision != membership.binding_revision
            || self.binding_revision != expected.binding_revision
            || self.specialist_id != membership.specialist_id
            || self.agent_revision != membership.agent_revision
            || self.agent_hash != membership.agent_hash
            || self.profile_id != membership.profile_id
            || self.profile_revision != membership.profile_revision
            || self.profile_hash != membership.profile_hash
        {
            return Err(ContractValidationError::Mismatch("membership"));
        }
        if self.assignment_id != expected.assignment_id
            || self.root_task_id != expected.root_task_id
            || self.child_id != expected.child_id
            || self.project_rules_digest != expected.project_rules_digest
        {
            return Err(ContractValidationError::Mismatch("assignment"));
        }
        if self.selected_config != membership.model_policy.resolve(expected.route_defaults)? {
            return Err(ContractValidationError::Mismatch("selected_config"));
        }
        Ok(())
    }
}

/// Closed specialist selection result. Only NoMatch permits dynamic fallback.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "reason", rename_all = "snake_case", deny_unknown_fields)]
pub enum SelectionResult {
    /// A matching active specialist with an immutable intended pin.
    Selected {
        /// Intended assignment, checked against trusted inputs at admission.
        pin: Box<SpecialistAssignmentPin>,
    },
    /// A complete authorized inventory has no active matching specialist.
    NoMatch,
    /// Matching specialists exist but capacity is not currently available.
    Busy,
    /// A matching specialist or required dependency is unavailable.
    Unavailable,
    /// Invalid or explicitly unsuitable specialist request.
    Invalid,
    /// A concurrent, stale, or contradictory binding prevents selection.
    Conflict,
}

impl SelectionResult {
    /// Validates the contained pin, if present.
    pub fn validate(&self) -> Result<(), ContractValidationError> {
        if let Self::Selected { pin } = self {
            pin.validate()?;
        }
        Ok(())
    }

    /// True only for a trusted, complete lookup yielding no eligible match.
    pub fn allows_dynamic_fallback(&self) -> bool {
        matches!(self, Self::NoMatch)
    }
}

/// Independent runtime observation; never copied from the intended pin as proof.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case", deny_unknown_fields)]
pub enum ActualExecution {
    /// Actual dispatch tuple has not been fully confirmed.
    Unknown,
    /// Core independently observed the complete actual dispatch tuple.
    Confirmed {
        /// Actual backend, route, provider, model and confirmed effort.
        actual_config: ResolvedModelConfig,
        /// Opaque reference to a trusted runtime receipt, never raw event text.
        evidence_ref: String,
        /// Canonical digest of that evidence.
        evidence_digest: String,
    },
}

impl ActualExecution {
    /// Validates a complete observation's tuple and bounded evidence metadata.
    pub fn validate(&self) -> Result<(), ContractValidationError> {
        if let Self::Confirmed {
            actual_config,
            evidence_ref,
            evidence_digest,
        } = self
        {
            actual_config.validate()?;
            if !id(evidence_ref) || !hash(evidence_digest) {
                return Err(ContractValidationError::Invalid("execution_receipt"));
            }
        }
        Ok(())
    }
}

/// Separate actual execution evidence associated with one immutable pin.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SpecialistExecutionEvidence {
    /// Version of this evidence contract.
    pub schema_version: u32,
    /// Exact assignment ID.
    pub assignment_id: String,
    /// Owning Hive root task ID.
    pub root_task_id: String,
    /// Exact child task ID.
    pub child_id: String,
    /// Exact project ID.
    pub project_id: String,
    /// Exact project binding digest.
    pub project_binding_digest: String,
    /// Actual dispatch observation, distinct from intended configuration.
    pub observation: ActualExecution,
}

/// Independently verified Core runtime receipt. Neither its identifiers nor its
/// observed configuration may be derived from an untrusted evidence DTO.
#[derive(Debug, Clone, Copy)]
pub struct TrustedExecutionReceipt<'a> {
    /// Verified assignment identifier.
    pub assignment_id: &'a str,
    /// Verified owning root task identifier.
    pub root_task_id: &'a str,
    /// Verified child task identifier.
    pub child_id: &'a str,
    /// Verified project identifier.
    pub project_id: &'a str,
    /// Verified project binding digest.
    pub project_binding_digest: &'a str,
    /// Independently observed complete actual dispatch tuple.
    pub actual_config: &'a ResolvedModelConfig,
    /// Verified opaque evidence reference.
    pub evidence_ref: &'a str,
    /// Verified canonical evidence digest.
    pub evidence_digest: &'a str,
}

/// Comparison of trusted actual dispatch evidence with intended settings.
/// Matching dispatch is not a successful task outcome.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExecutionMatch {
    /// Actual dispatch tuple remains incomplete or unobserved.
    Unknown,
    /// Complete observed dispatch tuple exactly matches intent.
    Matched,
    /// Complete observed dispatch tuple disagrees with intent.
    Mismatch,
}

impl SpecialistExecutionEvidence {
    /// Checks evidence shape without claiming the referenced receipt is authentic.
    pub fn validate(&self) -> Result<(), ContractValidationError> {
        version(self.schema_version)?;
        if !id(&self.assignment_id)
            || !id(&self.root_task_id)
            || !id(&self.child_id)
            || self.root_task_id == self.child_id
            || !id(&self.project_id)
            || !hash(&self.project_binding_digest)
        {
            return Err(ContractValidationError::Invalid("execution_evidence"));
        }
        self.observation.validate()
    }

    /// Compares actual evidence to the exact pin only after Core verifies the
    /// independent receipt reference/digest and its association with this assignment.
    ///
    /// The caller supplies verified evidence metadata, not one copied from this
    /// DTO. Missing evidence cannot confirm a dispatch; no task result is inferred.
    pub fn compare_verified(
        &self,
        pin: &SpecialistAssignmentPin,
        verified_receipt: Option<&TrustedExecutionReceipt<'_>>,
    ) -> Result<ExecutionMatch, ContractValidationError> {
        self.validate()?;
        pin.validate()?;
        if self.assignment_id != pin.assignment_id
            || self.root_task_id != pin.root_task_id
            || self.child_id != pin.child_id
            || self.project_id != pin.project_id
            || self.project_binding_digest != pin.project_binding_digest
        {
            return Err(ContractValidationError::Mismatch("assignment"));
        }
        match (&self.observation, verified_receipt) {
            (ActualExecution::Unknown, _) | (_, None) => Ok(ExecutionMatch::Unknown),
            (
                ActualExecution::Confirmed {
                    actual_config,
                    evidence_ref,
                    evidence_digest,
                },
                Some(receipt),
            ) => {
                if receipt.assignment_id != self.assignment_id
                    || receipt.root_task_id != self.root_task_id
                    || receipt.child_id != self.child_id
                    || receipt.project_id != self.project_id
                    || receipt.project_binding_digest != self.project_binding_digest
                    || receipt.actual_config != actual_config
                    || evidence_ref != receipt.evidence_ref
                    || evidence_digest != receipt.evidence_digest
                {
                    return Err(ContractValidationError::Mismatch("execution_receipt"));
                }
                if actual_config == &pin.selected_config {
                    Ok(ExecutionMatch::Matched)
                } else {
                    Ok(ExecutionMatch::Mismatch)
                }
            }
        }
    }
}

/// Bounded internal UTF-8 specialist instruction. Not serializable or Debug
/// printable; only the trusted profile resolver may load it for execution.
#[derive(Clone, PartialEq, Eq)]
pub struct SpecialistInstruction {
    text: String,
}

impl SpecialistInstruction {
    /// Constructs an internal instruction, rejecting rather than truncating.
    pub fn new(text: String) -> Result<Self, ContractValidationError> {
        let instruction = Self { text };
        instruction.validate()?;
        Ok(instruction)
    }

    /// Validates UTF-8 byte length, nonblank content and absence of NUL.
    pub fn validate(&self) -> Result<(), ContractValidationError> {
        if self.text.trim().is_empty()
            || self.text.len() > MAX_TEXT_BYTES
            || self.text.contains('\0')
        {
            return Err(ContractValidationError::Invalid("instruction"));
        }
        Ok(())
    }

    /// Internal exact instruction text for trusted prompt assembly.
    pub fn as_str(&self) -> &str {
        &self.text
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn defaults() -> ResolvedModelConfig {
        ResolvedModelConfig {
            route: ModelRouteRef {
                backend: HiveExecutionBackend::ModelGateway,
                route_ref: "hive-route".into(),
                provider: Some("openai_compatible".into()),
                provider_profile: Some("rout".into()),
            },
            model: "owner/default".into(),
            reasoning_effort: Some("backend-adaptive".into()),
        }
    }

    fn membership() -> ProjectSpecialistMembership {
        ProjectSpecialistMembership {
            schema_version: CONTRACT_VERSION,
            project_id: "project-a".into(),
            project_binding_digest: "a".repeat(HASH_BYTES),
            specialist_id: "agent-uuid".into(),
            binding_revision: 4,
            agent_revision: 2,
            agent_hash: "b".repeat(HASH_BYTES),
            profile_id: "profile-uuid".into(),
            profile_revision: 3,
            profile_hash: "c".repeat(HASH_BYTES),
            role_slug: "graphics".into(),
            priority: 1,
            state: MembershipState::Active,
            model_policy: ModelPolicy::Inherit,
        }
    }

    fn trusted_refs(value: &ProjectSpecialistMembership) -> TrustedMembershipRefs<'_> {
        TrustedMembershipRefs {
            project_id: &value.project_id,
            project_binding_digest: &value.project_binding_digest,
            specialist_id: &value.specialist_id,
            agent_revision: value.agent_revision,
            agent_hash: &value.agent_hash,
            profile_id: &value.profile_id,
            profile_revision: value.profile_revision,
            profile_hash: &value.profile_hash,
        }
    }

    fn fixture_pin(
        membership: &ProjectSpecialistMembership,
        defaults: &ResolvedModelConfig,
    ) -> SpecialistAssignmentPin {
        SpecialistAssignmentPin {
            schema_version: CONTRACT_VERSION,
            assignment_id: "assignment-a".into(),
            root_task_id: "root-a".into(),
            child_id: "child-a".into(),
            project_id: membership.project_id.clone(),
            project_binding_digest: membership.project_binding_digest.clone(),
            binding_revision: membership.binding_revision,
            specialist_id: membership.specialist_id.clone(),
            agent_revision: membership.agent_revision,
            agent_hash: membership.agent_hash.clone(),
            profile_id: membership.profile_id.clone(),
            profile_revision: membership.profile_revision,
            profile_hash: membership.profile_hash.clone(),
            project_rules_digest: "d".repeat(HASH_BYTES),
            selected_config: membership.model_policy.resolve(defaults).unwrap(),
        }
    }

    fn evidence(pin: &SpecialistAssignmentPin) -> SpecialistExecutionEvidence {
        SpecialistExecutionEvidence {
            schema_version: CONTRACT_VERSION,
            assignment_id: pin.assignment_id.clone(),
            root_task_id: pin.root_task_id.clone(),
            child_id: pin.child_id.clone(),
            project_id: pin.project_id.clone(),
            project_binding_digest: pin.project_binding_digest.clone(),
            observation: ActualExecution::Unknown,
        }
    }

    #[test]
    fn membership_requires_exact_project_agent_and_profile_identity() {
        let trusted = membership();
        let refs = trusted_refs(&trusted);
        assert!(trusted.validate_against(&refs).is_ok());
        let mut foreign = trusted.clone();
        foreign.project_id = "project-a-longer".into();
        assert_eq!(
            foreign.validate_against(&refs),
            Err(ContractValidationError::Mismatch("project"))
        );
        let mut moved = trusted.clone();
        moved.project_binding_digest = "e".repeat(HASH_BYTES);
        assert_eq!(
            moved.validate_against(&refs),
            Err(ContractValidationError::Mismatch("project"))
        );
        let mut wrong_agent = trusted.clone();
        wrong_agent.specialist_id = "different-agent".into();
        assert_eq!(
            wrong_agent.validate_against(&refs),
            Err(ContractValidationError::Mismatch("agent"))
        );
        let mut stale_agent = trusted.clone();
        stale_agent.agent_revision -= 1;
        assert_eq!(
            stale_agent.validate_against(&refs),
            Err(ContractValidationError::Mismatch("agent"))
        );
        let mut tampered_profile = trusted.clone();
        tampered_profile.profile_hash = "f".repeat(HASH_BYTES);
        assert_eq!(
            tampered_profile.validate_against(&refs),
            Err(ContractValidationError::Mismatch("profile"))
        );
        let encoded = serde_json::to_value(&trusted).unwrap();
        assert_eq!(
            serde_json::from_value::<ProjectSpecialistMembership>(encoded).unwrap(),
            trusted
        );
    }

    #[test]
    fn malformed_membership_priority_revision_hash_and_unknown_field_fail_closed() {
        let mut value = membership();
        value.priority = 100;
        assert!(value.validate().is_ok());
        for priority in [0, 101, 255] {
            value.priority = priority;
            assert_eq!(
                value.validate(),
                Err(ContractValidationError::Invalid("membership"))
            );
        }
        let mut value = membership();
        value.binding_revision = 0;
        assert!(value.validate().is_err());
        let mut value = membership();
        value.binding_revision = i64::MAX as u64 + 1;
        assert!(value.validate().is_err());
        let mut value = membership();
        value.profile_id = "p".repeat(MAX_PROFILE_ID_BYTES + 1);
        assert!(value.validate().is_err());
        let mut value = membership();
        value.profile_hash = "A".repeat(HASH_BYTES);
        assert!(value.validate().is_err());
        let mut value = membership();
        value.project_id = "C:/private/project".into();
        assert!(value.validate().is_err());
        let mut value = membership();
        value.schema_version = 2;
        assert_eq!(
            value.validate(),
            Err(ContractValidationError::UnsupportedVersion(2))
        );
        let mut encoded = serde_json::to_value(membership()).unwrap();
        encoded["project_root"] = json!("/private/workspace");
        assert!(serde_json::from_value::<ProjectSpecialistMembership>(encoded).is_err());
    }

    #[test]
    fn resolution_uses_exact_route_and_independent_inheritance_without_whitelist() {
        let defaults = defaults();
        assert_eq!(ModelPolicy::Inherit.resolve(&defaults).unwrap(), defaults);
        let pinned = ModelPolicy::Pinned {
            route: defaults.route.clone(),
            model: ModelSelection::Pinned {
                model: "future-provider/new-model:free".into(),
            },
            reasoning_effort: ReasoningPolicy::Inherit,
        };
        let resolved = pinned.resolve(&defaults).unwrap();
        assert_eq!(resolved.route, defaults.route);
        assert_eq!(resolved.model, "future-provider/new-model:free");
        assert_eq!(resolved.reasoning_effort, defaults.reasoning_effort);

        let effort_only = ModelPolicy::Pinned {
            route: defaults.route.clone(),
            model: ModelSelection::Inherit,
            reasoning_effort: ReasoningPolicy::Pinned {
                effort: "new_backend_effort-v2".into(),
            },
        };
        let resolved = effort_only.resolve(&defaults).unwrap();
        assert_eq!(resolved.model, defaults.model);
        assert_eq!(
            resolved.reasoning_effort.as_deref(),
            Some("new_backend_effort-v2")
        );

        let mut another = defaults.clone();
        another.route.provider_profile = Some("different-profile".into());
        assert_eq!(
            pinned.resolve(&another),
            Err(ContractValidationError::Mismatch("route"))
        );
        let mut codex = defaults.clone();
        codex.route = ModelRouteRef {
            backend: HiveExecutionBackend::CodexCli,
            route_ref: "codex".into(),
            provider: None,
            provider_profile: None,
        };
        assert!(ModelPolicy::Inherit.resolve(&codex).is_ok());
        codex.route.provider_profile = Some("rout".into());
        assert!(ModelPolicy::Inherit.resolve(&codex).is_err());
    }

    #[test]
    fn route_model_and_effort_identifiers_reject_malformed_values() {
        for model in [
            "",
            " ",
            "https://example.test/m",
            "/private/file",
            "C:/private/file",
            "x/../y",
            "x\\y",
            "x\ny",
        ] {
            let mut configured = defaults();
            configured.model = model.into();
            assert!(configured.validate().is_err(), "{model:?}");
        }
        let mut configured = defaults();
        configured.model = "a".repeat(MAX_MODEL_BYTES);
        assert!(configured.validate().is_ok());
        configured.model.push('a');
        assert!(configured.validate().is_err());
        let mut configured = defaults();
        configured.reasoning_effort = Some("not a slug".into());
        assert!(configured.validate().is_err());
        configured.reasoning_effort = Some("a".repeat(MAX_EFFORT_BYTES + 1));
        assert!(configured.validate().is_err());
        configured.reasoning_effort = None;
        assert!(configured.validate().is_ok());
        let mut serialized = serde_json::to_value(configured.route).unwrap();
        serialized["api_key"] = json!("synthetic");
        assert!(serde_json::from_value::<ModelRouteRef>(serialized).is_err());
    }

    #[test]
    fn assignment_checks_frozen_binding_expected_parent_and_exact_resolved_tuple() {
        let trusted = membership();
        let configured = defaults();
        let pin = fixture_pin(&trusted, &configured);
        let expected = AssignmentExpectation {
            membership_refs: trusted_refs(&trusted),
            binding_revision: 4,
            assignment_id: "assignment-a",
            root_task_id: "root-a",
            child_id: "child-a",
            project_rules_digest: &pin.project_rules_digest,
            route_defaults: &configured,
        };
        assert!(pin.validate_against(&trusted, &expected).is_ok());
        let mut invalid = pin.clone();
        invalid.binding_revision -= 1;
        assert_eq!(
            invalid.validate_against(&trusted, &expected),
            Err(ContractValidationError::Mismatch("membership"))
        );
        let mut invalid = pin.clone();
        invalid.root_task_id = "foreign-root".into();
        assert_eq!(
            invalid.validate_against(&trusted, &expected),
            Err(ContractValidationError::Mismatch("assignment"))
        );
        let mut invalid = pin.clone();
        invalid.project_rules_digest = "f".repeat(HASH_BYTES);
        assert_eq!(
            invalid.validate_against(&trusted, &expected),
            Err(ContractValidationError::Mismatch("assignment"))
        );
        let mut invalid = pin.clone();
        invalid.selected_config.model = "other/model".into();
        assert_eq!(
            invalid.validate_against(&trusted, &expected),
            Err(ContractValidationError::Mismatch("selected_config"))
        );
        let mut invalid = pin.clone();
        invalid.child_id = pin.root_task_id.clone();
        assert!(invalid.validate().is_err());
        for state in [MembershipState::Paused, MembershipState::Archived] {
            let mut inactive = trusted.clone();
            inactive.state = state;
            assert_eq!(
                pin.validate_against(&inactive, &expected),
                Err(ContractValidationError::Mismatch("membership_state"))
            );
        }
        let encoded = serde_json::to_value(&pin).unwrap();
        assert!(encoded.get("actual_model").is_none());
        assert!(encoded.get("project_root").is_none());
        assert!(encoded.get("instruction").is_none());
        assert_eq!(
            serde_json::from_value::<SpecialistAssignmentPin>(encoded).unwrap(),
            pin
        );
    }

    #[test]
    fn evidence_unknown_mismatch_and_confirmed_dispatch_are_distinct() {
        let pin = fixture_pin(&membership(), &defaults());
        let mut observed = evidence(&pin);
        assert_eq!(
            observed.compare_verified(&pin, None),
            Ok(ExecutionMatch::Unknown)
        );
        let digest = "f".repeat(HASH_BYTES);
        let receipt = TrustedExecutionReceipt {
            assignment_id: &pin.assignment_id,
            root_task_id: &pin.root_task_id,
            child_id: &pin.child_id,
            project_id: &pin.project_id,
            project_binding_digest: &pin.project_binding_digest,
            actual_config: &pin.selected_config,
            evidence_ref: "receipt-a",
            evidence_digest: &digest,
        };
        observed.observation = ActualExecution::Confirmed {
            actual_config: pin.selected_config.clone(),
            evidence_ref: "receipt-a".into(),
            evidence_digest: digest.clone(),
        };
        assert_eq!(
            observed.compare_verified(&pin, None),
            Ok(ExecutionMatch::Unknown)
        );
        assert_eq!(
            observed.compare_verified(
                &pin,
                Some(&TrustedExecutionReceipt {
                    evidence_ref: "wrong-receipt",
                    ..receipt
                })
            ),
            Err(ContractValidationError::Mismatch("execution_receipt"))
        );
        assert_eq!(
            observed.compare_verified(&pin, Some(&receipt)),
            Ok(ExecutionMatch::Matched)
        );
        let mut actual = pin.selected_config.clone();
        actual.model = "other/model".into();
        observed.observation = ActualExecution::Confirmed {
            actual_config: actual.clone(),
            evidence_ref: "receipt-a".into(),
            evidence_digest: digest.clone(),
        };
        assert_eq!(
            observed.compare_verified(&pin, Some(&receipt)),
            Err(ContractValidationError::Mismatch("execution_receipt"))
        );
        let other_receipt = TrustedExecutionReceipt {
            actual_config: &actual,
            ..receipt
        };
        assert_eq!(
            observed.compare_verified(&pin, Some(&other_receipt)),
            Ok(ExecutionMatch::Mismatch)
        );
        observed.child_id = "another-child".into();
        assert_eq!(
            observed.compare_verified(&pin, Some(&other_receipt)),
            Err(ContractValidationError::Mismatch("assignment"))
        );
        assert_eq!(pin.selected_config.model, "owner/default");
    }

    #[test]
    fn only_no_match_permits_dynamic_fallback() {
        assert!(SelectionResult::NoMatch.allows_dynamic_fallback());
        let pin = fixture_pin(&membership(), &defaults());
        for result in [
            SelectionResult::Selected { pin: Box::new(pin) },
            SelectionResult::Busy,
            SelectionResult::Unavailable,
            SelectionResult::Invalid,
            SelectionResult::Conflict,
        ] {
            assert!(result.validate().is_ok());
            assert!(!result.allows_dynamic_fallback());
            assert_eq!(
                serde_json::from_value::<SelectionResult>(serde_json::to_value(&result).unwrap())
                    .unwrap(),
                result
            );
        }
    }

    #[test]
    fn internal_instruction_checks_utf8_bytes_and_never_truncates() {
        let text = "я".repeat(MAX_TEXT_BYTES / 2);
        let valid = SpecialistInstruction::new(text.clone()).unwrap();
        assert_eq!(valid.as_str(), text);
        assert!(SpecialistInstruction::new(format!("{text}я")).is_err());
        assert!(SpecialistInstruction::new("   ".into()).is_err());
        assert!(SpecialistInstruction::new("x\0y".into()).is_err());
    }
}
