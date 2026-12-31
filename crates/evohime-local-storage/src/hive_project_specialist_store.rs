//! Manual Hive project membership, pinned canonical records and atomic receipts.
//!
//! Core validates the authoritative agent/profile contracts and permissions.
//! This store adds no runtime authority and never copies instructions into the
//! membership index or command receipt.

use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

const MAX_ID_BYTES: usize = 128;
const MAX_PROFILE_ID_BYTES: usize = 96;
const MAX_POLICY_BYTES: usize = 4096;
const MAX_BINDING_BYTES: usize = 16 * 1024;
const MAX_RECORD_BYTES: usize = 64 * 1024;
/// Largest explicit page size; callers must follow the continuation cursor.
pub const MAX_PAGE_SIZE: usize = 128;

/// Storage errors distinguish missing data, concurrent changes and integrity failures.
#[derive(Debug, thiserror::Error)]
pub enum SpecialistStoreError {
    /// Invalid or excessively large input.
    #[error("invalid specialist input: {0}")]
    Invalid(&'static str),
    /// Required canonical revision was not found.
    #[error("missing specialist record: {0}")]
    Missing(&'static str),
    /// Exact expected revision no longer matches.
    #[error("stale specialist revision: {0}")]
    Stale(&'static str),
    /// A canonical or exact-byte content hash disagrees with the pin.
    #[error("specialist hash mismatch: {0}")]
    HashMismatch(&'static str),
    /// The stored scope, identity or projection disagrees with its index.
    #[error("specialist integrity mismatch: {0}")]
    Integrity(&'static str),
    /// A reused operation key describes a different mutation.
    #[error("specialist operation replay conflict")]
    ReplayConflict,
    /// Another durable assignment owns the specialist, including an unknown outcome.
    #[error("specialist assignment is busy or unresolved")]
    AssignmentBusy,
    /// The exact reservation or expected transition disagrees with durable state.
    #[error("specialist assignment conflict")]
    AssignmentConflict,
    /// The underlying database operation failed; nothing was committed.
    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),
}

type Result<T> = std::result::Result<T, SpecialistStoreError>;

/// Exact immutable revision and canonical Core content hash.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RevisionPin {
    /// Positive revision within SQLite's signed integer range.
    pub revision: u64,
    /// Lowercase SHA-256 canonical content hash.
    pub hash: String,
}

/// Membership lifecycle, independent of temporary assignment availability.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpecialistState {
    /// Eligible for future assignment.
    Active,
    /// Not eligible until explicitly resumed.
    Paused,
    /// Archived from future use until explicitly restored; history is retained.
    Archived,
}

impl SpecialistState {
    fn agent_status(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Paused | Self::Archived => "paused",
        }
    }
}

/// Manual project membership; the agent and role profile remain canonical.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SpecialistMembership {
    /// Exact registered project ID (never a prefix or workspace path).
    pub project_id: String,
    /// Digest of the registered project identity including the owner root.
    pub project_binding_digest: String,
    /// Stable existing PersistentAgent ID, unique across manual memberships.
    pub specialist_id: String,
    /// Independent monotonically increasing membership revision.
    pub binding_revision: u64,
    /// Exact agent revision and Core canonical hash.
    pub agent: RevisionPin,
    /// ID of the canonical role profile, unique to this specialist.
    pub profile_id: String,
    /// Exact immutable role-profile revision and hash.
    pub profile: RevisionPin,
    /// Canonical role selector, not a display name.
    pub role_slug: String,
    /// Selection priority 1..=100, where 1 is preferred.
    pub priority: u8,
    /// Manual lifecycle state.
    pub state: SpecialistState,
    /// Bounded opaque JSON from the validated typed model policy.
    pub model_policy_json: String,
    /// SHA-256 of the exact model policy JSON bytes.
    pub model_policy_hash: String,
}

/// A bundle may publish a next canonical profile revision or pin existing history.
pub enum ProfileWrite<'a> {
    /// Create (no expected current) or update the exact expected current revision.
    NewRevision {
        /// Exact current profile revision/hash, or absent for creation.
        expected_current: Option<&'a RevisionPin>,
        /// Canonical serialized AI role profile.
        profile_json: &'a [u8],
    },
    /// Use exactly the stored immutable revision; no current-profile mutation.
    ExistingRevision,
}

/// Mutation validated and authorized by Core before persistence.
pub struct SaveSpecialistInput<'a> {
    /// Stable operation ID; reuse with different content is rejected.
    pub operation_id: &'a str,
    /// Exact authenticated owner request bytes fingerprint, if this is a native owner operation.
    pub owner_request_hash: Option<&'a str>,
    /// None for creation; otherwise exact current binding revision.
    pub expected_binding_revision: Option<u64>,
    /// None for a new agent; otherwise exact current canonical agent pin.
    pub expected_agent: Option<&'a RevisionPin>,
    /// Validated next binding metadata including all new pins.
    pub membership: &'a SpecialistMembership,
    /// Core-validated canonical agent bytes with the new profile reference.
    pub agent_json: &'a [u8],
    /// Profile publication or historical pin choice.
    pub profile: ProfileWrite<'a>,
    /// Bounded actor identifier (not a credential or prompt).
    pub actor: &'a str,
    /// Commit timestamp; excluded from operation identity to permit exact retries.
    pub now_ms: i64,
}

/// Metadata-only successful operation receipt, also returned on exact replay.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SpecialistReceipt {
    /// Operation identifier.
    pub operation_id: String,
    /// Exact project.
    pub project_id: String,
    /// Exact registered project identity.
    pub project_binding_digest: String,
    /// Exact specialist.
    pub specialist_id: String,
    /// Published membership revision.
    pub binding_revision: u64,
    /// Published canonical agent revision/hash.
    pub agent: RevisionPin,
    /// Pinned profile ID.
    pub profile_id: String,
    /// Pinned profile revision/hash.
    pub profile: RevisionPin,
    /// Committed state.
    pub state: SpecialistState,
    /// Original commit timestamp, preserved on replay.
    pub committed_at_ms: i64,
}

/// Exact stored membership plus canonical immutable payloads for Core validation.
pub struct PinnedSpecialist {
    /// Membership metadata.
    pub membership: SpecialistMembership,
    /// Original canonical agent bytes; Core must verify its canonical hash.
    pub agent_json: Vec<u8>,
    /// Original canonical profile bytes.
    pub profile_json: Vec<u8>,
}

