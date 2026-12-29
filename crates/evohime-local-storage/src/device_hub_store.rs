//! Local SQLite persistence for Eva Device Hub (plan 210.1).
//!
//! Stores registered devices, separated discovery candidates, scoped grants,
//! replay/idempotency records, hub safety settings, and a bounded redacted
//! audit journal. Raw secrets and credentials are never stored here; only
//! opaque secure-storage references (`secret_ref`) are accepted.

use rusqlite::{params, Connection, OptionalExtension, Transaction};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

/// Current payload schema version for Device Hub storage records.
pub const DEVICE_HUB_SCHEMA_VERSION: u32 = 1;
/// Maximum number of registered devices allowed in the local registry.
pub const MAX_DEVICES: usize = 128;
/// Maximum number of discovery candidates retained outside the paired registry.
pub const MAX_DISCOVERY_CANDIDATES: usize = 128;
/// Maximum number of grants retained per registered device.
pub const MAX_GRANTS_PER_DEVICE: usize = 64;
/// Maximum number of capabilities declared for a single device.
pub const MAX_CAPABILITIES_PER_DEVICE: usize = 64;
/// Maximum number of redacted journal rows retained in SQLite.
pub const MAX_JOURNAL_ENTRIES: usize = 1_000;
/// Maximum number of idempotency records retained for replay protection.
pub const MAX_IDEMPOTENCY_ENTRIES: usize = 2_000;
/// Maximum UTF-8 byte length of a device display name.
pub const MAX_DISPLAY_NAME_BYTES: usize = 120;
/// Maximum UTF-8 byte length of a device endpoint string.
pub const MAX_ENDPOINT_BYTES: usize = 256;
/// Maximum UTF-8 byte length of a normalized grant scope.
pub const MAX_SCOPE_BYTES: usize = 160;
/// Maximum UTF-8 byte length of a capability identifier.
pub const MAX_CAPABILITY_ID_BYTES: usize = 80;
/// Maximum UTF-8 byte length of an idempotency key.
pub const MAX_IDEMPOTENCY_KEY_BYTES: usize = 128;
/// Maximum UTF-8 byte length of a reason code or actor tag.
pub const MAX_REASON_BYTES: usize = 120;

/// Supported transport classes for Eva Device Hub devices.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeviceTransport {
    /// Local network transport over an authenticated channel.
    Lan,
    /// SSH with host-key pinning.
    Ssh,
    /// USB OTG serial transport.
    UsbSerial,
    /// Bluetooth Low Energy GATT transport.
    BluetoothLe,
    /// Authenticated HTTPS API transport.
    HttpsApi,
    /// Authenticated MQTT over TLS transport.
    MqttTls,
    /// Explicitly authorized Android Debug Bridge transport.
    Adb,
    /// Authenticated EvoHime Windows companion over LAN.
    WindowsCompanion,
}

impl DeviceTransport {
    /// Returns the canonical database and wire representation.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Lan => "lan",
            Self::Ssh => "ssh",
            Self::UsbSerial => "usb_serial",
            Self::BluetoothLe => "bluetooth_le",
            Self::HttpsApi => "https_api",
            Self::MqttTls => "mqtt_tls",
            Self::Adb => "adb",
            Self::WindowsCompanion => "windows_companion",
        }
    }

    /// Parses a canonical transport identifier.
    pub fn parse(value: &str) -> Result<Self, DeviceHubStoreError> {
        match value {
            "lan" => Ok(Self::Lan),
            "ssh" => Ok(Self::Ssh),
            "usb_serial" => Ok(Self::UsbSerial),
            "bluetooth_le" => Ok(Self::BluetoothLe),
            "https_api" => Ok(Self::HttpsApi),
            "mqtt_tls" => Ok(Self::MqttTls),
            "adb" => Ok(Self::Adb),
            "windows_companion" => Ok(Self::WindowsCompanion),
            _ => Err(DeviceHubStoreError::InvalidInput(
                "unsupported_transport".to_owned(),
            )),
        }
    }
}

/// Cryptographic trust lifecycle state of a registered device.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrustState {
    /// Added locally by endpoint/name only; commands are strictly forbidden.
    Unpaired,
    /// Pairing started and awaiting cryptographic verification on target.
    PairingPending,
    /// Paired with verified cryptographic identity fingerprint.
    Trusted,
    /// Trust explicitly revoked; all grants and observations are invalidated.
    Revoked,
}

impl TrustState {
    /// Returns the canonical database and wire representation.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Unpaired => "unpaired",
            Self::PairingPending => "pairing_pending",
            Self::Trusted => "trusted",
            Self::Revoked => "revoked",
        }
    }

    /// Parses a canonical trust state identifier.
    pub fn parse(value: &str) -> Result<Self, DeviceHubStoreError> {
        match value {
            "unpaired" => Ok(Self::Unpaired),
            "pairing_pending" => Ok(Self::PairingPending),
            "trusted" => Ok(Self::Trusted),
            "revoked" => Ok(Self::Revoked),
            _ => Err(DeviceHubStoreError::InvalidInput(
                "invalid_trust_state".to_owned(),
            )),
        }
    }
}

/// Observed connection state of a registered device.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConnectionState {
    /// No active session or link to the device.
    Disconnected,
    /// Session setup is in progress.
    Connecting,
    /// Live transport session is established.
    Connected,
    /// Device was previously reachable and is currently unreachable.
    Offline,
    /// Last connection attempt failed.
    Error,
}

impl ConnectionState {
    /// Returns the canonical database and wire representation.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Disconnected => "disconnected",
            Self::Connecting => "connecting",
            Self::Connected => "connected",
            Self::Offline => "offline",
            Self::Error => "error",
        }
    }

    /// Parses a canonical connection state identifier.
    pub fn parse(value: &str) -> Result<Self, DeviceHubStoreError> {
        match value {
            "disconnected" => Ok(Self::Disconnected),
            "connecting" => Ok(Self::Connecting),
            "connected" => Ok(Self::Connected),
            "offline" => Ok(Self::Offline),
            "error" => Ok(Self::Error),
            _ => Err(DeviceHubStoreError::InvalidInput(
                "invalid_connection_state".to_owned(),
            )),
        }
    }
}

/// Separate grant operation categories required by plan 210.1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeviceOperation {
    /// Read-only status or sensor observation.
    Read,
    /// Configuration or state mutation on the device.
    Write,
    /// Data or file transfer to/from the device.
    Transfer,
    /// Physical actuation or hardware effect.
    Physical,
}

impl DeviceOperation {
    /// Returns the canonical database and wire representation.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Write => "write",
            Self::Transfer => "transfer",
            Self::Physical => "physical",
        }
    }

    /// Parses a canonical operation identifier.
    pub fn parse(value: &str) -> Result<Self, DeviceHubStoreError> {
        match value {
            "read" => Ok(Self::Read),
            "write" => Ok(Self::Write),
            "transfer" => Ok(Self::Transfer),
            "physical" => Ok(Self::Physical),
            _ => Err(DeviceHubStoreError::InvalidInput(
                "invalid_operation".to_owned(),
            )),
        }
    }
}

/// Principal category that owns a scoped device grant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GrantPrincipalKind {
    /// Direct interactive user request.
    User,
    /// Specific chat or runtime session.
    Session,
    /// Specific task run.
    Task,
    /// Specific delegated Hive agent.
    HiveAgent,
}

impl GrantPrincipalKind {
    /// Returns the canonical database and wire representation.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Session => "session",
            Self::Task => "task",
            Self::HiveAgent => "hive_agent",
        }
    }

    /// Parses a canonical principal kind identifier.
    pub fn parse(value: &str) -> Result<Self, DeviceHubStoreError> {
        match value {
            "user" => Ok(Self::User),
            "session" => Ok(Self::Session),
            "task" => Ok(Self::Task),
            "hive_agent" => Ok(Self::HiveAgent),
            _ => Err(DeviceHubStoreError::InvalidInput(
                "invalid_principal_kind".to_owned(),
            )),
        }
    }
}

/// Durable registry entry for a local device.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegisteredDeviceRecord {
    /// Stable local UUID identifying the device.
    pub device_id: String,
    /// User-editable friendly label; never grants authority.
    pub display_name: String,
    /// Transport adapter category.
    pub transport: DeviceTransport,
    /// Endpoint descriptor (host:port, USB identifier, BLE address); never grants authority.
    pub endpoint: String,
    /// Verified SHA-256 hex identity fingerprint, present after pairing.
    pub identity_fingerprint: Option<String>,
    /// Opaque secure-storage reference (`keystore:...` or `vault:...`), never a raw secret.
    pub secret_ref: Option<String>,
    /// Declared capability identifiers for this device.
    pub capabilities: Vec<String>,
    /// Monotone generation incremented on trust/identity/revocation transitions.
    pub generation: u64,
    /// Current pairing and trust state.
    pub trust_state: TrustState,
    /// Current observed connection state.
    pub connection_state: ConnectionState,
    /// Last confirmed contact timestamp in Unix milliseconds, if any.
    pub last_seen_ms: Option<i64>,
    /// Stored schema version for forward-safe migrations.
    pub schema_version: u32,
    /// Creation timestamp in Unix milliseconds.
    pub created_at_ms: i64,
    /// Last update timestamp in Unix milliseconds.
    pub updated_at_ms: i64,
}

/// Input parameters for registering a new unpaired device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewDeviceInput {
    /// Optional explicit canonical UUID; generated locally when omitted.
    pub device_id: Option<String>,
    /// User-facing display name.
    pub display_name: String,
    /// Transport class.
    pub transport: DeviceTransport,
    /// Endpoint string; treated strictly as addressing metadata, not authority.
    pub endpoint: String,
    /// Initial declared capabilities.
    pub capabilities: Vec<String>,
}

