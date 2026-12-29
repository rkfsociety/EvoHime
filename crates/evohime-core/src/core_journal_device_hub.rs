//! Core `EventJournal` persistence wrappers for Eva Device Hub (plan 210.1).

use crate::EventJournal;
#[cfg(test)]
use evohime_local_storage::device_hub_store::NewGrantInput;
use evohime_local_storage::device_hub_store::{
    self as store, ConnectionState, DeviceGrantRecord, DeviceHubSettingsRecord,
    DeviceHubStoreError, DeviceJournalEntryRecord, DiscoveryCandidateRecord, IdempotencyRecord,
    NewDeviceInput, RegisteredDeviceRecord,
};

impl EventJournal {
    /// Registers a new unpaired local device in the shared Core SQLite database.
    pub async fn device_hub_add_device(
        &self,
        input: &NewDeviceInput,
        actor: &str,
        now_ms: i64,
    ) -> Result<RegisteredDeviceRecord, DeviceHubStoreError> {
        let database = self.database.lock().await;
        store::add_device(database.connection(), input, actor, now_ms)
    }

    /// Reads one registered device by its canonical UUID.
    pub async fn device_hub_get_device(
        &self,
        device_id: &str,
    ) -> Result<Option<RegisteredDeviceRecord>, DeviceHubStoreError> {
        let database = self.database.lock().await;
        store::get_device(database.connection(), device_id)
    }

    /// Lists all registered devices in the local registry.
    pub async fn device_hub_list_devices(
        &self,
    ) -> Result<Vec<RegisteredDeviceRecord>, DeviceHubStoreError> {
        let database = self.database.lock().await;
        store::list_devices(database.connection())
    }

    /// Renames a registered device without modifying trust or grants.
    pub async fn device_hub_rename_device(
        &self,
        device_id: &str,
        new_display_name: &str,
        actor: &str,
        now_ms: i64,
    ) -> Result<RegisteredDeviceRecord, DeviceHubStoreError> {
        let database = self.database.lock().await;
        store::rename_device(
            database.connection(),
            device_id,
            new_display_name,
            actor,
            now_ms,
        )
    }

    /// Updates observed connection state for a registered device.
    pub async fn device_hub_update_connection_state(
        &self,
        device_id: &str,
        state: ConnectionState,
        last_seen_ms: Option<i64>,
        now_ms: i64,
    ) -> Result<RegisteredDeviceRecord, DeviceHubStoreError> {
        let database = self.database.lock().await;
        store::update_connection_state(
            database.connection(),
            device_id,
            state,
            last_seen_ms,
            now_ms,
        )
    }

    /// Starts pairing for a registered device by pinning an expected fingerprint.
    pub async fn device_hub_begin_pairing(
        &self,
        device_id: &str,
        expected_fingerprint: &str,
        actor: &str,
        now_ms: i64,
    ) -> Result<RegisteredDeviceRecord, DeviceHubStoreError> {
        let database = self.database.lock().await;
        store::begin_pairing(
            database.connection(),
            device_id,
            expected_fingerprint,
            actor,
            now_ms,
        )
    }

    /// Refuses pairing promotion without authenticated target verification.
    pub async fn device_hub_confirm_pairing(
        &self,
        device_id: &str,
        verified_fingerprint: &str,
        secret_ref: Option<&str>,
        target_confirmed: bool,
        actor: &str,
        now_ms: i64,
    ) -> Result<RegisteredDeviceRecord, DeviceHubStoreError> {
        let database = self.database.lock().await;
        store::confirm_pairing(
            database.connection(),
            device_id,
            verified_fingerprint,
            secret_ref,
            target_confirmed,
            actor,
            now_ms,
        )
    }

    /// Rotates a device's cryptographic identity, invalidating prior grants.
    pub async fn device_hub_rotate_identity(
        &self,
        device_id: &str,
        new_fingerprint: &str,
        actor: &str,
        now_ms: i64,
    ) -> Result<RegisteredDeviceRecord, DeviceHubStoreError> {
        let database = self.database.lock().await;
        store::rotate_device_identity(
            database.connection(),
            device_id,
            new_fingerprint,
            actor,
            now_ms,
        )
    }

    /// Revokes device trust, advances generation, disconnects, and revokes grants.
    pub async fn device_hub_revoke_device(
        &self,
        device_id: &str,
        reason_code: &str,
        actor: &str,
        now_ms: i64,
    ) -> Result<RegisteredDeviceRecord, DeviceHubStoreError> {
        let database = self.database.lock().await;
        store::revoke_device(database.connection(), device_id, reason_code, actor, now_ms)
    }

    /// Removes a device while retaining redacted audit evidence.
    pub async fn device_hub_remove_device(
        &self,
        device_id: &str,
        reason_code: &str,
        actor: &str,
        now_ms: i64,
    ) -> Result<(), DeviceHubStoreError> {
        let database = self.database.lock().await;
        store::remove_device(database.connection(), device_id, reason_code, actor, now_ms)
    }

    /// Stores a discovery candidate outside the paired device table.
    pub async fn device_hub_upsert_discovery_candidate(
        &self,
        candidate: &DiscoveryCandidateRecord,
        now_ms: i64,
    ) -> Result<DiscoveryCandidateRecord, DeviceHubStoreError> {
        let database = self.database.lock().await;
        store::upsert_discovery_candidate(database.connection(), candidate, now_ms)
    }