/// A bounded exact-project page; None means no further row was present.
pub struct SpecialistPage {
    /// Rows in stable specialist-ID order.
    pub rows: Vec<SpecialistMembership>,
    /// Pass this ID as the next exclusive cursor.
    pub next_after: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StoredMembership {
    membership: SpecialistMembership,
    agent_bytes_hash: String,
}

fn sha(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

fn valid_id(id: &str, max: usize) -> bool {
    id.len() <= max
        && id.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.:".contains(&b))
}

fn valid_hash(hash: &str) -> bool {
    hash.len() == 64
        && hash
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn valid_revision(revision: u64) -> bool {
    revision > 0 && revision <= i64::MAX as u64
}

fn valid_pin(pin: &RevisionPin) -> bool {
    valid_revision(pin.revision) && valid_hash(&pin.hash)
}

fn next_revision(expected: Option<u64>, next: u64, entity: &'static str) -> Result<()> {
    if !valid_revision(next) || expected.is_some_and(|revision| !valid_revision(revision)) {
        return Err(SpecialistStoreError::Invalid(entity));
    }
    if expected.unwrap_or(0).checked_add(1) != Some(next) {
        return Err(SpecialistStoreError::Stale(entity));
    }
    Ok(())
}

fn validate_scope(project_id: &str, digest: &str) -> Result<()> {
    if !valid_id(project_id, MAX_ID_BYTES) || !valid_hash(digest) {
        return Err(SpecialistStoreError::Invalid("project"));
    }
    Ok(())
}

fn validate_membership(m: &SpecialistMembership) -> Result<()> {
    validate_scope(&m.project_id, &m.project_binding_digest)?;
    if !valid_id(&m.specialist_id, MAX_ID_BYTES)
        || !valid_id(&m.profile_id, MAX_PROFILE_ID_BYTES)
        || !valid_revision(m.binding_revision)
        || !valid_pin(&m.agent)
        || !valid_pin(&m.profile)
        || !valid_id(&m.role_slug, 64)
        || !m
            .role_slug
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        || !m
            .role_slug
            .as_bytes()
            .last()
            .is_some_and(u8::is_ascii_alphanumeric)
        || !(1..=100).contains(&m.priority)
        || m.model_policy_json.len() > MAX_POLICY_BYTES
        || !valid_hash(&m.model_policy_hash)
    {
        return Err(SpecialistStoreError::Invalid("membership"));
    }
    validate_model_policy(&m.model_policy_json)?;
    if sha(m.model_policy_json.as_bytes()) != m.model_policy_hash {
        return Err(SpecialistStoreError::HashMismatch("model_policy_hash"));
    }
    Ok(())
}

// Parse only the closed metadata shape. The Hive contract remains the owner
// of model/backend semantics and capability checks; no endpoint or secret
// field is accepted here, and duplicate/unknown fields fail deserialization.
#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum PolicyShape {
    Inherit {},
    Pinned {
        route: RouteShape,
        model: ModelShape,
        reasoning_effort: EffortShape,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RouteShape {
    backend: String,
    route_ref: String,
    provider: Option<String>,
    provider_profile: Option<String>,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum ModelShape {
    Inherit {},
    Pinned { model: String },
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum EffortShape {
    Inherit {},
    Pinned { effort: String },
}

fn policy_model(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 256
        && value.as_bytes()[0].is_ascii_alphanumeric()
        && !value.contains("://")
        && !(value.as_bytes().get(1) == Some(&b':') && value.as_bytes().get(2) == Some(&b'/'))
        && value.split('/').all(|part| {
            !part.is_empty()
                && part != "."
                && part != ".."
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.:@+".contains(&b))
        })
}

fn policy_effort(value: &str) -> bool {
    valid_id(value, 64) && !value.contains(':')
}

fn validate_model_policy(json: &str) -> Result<()> {
    let policy: PolicyShape = serde_json::from_str(json)
        .map_err(|_| SpecialistStoreError::Invalid("model_policy_json"))?;
    if let PolicyShape::Pinned {
        route,
        model,
        reasoning_effort,
    } = policy
    {
        let valid_route = valid_id(&route.route_ref, 128)
            && match route.backend.as_str() {
                "model_gateway" => {
                    route.provider.as_ref().is_some_and(|v| valid_id(v, 128))
                        && route
                            .provider_profile
                            .as_ref()
                            .is_none_or(|v| valid_id(v, 128))
                }
                "codex_cli" => route.provider.is_none() && route.provider_profile.is_none(),
                _ => false,
            };
        let valid_model = match model {
            ModelShape::Inherit {} => true,
            ModelShape::Pinned { model } => policy_model(&model),
        };
        let valid_effort = match reasoning_effort {
            EffortShape::Inherit {} => true,
            EffortShape::Pinned { effort } => policy_effort(&effort),
        };
        if !valid_route || !valid_model || !valid_effort {
            return Err(SpecialistStoreError::Invalid("model_policy"));
        }
    }
    Ok(())
}

fn object(bytes: &[u8], entity: &'static str) -> Result<Value> {
    if bytes.is_empty() || bytes.len() > MAX_RECORD_BYTES {
        return Err(SpecialistStoreError::Invalid(entity));
    }
    let value: Value =
        serde_json::from_slice(bytes).map_err(|_| SpecialistStoreError::Invalid(entity))?;
    if !value.is_object() {
        return Err(SpecialistStoreError::Invalid(entity));
    }
    Ok(value)
}

fn matches_str(value: &Value, key: &str, expected: &str) -> bool {
    value.get(key).and_then(Value::as_str) == Some(expected)
}

fn validate_profile(m: &SpecialistMembership, bytes: &[u8]) -> Result<()> {
    let v = object(bytes, "profile_json")?;
    if !matches_str(&v, "id", &m.profile_id)
        || v.get("revision").and_then(Value::as_u64) != Some(m.profile.revision)
        || v.get("schema_version").and_then(Value::as_u64) != Some(1)
        || !matches_str(&v, "execution_mode", "ai")
    {
        return Err(SpecialistStoreError::Integrity("profile_pin"));
    }
    if sha(bytes) != m.profile.hash {
        return Err(SpecialistStoreError::HashMismatch("profile_pin"));
    }
    Ok(())
}

fn validate_agent(m: &SpecialistMembership, bytes: &[u8]) -> Result<()> {
    let v = object(bytes, "agent_json")?;
    let scope = v
        .get("organization_scope")
        .ok_or(SpecialistStoreError::Integrity("agent_scope"))?;
    let profile = v
        .get("role_profile_ref")
        .ok_or(SpecialistStoreError::Integrity("agent_profile_ref"))?;
    // Agent canonical hash normalization belongs to Core; the store verifies
    // all indexed identity fields and records a separate exact byte digest.
    if !matches_str(&v, "id", &m.specialist_id)
        || v.get("revision").and_then(Value::as_u64) != Some(m.agent.revision)
        || v.get("schema_version").and_then(Value::as_u64) != Some(1)
        || !matches_str(&v, "status", m.state.agent_status())
        || !matches_str(scope, "kind", "project")
        || !matches_str(scope, "id", &m.project_id)
        || !matches_str(profile, "id", &m.profile_id)
        || profile.get("revision").and_then(Value::as_u64) != Some(m.profile.revision)
    {
        return Err(SpecialistStoreError::Integrity("agent_pin"));
    }
    if !matches_str(&v, "content_hash", &m.agent.hash)
        || !matches_str(profile, "content_hash", &m.profile.hash)
    {
        return Err(SpecialistStoreError::HashMismatch("agent_pin"));
    }
    Ok(())
}

/// Installs only additive sidecar tables; legacy agent/profile tables remain unchanged.
pub fn install_schema(connection: &Connection) -> std::result::Result<(), rusqlite::Error> {
    connection.execute_batch(
        "CREATE TABLE IF NOT EXISTS hive_project_specialists (
            project_id TEXT NOT NULL,
            specialist_id TEXT NOT NULL UNIQUE,
            project_binding_digest TEXT NOT NULL,
            profile_id TEXT NOT NULL UNIQUE,
            binding_revision INTEGER NOT NULL CHECK(binding_revision > 0),
            binding_json BLOB NOT NULL,
            PRIMARY KEY(project_id, specialist_id)
        );
        CREATE TABLE IF NOT EXISTS hive_project_specialist_revisions (
            project_id TEXT NOT NULL,
            specialist_id TEXT NOT NULL,
            binding_revision INTEGER NOT NULL CHECK(binding_revision > 0),
            binding_json BLOB NOT NULL,
            created_at_ms INTEGER NOT NULL,
            PRIMARY KEY(project_id, specialist_id, binding_revision)
        );
        CREATE TABLE IF NOT EXISTS hive_project_specialist_operations (
            operation_id TEXT PRIMARY KEY NOT NULL,
            request_hash TEXT NOT NULL,
            owner_request_hash TEXT,
            receipt_digest TEXT NOT NULL CHECK(length(receipt_digest)=64),
            receipt_json BLOB NOT NULL
        );
        CREATE TABLE IF NOT EXISTS hive_specialist_assignments (
            assignment_id TEXT PRIMARY KEY NOT NULL,
            project_id TEXT NOT NULL,
            project_binding_digest TEXT NOT NULL,
            specialist_id TEXT NOT NULL,
            child_task_id TEXT NOT NULL UNIQUE,
            reservation_json BLOB NOT NULL,
            state TEXT NOT NULL CHECK(state IN ('reserved','running','unknown','completed','failed','cancelled')),
            started_at_ms INTEGER,
            terminal_at_ms INTEGER
        );
        CREATE UNIQUE INDEX IF NOT EXISTS hive_specialist_assignments_live
          ON hive_specialist_assignments(specialist_id)
          WHERE state IN ('reserved','running','unknown');",
    )
}

fn ensure_project(connection: &Connection, project: &str, digest: &str) -> Result<()> {
    validate_scope(project, digest)?;
    let mismatch: bool = connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM hive_project_specialists
         WHERE project_id=?1 AND project_binding_digest<>?2)",
        params![project, digest],
        |row| row.get(0),
    )?;
    if mismatch {
        return Err(SpecialistStoreError::Integrity("project_binding_digest"));
    }
    Ok(())
}

fn decode_binding(
    bytes: &[u8],
    project: &str,
    digest: &str,
    specialist: &str,
    revision: u64,
) -> Result<StoredMembership> {
    if bytes.len() > MAX_BINDING_BYTES {
        return Err(SpecialistStoreError::Integrity("binding_size"));
    }
    let stored: StoredMembership = serde_json::from_slice(bytes)
        .map_err(|_| SpecialistStoreError::Integrity("binding_json"))?;
    let m = &stored.membership;
    validate_membership(m)?;
    if m.project_id != project
        || m.project_binding_digest != digest
        || m.specialist_id != specialist
        || m.binding_revision != revision
        || !valid_hash(&stored.agent_bytes_hash)
    {
        return Err(SpecialistStoreError::Integrity("binding_index"));
    }
    Ok(stored)
}

fn read_current(
    connection: &Connection,
    project: &str,
    digest: &str,
    specialist: &str,
) -> Result<Option<StoredMembership>> {
    let row: Option<(String, String, u64, Vec<u8>)> = connection
        .query_row(
            "SELECT project_binding_digest, profile_id, binding_revision, binding_json
         FROM hive_project_specialists WHERE project_id=?1 AND specialist_id=?2",
            params![project, specialist],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()?;
    row.map(|(scope, profile_id, revision, bytes)| {
        let stored = decode_binding(&bytes, project, digest, specialist, revision)?;
        if scope != digest || profile_id != stored.membership.profile_id {
            return Err(SpecialistStoreError::Integrity("binding_index"));
        }
        let history = read_revision(connection, project, digest, specialist, revision)?
            .ok_or(SpecialistStoreError::Missing("binding_history"))?;
        if history != stored {
            return Err(SpecialistStoreError::Integrity("binding_history"));
        }
        Ok(stored)
    })
    .transpose()
}

fn read_revision(
    connection: &Connection,
    project: &str,
    digest: &str,
    specialist: &str,
    revision: u64,
) -> Result<Option<StoredMembership>> {
    let bytes: Option<Vec<u8>> = connection
        .query_row(
            "SELECT binding_json FROM hive_project_specialist_revisions
         WHERE project_id=?1 AND specialist_id=?2 AND binding_revision=?3",
            params![project, specialist, revision as i64],
            |row| row.get(0),
        )
        .optional()?;
    bytes
        .map(|value| decode_binding(&value, project, digest, specialist, revision))
        .transpose()
}

fn require_one(rows: usize, entity: &'static str) -> Result<()> {
    if rows != 1 {
        return Err(SpecialistStoreError::Integrity(entity));
    }
    Ok(())
}

fn encode<T: Serialize>(value: &T) -> Result<Vec<u8>> {
    let bytes =
        serde_json::to_vec(value).map_err(|_| SpecialistStoreError::Invalid("serialization"))?;
    if bytes.len() > MAX_BINDING_BYTES {
        return Err(SpecialistStoreError::Invalid("binding_size"));
    }
    Ok(bytes)
}

type CanonicalRow = (u64, String, Vec<u8>);

fn current_agent(connection: &Connection, id: &str) -> Result<Option<CanonicalRow>> {
    let row: Option<(u64, String, Vec<u8>, String)> = connection
        .query_row(
            "SELECT revision, content_hash, agent_json, status FROM persistent_agents WHERE id=?1",
            [id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()?;
    row.map(|(revision, hash, bytes, status)| {
        let value = object(&bytes, "agent_current")?;
        if !matches_str(&value, "status", &status) {
            return Err(SpecialistStoreError::Integrity("agent_status"));
        }
        Ok((revision, hash, bytes))
    })
    .transpose()
}

fn current_profile(connection: &Connection, id: &str) -> Result<Option<CanonicalRow>> {
    Ok(connection
        .query_row(
            "SELECT revision, content_hash, profile_json FROM agent_role_profiles WHERE id=?1",
            [id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?)
}

fn check_expected(
    row: Option<CanonicalRow>,
    expected: Option<&RevisionPin>,
    entity: &'static str,
) -> Result<Option<Vec<u8>>> {
    match (row, expected) {
        (None, None) => Ok(None),
        (None, Some(_)) => Err(SpecialistStoreError::Missing(entity)),
        (Some(_), None) => Err(SpecialistStoreError::Stale(entity)),
        (Some((revision, hash, bytes)), Some(pin)) => {
            if revision != pin.revision {
                return Err(SpecialistStoreError::Stale(entity));
            }
            if hash != pin.hash {
                return Err(SpecialistStoreError::HashMismatch(entity));
            }
            Ok(Some(bytes))
        }
    }
}

fn history_agent(connection: &Connection, m: &SpecialistMembership) -> Result<Vec<u8>> {
    let row: Option<(String, Vec<u8>)> = connection
        .query_row(
            "SELECT content_hash, agent_json FROM persistent_agent_revisions
         WHERE agent_id=?1 AND revision=?2",
            params![m.specialist_id, m.agent.revision as i64],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let (hash, bytes) = row.ok_or(SpecialistStoreError::Missing("agent_history"))?;
    if hash != m.agent.hash {
        return Err(SpecialistStoreError::HashMismatch("agent_history"));
    }
    validate_agent(m, &bytes)?;
    Ok(bytes)
}

fn history_profile(connection: &Connection, m: &SpecialistMembership) -> Result<Vec<u8>> {
    let row: Option<(String, Vec<u8>)> = connection
        .query_row(
            "SELECT content_hash, profile_json FROM agent_role_profile_revisions
         WHERE profile_id=?1 AND revision=?2",
            params![m.profile_id, m.profile.revision as i64],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let (hash, bytes) = row.ok_or(SpecialistStoreError::Missing("profile_history"))?;
    if hash != m.profile.hash {
        return Err(SpecialistStoreError::HashMismatch("profile_history"));
    }
    validate_profile(m, &bytes)?;
    Ok(bytes)
}

// Strict, transaction-aware helpers are intentionally separate from the
// existing newer-only public save_revision/save_agent_revision wrappers.
fn save_profile_cas(
    tx: &Transaction<'_>,
    m: &SpecialistMembership,
    expected: Option<&RevisionPin>,
    bytes: &[u8],
    now_ms: i64,
) -> Result<()> {
    next_revision(
        expected.map(|pin| pin.revision),
        m.profile.revision,
        "profile",
    )?;
    validate_profile(m, bytes)?;
    let previous = check_expected(current_profile(tx, &m.profile_id)?, expected, "profile")?;
    if let (Some(pin), Some(previous)) = (expected, previous) {
        let mut old = m.clone();
        old.profile = pin.clone();
        if history_profile(tx, &old)? != previous {
            return Err(SpecialistStoreError::Integrity("profile_current"));
        }
    }
    require_one(
        tx.execute(
            "INSERT INTO agent_role_profile_revisions
         (profile_id,revision,content_hash,profile_json,created_at_ms) VALUES(?1,?2,?3,?4,?5)",
            params![
                m.profile_id,
                m.profile.revision as i64,
                m.profile.hash,
                bytes,
                now_ms
            ],
        )?,
        "profile_revision_insert",
    )?;
    let rows = if let Some(pin) = expected {
        tx.execute(
            "UPDATE agent_role_profiles SET revision=?2,content_hash=?3,profile_json=?4,updated_at_ms=?5
             WHERE id=?1 AND revision=?6 AND content_hash=?7",
            params![m.profile_id, m.profile.revision as i64, m.profile.hash, bytes, now_ms, pin.revision as i64, pin.hash],
        )?
    } else {
        tx.execute(
            "INSERT INTO agent_role_profiles(id,revision,content_hash,profile_json,updated_at_ms)
             VALUES(?1,?2,?3,?4,?5)",
            params![
                m.profile_id,
                m.profile.revision as i64,
                m.profile.hash,
                bytes,
                now_ms
            ],
        )?
    };
    if rows != 1 {
        return Err(SpecialistStoreError::Stale("profile"));
    }
    Ok(())
}

fn save_agent_cas(
    tx: &Transaction<'_>,
    input: &SaveSpecialistInput<'_>,
    old: Option<&StoredMembership>,
) -> Result<()> {
    let m = input.membership;
    next_revision(
        input.expected_agent.map(|pin| pin.revision),
        m.agent.revision,
        "agent",
    )?;
    let previous = check_expected(
        current_agent(tx, &m.specialist_id)?,
        input.expected_agent,
        "agent",
    )?;
    if let (Some(old), Some(previous)) = (old, previous) {
        let bytes = history_agent(tx, &old.membership)?;
        if previous != bytes || sha(&bytes) != old.agent_bytes_hash {
            return Err(SpecialistStoreError::Integrity("agent_current"));
        }
    }
    require_one(
        tx.execute(
            "INSERT INTO persistent_agent_revisions
         (agent_id,revision,content_hash,agent_json,actor,created_at_ms) VALUES(?1,?2,?3,?4,?5,?6)",
            params![
                m.specialist_id,
                m.agent.revision as i64,
                m.agent.hash,
                input.agent_json,
                input.actor,
                input.now_ms
            ],
        )?,
        "agent_revision_insert",
    )?;
    let rows = if let Some(pin) = input.expected_agent {
        tx.execute(
            "UPDATE persistent_agents SET revision=?2,status=?3,content_hash=?4,agent_json=?5,updated_at_ms=?6
             WHERE id=?1 AND revision=?7 AND content_hash=?8",
            params![m.specialist_id, m.agent.revision as i64, m.state.agent_status(), m.agent.hash, input.agent_json, input.now_ms, pin.revision as i64, pin.hash],
        )?
    } else {
        tx.execute(
            "INSERT INTO persistent_agents(id,revision,status,content_hash,agent_json,updated_at_ms)
             VALUES(?1,?2,?3,?4,?5,?6)",
            params![m.specialist_id, m.agent.revision as i64, m.state.agent_status(), m.agent.hash, input.agent_json, input.now_ms],
        )?
    };
    if rows != 1 {
        return Err(SpecialistStoreError::Stale("agent"));
    }
    Ok(())
}

fn request_hash(input: &SaveSpecialistInput<'_>) -> Result<String> {
    let profile = match &input.profile {
        ProfileWrite::NewRevision {
            expected_current,
            profile_json,
        } => {
            serde_json::json!({
                "kind": "new_revision",
                "expected_current": expected_current,
                "bytes_hash": sha(profile_json),
            })
        }
        ProfileWrite::ExistingRevision => serde_json::json!({"kind": "existing_revision"}),
    };
    let data = serde_json::json!({
        "domain": "hive-project-specialist-save-v1",
        "operation_id": input.operation_id,
        "owner_request_hash": input.owner_request_hash,
        "expected_binding_revision": input.expected_binding_revision,
        "expected_agent": input.expected_agent,
        "membership": input.membership,
        "agent_bytes_hash": sha(input.agent_json),
        "profile": profile,
        "actor": input.actor,
    });
    let bytes =
        serde_json::to_vec(&data).map_err(|_| SpecialistStoreError::Invalid("operation_hash"))?;
    Ok(sha(&bytes))
}

fn make_receipt(input: &SaveSpecialistInput<'_>, committed_at_ms: i64) -> SpecialistReceipt {
    let m = input.membership;
    SpecialistReceipt {
        operation_id: input.operation_id.to_owned(),
        project_id: m.project_id.clone(),
        project_binding_digest: m.project_binding_digest.clone(),
        specialist_id: m.specialist_id.clone(),
        binding_revision: m.binding_revision,
        agent: m.agent.clone(),
        profile_id: m.profile_id.clone(),
        profile: m.profile.clone(),
        state: m.state,
        committed_at_ms,
    }
}

/// Atomically publishes canonical profile, agent and membership revisions, plus
/// an immutable metadata-only receipt. Core must authorize exact registered
/// project identity and validate the canonical domain objects before calling.
/// Exact successful request replay returns the original receipt even after later
/// edits; distinct content with the same operation ID is rejected.
pub fn save_bundle(
    connection: &mut Connection,
    input: &SaveSpecialistInput<'_>,
) -> Result<SpecialistReceipt> {
    let m = input.membership;
    if !valid_id(input.operation_id, MAX_ID_BYTES)
        || !valid_id(input.actor, MAX_ID_BYTES)
        || input.now_ms < 0
        || input
            .owner_request_hash
            .is_some_and(|hash| !valid_hash(hash))
        || input.expected_agent.is_some_and(|pin| !valid_pin(pin))
    {
        return Err(SpecialistStoreError::Invalid("operation"));
    }
    validate_membership(m)?;
    validate_agent(m, input.agent_json)?;
    if let ProfileWrite::NewRevision {
        expected_current,
        profile_json,
    } = &input.profile
    {
        if expected_current.is_some_and(|pin| !valid_pin(pin)) {
            return Err(SpecialistStoreError::Invalid("profile_expected"));
        }
        validate_profile(m, profile_json)?;
    }
    let digest = request_hash(input)?;
    let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let existing: Option<(String, String, Vec<u8>)> = tx.query_row(
        "SELECT request_hash,receipt_digest,receipt_json FROM hive_project_specialist_operations WHERE operation_id=?1",
        [input.operation_id],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    ).optional()?;
    if let Some((previous_hash, previous_receipt_digest, bytes)) = existing {
        if previous_hash != digest {
            return Err(SpecialistStoreError::ReplayConflict);
        }
        if bytes.len() > MAX_BINDING_BYTES {
            return Err(SpecialistStoreError::Integrity("receipt_size"));
        }
        if sha(&bytes) != previous_receipt_digest {
            return Err(SpecialistStoreError::Integrity("receipt_digest"));
        }
        let receipt: SpecialistReceipt = serde_json::from_slice(&bytes)
            .map_err(|_| SpecialistStoreError::Integrity("receipt_json"))?;
        if receipt != make_receipt(input, receipt.committed_at_ms) {
            return Err(SpecialistStoreError::Integrity("receipt_identity"));
        }
        let pinned = load_historical(
            &tx,
            &m.project_id,
            &m.project_binding_digest,
            &m.specialist_id,
            m.binding_revision,
        )?
        .ok_or(SpecialistStoreError::Integrity("receipt_binding"))?;
        if pinned.membership != *m || pinned.agent_json.as_slice() != input.agent_json {
            return Err(SpecialistStoreError::Integrity("receipt_historical_agent"));
        }
        if let ProfileWrite::NewRevision { profile_json, .. } = &input.profile {
            if pinned.profile_json.as_slice() != *profile_json {
                return Err(SpecialistStoreError::Integrity(
                    "receipt_historical_profile",
                ));
            }
        }
        return Ok(receipt);
    }
    ensure_project(&tx, &m.project_id, &m.project_binding_digest)?;
    if live_assignment_for_id(&tx, &m.specialist_id)?.is_some() {
        return Err(SpecialistStoreError::AssignmentBusy);
    }
    next_revision(
        input.expected_binding_revision,
        m.binding_revision,
        "binding",
    )?;
    let old = read_current(
        &tx,
        &m.project_id,
        &m.project_binding_digest,
        &m.specialist_id,
    )?;
    if old
        .as_ref()
        .map(|record| record.membership.binding_revision)
        != input.expected_binding_revision
    {
        return Err(SpecialistStoreError::Stale("binding"));
    }
    let previous_agent = old.as_ref().map(|record| &record.membership.agent);
    if previous_agent.map(|pin| pin.revision) != input.expected_agent.map(|pin| pin.revision) {
        return Err(SpecialistStoreError::Stale("binding_agent"));
    }
    if previous_agent.map(|pin| &pin.hash) != input.expected_agent.map(|pin| &pin.hash) {
        return Err(SpecialistStoreError::HashMismatch("binding_agent"));
    }
    if let Some(old) = &old {
        if old.membership.profile_id != m.profile_id {
            return Err(SpecialistStoreError::Integrity("immutable_membership"));
        }
        // Never overwrite a record with a broken prior pin.
        history_profile(&tx, &old.membership)?;
    } else {
        // A pre-existing agent is never silently adopted as a manual specialist.
        let conflict: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM hive_project_specialists
             WHERE specialist_id=?1 OR profile_id=?2)",
            params![m.specialist_id, m.profile_id],
            |row| row.get(0),
        )?;
        if conflict {
            return Err(SpecialistStoreError::Integrity("membership_owner"));
        }
        if current_agent(&tx, &m.specialist_id)?.is_some() {
            return Err(SpecialistStoreError::Stale("agent"));
        }
    }
    match &input.profile {
        ProfileWrite::NewRevision {
            expected_current,
            profile_json,
        } => {
            if old.is_none() && expected_current.is_some() {
                return Err(SpecialistStoreError::Integrity("profile_owner"));
            }
            save_profile_cas(&tx, m, *expected_current, profile_json, input.now_ms)?;
        }
        ProfileWrite::ExistingRevision => {
            if old.is_none() {
                return Err(SpecialistStoreError::Integrity("profile_owner"));
            }
            history_profile(&tx, m)?;
        }
    }
    save_agent_cas(&tx, input, old.as_ref())?;
    let stored = StoredMembership {
        membership: m.clone(),
        agent_bytes_hash: sha(input.agent_json),
    };
    let binding_json = encode(&stored)?;
    require_one(
        tx.execute(
            "INSERT INTO hive_project_specialist_revisions
         (project_id,specialist_id,binding_revision,binding_json,created_at_ms)
         VALUES(?1,?2,?3,?4,?5)",
            params![
                m.project_id,
                m.specialist_id,
                m.binding_revision as i64,
                binding_json,
                input.now_ms
            ],
        )?,
        "binding_revision_insert",
    )?;
    let rows = if let Some(expected) = input.expected_binding_revision {
        tx.execute(
            "UPDATE hive_project_specialists SET binding_revision=?3,binding_json=?4
             WHERE project_id=?1 AND specialist_id=?2 AND binding_revision=?5 AND project_binding_digest=?6",
            params![m.project_id, m.specialist_id, m.binding_revision as i64, binding_json, expected as i64, m.project_binding_digest],
        )?
    } else {
        tx.execute(
            "INSERT INTO hive_project_specialists(project_id,specialist_id,binding_revision,binding_json,project_binding_digest,profile_id)
             VALUES(?1,?2,?3,?4,?5,?6)",
            params![m.project_id, m.specialist_id, m.binding_revision as i64, binding_json, m.project_binding_digest, m.profile_id],
        )?
    };
    if rows != 1 {
        return Err(SpecialistStoreError::Stale("binding"));
    }
    let receipt = make_receipt(input, input.now_ms);
    let receipt_json = encode(&receipt)?;
    let receipt_digest = sha(&receipt_json);
    require_one(tx.execute(
        "INSERT INTO hive_project_specialist_operations(operation_id,request_hash,owner_request_hash,receipt_digest,receipt_json)
         VALUES(?1,?2,?3,?4,?5)",
        params![input.operation_id, digest, input.owner_request_hash, receipt_digest, receipt_json],
    )?, "receipt_insert")?;
    let persisted = read_current(
        &tx,
        &m.project_id,
        &m.project_binding_digest,
        &m.specialist_id,
    )?
    .ok_or(SpecialistStoreError::Missing("published_binding"))?;
    if persisted != stored {
        return Err(SpecialistStoreError::Integrity("published_binding"));
    }
    let pinned = load_pinned(&tx, persisted, true)?;
    if pinned.agent_json.as_slice() != input.agent_json {
        return Err(SpecialistStoreError::HashMismatch("published_agent"));
    }
    if let ProfileWrite::NewRevision { profile_json, .. } = &input.profile {
        let current_bytes = check_expected(
            current_profile(&tx, &m.profile_id)?,
            Some(&m.profile),
            "published_profile",
        )?;
        if pinned.profile_json.as_slice() != *profile_json
            || current_bytes.as_deref() != Some(*profile_json)
        {
            return Err(SpecialistStoreError::HashMismatch("published_profile"));
        }
    }
    let written_receipt: (String, Option<String>, String, Vec<u8>) = tx.query_row(
        "SELECT request_hash,owner_request_hash,receipt_digest,receipt_json FROM hive_project_specialist_operations WHERE operation_id=?1",
        [input.operation_id],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
    )?;
    if written_receipt
        != (
            digest,
            input.owner_request_hash.map(str::to_owned),
            receipt_digest,
            receipt_json,
        )
    {
        return Err(SpecialistStoreError::Integrity("published_receipt"));
    }
    tx.commit()?;
    Ok(receipt)
}

fn load_pinned(
    connection: &Connection,
    stored: StoredMembership,
    current: bool,
) -> Result<PinnedSpecialist> {
    let m = &stored.membership;
    let agent_json = history_agent(connection, m)?;
    if sha(&agent_json) != stored.agent_bytes_hash {
        return Err(SpecialistStoreError::HashMismatch("agent_bytes_hash"));
    }
    let profile_json = history_profile(connection, m)?;
    if current {
        let current_bytes = check_expected(
            current_agent(connection, &m.specialist_id)?,
            Some(&m.agent),
            "agent",
        )?;
        if current_bytes.as_ref() != Some(&agent_json) {
            return Err(SpecialistStoreError::Integrity("agent_current"));
        }
    }
    Ok(PinnedSpecialist {
        membership: stored.membership,
        agent_json,
        profile_json,
    })
}

/// Loads an exact current specialist with checked immutable pins, or None for
/// an absent member. A stale/invalid canonical row is an error, never no-match.
pub fn load_current(
    connection: &Connection,
    project: &str,
    digest: &str,
    specialist: &str,
) -> Result<Option<PinnedSpecialist>> {
    ensure_project(connection, project, digest)?;
    if !valid_id(specialist, MAX_ID_BYTES) {
        return Err(SpecialistStoreError::Invalid("specialist_id"));
    }
    read_current(connection, project, digest, specialist)?
        .map(|stored| load_pinned(connection, stored, true))
        .transpose()
}

/// Loads historical membership and precisely the canonical revisions it pinned.
pub fn load_historical(
    connection: &Connection,
    project: &str,
    digest: &str,
    specialist: &str,
    revision: u64,
) -> Result<Option<PinnedSpecialist>> {
    validate_scope(project, digest)?;
    if !valid_id(specialist, MAX_ID_BYTES) || !valid_revision(revision) {
        return Err(SpecialistStoreError::Invalid("historical_binding"));
    }
    read_revision(connection, project, digest, specialist, revision)?
        .map(|stored| load_pinned(connection, stored, false))
        .transpose()
}

/// Lists an exact project with explicit keyset pagination. Every returned row
/// has its immutable pins checked; invalid data never becomes an empty page.
/// Callers requiring a stable complete snapshot should use a read transaction.
pub fn list_project(
    connection: &Connection,
    project: &str,
    digest: &str,
    after: Option<&str>,
    limit: usize,
) -> Result<SpecialistPage> {
    ensure_project(connection, project, digest)?;
    if !(1..=MAX_PAGE_SIZE).contains(&limit) || after.is_some_and(|id| !valid_id(id, MAX_ID_BYTES))
    {
        return Err(SpecialistStoreError::Invalid("page"));
    }
    let mut statement = connection.prepare(
        "SELECT specialist_id FROM hive_project_specialists
         WHERE project_id=?1 AND specialist_id>?2 ORDER BY specialist_id LIMIT ?3",
    )?;
    let mut ids = statement
        .query_map(
            params![project, after.unwrap_or(""), (limit + 1) as i64],
            |row| row.get::<_, String>(0),
        )?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let has_more = ids.len() > limit;
    if has_more {
        ids.pop();
    }
    let next_after = if has_more { ids.last().cloned() } else { None };
    let mut rows = Vec::with_capacity(ids.len());
    for id in ids {
        let pinned = load_current(connection, project, digest, &id)?
            .ok_or(SpecialistStoreError::Missing("listed_binding"))?;
        rows.push(pinned.membership);
    }
    Ok(SpecialistPage { rows, next_after })
}

/// True for a managed specialist in a prepared journal. Legacy bare stores
/// without the additive table cannot contain managed specialists.
pub fn is_managed_specialist(
    connection: &Connection,
    id: &str,
) -> std::result::Result<bool, rusqlite::Error> {
    let present: bool = connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='hive_project_specialists')", [], |row| row.get(0),
    )?;
    if !present {
        return Ok(false);
    }
    connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM hive_project_specialists WHERE specialist_id=?1)",
        [id],
        |row| row.get(0),
    )
}

/// True for a role profile belonging to a managed specialist.
pub fn is_managed_profile(
    connection: &Connection,
    id: &str,
) -> std::result::Result<bool, rusqlite::Error> {
    let present: bool = connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='hive_project_specialists')", [], |row| row.get(0),
    )?;
    if !present {
        return Ok(false);
    }
    connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM hive_project_specialists WHERE profile_id=?1)",
        [id],
        |row| row.get(0),
    )
}

