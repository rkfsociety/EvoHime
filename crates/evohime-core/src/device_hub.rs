//! Eva Device Hub Stage 1 (plan 210.1): safe local device registry, typed
//! contracts and durable permission bookkeeping. This stage is registry-only:
//! authenticated target pairing and transport dispatch are unavailable.
//!
//! Core owns all policy, registry state, grant evaluation, and redacted
//! evidence using the existing [`EventJournal`] and [`PermissionEngine`].
//! IP addresses, endpoints, and display names never confer authority, and no
//! command may reach any adapter before verified cryptographic pairing and
//! explicit scoped authorization.

use crate::EventJournal;
#[cfg(test)]
use evohime_local_storage::device_hub_store::scope_is_narrower_or_equal;
use evohime_local_storage::device_hub_store::{
    is_valid_fingerprint, is_valid_uuid, normalize_endpoint, normalize_scope, sha256_hex,
};
pub use evohime_local_storage::device_hub_store::{
    ConnectionState, DeviceGrantRecord, DeviceHubSettingsRecord, DeviceHubStoreError,
    DeviceJournalEntryRecord, DeviceOperation, DeviceTransport, DiscoveryCandidateRecord,
    GrantPrincipalKind, NewDeviceInput, NewGrantInput, RegisteredDeviceRecord, TrustState,
    DEVICE_HUB_SCHEMA_VERSION,
};
use evohime_permissions::{fingerprint_input, Permission, PermissionEngine};
#[cfg(test)]
use evohime_permissions::{
    ApprovalState, CallIdentity, PermissionCheck, PermissionDecision, PermissionMode,
};
use serde::{Deserialize, Serialize};
#[cfg(test)]
use std::time::Duration;
use uuid::Uuid;

/// Maximum serialized UTF-8 bytes accepted in [`DeviceAction::args`].
pub const MAX_ACTION_ARGS_BYTES: usize = 8 * 1024;
/// Maximum serialized UTF-8 bytes accepted in [`DeviceObservation::redacted_payload`].
pub const MAX_OBSERVATION_PAYLOAD_BYTES: usize = 16 * 1024;
/// Maximum UTF-8 bytes for an idempotency key.
pub const MAX_ACTION_IDEMPOTENCY_KEY_BYTES: usize = 128;

/// Actor principal requesting a device operation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DevicePrincipal {
    /// Principal category (user, session, task, or delegated Hive agent).
    pub kind: GrantPrincipalKind,
    /// Stable principal identifier.
    pub id: String,
}

/// Typed action request submitted to the Device Hub authorization gate.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceAction {
    /// Canonical local UUID of the target paired device.
    pub device_id: String,
    /// Declared capability identifier requested on the device.
    pub capability_id: String,
    /// Bounded JSON arguments for the capability (never credentials).
    pub args: serde_json::Value,
    /// Task identifier requesting the action.
    pub task_id: Uuid,
    /// Optional session identifier for scoped permissions and approvals.
    pub session_id: Option<Uuid>,
    /// Optional agent identifier when initiated by an agent or Hive worker.
    pub agent_id: Option<String>,
    /// Exact principal bound to the grant check.
    pub principal: DevicePrincipal,
    /// Execution deadline in Unix milliseconds.
    pub deadline_ms: i64,
    /// Unique idempotency key preventing duplicate or replayed dispatch.
    pub idempotency_key: String,
    /// Expected device generation; stale generations are refused.
    pub expected_generation: u64,
    /// Optional approval token ID from [`PermissionEngine`] when mode is `Ask`.
    pub approval_ref: Option<Uuid>,
}

/// Typed observation returned from a device read with provenance and freshness.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceObservation {
    /// Canonical UUID of the observed device.
    pub device_id: String,
    /// Device generation at observation time.
    pub device_generation: u64,
    /// Capability identifier that produced the observation.
    pub capability_id: String,
    /// Observation timestamp in Unix milliseconds.
    pub observed_at_ms: i64,
    /// Maximum age in milliseconds for which this observation stays fresh.
    pub freshness_ttl_ms: i64,
    /// Observation provenance tag (for example `adapter:lan_status`).
    pub provenance: String,
    /// Bounded redacted payload without secrets or raw credentials.
    pub redacted_payload: serde_json::Value,
    /// SHA-256 hex digest of the canonical redacted payload.
    pub payload_hash: String,
}

impl DeviceObservation {
    /// Constructs a validated, hashed, bounded observation.
    pub fn new(
        device_id: impl Into<String>,
        device_generation: u64,
        capability_id: impl Into<String>,
        observed_at_ms: i64,
        freshness_ttl_ms: i64,
        provenance: impl Into<String>,
        redacted_payload: serde_json::Value,
    ) -> Result<Self, DeviceHubStoreError> {
        let device_id = device_id.into();
        let capability_id = capability_id.into();
        let provenance = provenance.into();
        if !is_valid_uuid(&device_id)
            || device_generation == 0
            || capability_id.trim().is_empty()
            || observed_at_ms < 0
            || freshness_ttl_ms <= 0
            || provenance.trim().is_empty()
            || provenance.len() > 80
            || provenance.chars().any(char::is_control)
        {
            return Err(DeviceHubStoreError::InvalidInput(
                "invalid_device_observation".to_owned(),
            ));
        }
        let canonical = fingerprint_input(&redacted_payload);
        if canonical.len() > MAX_OBSERVATION_PAYLOAD_BYTES {
            return Err(DeviceHubStoreError::InvalidInput(
                "observation_payload_too_large".to_owned(),
            ));
        }
        let payload_hash = sha256_hex(canonical.as_bytes());
        Ok(Self {
            device_id,
            device_generation,
            capability_id,
            observed_at_ms,
            freshness_ttl_ms,
            provenance,
            redacted_payload,
            payload_hash,
        })
    }