/// Separate discovery candidate stored outside the paired device table.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscoveryCandidateRecord {
    /// Stable local candidate UUID.
    pub candidate_id: String,
    /// Advertised or observed display label.
    pub display_name: String,
    /// Discovered transport class.
    pub transport: DeviceTransport,
    /// Advertised endpoint metadata.
    pub endpoint: String,
    /// Optional unverified fingerprint advertised during discovery.
    pub advertised_fingerprint: Option<String>,
    /// Discovery source (for example `mdns`, `usb_host`, `ble_scan`, `manual`).
    pub provenance: String,
    /// Discovery timestamp in Unix milliseconds.
    pub discovered_at_ms: i64,
    /// Candidate expiration timestamp in Unix milliseconds.
    pub expires_at_ms: i64,
    /// Stored schema version.
    pub schema_version: u32,
}

/// Durable scoped authorization grant bound to a paired device generation and identity.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceGrantRecord {
    /// Unique grant identifier (UUID).
    pub grant_id: String,
    /// Target paired device UUID.
    pub device_id: String,
    /// Device generation at the time the grant was issued.
    pub device_generation: u64,
    /// Device cryptographic fingerprint pinned into the grant.
    pub identity_fingerprint: String,
    /// Operation category permitted by this grant.
    pub operation: DeviceOperation,
    /// Bounded normalized scope within the operation.
    pub scope: String,
    /// Category of principal allowed to use this grant.
    pub principal_kind: GrantPrincipalKind,
    /// Exact principal identifier (user, session, task, or Hive agent ID).
    pub principal_id: String,
    /// Optional parent grant ID when created via Hive delegation.
    pub parent_grant_id: Option<String>,
    /// Maximum number of dispatches allowed under this grant.
    pub max_calls: u32,
    /// Number of dispatches already consumed under this grant.
    pub used_calls: u32,
    /// Expiry timestamp in Unix milliseconds.
    pub expires_at_ms: i64,
    /// Whether this grant has been revoked.
    pub revoked: bool,
    /// Revocation timestamp in Unix milliseconds, when revoked.
    pub revoked_at_ms: Option<i64>,
    /// Bounded reason code recorded on revocation.
    pub revocation_reason: Option<String>,
    /// Creation timestamp in Unix milliseconds.
    pub created_at_ms: i64,
    /// Stored schema version.
    pub schema_version: u32,
}

/// Input parameters for issuing a grant to a trusted device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewGrantInput {
    /// Optional explicit canonical UUID; generated locally when omitted.
    pub grant_id: Option<String>,
    /// Target paired device UUID.
    pub device_id: String,
    /// Operation category (`read`, `write`, `transfer`, `physical`).
    pub operation: DeviceOperation,
    /// Bounded normalized scope.
    pub scope: String,
    /// Principal category.
    pub principal_kind: GrantPrincipalKind,
    /// Exact principal identifier.
    pub principal_id: String,
    /// Optional parent grant identifier for narrowing delegation.
    pub parent_grant_id: Option<String>,
    /// Maximum allowed dispatch calls (budget).
    pub max_calls: u32,
    /// Expiry timestamp in Unix milliseconds.
    pub expires_at_ms: i64,
}

/// Global Device Hub safety settings persisted across restarts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceHubSettingsRecord {
    /// Emergency stop switch; when true, all device dispatch is blocked.
    pub emergency_stop: bool,
    /// Redacted reason code for the active emergency stop, if any.
    pub emergency_stop_reason: Option<String>,
    /// Rollback switch; disabling execution blocks dispatch without deleting evidence.
    pub execution_enabled: bool,
    /// Last update timestamp in Unix milliseconds.
    pub updated_at_ms: i64,
}

/// Redacted bounded audit journal record for Device Hub operations.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceJournalEntryRecord {
    /// Monotone journal entry ID.
    pub entry_id: i64,
    /// Device UUID or `"hub"` for global safety events.
    pub device_id: String,
    /// Canonical event kind (for example `device.added`, `dispatch.refused`).
    pub event_kind: String,
    /// Safe machine-readable reason code without credentials.
    pub reason_code: String,
    /// Safe actor identifier.
    pub actor: String,
    /// SHA-256 hex digest of the canonical redacted summary.
    pub payload_hash: String,
    /// Bounded redacted summary JSON without secrets.
    pub redacted_summary_json: String,
    /// Timestamp in Unix milliseconds.
    pub recorded_at_ms: i64,
}

/// Stored idempotency entry protecting against duplicate/replayed dispatch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IdempotencyRecord {
    /// Target device UUID.
    pub device_id: String,
    /// Caller-supplied idempotency key.
    pub idempotency_key: String,
    /// SHA-256 hex digest of the canonical action payload.
    pub action_hash: String,
    /// Last recorded effect status.
    pub effect_status: String,
    /// Timestamp in Unix milliseconds.
    pub recorded_at_ms: i64,
}

/// Errors returned by the Device Hub SQLite store.
#[derive(Debug, thiserror::Error)]
pub enum DeviceHubStoreError {
    /// Underlying SQLite failure.
    #[error("device hub SQLite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    /// Validation error on caller input.
    #[error("invalid device hub input: {0}")]
    InvalidInput(String),
    /// Target device, candidate, or grant does not exist.
    #[error("device hub entity not found: {0}")]
    NotFound(String),
    /// State transition, generation, replay, or trust precondition failed.
    #[error("device hub state conflict: {0}")]
    Conflict(String),
    /// Storage safety capacity limit has been reached.
    #[error("device hub capacity exceeded: {0}")]
    CapacityExceeded(String),
}

/// Installs the Device Hub SQLite tables and indexes idempotently.
pub fn install_schema(connection: &Connection) -> rusqlite::Result<()> {
    connection.execute_batch(
        "CREATE TABLE IF NOT EXISTS device_hub_devices (
            device_id TEXT PRIMARY KEY NOT NULL,
            display_name TEXT NOT NULL,
            transport TEXT NOT NULL CHECK (transport IN (
                'lan', 'ssh', 'usb_serial', 'bluetooth_le',
                'https_api', 'mqtt_tls', 'adb', 'windows_companion'
            )),
            endpoint TEXT NOT NULL,
            identity_fingerprint TEXT,
            secret_ref TEXT,
            capabilities_json TEXT NOT NULL,
            generation INTEGER NOT NULL CHECK (generation >= 1),
            trust_state TEXT NOT NULL CHECK (trust_state IN (
                'unpaired', 'pairing_pending', 'trusted', 'revoked'
            )),
            connection_state TEXT NOT NULL CHECK (connection_state IN (
                'disconnected', 'connecting', 'connected', 'offline', 'error'
            )),
            last_seen_ms INTEGER,
            schema_version INTEGER NOT NULL CHECK (schema_version >= 1),
            created_at_ms INTEGER NOT NULL,
            updated_at_ms INTEGER NOT NULL,
            CHECK (
                trust_state != 'trusted'
                OR (identity_fingerprint IS NOT NULL AND length(identity_fingerprint) = 64)
            )
        );
        CREATE INDEX IF NOT EXISTS idx_device_hub_devices_updated
            ON device_hub_devices (updated_at_ms DESC);

        CREATE TABLE IF NOT EXISTS device_hub_discovery_candidates (
            candidate_id TEXT PRIMARY KEY NOT NULL,
            display_name TEXT NOT NULL,
            transport TEXT NOT NULL CHECK (transport IN (
                'lan', 'ssh', 'usb_serial', 'bluetooth_le',
                'https_api', 'mqtt_tls', 'adb', 'windows_companion'
            )),
            endpoint TEXT NOT NULL,
            advertised_fingerprint TEXT,
            provenance TEXT NOT NULL,
            discovered_at_ms INTEGER NOT NULL,
            expires_at_ms INTEGER NOT NULL,
            schema_version INTEGER NOT NULL CHECK (schema_version >= 1)
        );
        CREATE INDEX IF NOT EXISTS idx_device_hub_candidates_expiry
            ON device_hub_discovery_candidates (expires_at_ms);

        CREATE TABLE IF NOT EXISTS device_hub_grants (
            grant_id TEXT PRIMARY KEY NOT NULL,
            device_id TEXT NOT NULL REFERENCES device_hub_devices(device_id) ON DELETE CASCADE,
            device_generation INTEGER NOT NULL CHECK (device_generation >= 1),
            identity_fingerprint TEXT NOT NULL CHECK (length(identity_fingerprint) = 64),
            operation TEXT NOT NULL CHECK (operation IN ('read', 'write', 'transfer', 'physical')),
            scope TEXT NOT NULL,
            principal_kind TEXT NOT NULL CHECK (principal_kind IN ('user', 'session', 'task', 'hive_agent')),
            principal_id TEXT NOT NULL,
            parent_grant_id TEXT,
            max_calls INTEGER NOT NULL CHECK (max_calls >= 1),
            used_calls INTEGER NOT NULL DEFAULT 0 CHECK (used_calls >= 0 AND used_calls <= max_calls),
            expires_at_ms INTEGER NOT NULL,
            revoked INTEGER NOT NULL DEFAULT 0 CHECK (revoked IN (0, 1)),
            revoked_at_ms INTEGER,
            revocation_reason TEXT,
            created_at_ms INTEGER NOT NULL,
            schema_version INTEGER NOT NULL CHECK (schema_version >= 1)
        );
        CREATE INDEX IF NOT EXISTS idx_device_hub_grants_device
            ON device_hub_grants (device_id, operation, revoked);
        CREATE INDEX IF NOT EXISTS idx_device_hub_grants_parent
            ON device_hub_grants (parent_grant_id);

        CREATE TABLE IF NOT EXISTS device_hub_journal (
            entry_id INTEGER PRIMARY KEY AUTOINCREMENT,
            device_id TEXT NOT NULL,
            event_kind TEXT NOT NULL,
            reason_code TEXT NOT NULL,
            actor TEXT NOT NULL,
            payload_hash TEXT NOT NULL CHECK (length(payload_hash) = 64),
            redacted_summary_json TEXT NOT NULL,
            recorded_at_ms INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_device_hub_journal_device
            ON device_hub_journal (device_id, entry_id DESC);

        CREATE TABLE IF NOT EXISTS device_hub_idempotency (
            device_id TEXT NOT NULL,
            idempotency_key TEXT NOT NULL,
            action_hash TEXT NOT NULL CHECK (length(action_hash) = 64),
            effect_status TEXT NOT NULL,
            recorded_at_ms INTEGER NOT NULL,
            PRIMARY KEY (device_id, idempotency_key)
        );
        CREATE INDEX IF NOT EXISTS idx_device_hub_idempotency_recorded
            ON device_hub_idempotency (recorded_at_ms);

        CREATE TABLE IF NOT EXISTS device_hub_settings (
            singleton_id INTEGER PRIMARY KEY CHECK (singleton_id = 1),
            emergency_stop INTEGER NOT NULL DEFAULT 0 CHECK (emergency_stop IN (0, 1)),
            emergency_stop_reason TEXT,
            execution_enabled INTEGER NOT NULL DEFAULT 0 CHECK (execution_enabled IN (0, 1)),
            updated_at_ms INTEGER NOT NULL
        );",
    )
}