/// Looks up only an exact original authenticated owner request fingerprint.
/// The caller must re-establish current owner/project identity before calling.
/// No mutation or new delivery occurs; the pinned historical bytes are returned
/// internally so Core can re-validate their canonical identities.
pub fn lookup_owner_receipt(
    connection: &Connection,
    project: &str,
    digest: &str,
    operation_id: &str,
    request_hash: &str,
) -> Result<Option<(SpecialistReceipt, PinnedSpecialist)>> {
    validate_scope(project, digest)?;
    if !valid_id(operation_id, MAX_ID_BYTES) || !valid_hash(request_hash) {
        return Err(SpecialistStoreError::Invalid("owner_receipt"));
    }
    ensure_project(connection, project, digest)?;
    let row: Option<(Option<String>, String, Vec<u8>)> = connection.query_row(
        "SELECT owner_request_hash,receipt_digest,receipt_json FROM hive_project_specialist_operations WHERE operation_id=?1",
        [operation_id], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    ).optional()?;
    let Some((fingerprint, receipt_digest, bytes)) = row else {
        return Ok(None);
    };
    if fingerprint.as_deref() != Some(request_hash) {
        return Err(SpecialistStoreError::ReplayConflict);
    }
    if bytes.len() > MAX_BINDING_BYTES {
        return Err(SpecialistStoreError::Integrity("receipt_size"));
    }
    if sha(&bytes) != receipt_digest {
        return Err(SpecialistStoreError::Integrity("receipt_digest"));
    }
    let receipt: SpecialistReceipt = serde_json::from_slice(&bytes)
        .map_err(|_| SpecialistStoreError::Integrity("receipt_json"))?;
    if receipt.operation_id != operation_id
        || receipt.project_id != project
        || receipt.project_binding_digest != digest
    {
        return Err(SpecialistStoreError::ReplayConflict);
    }
    let pinned = load_historical(
        connection,
        project,
        digest,
        &receipt.specialist_id,
        receipt.binding_revision,
    )?
    .ok_or(SpecialistStoreError::Integrity("receipt_binding"))?;
    let m = &pinned.membership;
    let committed_at_ms: i64 = connection.query_row(
        "SELECT created_at_ms FROM hive_project_specialist_revisions WHERE project_id=?1 AND specialist_id=?2 AND binding_revision=?3",
        params![receipt.project_id, receipt.specialist_id, receipt.binding_revision as i64], |row| row.get(0),
    )?;
    if receipt.committed_at_ms != committed_at_ms
        || receipt.agent != m.agent
        || receipt.profile_id != m.profile_id
        || receipt.profile != m.profile
        || receipt.state != m.state
    {
        return Err(SpecialistStoreError::Integrity("receipt_identity"));
    }
    Ok(Some((receipt, pinned)))
}