    /// Returns true only while the device remains trusted at the exact same
    /// generation and the observation is within its freshness TTL.
    pub fn is_fresh(&self, device: &RegisteredDeviceRecord, now_ms: i64) -> bool {
        device.device_id == self.device_id
            && device.trust_state == TrustState::Trusted
            && device.generation == self.device_generation
            && now_ms >= self.observed_at_ms
            && now_ms.saturating_sub(self.observed_at_ms) <= self.freshness_ttl_ms
    }
}

/// Safe machine-readable refusal reasons produced without leaking credentials.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeviceRefusalReason {
    /// Global emergency stop is active.
    EmergencyStopActive,
    /// Execution is disabled by rollback switch.
    ExecutionDisabled,
    /// No authenticated pairing/transport adapter and effect fence exist.
    AuthenticatedAdapterUnavailable,
    /// Input failed validation or exceeded size bounds.
    MalformedInput,
    /// Action deadline already elapsed.
    DeadlineExpired,
    /// Target device UUID is not registered.
    DeviceNotFound,
    /// Device has not completed verified cryptographic pairing.
    DeviceNotPaired,
    /// Device trust has been revoked.
    DeviceRevoked,
    /// Device lacks a valid cryptographic identity fingerprint.
    IdentityMissingOrMismatch,
    /// Caller's `expected_generation` does not match the current generation.
    GenerationMismatch,
    /// Requested capability is not declared on the device.
    CapabilityNotDeclared,
    /// `(device_id, idempotency_key)` was already dispatched.
    ReplayDetected,
    /// Existing [`PermissionEngine`] denied the canonical device subject.
    PermissionDenied,
    /// Existing [`PermissionEngine`] requires an approval token.
    PermissionNeedsApproval,
    /// Supplied `approval_ref` was missing, denied, expired, or mismatched.
    ApprovalRefMissingOrMismatch,
    /// No active grant matched the device and operation.
    GrantMissingOrInvalid,
    /// Matching grant expired.
    GrantExpired,
    /// Matching grant was revoked.
    GrantRevoked,
    /// Matching grant exhausted its call budget.
    GrantBudgetExhausted,
    /// Grant belongs to a different principal/agent.
    GrantPrincipalMismatch,
    /// Grant scope does not cover the requested operation scope.
    GrantScopeMismatch,
}

impl DeviceRefusalReason {
    /// Returns the canonical snake_case reason code.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::EmergencyStopActive => "emergency_stop_active",
            Self::ExecutionDisabled => "execution_disabled",
            Self::AuthenticatedAdapterUnavailable => "authenticated_adapter_unavailable",
            Self::MalformedInput => "malformed_input",
            Self::DeadlineExpired => "deadline_expired",
            Self::DeviceNotFound => "device_not_found",
            Self::DeviceNotPaired => "device_not_paired",
            Self::DeviceRevoked => "device_revoked",
            Self::IdentityMissingOrMismatch => "identity_missing_or_mismatch",
            Self::GenerationMismatch => "generation_mismatch",
            Self::CapabilityNotDeclared => "capability_not_declared",
            Self::ReplayDetected => "replay_detected",
            Self::PermissionDenied => "permission_denied",
            Self::PermissionNeedsApproval => "permission_needs_approval",
            Self::ApprovalRefMissingOrMismatch => "approval_ref_missing_or_mismatch",
            Self::GrantMissingOrInvalid => "grant_missing_or_invalid",
            Self::GrantExpired => "grant_expired",
            Self::GrantRevoked => "grant_revoked",
            Self::GrantBudgetExhausted => "grant_budget_exhausted",
            Self::GrantPrincipalMismatch => "grant_principal_mismatch",
            Self::GrantScopeMismatch => "grant_scope_mismatch",
        }
    }
}

/// Typed effect taxonomy required by plan 210.1 (`ack` is never `success`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum DeviceEffect {
    /// Effect confirmed by independent verification; `ack_only == true` is NOT success.
    Confirmed {
        /// SHA-256 digest of the redacted verification evidence.
        verified_hash: String,
        /// True when only a transport acknowledgement was received without readback.
        ack_only: bool,
    },
    /// Refused before dispatch by policy, trust, grant, or safety gate.
    Refused {
        /// Safe machine-readable refusal reason.
        reason_code: DeviceRefusalReason,
    },
    /// Capability or transport adapter is currently unavailable.
    Unavailable {
        /// Safe machine-readable unavailability code.
        reason_code: String,
    },
    /// Transport completed without evidence of state change.
    SuspectedNoop {
        /// Safe machine-readable code.
        reason_code: String,
    },
    /// Dispatch may have occurred, but outcome could not be verified.
    UnknownOutcome {
        /// Safe machine-readable code.
        reason_code: String,
    },
    /// Operation was cancelled before completion.
    Cancelled {
        /// Safe machine-readable code.
        reason_code: String,
    },
}

impl DeviceEffect {
    /// Returns true only for an independently verified confirmation (`ack` is not success).
    pub fn is_confirmed_success(&self) -> bool {
        matches!(
            self,
            Self::Confirmed {
                ack_only: false,
                ..
            }
        )
    }

    /// Returns the canonical status label for idempotency and audit records.
    pub const fn status_label(&self) -> &'static str {
        match self {
            Self::Confirmed { ack_only: true, .. } => "ack_unverified",
            Self::Confirmed {
                ack_only: false, ..
            } => "confirmed",
            Self::Refused { .. } => "refused",
            Self::Unavailable { .. } => "unavailable",
            Self::SuspectedNoop { .. } => "suspected_noop",
            Self::UnknownOutcome { .. } => "unknown_outcome",
            Self::Cancelled { .. } => "cancelled",
        }
    }
}