/// Validates a canonical lowercase UUID string.
pub fn is_valid_uuid(value: &str) -> bool {
    Uuid::parse_str(value)
        .ok()
        .is_some_and(|parsed| parsed.to_string() == value)
}

/// Validates a 64-character lowercase SHA-256 hex fingerprint.
pub fn is_valid_fingerprint(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
}

/// Validates an opaque secure-storage reference (`keystore:...` or `vault:...`).
///
/// Rejects raw credentials, PEM headers, tokens, whitespace, and control characters.
pub fn is_valid_secret_ref(value: &str) -> bool {
    let suffix = value
        .strip_prefix("keystore:")
        .or_else(|| value.strip_prefix("vault:"));
    let Some(suffix) = suffix else {
        return false;
    };
    if suffix.is_empty() || suffix.len() > 120 {
        return false;
    }
    let lowered = suffix.to_ascii_lowercase();
    if lowered.contains("begin")
        || lowered.contains("password")
        || lowered.contains("bearer")
        || lowered.contains("token=")
        || lowered.starts_with("sk-")
        || lowered.starts_with("ghp_")
    {
        return false;
    }
    suffix
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-' | b':'))
}

/// Validates and normalizes a device display name.
pub fn normalize_display_name(value: &str) -> Result<String, DeviceHubStoreError> {
    let trimmed = value.trim();
    if trimmed.is_empty()
        || trimmed.len() > MAX_DISPLAY_NAME_BYTES
        || trimmed.chars().any(char::is_control)
    {
        return Err(DeviceHubStoreError::InvalidInput(
            "invalid_display_name".to_owned(),
        ));
    }
    Ok(trimmed.to_owned())
}

/// Validates a connection address, not credentials or a URL query/fragment.
pub fn normalize_endpoint(value: &str) -> Result<String, DeviceHubStoreError> {
    let trimmed = value.trim();
    if trimmed.is_empty()
        || trimmed.len() > MAX_ENDPOINT_BYTES
        || trimmed.contains(['@', '?', '#', '='])
        || trimmed
            .chars()
            .any(|ch| ch.is_control() || ch.is_whitespace())
    {
        return Err(DeviceHubStoreError::InvalidInput(
            "invalid_endpoint".to_owned(),
        ));
    }
    Ok(trimmed.to_owned())
}

/// Validates and normalizes a grant scope string.
pub fn normalize_scope(value: &str) -> Result<String, DeviceHubStoreError> {
    let trimmed = value.trim().replace('\\', "/");
    if trimmed.is_empty()
        || trimmed.len() > MAX_SCOPE_BYTES
        || trimmed.contains("..")
        || trimmed.contains('*')
        || trimmed
            .chars()
            .any(|ch| ch.is_control() || ch.is_whitespace())
    {
        return Err(DeviceHubStoreError::InvalidInput(
            "invalid_scope".to_owned(),
        ));
    }
    Ok(trimmed)
}

/// Returns true when `child` scope is equal to or strictly narrower than `parent`.
pub fn scope_is_narrower_or_equal(parent: &str, child: &str) -> bool {
    if parent == child {
        return true;
    }
    let slash_prefix = format!("{parent}/");
    let colon_prefix = format!("{parent}:");
    child.starts_with(&slash_prefix) || child.starts_with(&colon_prefix)
}

fn normalize_capabilities(values: &[String]) -> Result<Vec<String>, DeviceHubStoreError> {
    if values.len() > MAX_CAPABILITIES_PER_DEVICE {
        return Err(DeviceHubStoreError::InvalidInput(
            "too_many_capabilities".to_owned(),
        ));
    }
    let mut normalized = Vec::with_capacity(values.len());
    for raw in values {
        let cap = raw.trim();
        if cap.is_empty()
            || cap.len() > MAX_CAPABILITY_ID_BYTES
            || !cap.bytes().all(|byte| {
                byte.is_ascii_lowercase()
                    || byte.is_ascii_digit()
                    || matches!(byte, b'.' | b'_' | b'-' | b':')
            })
        {
            return Err(DeviceHubStoreError::InvalidInput(
                "invalid_capability_id".to_owned(),
            ));
        }
        if !normalized.iter().any(|existing| existing == cap) {
            normalized.push(cap.to_owned());
        }
    }
    Ok(normalized)
}

fn validate_identifier(
    value: &str,
    max_bytes: usize,
    code: &str,
) -> Result<String, DeviceHubStoreError> {
    let trimmed = value.trim();
    if trimmed.is_empty()
        || trimmed.len() > max_bytes
        || trimmed
            .chars()
            .any(|ch| ch.is_control() || ch.is_whitespace())
    {
        return Err(DeviceHubStoreError::InvalidInput(code.to_owned()));
    }
    Ok(trimmed.to_owned())
}

fn validate_timestamp(now_ms: i64) -> Result<(), DeviceHubStoreError> {
    if now_ms < 0 {
        return Err(DeviceHubStoreError::InvalidInput(
            "negative_timestamp".to_owned(),
        ));
    }
    Ok(())
}

/// Computes a lowercase SHA-256 hex digest.
pub fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

fn append_journal_entry_tx(
    tx: &Transaction<'_>,
    device_id: &str,
    event_kind: &str,
    reason_code: &str,
    actor: &str,
    redacted_summary: &serde_json::Value,
    recorded_at_ms: i64,
) -> Result<(), DeviceHubStoreError> {
    let summary_json = serde_json::to_string(redacted_summary).map_err(|_| {
        DeviceHubStoreError::InvalidInput("summary_serialization_failed".to_owned())
    })?;
    let payload_hash = sha256_hex(summary_json.as_bytes());
    tx.execute(
        "INSERT INTO device_hub_journal
         (device_id, event_kind, reason_code, actor, payload_hash, redacted_summary_json, recorded_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            device_id,
            event_kind,
            reason_code,
            actor,
            payload_hash,
            summary_json,
            recorded_at_ms,
        ],
    )?;
    tx.execute(
        "DELETE FROM device_hub_journal
         WHERE entry_id NOT IN (
             SELECT entry_id FROM device_hub_journal ORDER BY entry_id DESC LIMIT ?1
         )",
        params![MAX_JOURNAL_ENTRIES as i64],
    )?;
    Ok(())
}

/// Appends a bounded redacted audit journal entry.
pub fn append_journal_entry(
    connection: &Connection,
    device_id: &str,
    event_kind: &str,
    reason_code: &str,
    actor: &str,
    redacted_summary: &serde_json::Value,
    recorded_at_ms: i64,
) -> Result<(), DeviceHubStoreError> {
    validate_timestamp(recorded_at_ms)?;
    let device_id = validate_identifier(device_id, 64, "invalid_device_id")?;
    let event_kind = validate_identifier(event_kind, 80, "invalid_event_kind")?;
    let reason_code = validate_identifier(reason_code, MAX_REASON_BYTES, "invalid_reason_code")?;
    let actor = validate_identifier(actor, MAX_REASON_BYTES, "invalid_actor")?;
    let tx = connection.unchecked_transaction()?;
    append_journal_entry_tx(
        &tx,
        &device_id,
        &event_kind,
        &reason_code,
        &actor,
        redacted_summary,
        recorded_at_ms,
    )?;
    tx.commit()?;
    Ok(())
}

fn map_device_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<RegisteredDeviceRecord> {
    let transport_raw: String = row.get(2)?;
    let capabilities_raw: String = row.get(6)?;
    let trust_raw: String = row.get(8)?;
    let connection_raw: String = row.get(9)?;
    let transport = DeviceTransport::parse(&transport_raw).map_err(|_| {
        rusqlite::Error::FromSqlConversionFailure(
            2,
            rusqlite::types::Type::Text,
            Box::new(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "invalid transport",
            )),
        )
    })?;
    let capabilities: Vec<String> = serde_json::from_str(&capabilities_raw).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(6, rusqlite::types::Type::Text, Box::new(error))
    })?;
    let trust_state = TrustState::parse(&trust_raw).map_err(|_| {
        rusqlite::Error::FromSqlConversionFailure(
            8,
            rusqlite::types::Type::Text,
            Box::new(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "invalid trust_state",
            )),
        )
    })?;
    let connection_state = ConnectionState::parse(&connection_raw).map_err(|_| {
        rusqlite::Error::FromSqlConversionFailure(
            9,
            rusqlite::types::Type::Text,
            Box::new(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "invalid connection_state",
            )),
        )
    })?;
    Ok(RegisteredDeviceRecord {
        device_id: row.get(0)?,
        display_name: row.get(1)?,
        transport,
        endpoint: row.get(3)?,
        identity_fingerprint: row.get(4)?,
        secret_ref: row.get(5)?,
        capabilities,
        generation: row.get::<_, i64>(7)?.max(1) as u64,
        trust_state,
        connection_state,
        last_seen_ms: row.get(10)?,
        schema_version: row.get(11)?,
        created_at_ms: row.get(12)?,
        updated_at_ms: row.get(13)?,
    })
}