    /// Lists non-expired discovery candidates.
    pub async fn device_hub_list_discovery_candidates(
        &self,
        now_ms: i64,
    ) -> Result<Vec<DiscoveryCandidateRecord>, DeviceHubStoreError> {
        let database = self.database.lock().await;
        store::list_discovery_candidates(database.connection(), now_ms)
    }

    /// Issues a scoped grant bound to a trusted device generation and fingerprint.
    #[cfg(test)]
    pub(crate) async fn device_hub_issue_grant(
        &self,
        input: &NewGrantInput,
        actor: &str,
        now_ms: i64,
    ) -> Result<DeviceGrantRecord, DeviceHubStoreError> {
        let database = self.database.lock().await;
        store::issue_grant(database.connection(), input, actor, now_ms)
    }

    /// Fetches a single grant by UUID.
    pub async fn device_hub_get_grant(
        &self,
        grant_id: &str,
    ) -> Result<Option<DeviceGrantRecord>, DeviceHubStoreError> {
        let database = self.database.lock().await;
        store::get_grant(database.connection(), grant_id)
    }

    /// Lists grants associated with a registered device.
    pub async fn device_hub_list_grants_for_device(
        &self,
        device_id: &str,
    ) -> Result<Vec<DeviceGrantRecord>, DeviceHubStoreError> {
        let database = self.database.lock().await;
        store::list_grants_for_device(database.connection(), device_id)
    }

    /// Counts active grants for a device at its current generation.
    pub async fn device_hub_count_active_grants(
        &self,
        device_id: &str,
        generation: u64,
        now_ms: i64,
    ) -> Result<usize, DeviceHubStoreError> {
        let database = self.database.lock().await;
        store::count_active_grants(database.connection(), device_id, generation, now_ms)
    }

    /// Revokes a grant and any delegated descendant grants.
    pub async fn device_hub_revoke_grant(
        &self,
        grant_id: &str,
        reason_code: &str,
        actor: &str,
        now_ms: i64,
    ) -> Result<usize, DeviceHubStoreError> {
        let database = self.database.lock().await;
        store::revoke_grant(database.connection(), grant_id, reason_code, actor, now_ms)
    }

    /// Atomically consumes one grant call and records replay-protection state.
    #[allow(clippy::too_many_arguments)]
    #[cfg(test)]
    pub(crate) async fn device_hub_consume_grant_and_record_idempotency(
        &self,
        grant_id: &str,
        device_id: &str,
        expected_generation: u64,
        expected_fingerprint: &str,
        idempotency_key: &str,
        action_hash: &str,
        effect_status: &str,
        actor: &str,
        now_ms: i64,
    ) -> Result<DeviceGrantRecord, DeviceHubStoreError> {
        let database = self.database.lock().await;
        store::consume_grant_and_record_idempotency(
            database.connection(),
            grant_id,
            device_id,
            expected_generation,
            expected_fingerprint,
            idempotency_key,
            action_hash,
            effect_status,
            actor,
            now_ms,
        )
    }

    /// Checks whether a `(device_id, idempotency_key)` pair was already recorded.
    pub async fn device_hub_get_idempotency_record(
        &self,
        device_id: &str,
        idempotency_key: &str,
    ) -> Result<Option<IdempotencyRecord>, DeviceHubStoreError> {
        let database = self.database.lock().await;
        store::get_idempotency_record(database.connection(), device_id, idempotency_key)
    }

    /// Reads persisted Device Hub safety settings.
    pub async fn device_hub_settings(
        &self,
    ) -> Result<DeviceHubSettingsRecord, DeviceHubStoreError> {
        let database = self.database.lock().await;
        store::get_settings(database.connection())
    }

    /// Persists emergency stop state.
    pub async fn device_hub_set_emergency_stop(
        &self,
        enabled: bool,
        reason_code: &str,
        actor: &str,
        now_ms: i64,
    ) -> Result<DeviceHubSettingsRecord, DeviceHubStoreError> {
        let database = self.database.lock().await;
        store::set_emergency_stop(database.connection(), enabled, reason_code, actor, now_ms)
    }

    /// Persists the rollback execution toggle without deleting evidence.
    pub async fn device_hub_set_execution_enabled(
        &self,
        enabled: bool,
        reason_code: &str,
        actor: &str,
        now_ms: i64,
    ) -> Result<DeviceHubSettingsRecord, DeviceHubStoreError> {
        let database = self.database.lock().await;
        store::set_execution_enabled(database.connection(), enabled, reason_code, actor, now_ms)
    }

    /// Appends a bounded redacted audit journal entry.
    pub async fn device_hub_append_journal(
        &self,
        device_id: &str,
        event_kind: &str,
        reason_code: &str,
        actor: &str,
        redacted_summary: &serde_json::Value,
        recorded_at_ms: i64,
    ) -> Result<(), DeviceHubStoreError> {
        let database = self.database.lock().await;
        store::append_journal_entry(
            database.connection(),
            device_id,
            event_kind,
            reason_code,
            actor,
            redacted_summary,
            recorded_at_ms,
        )
    }

    /// Lists bounded redacted journal entries for the hub or one device.
    pub async fn device_hub_list_journal(
        &self,
        device_id: Option<&str>,
        limit: usize,
    ) -> Result<Vec<DeviceJournalEntryRecord>, DeviceHubStoreError> {
        let database = self.database.lock().await;
        store::list_journal_entries(database.connection(), device_id, limit)
    }
}