/// Reserved metadata for a future authenticated admission. The registry-only
/// stage never issues this ticket from its production entry point.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthorizedDispatchTicket {
    /// Target paired device UUID.
    pub device_id: String,
    /// Verified device generation.
    pub device_generation: u64,
    /// Verified device cryptographic fingerprint.
    pub identity_fingerprint: String,
    /// Consumed grant UUID.
    pub grant_id: String,
    /// Authorized operation category.
    pub operation: DeviceOperation,
    /// Normalized authorized scope.
    pub scope: String,
    /// SHA-256 hex digest of the canonical action request.
    pub action_hash: String,
    /// Recorded idempotency key.
    pub idempotency_key: String,
}

/// Redacted UI-safe projection of a registered device (never exposes secrets).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceView {
    /// Stable local UUID.
    pub device_id: String,
    /// User-editable display name.
    pub display_name: String,
    /// Configured transport class.
    pub transport: DeviceTransport,
    /// Configured endpoint metadata.
    pub endpoint: String,
    /// Current pairing and trust state.
    pub trust_state: TrustState,
    /// Current connection state.
    pub connection_state: ConnectionState,
    /// Current device generation.
    pub generation: u64,
    /// Declared capability identifiers.
    pub capabilities: Vec<String>,
    /// Last confirmed contact timestamp in Unix milliseconds.
    pub last_seen_ms: Option<i64>,
    /// Short non-secret fingerprint prefix for visual verification.
    pub fingerprint_preview: Option<String>,
    /// Whether an opaque secure-storage reference is bound.
    pub has_secret_ref: bool,
    /// Number of currently active grants for this generation.
    pub active_grant_count: usize,
    /// Always false in the registry-only stage; a stored grant is not transport authority.
    pub commands_allowed: bool,
    /// Creation timestamp in Unix milliseconds.
    pub created_at_ms: i64,
    /// Last update timestamp in Unix milliseconds.
    pub updated_at_ms: i64,
}

/// UI-safe snapshot of the local Device Hub registry and safety switches.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceHubSnapshot {
    /// Contract schema version.
    pub schema_version: u32,
    /// Whether global emergency stop is active.
    pub emergency_stop: bool,
    /// Redacted reason code for active emergency stop, if any.
    pub emergency_stop_reason: Option<String>,
    /// Whether actual execution is available; false in the registry-only stage.
    pub execution_enabled: bool,
    /// Registered devices in display order.
    pub devices: Vec<DeviceView>,
}

/// Maps a [`DeviceOperation`] onto its dedicated deny-by-default [`Permission`].
pub const fn permission_for_operation(operation: DeviceOperation) -> Permission {
    match operation {
        DeviceOperation::Read => Permission::DeviceRead,
        DeviceOperation::Write => Permission::DeviceWrite,
        DeviceOperation::Transfer => Permission::DeviceTransfer,
        DeviceOperation::Physical => Permission::DevicePhysical,
    }
}

/// Builds the canonical permission subject from device UUID, operation, and scope.
///
/// IP addresses, endpoints, and display names are intentionally excluded so
/// renaming a device or reusing an IP address can never inherit authority.
pub fn canonical_device_subject(
    device_id: &str,
    operation: DeviceOperation,
    scope: &str,
) -> Result<String, DeviceHubStoreError> {
    if !is_valid_uuid(device_id) {
        return Err(DeviceHubStoreError::InvalidInput(
            "invalid_device_id".to_owned(),
        ));
    }
    let normalized = normalize_scope(scope)?;
    Ok(format!(
        "device-hub/{device_id}/{}/{}",
        operation.as_str(),
        normalized
    ))
}

/// Computes a deterministic SHA-256 hex digest for a [`DeviceAction`].
pub fn canonical_action_hash(
    action: &DeviceAction,
    operation: DeviceOperation,
    scope: &str,
) -> String {
    let payload = serde_json::json!({
        "device_id": action.device_id,
        "capability_id": action.capability_id,
        "operation": operation.as_str(),
        "scope": scope,
        "args": action.args,
        "task_id": action.task_id.to_string(),
        "session_id": action.session_id.map(|id| id.to_string()),
        "agent_id": action.agent_id,
        "principal": action.principal,
        "deadline_ms": action.deadline_ms,
        "idempotency_key": action.idempotency_key,
        "expected_generation": action.expected_generation
    });
    sha256_hex(fingerprint_input(&payload).as_bytes())
}

/// Core-owned controller for the local Device Hub registry and authorization gate.
#[derive(Clone)]
pub struct DeviceHubService {
    journal: EventJournal,
    permissions: PermissionEngine,
}

impl DeviceHubService {
    /// Creates a service bound to the existing Core [`EventJournal`] and [`PermissionEngine`].
    pub fn new(journal: EventJournal, permissions: PermissionEngine) -> Self {
        Self {
            journal,
            permissions,
        }
    }

    /// Creates a service bound to `journal` with a default deny-by-default [`PermissionEngine`].
    pub fn with_default_permissions(journal: EventJournal) -> Self {
        Self::new(journal, PermissionEngine::new())
    }

    /// Returns a reference to the shared [`PermissionEngine`].
    pub fn permissions(&self) -> &PermissionEngine {
        &self.permissions
    }

    /// No durable grant is installed as executable permission in this stage.
    pub async fn sync_active_grants_to_permissions(
        &self,
        _now_ms: i64,
    ) -> Result<usize, DeviceHubStoreError> {
        Err(DeviceHubStoreError::Conflict(
            "authenticated_adapter_unavailable".to_owned(),
        ))
    }