/// Immutable authorization identity of one specialist assignment. No prompt,
/// key, filesystem path or raw model output is stored.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AssignmentReservation {
    /// Unique assignment ID; never reused for a retry.
    pub assignment_id: String,
    /// Exact registered project.
    pub project_id: String,
    /// Trusted root identity digest.
    pub project_binding_digest: String,
    /// Stable manual specialist.
    pub specialist_id: String,
    /// Exact binding revision at admission.
    pub binding_revision: u64,
    /// Exact canonical agent revision/hash.
    pub agent: RevisionPin,
    /// Exact pinned profile ID.
    pub profile_id: String,
    /// Exact profile revision/hash.
    pub profile: RevisionPin,
    /// Root task ID.
    pub root_task_id: String,
    /// Unique child task ID.
    pub child_task_id: String,
    /// Runtime authority identifier.
    pub execution_owner_id: String,
    /// Process generation that owns dispatch.
    pub owner_generation: String,
    /// SHA-256 of exact immutable assignment pin bytes.
    pub assignment_pin_digest: String,
    /// Core admission timestamp.
    pub admitted_at_ms: i64,
}

/// Durable state, independent of bounded generic event retention.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AssignmentState {
    /// Accepted exclusively but not dispatched.
    Reserved,
    /// Exactly one dispatch transition was committed.
    Running,
    /// Worker/effect outcome cannot be proven; remains exclusively fenced.
    Unknown,
    /// Confirmed worker completed.
    Completed,
    /// Confirmed worker failed and is no longer executing.
    Failed,
    /// Confirmed cancellation and worker quiescence.
    Cancelled,
}