/// Registers a new local device in `Unpaired` and `Disconnected` state.
///
/// Adding a device never grants permissions or sends any command.
pub fn add_device(
    connection: &Connection,
    input: &NewDeviceInput,
    actor: &str,
    now_ms: i64,
) -> Result<RegisteredDeviceRecord, DeviceHubStoreError> {
    validate_timestamp(now_ms)?;
    let device_id = match input.device_id.as_deref() {
        Some(explicit) => {
            if !is_valid_uuid(explicit) {
                return Err(DeviceHubStoreError::InvalidInput(
                    "invalid_device_id".to_owned(),
                ));
            }
            explicit.to_owned()
        }
        None => Uuid::now_v7().to_string(),
    };
    let display_name = normalize_display_name(&input.display_name)?;
    let endpoint = normalize_endpoint(&input.endpoint)?;
    let capabilities = normalize_capabilities(&input.capabilities)?;
    let actor = validate_identifier(actor, MAX_REASON_BYTES, "invalid_actor")?;
    let capabilities_json = serde_json::to_string(&capabilities).map_err(|_| {
        DeviceHubStoreError::InvalidInput("capabilities_serialization_failed".to_owned())
    })?;

    let tx = connection.unchecked_transaction()?;
    let count: i64 = tx.query_row("SELECT COUNT(*) FROM device_hub_devices", [], |row| {
        row.get(0)
    })?;
    if count >= MAX_DEVICES as i64 {
        return Err(DeviceHubStoreError::CapacityExceeded(
            "device_registry_limit_reached".to_owned(),
        ));
    }
    let exists: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM device_hub_devices WHERE device_id = ?1)",
        [&device_id],
        |row| row.get(0),
    )?;
    if exists {
        return Err(DeviceHubStoreError::Conflict(
            "device_id_already_exists".to_owned(),
        ));
    }
    tx.execute(
        "INSERT INTO device_hub_devices
         (device_id, display_name, transport, endpoint, identity_fingerprint, secret_ref,
          capabilities_json, generation, trust_state, connection_state, last_seen_ms,
          schema_version, created_at_ms, updated_at_ms)
         VALUES (?1, ?2, ?3, ?4, NULL, NULL, ?5, 1, 'unpaired', 'disconnected', NULL, ?6, ?7, ?7)",
        params![
            device_id,
            display_name,
            input.transport.as_str(),
            endpoint,
            capabilities_json,
            DEVICE_HUB_SCHEMA_VERSION,
            now_ms,
        ],
    )?;
    append_journal_entry_tx(
        &tx,
        &device_id,
        "device.added",
        "registered_unpaired",
        &actor,
        &serde_json::json!({
            "transport": input.transport.as_str(),
            "trust_state": TrustState::Unpaired.as_str(),
            "generation": 1
        }),
        now_ms,
    )?;
    tx.commit()?;
    get_device(connection, &device_id)?
        .ok_or_else(|| DeviceHubStoreError::NotFound("device_not_found".to_owned()))
}

/// Fetches a registered device by its canonical local UUID.
pub fn get_device(
    connection: &Connection,
    device_id: &str,
) -> Result<Option<RegisteredDeviceRecord>, DeviceHubStoreError> {
    if !is_valid_uuid(device_id) {
        return Err(DeviceHubStoreError::InvalidInput(
            "invalid_device_id".to_owned(),
        ));
    }
    connection
        .query_row(
            "SELECT device_id, display_name, transport, endpoint, identity_fingerprint, secret_ref,
                    capabilities_json, generation, trust_state, connection_state, last_seen_ms,
                    schema_version, created_at_ms, updated_at_ms
             FROM device_hub_devices
             WHERE device_id = ?1",
            [device_id],
            map_device_row,
        )
        .optional()
        .map_err(DeviceHubStoreError::from)
}

/// Lists all registered devices ordered by most recently updated first.
pub fn list_devices(
    connection: &Connection,
) -> Result<Vec<RegisteredDeviceRecord>, DeviceHubStoreError> {
    let mut statement = connection.prepare(
        "SELECT device_id, display_name, transport, endpoint, identity_fingerprint, secret_ref,
                capabilities_json, generation, trust_state, connection_state, last_seen_ms,
                schema_version, created_at_ms, updated_at_ms
         FROM device_hub_devices
         ORDER BY updated_at_ms DESC, created_at_ms DESC, device_id ASC
         LIMIT ?1",
    )?;
    let rows = statement.query_map([MAX_DEVICES as i64], map_device_row)?;
    let mut devices = Vec::new();
    for row in rows {
        devices.push(row?);
    }
    Ok(devices)
}

/// Renames a registered device without changing its UUID, trust state, generation, or grants.
pub fn rename_device(
    connection: &Connection,
    device_id: &str,
    new_display_name: &str,
    actor: &str,
    now_ms: i64,
) -> Result<RegisteredDeviceRecord, DeviceHubStoreError> {
    validate_timestamp(now_ms)?;
    if !is_valid_uuid(device_id) {
        return Err(DeviceHubStoreError::InvalidInput(
            "invalid_device_id".to_owned(),
        ));
    }
    let display_name = normalize_display_name(new_display_name)?;
    let actor = validate_identifier(actor, MAX_REASON_BYTES, "invalid_actor")?;

    let tx = connection.unchecked_transaction()?;
    let updated = tx.execute(
        "UPDATE device_hub_devices
         SET display_name = ?2, updated_at_ms = ?3
         WHERE device_id = ?1",
        params![device_id, display_name, now_ms],
    )?;
    if updated == 0 {
        return Err(DeviceHubStoreError::NotFound("device_not_found".to_owned()));
    }
    append_journal_entry_tx(
        &tx,
        device_id,
        "device.renamed",
        "display_name_updated",
        &actor,
        &serde_json::json!({
            "display_name_hash": sha256_hex(display_name.as_bytes())
        }),
        now_ms,
    )?;
    tx.commit()?;
    get_device(connection, device_id)?
        .ok_or_else(|| DeviceHubStoreError::NotFound("device_not_found".to_owned()))
}

/// Updates the observed connection state and optional `last_seen_ms` timestamp.
///
/// Updating connection state never modifies `trust_state` or grants.
pub fn update_connection_state(
    connection: &Connection,
    device_id: &str,
    state: ConnectionState,
    last_seen_ms: Option<i64>,
    now_ms: i64,
) -> Result<RegisteredDeviceRecord, DeviceHubStoreError> {
    validate_timestamp(now_ms)?;
    if state != ConnectionState::Disconnected || last_seen_ms.is_some() {
        return Err(DeviceHubStoreError::Conflict(
            "authenticated_adapter_unavailable".to_owned(),
        ));
    }
    if !is_valid_uuid(device_id) {
        return Err(DeviceHubStoreError::InvalidInput(
            "invalid_device_id".to_owned(),
        ));
    }
    let tx = connection.unchecked_transaction()?;
    let updated = tx.execute(
        "UPDATE device_hub_devices
         SET connection_state = ?2,
             last_seen_ms = COALESCE(?3, last_seen_ms),
             updated_at_ms = ?4
         WHERE device_id = ?1",
        params![device_id, state.as_str(), last_seen_ms, now_ms],
    )?;
    if updated == 0 {
        return Err(DeviceHubStoreError::NotFound("device_not_found".to_owned()));
    }
    tx.commit()?;
    get_device(connection, device_id)?
        .ok_or_else(|| DeviceHubStoreError::NotFound("device_not_found".to_owned()))
}

/// Begins pairing by pinning an expected cryptographic fingerprint and moving
/// the device to `PairingPending`. Commands remain blocked until confirmed.
pub fn begin_pairing(
    connection: &Connection,
    device_id: &str,
    expected_fingerprint: &str,
    actor: &str,
    now_ms: i64,
) -> Result<RegisteredDeviceRecord, DeviceHubStoreError> {
    validate_timestamp(now_ms)?;
    if !is_valid_uuid(device_id) {
        return Err(DeviceHubStoreError::InvalidInput(
            "invalid_device_id".to_owned(),
        ));
    }
    if !is_valid_fingerprint(expected_fingerprint) {
        return Err(DeviceHubStoreError::InvalidInput(
            "invalid_identity_fingerprint".to_owned(),
        ));
    }
    let actor = validate_identifier(actor, MAX_REASON_BYTES, "invalid_actor")?;

    let tx = connection.unchecked_transaction()?;
    let current = tx
        .query_row(
            "SELECT generation, trust_state FROM device_hub_devices WHERE device_id = ?1",
            [device_id],
            |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?)),
        )
        .optional()?;
    let Some((generation, _trust)) = current else {
        return Err(DeviceHubStoreError::NotFound("device_not_found".to_owned()));
    };
    let next_generation = generation
        .checked_add(1)
        .ok_or_else(|| DeviceHubStoreError::Conflict("generation_overflow".to_owned()))?;
    tx.execute(
        "UPDATE device_hub_devices
         SET identity_fingerprint = ?2,
             trust_state = 'pairing_pending',
             connection_state = 'disconnected',
             generation = ?3,
             updated_at_ms = ?4
         WHERE device_id = ?1",
        params![device_id, expected_fingerprint, next_generation, now_ms],
    )?;
    revoke_device_grants_tx(&tx, device_id, "pairing_restarted", now_ms)?;
    append_journal_entry_tx(
        &tx,
        device_id,
        "device.pairing_started",
        "awaiting_target_confirmation",
        &actor,
        &serde_json::json!({
            "generation": next_generation,
            "fingerprint_prefix": &expected_fingerprint[..12]
        }),
        now_ms,
    )?;
    tx.commit()?;
    get_device(connection, device_id)?
        .ok_or_else(|| DeviceHubStoreError::NotFound("device_not_found".to_owned()))
}