    // Isolated fixture-only permission bookkeeping, never production authority.
    #[cfg(test)]
    async fn fixture_sync_active_grants_to_permissions(
        &self,
        now_ms: i64,
    ) -> Result<usize, DeviceHubStoreError> {
        let devices = self.journal.device_hub_list_devices().await?;
        let mut synced = 0usize;
        for device in devices {
            if device.trust_state != TrustState::Trusted {
                continue;
            }
            let Some(fingerprint) = device.identity_fingerprint.as_deref() else {
                continue;
            };
            let grants = self
                .journal
                .device_hub_list_grants_for_device(&device.device_id)
                .await?;
            for grant in grants {
                if grant.revoked
                    || grant.device_generation != device.generation
                    || grant.identity_fingerprint != fingerprint
                    || grant.expires_at_ms <= now_ms
                    || grant.used_calls >= grant.max_calls
                {
                    continue;
                }
                self.install_permission_path_grant(&grant, now_ms).await?;
                synced += 1;
            }
        }
        Ok(synced)
    }

    /// Registers a new device in `Unpaired` / `Disconnected` state.
    pub async fn add_device(
        &self,
        input: &NewDeviceInput,
        actor: &str,
        now_ms: i64,
    ) -> Result<RegisteredDeviceRecord, DeviceHubStoreError> {
        self.journal
            .device_hub_add_device(input, actor, now_ms)
            .await
    }

    /// Reads a registered device by canonical UUID.
    pub async fn get_device(
        &self,
        device_id: &str,
    ) -> Result<Option<RegisteredDeviceRecord>, DeviceHubStoreError> {
        self.journal.device_hub_get_device(device_id).await
    }

    /// Lists raw registered devices from SQLite.
    pub async fn list_devices(&self) -> Result<Vec<RegisteredDeviceRecord>, DeviceHubStoreError> {
        self.journal.device_hub_list_devices().await
    }

    /// Builds a redacted UI-safe snapshot of all devices and safety switches.
    pub async fn snapshot(&self, _now_ms: i64) -> Result<DeviceHubSnapshot, DeviceHubStoreError> {
        let settings = self.journal.device_hub_settings().await?;
        let devices = self.journal.device_hub_list_devices().await?;
        let mut views = Vec::with_capacity(devices.len());
        for device in devices {
            // No authenticated target verifier is present. Older/synthetic
            // trusted rows cannot be projected as currently verified or usable.
            let trust_state = if device.trust_state == TrustState::Trusted {
                TrustState::PairingPending
            } else {
                device.trust_state
            };
            let fingerprint_preview = device
                .identity_fingerprint
                .as_deref()
                .filter(|fp| is_valid_fingerprint(fp))
                .map(|fp| fp[..12].to_owned());
            views.push(DeviceView {
                device_id: device.device_id,
                display_name: device.display_name,
                transport: device.transport,
                endpoint: normalize_endpoint(&device.endpoint)
                    .unwrap_or_else(|_| "hidden".to_owned()),
                trust_state,
                connection_state: ConnectionState::Disconnected,
                generation: device.generation,
                capabilities: device.capabilities,
                last_seen_ms: None,
                fingerprint_preview,
                has_secret_ref: false,
                active_grant_count: 0,
                commands_allowed: false,
                created_at_ms: device.created_at_ms,
                updated_at_ms: device.updated_at_ms,
            });
        }
        Ok(DeviceHubSnapshot {
            schema_version: DEVICE_HUB_SCHEMA_VERSION,
            emergency_stop: settings.emergency_stop,
            emergency_stop_reason: settings.emergency_stop_reason,
            execution_enabled: false,
            devices: views,
        })
    }

    /// Renames a device without affecting its UUID, trust state, generation, or grants.
    pub async fn rename_device(
        &self,
        device_id: &str,
        new_display_name: &str,
        actor: &str,
        now_ms: i64,
    ) -> Result<RegisteredDeviceRecord, DeviceHubStoreError> {
        self.journal
            .device_hub_rename_device(device_id, new_display_name, actor, now_ms)
            .await
    }

    /// Updates observed connection state for a device without altering trust or grants.
    pub async fn update_connection_state(
        &self,
        device_id: &str,
        state: ConnectionState,
        last_seen_ms: Option<i64>,
        now_ms: i64,
    ) -> Result<RegisteredDeviceRecord, DeviceHubStoreError> {
        self.journal
            .device_hub_update_connection_state(device_id, state, last_seen_ms, now_ms)
            .await
    }

    /// Starts pairing by pinning an expected fingerprint (`PairingPending`).
    pub async fn begin_pairing(
        &self,
        device_id: &str,
        expected_fingerprint: &str,
        actor: &str,
        now_ms: i64,
    ) -> Result<RegisteredDeviceRecord, DeviceHubStoreError> {
        let existing_grants = self
            .journal
            .device_hub_list_grants_for_device(device_id)
            .await
            .unwrap_or_default();
        let record = self
            .journal
            .device_hub_begin_pairing(device_id, expected_fingerprint, actor, now_ms)
            .await?;
        self.clear_permission_grants(&existing_grants).await;
        Ok(record)
    }

    /// Refuses unverified pairing promotion; a caller boolean is not target proof.
    pub async fn confirm_pairing(
        &self,
        device_id: &str,
        verified_fingerprint: &str,
        secret_ref: Option<&str>,
        target_confirmed: bool,
        actor: &str,
        now_ms: i64,
    ) -> Result<RegisteredDeviceRecord, DeviceHubStoreError> {
        self.journal
            .device_hub_confirm_pairing(
                device_id,
                verified_fingerprint,
                secret_ref,
                target_confirmed,
                actor,
                now_ms,
            )
            .await
    }

    /// Rotates cryptographic identity, invalidating grants and forcing re-verification.
    pub async fn rotate_device_identity(
        &self,
        device_id: &str,
        new_fingerprint: &str,
        actor: &str,
        now_ms: i64,
    ) -> Result<RegisteredDeviceRecord, DeviceHubStoreError> {
        let existing_grants = self
            .journal
            .device_hub_list_grants_for_device(device_id)
            .await
            .unwrap_or_default();
        let record = self
            .journal
            .device_hub_rotate_identity(device_id, new_fingerprint, actor, now_ms)
            .await?;
        self.clear_permission_grants(&existing_grants).await;
        Ok(record)
    }