impl AssignmentState {
    fn as_str(self) -> &'static str {
        match self {
            Self::Reserved => "reserved",
            Self::Running => "running",
            Self::Unknown => "unknown",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
        }
    }

    fn from_str(value: &str) -> Result<Self> {
        match value {
            "reserved" => Ok(Self::Reserved),
            "running" => Ok(Self::Running),
            "unknown" => Ok(Self::Unknown),
            "completed" => Ok(Self::Completed),
            "failed" => Ok(Self::Failed),
            "cancelled" => Ok(Self::Cancelled),
            _ => Err(SpecialistStoreError::Integrity("assignment_state")),
        }
    }
}

/// A terminal result known by the actual runtime; unknown does not release.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AssignmentTerminal {
    /// Confirmed completed.
    Completed,
    /// Confirmed failed and quiescent.
    Failed,
    /// Confirmed cancelled and quiescent.
    Cancelled,
}

impl AssignmentTerminal {
    fn state(self) -> AssignmentState {
        match self {
            Self::Completed => AssignmentState::Completed,
            Self::Failed => AssignmentState::Failed,
            Self::Cancelled => AssignmentState::Cancelled,
        }
    }
}

/// Non-pruned durable reservation and transition timestamps.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AssignmentRecord {
    /// Exact reservation identity.
    pub reservation: AssignmentReservation,
    /// Current authoritative state.
    pub state: AssignmentState,
    /// Timestamp of single committed dispatch transition.
    pub started_at_ms: Option<i64>,
    /// Confirmed terminal timestamp, never set for unknown.
    pub terminal_at_ms: Option<i64>,
}