/// Refuses promotion until an authenticated target-side pairing verifier exists.
/// A caller-provided fingerprint and confirmation flag are not proof of trust.
pub fn confirm_pairing(
    connection: &Connection,
    device_id: &str,
    verified_fingerprint: &str,
    secret_ref: Option<&str>,
    target_confirmed: bool,
    actor: &str,
    now_ms: i64,
) -> Result<RegisteredDeviceRecord, DeviceHubStoreError> {
    validate_timestamp(now_ms)?;
    if !target_confirmed {
        return Err(DeviceHubStoreError::Conflict(
            "target_confirmation_required".to_owned(),
        ));
    }
    if !is_valid_uuid(device_id) {
        return Err(DeviceHubStoreError::InvalidInput(
            "invalid_device_id".to_owned(),
        ));
    }
    if !is_valid_fingerprint(verified_fingerprint) {
        return Err(DeviceHubStoreError::InvalidInput(
            "invalid_identity_fingerprint".to_owned(),
        ));
    }
    if let Some(reference) = secret_ref {
        if !is_valid_secret_ref(reference) {
            return Err(DeviceHubStoreError::InvalidInput(
                "invalid_secret_ref".to_owned(),
            ));
        }
    }
    validate_identifier(actor, MAX_REASON_BYTES, "invalid_actor")?;

    let row = connection
        .query_row(
            "SELECT generation, trust_state, identity_fingerprint
             FROM device_hub_devices WHERE device_id = ?1",
            [device_id],
            |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<String>>(2)?,
                ))
            },
        )
        .optional()?;
    let Some((_generation, trust_raw, stored_fp)) = row else {
        return Err(DeviceHubStoreError::NotFound("device_not_found".to_owned()));
    };
    if trust_raw != TrustState::PairingPending.as_str() {
        return Err(DeviceHubStoreError::Conflict(
            "device_not_in_pairing_pending".to_owned(),
        ));
    }
    if stored_fp.as_deref() != Some(verified_fingerprint) {
        return Err(DeviceHubStoreError::Conflict(
            "identity_fingerprint_mismatch".to_owned(),
        ));
    }
    Err(DeviceHubStoreError::Conflict(
        "authenticated_pairing_unavailable".to_owned(),
    ))
}

/// Rotates a device's identity fingerprint, invalidating all prior grants and
/// forcing re-verification (`PairingPending`).
pub fn rotate_device_identity(
    connection: &Connection,
    device_id: &str,
    new_fingerprint: &str,
    actor: &str,
    now_ms: i64,
) -> Result<RegisteredDeviceRecord, DeviceHubStoreError> {
    validate_timestamp(now_ms)?;
    if !is_valid_uuid(device_id) {
        return Err(DeviceHubStoreError::InvalidInput(
            "invalid_device_id".to_owned(),
        ));
    }
    if !is_valid_fingerprint(new_fingerprint) {
        return Err(DeviceHubStoreError::InvalidInput(
            "invalid_identity_fingerprint".to_owned(),
        ));
    }
    let actor = validate_identifier(actor, MAX_REASON_BYTES, "invalid_actor")?;

    let tx = connection.unchecked_transaction()?;
    let generation: Option<i64> = tx
        .query_row(
            "SELECT generation FROM device_hub_devices WHERE device_id = ?1",
            [device_id],
            |row| row.get(0),
        )
        .optional()?;
    let Some(generation) = generation else {
        return Err(DeviceHubStoreError::NotFound("device_not_found".to_owned()));
    };
    let next_generation = generation
        .checked_add(1)
        .ok_or_else(|| DeviceHubStoreError::Conflict("generation_overflow".to_owned()))?;
    tx.execute(
        "UPDATE device_hub_devices
         SET identity_fingerprint = ?2,
             secret_ref = NULL,
             trust_state = 'pairing_pending',
             connection_state = 'disconnected',
             generation = ?3,
             updated_at_ms = ?4
         WHERE device_id = ?1",
        params![device_id, new_fingerprint, next_generation, now_ms],
    )?;
    revoke_device_grants_tx(&tx, device_id, "identity_rotated", now_ms)?;
    append_journal_entry_tx(
        &tx,
        device_id,
        "device.identity_rotated",
        "identity_changed_reverification_required",
        &actor,
        &serde_json::json!({
            "generation": next_generation,
            "fingerprint_prefix": &new_fingerprint[..12]
        }),
        now_ms,
    )?;
    tx.commit()?;
    get_device(connection, device_id)?
        .ok_or_else(|| DeviceHubStoreError::NotFound("device_not_found".to_owned()))
}

/// Revokes trust for a device, clears its secret reference, disconnects it,
/// advances `generation`, and revokes every active grant atomically.
pub fn revoke_device(
    connection: &Connection,
    device_id: &str,
    reason_code: &str,
    actor: &str,
    now_ms: i64,
) -> Result<RegisteredDeviceRecord, DeviceHubStoreError> {
    validate_timestamp(now_ms)?;
    if !is_valid_uuid(device_id) {
        return Err(DeviceHubStoreError::InvalidInput(
            "invalid_device_id".to_owned(),
        ));
    }
    let reason_code = validate_identifier(reason_code, MAX_REASON_BYTES, "invalid_reason_code")?;
    let actor = validate_identifier(actor, MAX_REASON_BYTES, "invalid_actor")?;

    let tx = connection.unchecked_transaction()?;
    let generation: Option<i64> = tx
        .query_row(
            "SELECT generation FROM device_hub_devices WHERE device_id = ?1",
            [device_id],
            |row| row.get(0),
        )
        .optional()?;
    let Some(generation) = generation else {
        return Err(DeviceHubStoreError::NotFound("device_not_found".to_owned()));
    };
    let next_generation = generation
        .checked_add(1)
        .ok_or_else(|| DeviceHubStoreError::Conflict("generation_overflow".to_owned()))?;
    tx.execute(
        "UPDATE device_hub_devices
         SET trust_state = 'revoked',
             connection_state = 'disconnected',
             secret_ref = NULL,
             generation = ?2,
             updated_at_ms = ?3
         WHERE device_id = ?1",
        params![device_id, next_generation, now_ms],
    )?;
    let revoked_grants = revoke_device_grants_tx(&tx, device_id, &reason_code, now_ms)?;
    append_journal_entry_tx(
        &tx,
        device_id,
        "device.revoked",
        &reason_code,
        &actor,
        &serde_json::json!({
            "generation": next_generation,
            "revoked_grants": revoked_grants
        }),
        now_ms,
    )?;
    tx.commit()?;
    get_device(connection, device_id)?
        .ok_or_else(|| DeviceHubStoreError::NotFound("device_not_found".to_owned()))
}

/// Removes a registered device and its grants while preserving the redacted
/// journal evidence of removal.
pub fn remove_device(
    connection: &Connection,
    device_id: &str,
    reason_code: &str,
    actor: &str,
    now_ms: i64,
) -> Result<(), DeviceHubStoreError> {
    validate_timestamp(now_ms)?;
    if !is_valid_uuid(device_id) {
        return Err(DeviceHubStoreError::InvalidInput(
            "invalid_device_id".to_owned(),
        ));
    }
    let reason_code = validate_identifier(reason_code, MAX_REASON_BYTES, "invalid_reason_code")?;
    let actor = validate_identifier(actor, MAX_REASON_BYTES, "invalid_actor")?;

    let tx = connection.unchecked_transaction()?;
    let revoked_grants = revoke_device_grants_tx(&tx, device_id, &reason_code, now_ms)?;
    let deleted = tx.execute(
        "DELETE FROM device_hub_devices WHERE device_id = ?1",
        [device_id],
    )?;
    if deleted == 0 {
        return Err(DeviceHubStoreError::NotFound("device_not_found".to_owned()));
    }
    append_journal_entry_tx(
        &tx,
        device_id,
        "device.removed",
        &reason_code,
        &actor,
        &serde_json::json!({
            "revoked_grants": revoked_grants
        }),
        now_ms,
    )?;
    tx.commit()?;
    Ok(())
}

/// Records or updates a discovery candidate outside the paired device table.
pub fn upsert_discovery_candidate(
    connection: &Connection,
    candidate: &DiscoveryCandidateRecord,
    now_ms: i64,
) -> Result<DiscoveryCandidateRecord, DeviceHubStoreError> {
    validate_timestamp(now_ms)?;
    validate_timestamp(candidate.discovered_at_ms)?;
    if !is_valid_uuid(&candidate.candidate_id) {
        return Err(DeviceHubStoreError::InvalidInput(
            "invalid_candidate_id".to_owned(),
        ));
    }
    let display_name = normalize_display_name(&candidate.display_name)?;
    let endpoint = normalize_endpoint(&candidate.endpoint)?;
    let provenance = validate_identifier(&candidate.provenance, 64, "invalid_provenance")?;
    if candidate.expires_at_ms <= candidate.discovered_at_ms {
        return Err(DeviceHubStoreError::InvalidInput(
            "invalid_candidate_expiry".to_owned(),
        ));
    }
    if let Some(fp) = candidate.advertised_fingerprint.as_deref() {
        if !is_valid_fingerprint(fp) {
            return Err(DeviceHubStoreError::InvalidInput(
                "invalid_advertised_fingerprint".to_owned(),
            ));
        }
    }

    let tx = connection.unchecked_transaction()?;
    tx.execute(
        "DELETE FROM device_hub_discovery_candidates WHERE expires_at_ms <= ?1",
        [now_ms],
    )?;
    let count: i64 = tx.query_row(
        "SELECT COUNT(*) FROM device_hub_discovery_candidates WHERE candidate_id != ?1",
        [&candidate.candidate_id],
        |row| row.get(0),
    )?;
    if count >= MAX_DISCOVERY_CANDIDATES as i64 {
        return Err(DeviceHubStoreError::CapacityExceeded(
            "discovery_candidate_limit_reached".to_owned(),
        ));
    }
    tx.execute(
        "INSERT INTO device_hub_discovery_candidates
         (candidate_id, display_name, transport, endpoint, advertised_fingerprint,
          provenance, discovered_at_ms, expires_at_ms, schema_version)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
         ON CONFLICT(candidate_id) DO UPDATE SET
          display_name = excluded.display_name,
          transport = excluded.transport,
          endpoint = excluded.endpoint,
          advertised_fingerprint = excluded.advertised_fingerprint,
          provenance = excluded.provenance,
          discovered_at_ms = excluded.discovered_at_ms,
          expires_at_ms = excluded.expires_at_ms,
          schema_version = excluded.schema_version",
        params![
            candidate.candidate_id,
            display_name,
            candidate.transport.as_str(),
            endpoint,
            candidate.advertised_fingerprint,
            provenance,
            candidate.discovered_at_ms,
            candidate.expires_at_ms,
            DEVICE_HUB_SCHEMA_VERSION,
        ],
    )?;
    tx.commit()?;
    Ok(DiscoveryCandidateRecord {
        candidate_id: candidate.candidate_id.clone(),
        display_name,
        transport: candidate.transport,
        endpoint,
        advertised_fingerprint: candidate.advertised_fingerprint.clone(),
        provenance,
        discovered_at_ms: candidate.discovered_at_ms,
        expires_at_ms: candidate.expires_at_ms,
        schema_version: DEVICE_HUB_SCHEMA_VERSION,
    })
}