    /// Revokes access to a device, disconnects it, advances generation, and
    /// revokes all durable and in-memory permission grants.
    pub async fn revoke_device(
        &self,
        device_id: &str,
        reason_code: &str,
        actor: &str,
        now_ms: i64,
    ) -> Result<RegisteredDeviceRecord, DeviceHubStoreError> {
        let existing_grants = self
            .journal
            .device_hub_list_grants_for_device(device_id)
            .await
            .unwrap_or_default();
        let record = self
            .journal
            .device_hub_revoke_device(device_id, reason_code, actor, now_ms)
            .await?;
        self.clear_permission_grants(&existing_grants).await;
        Ok(record)
    }

    /// Removes a device and revokes all its grants while retaining redacted evidence.
    pub async fn remove_device(
        &self,
        device_id: &str,
        reason_code: &str,
        actor: &str,
        now_ms: i64,
    ) -> Result<(), DeviceHubStoreError> {
        let existing_grants = self
            .journal
            .device_hub_list_grants_for_device(device_id)
            .await
            .unwrap_or_default();
        self.journal
            .device_hub_remove_device(device_id, reason_code, actor, now_ms)
            .await?;
        self.clear_permission_grants(&existing_grants).await;
        Ok(())
    }

    /// Stores a discovery candidate in its own table separated from paired devices.
    pub async fn record_discovery_candidate(
        &self,
        candidate: &DiscoveryCandidateRecord,
        now_ms: i64,
    ) -> Result<DiscoveryCandidateRecord, DeviceHubStoreError> {
        self.journal
            .device_hub_upsert_discovery_candidate(candidate, now_ms)
            .await
    }

    /// Lists non-expired discovery candidates.
    pub async fn list_discovery_candidates(
        &self,
        now_ms: i64,
    ) -> Result<Vec<DiscoveryCandidateRecord>, DeviceHubStoreError> {
        self.journal
            .device_hub_list_discovery_candidates(now_ms)
            .await
    }

    /// Grant activation is unavailable until authenticated pairing and dispatch exist.
    pub async fn issue_grant(
        &self,
        _input: &NewGrantInput,
        _actor: &str,
        _now_ms: i64,
    ) -> Result<DeviceGrantRecord, DeviceHubStoreError> {
        Err(DeviceHubStoreError::Conflict(
            "authenticated_adapter_unavailable".to_owned(),
        ))
    }

    // Fixture-only durable grant bookkeeping.
    #[cfg(test)]
    async fn fixture_issue_grant(
        &self,
        input: &NewGrantInput,
        actor: &str,
        now_ms: i64,
    ) -> Result<DeviceGrantRecord, DeviceHubStoreError> {
        let grant = self
            .journal
            .device_hub_issue_grant(input, actor, now_ms)
            .await?;
        self.install_permission_path_grant(&grant, now_ms).await?;
        Ok(grant)
    }

    /// Delegated grant activation is unavailable in the registry-only stage.
    #[allow(clippy::too_many_arguments)]
    pub async fn delegate_grant(
        &self,
        _parent_grant_id: &str,
        _principal: DevicePrincipal,
        _scope: impl Into<String>,
        _max_calls: u32,
        _expires_at_ms: i64,
        _actor: &str,
        _now_ms: i64,
    ) -> Result<DeviceGrantRecord, DeviceHubStoreError> {
        Err(DeviceHubStoreError::Conflict(
            "authenticated_adapter_unavailable".to_owned(),
        ))
    }

    // Fixture-only delegated grant bookkeeping.
    #[cfg(test)]
    #[allow(clippy::too_many_arguments)]
    async fn fixture_delegate_grant(
        &self,
        parent_grant_id: &str,
        principal: DevicePrincipal,
        scope: impl Into<String>,
        max_calls: u32,
        expires_at_ms: i64,
        actor: &str,
        now_ms: i64,
    ) -> Result<DeviceGrantRecord, DeviceHubStoreError> {
        let parent = self
            .journal
            .device_hub_get_grant(parent_grant_id)
            .await?
            .ok_or_else(|| DeviceHubStoreError::NotFound("parent_grant_not_found".to_owned()))?;
        let input = NewGrantInput {
            grant_id: None,
            device_id: parent.device_id,
            operation: parent.operation,
            scope: scope.into(),
            principal_kind: principal.kind,
            principal_id: principal.id,
            parent_grant_id: Some(parent.grant_id),
            max_calls,
            expires_at_ms,
        };
        self.fixture_issue_grant(&input, actor, now_ms).await
    }

    /// Revokes one grant and all of its delegated descendants, clearing
    /// corresponding entries from [`PermissionEngine`].
    pub async fn revoke_grant(
        &self,
        grant_id: &str,
        reason_code: &str,
        actor: &str,
        now_ms: i64,
    ) -> Result<usize, DeviceHubStoreError> {
        let grant = self
            .journal
            .device_hub_get_grant(grant_id)
            .await?
            .ok_or_else(|| DeviceHubStoreError::NotFound("grant_not_found".to_owned()))?;
        let all_device_grants = self
            .journal
            .device_hub_list_grants_for_device(&grant.device_id)
            .await?;
        let revoked = self
            .journal
            .device_hub_revoke_grant(grant_id, reason_code, actor, now_ms)
            .await?;
        let updated_grants = self
            .journal
            .device_hub_list_grants_for_device(&grant.device_id)
            .await?;
        for before in &all_device_grants {
            if updated_grants
                .iter()
                .any(|after| after.grant_id == before.grant_id && after.revoked)
            {
                self.clear_single_permission_grant(before).await;
            }
        }
        let _ = self.sync_active_grants_to_permissions(now_ms).await;
        Ok(revoked)
    }