fn validate_assignment(a: &AssignmentReservation) -> Result<()> {
    validate_scope(&a.project_id, &a.project_binding_digest)?;
    if ![
        &a.assignment_id,
        &a.specialist_id,
        &a.root_task_id,
        &a.child_task_id,
        &a.execution_owner_id,
        &a.owner_generation,
    ]
    .iter()
    .all(|id| valid_id(id, MAX_ID_BYTES))
        || !valid_id(&a.profile_id, MAX_PROFILE_ID_BYTES)
        || !valid_revision(a.binding_revision)
        || !valid_pin(&a.agent)
        || !valid_pin(&a.profile)
        || !valid_hash(&a.assignment_pin_digest)
        || a.root_task_id == a.child_task_id
        || a.admitted_at_ms < 0
    {
        return Err(SpecialistStoreError::Invalid("assignment"));
    }
    Ok(())
}

type AssignmentRow = (
    String,
    String,
    String,
    String,
    String,
    Vec<u8>,
    String,
    Option<i64>,
    Option<i64>,
);

fn decode_assignment(row: AssignmentRow) -> Result<AssignmentRecord> {
    let (
        assignment_id,
        project_id,
        digest,
        specialist_id,
        child_id,
        bytes,
        state,
        started,
        terminal,
    ) = row;
    if bytes.len() > MAX_BINDING_BYTES {
        return Err(SpecialistStoreError::Integrity("assignment_bytes"));
    }
    let reservation: AssignmentReservation = serde_json::from_slice(&bytes)
        .map_err(|_| SpecialistStoreError::Integrity("assignment_json"))?;
    validate_assignment(&reservation)?;
    let state = AssignmentState::from_str(&state)?;
    if reservation.assignment_id != assignment_id
        || reservation.project_id != project_id
        || reservation.project_binding_digest != digest
        || reservation.specialist_id != specialist_id
        || reservation.child_task_id != child_id
        || started.is_some_and(|ms| ms < reservation.admitted_at_ms)
        || terminal.is_some_and(|ms| ms < started.unwrap_or(reservation.admitted_at_ms))
        || match state {
            AssignmentState::Reserved => started.is_some() || terminal.is_some(),
            AssignmentState::Running => started.is_none() || terminal.is_some(),
            AssignmentState::Unknown => terminal.is_some(),
            AssignmentState::Completed => started.is_none() || terminal.is_none(),
            AssignmentState::Failed | AssignmentState::Cancelled => terminal.is_none(),
        }
    {
        return Err(SpecialistStoreError::Integrity("assignment_identity"));
    }
    Ok(AssignmentRecord {
        reservation,
        state,
        started_at_ms: started,
        terminal_at_ms: terminal,
    })
}