/// Lists non-expired discovery candidates.
pub fn list_discovery_candidates(
    connection: &Connection,
    now_ms: i64,
) -> Result<Vec<DiscoveryCandidateRecord>, DeviceHubStoreError> {
    validate_timestamp(now_ms)?;
    let mut statement = connection.prepare(
        "SELECT candidate_id, display_name, transport, endpoint, advertised_fingerprint,
                provenance, discovered_at_ms, expires_at_ms, schema_version
         FROM device_hub_discovery_candidates
         WHERE expires_at_ms > ?1
         ORDER BY discovered_at_ms DESC, candidate_id ASC
         LIMIT ?2",
    )?;
    let rows = statement.query_map(params![now_ms, MAX_DISCOVERY_CANDIDATES as i64], |row| {
        let transport_raw: String = row.get(2)?;
        let transport = DeviceTransport::parse(&transport_raw).map_err(|_| {
            rusqlite::Error::FromSqlConversionFailure(
                2,
                rusqlite::types::Type::Text,
                Box::new(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "invalid transport",
                )),
            )
        })?;
        Ok(DiscoveryCandidateRecord {
            candidate_id: row.get(0)?,
            display_name: row.get(1)?,
            transport,
            endpoint: row.get(3)?,
            advertised_fingerprint: row.get(4)?,
            provenance: row.get(5)?,
            discovered_at_ms: row.get(6)?,
            expires_at_ms: row.get(7)?,
            schema_version: row.get(8)?,
        })
    })?;
    let mut candidates = Vec::new();
    for row in rows {
        candidates.push(row?);
    }
    Ok(candidates)
}

fn map_grant_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<DeviceGrantRecord> {
    let op_raw: String = row.get(4)?;
    let principal_raw: String = row.get(6)?;
    let operation = DeviceOperation::parse(&op_raw).map_err(|_| {
        rusqlite::Error::FromSqlConversionFailure(
            4,
            rusqlite::types::Type::Text,
            Box::new(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "invalid operation",
            )),
        )
    })?;
    let principal_kind = GrantPrincipalKind::parse(&principal_raw).map_err(|_| {
        rusqlite::Error::FromSqlConversionFailure(
            6,
            rusqlite::types::Type::Text,
            Box::new(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "invalid principal_kind",
            )),
        )
    })?;
    Ok(DeviceGrantRecord {
        grant_id: row.get(0)?,
        device_id: row.get(1)?,
        device_generation: row.get::<_, i64>(2)?.max(1) as u64,
        identity_fingerprint: row.get(3)?,
        operation,
        scope: row.get(5)?,
        principal_kind,
        principal_id: row.get(7)?,
        parent_grant_id: row.get(8)?,
        max_calls: row.get::<_, i64>(9)?.max(1) as u32,
        used_calls: row.get::<_, i64>(10)?.max(0) as u32,
        expires_at_ms: row.get(11)?,
        revoked: row.get::<_, i64>(12)? != 0,
        revoked_at_ms: row.get(13)?,
        revocation_reason: row.get(14)?,
        created_at_ms: row.get(15)?,
        schema_version: row.get(16)?,
    })
}

/// Issues a scoped grant bound to a currently `Trusted` device, its generation,
/// and its verified cryptographic fingerprint.
pub fn issue_grant(
    connection: &Connection,
    input: &NewGrantInput,
    actor: &str,
    now_ms: i64,
) -> Result<DeviceGrantRecord, DeviceHubStoreError> {
    validate_timestamp(now_ms)?;
    if !is_valid_uuid(&input.device_id) {
        return Err(DeviceHubStoreError::InvalidInput(
            "invalid_device_id".to_owned(),
        ));
    }
    let grant_id = match input.grant_id.as_deref() {
        Some(explicit) => {
            if !is_valid_uuid(explicit) {
                return Err(DeviceHubStoreError::InvalidInput(
                    "invalid_grant_id".to_owned(),
                ));
            }
            explicit.to_owned()
        }
        None => Uuid::now_v7().to_string(),
    };
    let scope = normalize_scope(&input.scope)?;
    let principal_id = validate_identifier(&input.principal_id, 128, "invalid_principal_id")?;
    let actor = validate_identifier(actor, MAX_REASON_BYTES, "invalid_actor")?;
    if input.max_calls == 0 || input.expires_at_ms <= now_ms {
        return Err(DeviceHubStoreError::InvalidInput(
            "invalid_grant_budget_or_expiry".to_owned(),
        ));
    }

    let tx = connection.unchecked_transaction()?;
    let device = tx
        .query_row(
            "SELECT generation, trust_state, identity_fingerprint
             FROM device_hub_devices WHERE device_id = ?1",
            [&input.device_id],
            |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<String>>(2)?,
                ))
            },
        )
        .optional()?;
    let Some((generation, trust_raw, identity_fp)) = device else {
        return Err(DeviceHubStoreError::NotFound("device_not_found".to_owned()));
    };
    if trust_raw != TrustState::Trusted.as_str() {
        return Err(DeviceHubStoreError::Conflict(
            "device_must_be_trusted_for_grant".to_owned(),
        ));
    }
    let Some(identity_fingerprint) = identity_fp.filter(|fp| is_valid_fingerprint(fp)) else {
        return Err(DeviceHubStoreError::Conflict(
            "device_identity_missing".to_owned(),
        ));
    };

    if let Some(parent_id) = input.parent_grant_id.as_deref() {
        if !is_valid_uuid(parent_id) {
            return Err(DeviceHubStoreError::InvalidInput(
                "invalid_parent_grant_id".to_owned(),
            ));
        }
        let parent = tx
            .query_row(
                "SELECT grant_id, device_id, device_generation, identity_fingerprint, operation,
                        scope, principal_kind, principal_id, parent_grant_id, max_calls,
                        used_calls, expires_at_ms, revoked, revoked_at_ms, revocation_reason,
                        created_at_ms, schema_version
                 FROM device_hub_grants WHERE grant_id = ?1",
                [parent_id],
                map_grant_row,
            )
            .optional()?;
        let Some(parent) = parent else {
            return Err(DeviceHubStoreError::NotFound(
                "parent_grant_not_found".to_owned(),
            ));
        };
        if parent.revoked
            || parent.expires_at_ms <= now_ms
            || parent.device_id != input.device_id
            || parent.device_generation != generation as u64
            || parent.identity_fingerprint != identity_fingerprint
            || parent.operation != input.operation
        {
            return Err(DeviceHubStoreError::Conflict(
                "parent_grant_incompatible".to_owned(),
            ));
        }
        let remaining = parent.max_calls.saturating_sub(parent.used_calls);
        if !scope_is_narrower_or_equal(&parent.scope, &scope)
            || input.expires_at_ms > parent.expires_at_ms
            || input.max_calls > remaining
        {
            return Err(DeviceHubStoreError::Conflict(
                "delegation_cannot_widen_parent_grant".to_owned(),
            ));
        }
    }

    let existing_count: i64 = tx.query_row(
        "SELECT COUNT(*) FROM device_hub_grants WHERE device_id = ?1",
        [&input.device_id],
        |row| row.get(0),
    )?;
    if existing_count >= MAX_GRANTS_PER_DEVICE as i64 {
        return Err(DeviceHubStoreError::CapacityExceeded(
            "device_grant_limit_reached".to_owned(),
        ));
    }

    tx.execute(
        "INSERT INTO device_hub_grants
         (grant_id, device_id, device_generation, identity_fingerprint, operation, scope,
          principal_kind, principal_id, parent_grant_id, max_calls, used_calls, expires_at_ms,
          revoked, revoked_at_ms, revocation_reason, created_at_ms, schema_version)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 0, ?11, 0, NULL, NULL, ?12, ?13)",
        params![
            grant_id,
            input.device_id,
            generation,
            identity_fingerprint,
            input.operation.as_str(),
            scope,
            input.principal_kind.as_str(),
            principal_id,
            input.parent_grant_id,
            input.max_calls as i64,
            input.expires_at_ms,
            now_ms,
            DEVICE_HUB_SCHEMA_VERSION,
        ],
    )?;
    let event_kind = if input.parent_grant_id.is_some() {
        "grant.delegated"
    } else {
        "grant.issued"
    };
    append_journal_entry_tx(
        &tx,
        &input.device_id,
        event_kind,
        "grant_created",
        &actor,
        &serde_json::json!({
            "grant_id": grant_id,
            "generation": generation,
            "operation": input.operation.as_str(),
            "scope": scope,
            "principal_kind": input.principal_kind.as_str(),
            "max_calls": input.max_calls
        }),
        now_ms,
    )?;
    tx.commit()?;
    get_grant(connection, &grant_id)?
        .ok_or_else(|| DeviceHubStoreError::NotFound("grant_not_found".to_owned()))
}