    /// Lists grants stored for a registered device.
    pub async fn list_grants_for_device(
        &self,
        device_id: &str,
    ) -> Result<Vec<DeviceGrantRecord>, DeviceHubStoreError> {
        self.journal
            .device_hub_list_grants_for_device(device_id)
            .await
    }

    /// Reads safety settings with actual execution unavailable in this stage.
    pub async fn settings(&self) -> Result<DeviceHubSettingsRecord, DeviceHubStoreError> {
        let mut settings = self.journal.device_hub_settings().await?;
        settings.execution_enabled = false;
        Ok(settings)
    }

    /// Toggles the durable emergency stop switch.
    pub async fn set_emergency_stop(
        &self,
        enabled: bool,
        reason_code: &str,
        actor: &str,
        now_ms: i64,
    ) -> Result<DeviceHubSettingsRecord, DeviceHubStoreError> {
        self.journal
            .device_hub_set_emergency_stop(enabled, reason_code, actor, now_ms)
            .await
    }

    /// Toggles execution for safe rollback without losing devices or audit evidence.
    pub async fn set_execution_enabled(
        &self,
        enabled: bool,
        reason_code: &str,
        actor: &str,
        now_ms: i64,
    ) -> Result<DeviceHubSettingsRecord, DeviceHubStoreError> {
        self.journal
            .device_hub_set_execution_enabled(enabled, reason_code, actor, now_ms)
            .await
    }

    /// Lists bounded redacted journal entries for the hub or one device.
    pub async fn list_journal(
        &self,
        device_id: Option<&str>,
        limit: usize,
    ) -> Result<Vec<DeviceJournalEntryRecord>, DeviceHubStoreError> {
        self.journal.device_hub_list_journal(device_id, limit).await
    }

    /// Registry-only production gate. It cannot issue an executable ticket
    /// until authenticated target identity, trusted runtime principal and
    /// atomic effect-time admission are implemented.
    pub async fn authorize_dispatch(
        &self,
        action: &DeviceAction,
        _operation: DeviceOperation,
        _required_scope: &str,
        now_ms: i64,
    ) -> Result<AuthorizedDispatchTicket, DeviceRefusalReason> {
        let reason = match self.journal.device_hub_settings().await {
            Ok(settings) if settings.emergency_stop => DeviceRefusalReason::EmergencyStopActive,
            Ok(settings) if !settings.execution_enabled => DeviceRefusalReason::ExecutionDisabled,
            Ok(_) => DeviceRefusalReason::AuthenticatedAdapterUnavailable,
            Err(_) => DeviceRefusalReason::MalformedInput,
        };
        self.record_refusal(&action.device_id, reason, &action.principal.id, now_ms)
            .await;
        Err(reason)
    }