fn assignment_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<AssignmentRow> {
    Ok((
        row.get(0)?,
        row.get(1)?,
        row.get(2)?,
        row.get(3)?,
        row.get(4)?,
        row.get(5)?,
        row.get(6)?,
        row.get(7)?,
        row.get(8)?,
    ))
}

const ASSIGNMENT_COLUMNS: &str = "assignment_id,project_id,project_binding_digest,specialist_id,child_task_id,reservation_json,state,started_at_ms,terminal_at_ms";

/// Loads one exact assignment including terminal history.
pub fn load_assignment(
    connection: &Connection,
    assignment_id: &str,
) -> Result<Option<AssignmentRecord>> {
    if !valid_id(assignment_id, MAX_ID_BYTES) {
        return Err(SpecialistStoreError::Invalid("assignment_id"));
    }
    let query = format!(
        "SELECT {ASSIGNMENT_COLUMNS} FROM hive_specialist_assignments WHERE assignment_id=?1"
    );
    connection
        .query_row(&query, [assignment_id], assignment_row)
        .optional()?
        .map(decode_assignment)
        .transpose()
}

fn live_assignment_for_id(
    connection: &Connection,
    specialist_id: &str,
) -> Result<Option<AssignmentRecord>> {
    let query = format!(
        "SELECT {ASSIGNMENT_COLUMNS} FROM hive_specialist_assignments
        WHERE specialist_id=?1 AND state IN ('reserved','running','unknown')"
    );
    connection
        .query_row(&query, [specialist_id], assignment_row)
        .optional()?
        .map(decode_assignment)
        .transpose()
}

/// Returns only the live exact-project reservation (including sticky unknown).
pub fn assignment_status_for_specialist(
    connection: &Connection,
    project: &str,
    digest: &str,
    specialist_id: &str,
) -> Result<Option<AssignmentRecord>> {
    validate_scope(project, digest)?;
    if !valid_id(specialist_id, MAX_ID_BYTES) {
        return Err(SpecialistStoreError::Invalid("specialist_id"));
    }
    ensure_project(connection, project, digest)?;
    let row = live_assignment_for_id(connection, specialist_id)?;
    if row.as_ref().is_some_and(|row| {
        row.reservation.project_id != project || row.reservation.project_binding_digest != digest
    }) {
        return Err(SpecialistStoreError::Integrity("assignment_project"));
    }
    Ok(row)
}

fn validate_current_assignment(connection: &Connection, a: &AssignmentReservation) -> Result<()> {
    let pinned = load_current(
        connection,
        &a.project_id,
        &a.project_binding_digest,
        &a.specialist_id,
    )?
    .ok_or(SpecialistStoreError::Missing("assignment_specialist"))?;
    let m = pinned.membership;
    if m.binding_revision != a.binding_revision
        || m.agent != a.agent
        || m.profile_id != a.profile_id
        || m.profile != a.profile
        || m.state != SpecialistState::Active
    {
        return Err(SpecialistStoreError::AssignmentConflict);
    }
    Ok(())
}

fn exact_assignment(
    connection: &Connection,
    a: &AssignmentReservation,
) -> Result<AssignmentRecord> {
    validate_assignment(a)?;
    let row = load_assignment(connection, &a.assignment_id)?
        .ok_or(SpecialistStoreError::AssignmentConflict)?;
    if row.reservation != *a {
        return Err(SpecialistStoreError::AssignmentConflict);
    }
    Ok(row)
}