/// Fetches a grant by its canonical UUID.
pub fn get_grant(
    connection: &Connection,
    grant_id: &str,
) -> Result<Option<DeviceGrantRecord>, DeviceHubStoreError> {
    if !is_valid_uuid(grant_id) {
        return Err(DeviceHubStoreError::InvalidInput(
            "invalid_grant_id".to_owned(),
        ));
    }
    connection
        .query_row(
            "SELECT grant_id, device_id, device_generation, identity_fingerprint, operation,
                    scope, principal_kind, principal_id, parent_grant_id, max_calls,
                    used_calls, expires_at_ms, revoked, revoked_at_ms, revocation_reason,
                    created_at_ms, schema_version
             FROM device_hub_grants WHERE grant_id = ?1",
            [grant_id],
            map_grant_row,
        )
        .optional()
        .map_err(DeviceHubStoreError::from)
}

/// Lists grants for a registered device.
pub fn list_grants_for_device(
    connection: &Connection,
    device_id: &str,
) -> Result<Vec<DeviceGrantRecord>, DeviceHubStoreError> {
    if !is_valid_uuid(device_id) {
        return Err(DeviceHubStoreError::InvalidInput(
            "invalid_device_id".to_owned(),
        ));
    }
    let mut statement = connection.prepare(
        "SELECT grant_id, device_id, device_generation, identity_fingerprint, operation,
                scope, principal_kind, principal_id, parent_grant_id, max_calls,
                used_calls, expires_at_ms, revoked, revoked_at_ms, revocation_reason,
                created_at_ms, schema_version
         FROM device_hub_grants
         WHERE device_id = ?1
         ORDER BY created_at_ms DESC, grant_id ASC
         LIMIT ?2",
    )?;
    let rows = statement.query_map(
        params![device_id, MAX_GRANTS_PER_DEVICE as i64],
        map_grant_row,
    )?;
    let mut grants = Vec::new();
    for row in rows {
        grants.push(row?);
    }
    Ok(grants)
}

/// Counts active (non-revoked, non-expired, remaining-budget, generation-matching) grants for a device.
pub fn count_active_grants(
    connection: &Connection,
    device_id: &str,
    generation: u64,
    now_ms: i64,
) -> Result<usize, DeviceHubStoreError> {
    validate_timestamp(now_ms)?;
    if !is_valid_uuid(device_id) {
        return Err(DeviceHubStoreError::InvalidInput(
            "invalid_device_id".to_owned(),
        ));
    }
    let count: i64 = connection.query_row(
        "SELECT COUNT(*) FROM device_hub_grants
         WHERE device_id = ?1
           AND device_generation = ?2
           AND revoked = 0
           AND expires_at_ms > ?3
           AND used_calls < max_calls",
        params![device_id, generation as i64, now_ms],
        |row| row.get(0),
    )?;
    Ok(count.max(0) as usize)
}

/// Revokes a specific grant and recursively revokes all child delegated grants.
pub fn revoke_grant(
    connection: &Connection,
    grant_id: &str,
    reason_code: &str,
    actor: &str,
    now_ms: i64,
) -> Result<usize, DeviceHubStoreError> {
    validate_timestamp(now_ms)?;
    if !is_valid_uuid(grant_id) {
        return Err(DeviceHubStoreError::InvalidInput(
            "invalid_grant_id".to_owned(),
        ));
    }
    let reason_code = validate_identifier(reason_code, MAX_REASON_BYTES, "invalid_reason_code")?;
    let actor = validate_identifier(actor, MAX_REASON_BYTES, "invalid_actor")?;

    let tx = connection.unchecked_transaction()?;
    let device_id: Option<String> = tx
        .query_row(
            "SELECT device_id FROM device_hub_grants WHERE grant_id = ?1",
            [grant_id],
            |row| row.get(0),
        )
        .optional()?;
    let Some(device_id) = device_id else {
        return Err(DeviceHubStoreError::NotFound("grant_not_found".to_owned()));
    };

    let revoked = tx.execute(
        "WITH RECURSIVE descendants(id) AS (
             SELECT grant_id FROM device_hub_grants WHERE grant_id = ?1
             UNION ALL
             SELECT g.grant_id
             FROM device_hub_grants AS g
             JOIN descendants AS d ON g.parent_grant_id = d.id
         )
         UPDATE device_hub_grants
         SET revoked = 1,
             revoked_at_ms = COALESCE(revoked_at_ms, ?2),
             revocation_reason = COALESCE(revocation_reason, ?3)
         WHERE grant_id IN (SELECT id FROM descendants)
           AND revoked = 0",
        params![grant_id, now_ms, reason_code],
    )?;
    append_journal_entry_tx(
        &tx,
        &device_id,
        "grant.revoked",
        &reason_code,
        &actor,
        &serde_json::json!({
            "grant_id": grant_id,
            "revoked_count": revoked
        }),
        now_ms,
    )?;
    tx.commit()?;
    Ok(revoked)
}

fn revoke_device_grants_tx(
    tx: &Transaction<'_>,
    device_id: &str,
    reason_code: &str,
    now_ms: i64,
) -> Result<usize, DeviceHubStoreError> {
    let affected = tx.execute(
        "UPDATE device_hub_grants
         SET revoked = 1,
             revoked_at_ms = COALESCE(revoked_at_ms, ?2),
             revocation_reason = COALESCE(revocation_reason, ?3)
         WHERE device_id = ?1 AND revoked = 0",
        params![device_id, now_ms, reason_code],
    )?;
    Ok(affected)
}

/// Internal bookkeeping primitive: atomically consumes a call from a grant
/// and its ancestors, recording a non-evicting idempotency key. This is not
/// an authenticated transport admission or permission to send a command.
#[allow(clippy::too_many_arguments)]
pub fn consume_grant_and_record_idempotency(
    connection: &Connection,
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
    validate_timestamp(now_ms)?;
    if !is_valid_uuid(grant_id) || !is_valid_uuid(device_id) {
        return Err(DeviceHubStoreError::InvalidInput(
            "invalid_identifier".to_owned(),
        ));
    }
    if !is_valid_fingerprint(expected_fingerprint) || !is_valid_fingerprint(action_hash) {
        return Err(DeviceHubStoreError::InvalidInput(
            "invalid_digest".to_owned(),
        ));
    }
    let idempotency_key = validate_identifier(
        idempotency_key,
        MAX_IDEMPOTENCY_KEY_BYTES,
        "invalid_idempotency_key",
    )?;
    let effect_status = validate_identifier(effect_status, 64, "invalid_effect_status")?;
    let actor = validate_identifier(actor, MAX_REASON_BYTES, "invalid_actor")?;

    let tx = connection.unchecked_transaction()?;
    let replay_exists: bool = tx.query_row(
        "SELECT EXISTS(
             SELECT 1 FROM device_hub_idempotency
             WHERE device_id = ?1 AND idempotency_key = ?2
         )",
        params![device_id, idempotency_key],
        |row| row.get(0),
    )?;
    if replay_exists {
        return Err(DeviceHubStoreError::Conflict("replay_detected".to_owned()));
    }
    let settings = get_settings(&tx)?;
    if settings.emergency_stop || !settings.execution_enabled {
        return Err(DeviceHubStoreError::Conflict(
            "execution_blocked".to_owned(),
        ));
    }
    let device = get_device(&tx, device_id)?
        .ok_or_else(|| DeviceHubStoreError::NotFound("device_not_found".to_owned()))?;
    if device.trust_state != TrustState::Trusted
        || device.generation != expected_generation
        || device.identity_fingerprint.as_deref() != Some(expected_fingerprint)
    {
        return Err(DeviceHubStoreError::Conflict(
            "device_identity_changed".to_owned(),
        ));
    }
    let count: i64 = tx.query_row("SELECT COUNT(*) FROM device_hub_idempotency", [], |row| {
        row.get(0)
    })?;
    if count >= MAX_IDEMPOTENCY_ENTRIES as i64 {
        // Do not evict a still-replayable admission. A future adapter must
        // supply a proven expiry window before garbage collection is safe.
        return Err(DeviceHubStoreError::CapacityExceeded(
            "idempotency_limit_reached".to_owned(),
        ));
    }

    // Consume every ancestor atomically: multiple delegated child grants
    // must share the parent's total call budget rather than multiply it.
    let mut cursor = Some(grant_id.to_owned());
    let mut lineage = std::collections::BTreeSet::new();
    let mut child: Option<DeviceGrantRecord> = None;
    while let Some(current_id) = cursor.take() {
        if lineage.len() >= MAX_GRANTS_PER_DEVICE || !lineage.insert(current_id.clone()) {
            return Err(DeviceHubStoreError::Conflict(
                "invalid_grant_lineage".to_owned(),
            ));
        }
        let current = get_grant(&tx, &current_id)?
            .ok_or_else(|| DeviceHubStoreError::NotFound("grant_lineage_missing".to_owned()))?;
        if current.device_id != device_id
            || current.device_generation != expected_generation
            || current.identity_fingerprint != expected_fingerprint
            || current.revoked
            || current.expires_at_ms <= now_ms
            || current.used_calls >= current.max_calls
            || child.as_ref().is_some_and(|child| {
                child.operation != current.operation
                    || !scope_is_narrower_or_equal(&current.scope, &child.scope)
                    || child.expires_at_ms > current.expires_at_ms
            })
        {
            return Err(DeviceHubStoreError::Conflict(
                "grant_unavailable_for_consumption".to_owned(),
            ));
        }
        cursor = current.parent_grant_id.clone();
        child = Some(current);
    }
    for id in lineage {
        let updated = tx.execute(
            "UPDATE device_hub_grants SET used_calls=used_calls+1
             WHERE grant_id=?1 AND device_id=?2 AND device_generation=?3
               AND identity_fingerprint=?4 AND revoked=0 AND expires_at_ms>?5
               AND used_calls<max_calls",
            params![
                id,
                device_id,
                expected_generation as i64,
                expected_fingerprint,
                now_ms
            ],
        )?;
        if updated != 1 {
            return Err(DeviceHubStoreError::Conflict(
                "grant_unavailable_for_consumption".to_owned(),
            ));
        }
    }
    let inserted = tx.execute(
        "INSERT INTO device_hub_idempotency
         (device_id, idempotency_key, action_hash, effect_status, recorded_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![
            device_id,
            idempotency_key,
            action_hash,
            effect_status,
            now_ms
        ],
    )?;
    if inserted != 1 {
        return Err(DeviceHubStoreError::Conflict(
            "idempotency_not_recorded".to_owned(),
        ));
    }
    append_journal_entry_tx(
        &tx,
        device_id,
        "dispatch.admitted",
        "grant_verified",
        &actor,
        &serde_json::json!({
            "grant_id": grant_id,
            "generation": expected_generation,
            "action_hash": action_hash,
            "effect_status": effect_status
        }),
        now_ms,
    )?;
    tx.commit()?;
    get_grant(connection, grant_id)?
        .ok_or_else(|| DeviceHubStoreError::NotFound("grant_not_found".to_owned()))
}