    // Exercise durable policy bookkeeping in isolated synthetic tests only.
    // These checks do not prove a live peer or safely fence a physical effect.
    #[cfg(test)]
    async fn fixture_authorize_policy(
        &self,
        action: &DeviceAction,
        operation: DeviceOperation,
        required_scope: &str,
        now_ms: i64,
    ) -> Result<AuthorizedDispatchTicket, DeviceRefusalReason> {
        let settings = match self.journal.device_hub_settings().await {
            Ok(settings) => settings,
            Err(_) => return Err(DeviceRefusalReason::MalformedInput),
        };
        if settings.emergency_stop {
            self.record_refusal(
                &action.device_id,
                DeviceRefusalReason::EmergencyStopActive,
                &action.principal.id,
                now_ms,
            )
            .await;
            return Err(DeviceRefusalReason::EmergencyStopActive);
        }
        if !settings.execution_enabled {
            self.record_refusal(
                &action.device_id,
                DeviceRefusalReason::ExecutionDisabled,
                &action.principal.id,
                now_ms,
            )
            .await;
            return Err(DeviceRefusalReason::ExecutionDisabled);
        }

        if let Err(reason) = validate_action_input(action, required_scope, now_ms) {
            self.record_refusal(&action.device_id, reason, &action.principal.id, now_ms)
                .await;
            return Err(reason);
        }
        let normalized_scope = match normalize_scope(required_scope) {
            Ok(scope) => scope,
            Err(_) => {
                self.record_refusal(
                    &action.device_id,
                    DeviceRefusalReason::MalformedInput,
                    &action.principal.id,
                    now_ms,
                )
                .await;
                return Err(DeviceRefusalReason::MalformedInput);
            }
        };

        let device = match self.journal.device_hub_get_device(&action.device_id).await {
            Ok(Some(device)) => device,
            Ok(None) => {
                self.record_refusal(
                    &action.device_id,
                    DeviceRefusalReason::DeviceNotFound,
                    &action.principal.id,
                    now_ms,
                )
                .await;
                return Err(DeviceRefusalReason::DeviceNotFound);
            }
            Err(_) => {
                self.record_refusal(
                    &action.device_id,
                    DeviceRefusalReason::MalformedInput,
                    &action.principal.id,
                    now_ms,
                )
                .await;
                return Err(DeviceRefusalReason::MalformedInput);
            }
        };

        match device.trust_state {
            TrustState::Revoked => {
                self.record_refusal(
                    &device.device_id,
                    DeviceRefusalReason::DeviceRevoked,
                    &action.principal.id,
                    now_ms,
                )
                .await;
                return Err(DeviceRefusalReason::DeviceRevoked);
            }
            TrustState::Unpaired | TrustState::PairingPending => {
                self.record_refusal(
                    &device.device_id,
                    DeviceRefusalReason::DeviceNotPaired,
                    &action.principal.id,
                    now_ms,
                )
                .await;
                return Err(DeviceRefusalReason::DeviceNotPaired);
            }
            TrustState::Trusted => {}
        }

        let Some(identity_fingerprint) = device
            .identity_fingerprint
            .as_deref()
            .filter(|fp| is_valid_fingerprint(fp))
        else {
            self.record_refusal(
                &device.device_id,
                DeviceRefusalReason::IdentityMissingOrMismatch,
                &action.principal.id,
                now_ms,
            )
            .await;
            return Err(DeviceRefusalReason::IdentityMissingOrMismatch);
        };

        if action.expected_generation != device.generation {
            self.record_refusal(
                &device.device_id,
                DeviceRefusalReason::GenerationMismatch,
                &action.principal.id,
                now_ms,
            )
            .await;
            return Err(DeviceRefusalReason::GenerationMismatch);
        }

        if !device
            .capabilities
            .iter()
            .any(|cap| cap == &action.capability_id)
        {
            self.record_refusal(
                &device.device_id,
                DeviceRefusalReason::CapabilityNotDeclared,
                &action.principal.id,
                now_ms,
            )
            .await;
            return Err(DeviceRefusalReason::CapabilityNotDeclared);
        }

        match self
            .journal
            .device_hub_get_idempotency_record(&device.device_id, &action.idempotency_key)
            .await
        {
            Ok(Some(_)) => {
                self.record_refusal(
                    &device.device_id,
                    DeviceRefusalReason::ReplayDetected,
                    &action.principal.id,
                    now_ms,
                )
                .await;
                return Err(DeviceRefusalReason::ReplayDetected);
            }
            Ok(None) => {}
            Err(_) => {
                self.record_refusal(
                    &device.device_id,
                    DeviceRefusalReason::MalformedInput,
                    &action.principal.id,
                    now_ms,
                )
                .await;
                return Err(DeviceRefusalReason::MalformedInput);
            }
        }

        let grants = match self
            .journal
            .device_hub_list_grants_for_device(&device.device_id)
            .await
        {
            Ok(grants) => grants,
            Err(_) => {
                self.record_refusal(
                    &device.device_id,
                    DeviceRefusalReason::GrantMissingOrInvalid,
                    &action.principal.id,
                    now_ms,
                )
                .await;
                return Err(DeviceRefusalReason::GrantMissingOrInvalid);
            }
        };

        let matching_grant = match select_matching_grant(
            &grants,
            &device,
            identity_fingerprint,
            operation,
            &normalized_scope,
            &action.principal,
            now_ms,
        ) {
            Ok(grant) => grant,
            Err(reason) => {
                self.record_refusal(&device.device_id, reason, &action.principal.id, now_ms)
                    .await;
                return Err(reason);
            }
        };

        let permission = permission_for_operation(operation);
        let subject =
            match canonical_device_subject(&device.device_id, operation, &normalized_scope) {
                Ok(subject) => subject,
                Err(_) => {
                    self.record_refusal(
                        &device.device_id,
                        DeviceRefusalReason::MalformedInput,
                        &action.principal.id,
                        now_ms,
                    )
                    .await;
                    return Err(DeviceRefusalReason::MalformedInput);
                }
            };
        let decision = self
            .permissions
            .check_scoped_with_subject(
                permission,
                &PermissionCheck {
                    session_id: action.session_id,
                    path: Some(&subject),
                    command: None,
                },
                &subject,
            )
            .await;

        match decision {
            PermissionDecision::Allowed => {}
            PermissionDecision::Denied => {
                self.record_refusal(
                    &device.device_id,
                    DeviceRefusalReason::PermissionDenied,
                    &action.principal.id,
                    now_ms,
                )
                .await;
                return Err(DeviceRefusalReason::PermissionDenied);
            }
            PermissionDecision::NeedsApproval => {
                let Some(approval_id) = action.approval_ref else {
                    self.record_refusal(
                        &device.device_id,
                        DeviceRefusalReason::PermissionNeedsApproval,
                        &action.principal.id,
                        now_ms,
                    )
                    .await;
                    return Err(DeviceRefusalReason::PermissionNeedsApproval);
                };
                let claimed = self
                    .permissions
                    .claim_approval_for_call(
                        approval_id,
                        CallIdentity {
                            task_id: action.task_id,
                            session_id: action.session_id,
                            tool_name: &action.capability_id,
                            permission,
                            scope: &subject,
                            input: &action.args,
                        },
                    )
                    .await;
                if claimed != Some(ApprovalState::Granted) {
                    self.record_refusal(
                        &device.device_id,
                        DeviceRefusalReason::ApprovalRefMissingOrMismatch,
                        &action.principal.id,
                        now_ms,
                    )
                    .await;
                    return Err(DeviceRefusalReason::ApprovalRefMissingOrMismatch);
                }
            }
        }

        let action_hash = canonical_action_hash(action, operation, &normalized_scope);
        let consumed = self
            .journal
            .device_hub_consume_grant_and_record_idempotency(
                &matching_grant.grant_id,
                &device.device_id,
                device.generation,
                identity_fingerprint,
                &action.idempotency_key,
                &action_hash,
                "admitted",
                &action.principal.id,
                now_ms,
            )
            .await;

        if let Err(error) = consumed {
            let reason = match error {
                DeviceHubStoreError::Conflict(ref message) if message == "replay_detected" => {
                    DeviceRefusalReason::ReplayDetected
                }
                _ => DeviceRefusalReason::GrantMissingOrInvalid,
            };
            self.record_refusal(&device.device_id, reason, &action.principal.id, now_ms)
                .await;
            return Err(reason);
        }

        Ok(AuthorizedDispatchTicket {
            device_id: device.device_id,
            device_generation: device.generation,
            identity_fingerprint: identity_fingerprint.to_owned(),
            grant_id: matching_grant.grant_id,
            operation,
            scope: normalized_scope,
            action_hash,
            idempotency_key: action.idempotency_key.clone(),
        })
    }