/// Atomically reserves one specialist and its exact current canonical pins.
/// Existing assignment IDs (even terminal) never authorize another dispatch.
pub fn reserve_assignment(
    connection: &mut Connection,
    a: &AssignmentReservation,
) -> Result<AssignmentRecord> {
    validate_assignment(a)?;
    let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if load_assignment(&tx, &a.assignment_id)?.is_some() {
        return Err(SpecialistStoreError::AssignmentConflict);
    }
    if live_assignment_for_id(&tx, &a.specialist_id)?.is_some() {
        return Err(SpecialistStoreError::AssignmentBusy);
    }
    validate_current_assignment(&tx, a)?;
    let child_exists: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM hive_specialist_assignments WHERE child_task_id=?1)",
        [&a.child_task_id],
        |row| row.get(0),
    )?;
    if child_exists {
        return Err(SpecialistStoreError::AssignmentConflict);
    }
    require_one(tx.execute(
        "INSERT INTO hive_specialist_assignments(assignment_id,project_id,project_binding_digest,specialist_id,child_task_id,reservation_json,state)
         VALUES(?1,?2,?3,?4,?5,?6,'reserved')",
        params![a.assignment_id,a.project_id,a.project_binding_digest,a.specialist_id,a.child_task_id,encode(a)?],
    )?, "assignment_reserve")?;
    let row = exact_assignment(&tx, a)?;
    if row.state != AssignmentState::Reserved {
        return Err(SpecialistStoreError::Integrity("assignment_reserve"));
    }
    tx.commit()?;
    Ok(row)
}

/// Commits the single dispatch transition immediately before execution.
/// A second call is a conflict, not an idempotent permission to dispatch.
pub fn mark_assignment_running(
    connection: &mut Connection,
    a: &AssignmentReservation,
    now_ms: i64,
) -> Result<()> {
    let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let row = exact_assignment(&tx, a)?;
    if row.state != AssignmentState::Reserved || now_ms < a.admitted_at_ms {
        return Err(SpecialistStoreError::AssignmentConflict);
    }
    validate_current_assignment(&tx, a)?;
    require_one(tx.execute(
        "UPDATE hive_specialist_assignments SET state='running',started_at_ms=?2 WHERE assignment_id=?1 AND state='reserved'",
        params![a.assignment_id,now_ms],
    )?, "assignment_running")?;
    let written = exact_assignment(&tx, a)?;
    if written.state != AssignmentState::Running || written.started_at_ms != Some(now_ms) {
        return Err(SpecialistStoreError::Integrity("assignment_running"));
    }
    tx.commit()?;
    Ok(())
}

/// Records a possibly live/unknown worker after an unconfirmed drain.
/// No terminal timestamp or release is produced; restart keeps this fence.
pub fn mark_assignment_unknown(
    connection: &mut Connection,
    a: &AssignmentReservation,
    now_ms: i64,
) -> Result<()> {
    let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let row = exact_assignment(&tx, a)?;
    if now_ms < row.started_at_ms.unwrap_or(a.admitted_at_ms) {
        return Err(SpecialistStoreError::AssignmentConflict);
    }
    if row.state == AssignmentState::Unknown {
        return Ok(());
    }
    if !matches!(
        row.state,
        AssignmentState::Reserved | AssignmentState::Running
    ) {
        return Err(SpecialistStoreError::AssignmentConflict);
    }
    require_one(tx.execute(
        "UPDATE hive_specialist_assignments SET state='unknown' WHERE assignment_id=?1 AND state IN ('reserved','running')",
        [&a.assignment_id],
    )?, "assignment_unknown")?;
    if exact_assignment(&tx, a)?.state != AssignmentState::Unknown {
        return Err(SpecialistStoreError::Integrity("assignment_unknown"));
    }
    tx.commit()?;
    Ok(())
}

fn terminalize_reserved_assignment(
    connection: &mut Connection,
    a: &AssignmentReservation,
    terminal: AssignmentTerminal,
    now_ms: i64,
) -> Result<()> {
    validate_assignment(a)?;
    if terminal == AssignmentTerminal::Completed {
        return Err(SpecialistStoreError::AssignmentConflict);
    }
    let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let row = exact_assignment(&tx, a)?;
    let target = terminal.state();
    if row.state == target {
        return Ok(());
    }
    if row.state != AssignmentState::Reserved || now_ms < a.admitted_at_ms {
        return Err(SpecialistStoreError::AssignmentConflict);
    }
    require_one(
        tx.execute(
            "UPDATE hive_specialist_assignments SET state=?2,terminal_at_ms=?3
             WHERE assignment_id=?1 AND reservation_json=?4 AND state='reserved'",
            params![a.assignment_id, target.as_str(), now_ms, encode(a)?],
        )?,
        "assignment_terminal_reserved",
    )?;
    let written = exact_assignment(&tx, a)?;
    if written.state != target || written.terminal_at_ms != Some(now_ms) {
        return Err(SpecialistStoreError::Integrity(
            "assignment_terminal_reserved",
        ));
    }
    tx.commit()?;
    Ok(())
}

/// Marks an exact abandoned pre-dispatch reservation failed.
///
/// Uses an immediate transaction and only accepts the exact reservation while
/// its durable state is `Reserved`. It cannot release a dispatched or unknown
/// assignment.
///
/// # Errors
///
/// Returns [`SpecialistStoreError::AssignmentConflict`] unless the exact
/// reservation is still `Reserved`.
pub fn fail_reserved_assignment(
    connection: &mut Connection,
    a: &AssignmentReservation,
    now_ms: i64,
) -> Result<()> {
    terminalize_reserved_assignment(connection, a, AssignmentTerminal::Failed, now_ms)
}

/// Cancels an exact pre-dispatch reservation that never reached dispatch.
///
/// # Errors
///
/// Returns [`SpecialistStoreError::AssignmentConflict`] unless the exact
/// reservation is still `Reserved`.
pub fn cancel_reserved_assignment(
    connection: &mut Connection,
    a: &AssignmentReservation,
    now_ms: i64,
) -> Result<()> {
    terminalize_reserved_assignment(connection, a, AssignmentTerminal::Cancelled, now_ms)
}

/// Releases only an exact confirmed terminal worker. Caller must have observed
/// termination/quiescence. Unknown cannot be cleared by this API, by retry,
/// or by pruning generic event history. Owner recovery requires separate
/// authoritative termination evidence and is not yet available. This API can
/// terminalize `Running`; it never releases `Unknown`.
///
/// # Errors
///
/// Returns an error if the exact dispatched reservation is not running or
/// cannot be moved to its requested terminal state.
pub fn finish_assignment(
    connection: &mut Connection,
    a: &AssignmentReservation,
    terminal: AssignmentTerminal,
    now_ms: i64,
) -> Result<()> {
    let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let row = exact_assignment(&tx, a)?;
    let target = terminal.state();
    if row.state == target {
        return Ok(());
    }
    if now_ms < row.started_at_ms.unwrap_or(a.admitted_at_ms)
        || !(row.state == AssignmentState::Running
            || (row.state == AssignmentState::Reserved
                && terminal != AssignmentTerminal::Completed))
    {
        return Err(SpecialistStoreError::AssignmentConflict);
    }
    require_one(
        tx.execute(
            "UPDATE hive_specialist_assignments SET state=?2,terminal_at_ms=?3
          WHERE assignment_id=?1 AND state=?4",
            params![a.assignment_id, target.as_str(), now_ms, row.state.as_str()],
        )?,
        "assignment_terminal",
    )?;
    let written = exact_assignment(&tx, a)?;
    if written.state != target || written.terminal_at_ms != Some(now_ms) {
        return Err(SpecialistStoreError::Integrity("assignment_terminal"));
    }
    tx.commit()?;
    Ok(())
}

#[cfg(test)]
#[path = "hive_project_specialist_store_tests.rs"]
mod tests;