/// Checks whether `(device_id, idempotency_key)` was already recorded.
pub fn get_idempotency_record(
    connection: &Connection,
    device_id: &str,
    idempotency_key: &str,
) -> Result<Option<IdempotencyRecord>, DeviceHubStoreError> {
    if !is_valid_uuid(device_id) {
        return Err(DeviceHubStoreError::InvalidInput(
            "invalid_device_id".to_owned(),
        ));
    }
    let idempotency_key = validate_identifier(
        idempotency_key,
        MAX_IDEMPOTENCY_KEY_BYTES,
        "invalid_idempotency_key",
    )?;
    connection
        .query_row(
            "SELECT device_id, idempotency_key, action_hash, effect_status, recorded_at_ms
             FROM device_hub_idempotency
             WHERE device_id = ?1 AND idempotency_key = ?2",
            params![device_id, idempotency_key],
            |row| {
                Ok(IdempotencyRecord {
                    device_id: row.get(0)?,
                    idempotency_key: row.get(1)?,
                    action_hash: row.get(2)?,
                    effect_status: row.get(3)?,
                    recorded_at_ms: row.get(4)?,
                })
            },
        )
        .optional()
        .map_err(DeviceHubStoreError::from)
}

/// Reads the persisted Device Hub safety settings (execution is disabled by default).
pub fn get_settings(
    connection: &Connection,
) -> Result<DeviceHubSettingsRecord, DeviceHubStoreError> {
    let row = connection
        .query_row(
            "SELECT emergency_stop, emergency_stop_reason, execution_enabled, updated_at_ms
             FROM device_hub_settings WHERE singleton_id = 1",
            [],
            |row| {
                Ok(DeviceHubSettingsRecord {
                    emergency_stop: row.get::<_, i64>(0)? != 0,
                    emergency_stop_reason: row.get(1)?,
                    execution_enabled: row.get::<_, i64>(2)? != 0,
                    updated_at_ms: row.get(3)?,
                })
            },
        )
        .optional()?;
    Ok(row.unwrap_or(DeviceHubSettingsRecord {
        emergency_stop: false,
        emergency_stop_reason: None,
        execution_enabled: false,
        updated_at_ms: 0,
    }))
}

/// Persists the global emergency-stop state and writes a redacted audit entry.
pub fn set_emergency_stop(
    connection: &Connection,
    enabled: bool,
    reason_code: &str,
    actor: &str,
    now_ms: i64,
) -> Result<DeviceHubSettingsRecord, DeviceHubStoreError> {
    validate_timestamp(now_ms)?;
    let reason_code = validate_identifier(reason_code, MAX_REASON_BYTES, "invalid_reason_code")?;
    let actor = validate_identifier(actor, MAX_REASON_BYTES, "invalid_actor")?;

    let tx = connection.unchecked_transaction()?;
    let current = tx
        .query_row(
            "SELECT execution_enabled FROM device_hub_settings WHERE singleton_id = 1",
            [],
            |row| row.get::<_, i64>(0),
        )
        .optional()?
        .unwrap_or(0);
    let stored_reason = enabled.then_some(reason_code.as_str());
    tx.execute(
        "INSERT INTO device_hub_settings
         (singleton_id, emergency_stop, emergency_stop_reason, execution_enabled, updated_at_ms)
         VALUES (1, ?1, ?2, ?3, ?4)
         ON CONFLICT(singleton_id) DO UPDATE SET
          emergency_stop = excluded.emergency_stop,
          emergency_stop_reason = excluded.emergency_stop_reason,
          updated_at_ms = excluded.updated_at_ms",
        params![if enabled { 1 } else { 0 }, stored_reason, current, now_ms],
    )?;
    if enabled {
        tx.execute(
            "UPDATE device_hub_devices SET connection_state = 'disconnected', updated_at_ms = ?1",
            [now_ms],
        )?;
    }
    append_journal_entry_tx(
        &tx,
        "hub",
        if enabled {
            "emergency_stop.enabled"
        } else {
            "emergency_stop.cleared"
        },
        &reason_code,
        &actor,
        &serde_json::json!({ "emergency_stop": enabled }),
        now_ms,
    )?;
    tx.commit()?;
    get_settings(connection)
}

/// Persists the rollback execution toggle without deleting any devices, grants, or journal evidence.
pub fn set_execution_enabled(
    connection: &Connection,
    enabled: bool,
    reason_code: &str,
    actor: &str,
    now_ms: i64,
) -> Result<DeviceHubSettingsRecord, DeviceHubStoreError> {
    validate_timestamp(now_ms)?;
    if enabled {
        return Err(DeviceHubStoreError::Conflict(
            "authenticated_adapter_unavailable".to_owned(),
        ));
    }
    let reason_code = validate_identifier(reason_code, MAX_REASON_BYTES, "invalid_reason_code")?;
    let actor = validate_identifier(actor, MAX_REASON_BYTES, "invalid_actor")?;

    let tx = connection.unchecked_transaction()?;
    let (emergency_stop, emergency_reason) = tx
        .query_row(
            "SELECT emergency_stop, emergency_stop_reason
             FROM device_hub_settings WHERE singleton_id = 1",
            [],
            |row| Ok((row.get::<_, i64>(0)?, row.get::<_, Option<String>>(1)?)),
        )
        .optional()?
        .unwrap_or((0, None));
    tx.execute(
        "INSERT INTO device_hub_settings
         (singleton_id, emergency_stop, emergency_stop_reason, execution_enabled, updated_at_ms)
         VALUES (1, ?1, ?2, ?3, ?4)
         ON CONFLICT(singleton_id) DO UPDATE SET
          execution_enabled = excluded.execution_enabled,
          updated_at_ms = excluded.updated_at_ms",
        params![
            emergency_stop,
            emergency_reason,
            if enabled { 1 } else { 0 },
            now_ms
        ],
    )?;
    append_journal_entry_tx(
        &tx,
        "hub",
        if enabled {
            "hub.execution_enabled"
        } else {
            "hub.execution_disabled"
        },
        &reason_code,
        &actor,
        &serde_json::json!({ "execution_enabled": enabled }),
        now_ms,
    )?;
    tx.commit()?;
    get_settings(connection)
}

/// Lists bounded redacted journal entries, optionally filtered to one device ID.
pub fn list_journal_entries(
    connection: &Connection,
    device_id: Option<&str>,
    limit: usize,
) -> Result<Vec<DeviceJournalEntryRecord>, DeviceHubStoreError> {
    let bounded = limit.clamp(1, MAX_JOURNAL_ENTRIES) as i64;
    let mut entries = Vec::new();
    if let Some(device_id) = device_id {
        let device_id = validate_identifier(device_id, 64, "invalid_device_id")?;
        let mut statement = connection.prepare(
            "SELECT entry_id, device_id, event_kind, reason_code, actor, payload_hash,
                    redacted_summary_json, recorded_at_ms
             FROM device_hub_journal
             WHERE device_id = ?1
             ORDER BY entry_id DESC
             LIMIT ?2",
        )?;
        let rows = statement.query_map(params![device_id, bounded], |row| {
            Ok(DeviceJournalEntryRecord {
                entry_id: row.get(0)?,
                device_id: row.get(1)?,
                event_kind: row.get(2)?,
                reason_code: row.get(3)?,
                actor: row.get(4)?,
                payload_hash: row.get(5)?,
                redacted_summary_json: row.get(6)?,
                recorded_at_ms: row.get(7)?,
            })
        })?;
        for row in rows {
            entries.push(row?);
        }
    } else {
        let mut statement = connection.prepare(
            "SELECT entry_id, device_id, event_kind, reason_code, actor, payload_hash,
                    redacted_summary_json, recorded_at_ms
             FROM device_hub_journal
             ORDER BY entry_id DESC
             LIMIT ?1",
        )?;
        let rows = statement.query_map([bounded], |row| {
            Ok(DeviceJournalEntryRecord {
                entry_id: row.get(0)?,
                device_id: row.get(1)?,
                event_kind: row.get(2)?,
                reason_code: row.get(3)?,
                actor: row.get(4)?,
                payload_hash: row.get(5)?,
                redacted_summary_json: row.get(6)?,
                recorded_at_ms: row.get(7)?,
            })
        })?;
        for row in rows {
            entries.push(row?);
        }
    }
    Ok(entries)
}

#[cfg(test)]
#[path = "device_hub_store_tests.rs"]
mod tests;