    /// Registry-only dispatch boundary: the adapter callback is never invoked.
    pub async fn dispatch_with_adapter<F>(
        &self,
        action: &DeviceAction,
        operation: DeviceOperation,
        required_scope: &str,
        now_ms: i64,
        _adapter: F,
    ) -> DeviceEffect
    where
        F: FnOnce(AuthorizedDispatchTicket) -> DeviceEffect,
    {
        match self
            .authorize_dispatch(action, operation, required_scope, now_ms)
            .await
        {
            Ok(_) => DeviceEffect::Unavailable {
                reason_code: "authenticated_adapter_unavailable".to_owned(),
            },
            Err(reason_code) => DeviceEffect::Refused { reason_code },
        }
    }

    #[cfg(test)]
    async fn install_permission_path_grant(
        &self,
        grant: &DeviceGrantRecord,
        now_ms: i64,
    ) -> Result<(), DeviceHubStoreError> {
        let subject = canonical_device_subject(&grant.device_id, grant.operation, &grant.scope)?;
        let session_id = match grant.principal_kind {
            GrantPrincipalKind::Session => Uuid::parse_str(&grant.principal_id).ok(),
            _ => None,
        };
        let remaining_ms = grant.expires_at_ms.saturating_sub(now_ms).max(1) as u64;
        self.permissions
            .set_path_grant(
                permission_for_operation(grant.operation),
                subject,
                PermissionMode::Allow,
                session_id,
                Some(Duration::from_millis(remaining_ms)),
            )
            .await;
        Ok(())
    }

    async fn clear_single_permission_grant(&self, grant: &DeviceGrantRecord) {
        if let Ok(subject) =
            canonical_device_subject(&grant.device_id, grant.operation, &grant.scope)
        {
            let session_id = match grant.principal_kind {
                GrantPrincipalKind::Session => Uuid::parse_str(&grant.principal_id).ok(),
                _ => None,
            };
            self.permissions
                .clear_path_grant(
                    permission_for_operation(grant.operation),
                    &subject,
                    session_id,
                )
                .await;
        }
    }

    async fn clear_permission_grants(&self, grants: &[DeviceGrantRecord]) {
        for grant in grants {
            self.clear_single_permission_grant(grant).await;
        }
    }

    async fn record_refusal(
        &self,
        device_id: &str,
        reason: DeviceRefusalReason,
        actor: &str,
        now_ms: i64,
    ) {
        let safe_device = if is_valid_uuid(device_id) {
            device_id
        } else {
            "unknown"
        };
        let safe_actor = if !actor.trim().is_empty()
            && actor.len() <= 120
            && !actor
                .chars()
                .any(|ch| ch.is_control() || ch.is_whitespace())
        {
            actor
        } else {
            "unknown"
        };
        let _ = self
            .journal
            .device_hub_append_journal(
                safe_device,
                "dispatch.refused",
                reason.as_str(),
                safe_actor,
                &serde_json::json!({ "reason_code": reason.as_str() }),
                now_ms.max(0),
            )
            .await;
    }
}

#[cfg(test)]
fn validate_action_input(
    action: &DeviceAction,
    required_scope: &str,
    now_ms: i64,
) -> Result<(), DeviceRefusalReason> {
    if now_ms < 0
        || !is_valid_uuid(&action.device_id)
        || action.expected_generation == 0
        || action.capability_id.trim().is_empty()
        || action.capability_id.len() > 80
        || action.idempotency_key.trim().is_empty()
        || action.idempotency_key.len() > MAX_ACTION_IDEMPOTENCY_KEY_BYTES
        || action
            .idempotency_key
            .chars()
            .any(|ch| ch.is_control() || ch.is_whitespace())
        || action.principal.id.trim().is_empty()
        || action.principal.id.len() > 128
        || action
            .principal
            .id
            .chars()
            .any(|ch| ch.is_control() || ch.is_whitespace())
        || normalize_scope(required_scope).is_err()
    {
        return Err(DeviceRefusalReason::MalformedInput);
    }
    let canonical_args = fingerprint_input(&action.args);
    if canonical_args.len() > MAX_ACTION_ARGS_BYTES {
        return Err(DeviceRefusalReason::MalformedInput);
    }
    if action.deadline_ms <= now_ms {
        return Err(DeviceRefusalReason::DeadlineExpired);
    }
    Ok(())
}

#[cfg(test)]
fn select_matching_grant(
    grants: &[DeviceGrantRecord],
    device: &RegisteredDeviceRecord,
    identity_fingerprint: &str,
    operation: DeviceOperation,
    required_scope: &str,
    principal: &DevicePrincipal,
    now_ms: i64,
) -> Result<DeviceGrantRecord, DeviceRefusalReason> {
    let mut best_failure: Option<DeviceRefusalReason> = None;

    for grant in grants {
        if grant.operation != operation {
            continue;
        }
        if grant.device_id != device.device_id {
            continue;
        }
        if grant.principal_kind != principal.kind || grant.principal_id != principal.id {
            best_failure.get_or_insert(DeviceRefusalReason::GrantPrincipalMismatch);
            continue;
        }
        if !scope_is_narrower_or_equal(&grant.scope, required_scope) {
            best_failure = Some(DeviceRefusalReason::GrantScopeMismatch);
            continue;
        }
        if grant.revoked {
            best_failure = Some(DeviceRefusalReason::GrantRevoked);
            continue;
        }
        if grant.device_generation != device.generation
            || grant.identity_fingerprint != identity_fingerprint
        {
            best_failure = Some(DeviceRefusalReason::GenerationMismatch);
            continue;
        }
        if grant.expires_at_ms <= now_ms {
            best_failure = Some(DeviceRefusalReason::GrantExpired);
            continue;
        }
        if grant.used_calls >= grant.max_calls {
            best_failure = Some(DeviceRefusalReason::GrantBudgetExhausted);
            continue;
        }
        return Ok(grant.clone());
    }

    Err(best_failure.unwrap_or(DeviceRefusalReason::GrantMissingOrInvalid))
}

#[cfg(test)]
#[path = "device_hub_tests.rs"]
mod tests;
