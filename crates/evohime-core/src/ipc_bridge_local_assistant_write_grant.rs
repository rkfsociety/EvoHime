//! Closed Core owner-confirmed write-grant lifecycle. No IPC route, external
//! capability, or task runtime consumes this module yet. All callers must hold
//! the journal database lock; the future write gate also serializes live
//! owner policy changes with each actual filesystem mutation.

use super::{
    active_scope, load_active_connection, load_connection, public_fingerprint, valid_hex, valid_id,
    valid_proposal_id, AuthenticatedIpcClient,
};
use evohime_local_storage::{local_assistant_project_write_store as grants, LocalDatabase};
use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;

const CHALLENGE_TTL_MS: i64 = 90_000;
const MAX_CHALLENGES: usize = 64;
const MAX_POLICIES: u32 = 4096;
const MAX_LINEAGES: u32 = 4096;
const MAX_SAFE_INTEGER: u64 = 9_007_199_254_740_991;

fn storage<T>(result: rusqlite::Result<T>) -> Result<T, &'static str> {
    result.map_err(|_| "storage_failed")
}

fn safe_positive(value: u64) -> bool {
    value > 0 && value <= MAX_SAFE_INTEGER
}

fn native_project_id(id: &str) -> bool {
    id.strip_prefix("shell-project-")
        .is_some_and(|digest| valid_hex(digest, 32))
}

fn owner(client: &AuthenticatedIpcClient) -> Result<(), &'static str> {
    if client.client_role != "shell"
        || !client.owner_shell_verified
        || client.is_hive_daemon()
        || client.connection_generation.is_empty()
        || client.connection_generation.len() > 256
    {
        return Err("permission_denied");
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct PolicySnapshot {
    pub project_id: String,
    pub project_version: i64,
    pub identity_digest: String,
    pub owner_policy_epoch: u64,
    pub owner_policy_lineage: String,
    pub owner_policy_digest: String,
    pub permission_mode: String,
}

impl PolicySnapshot {
    pub(super) fn valid(&self) -> bool {
        if !native_project_id(&self.project_id)
            || self.project_version <= 0
            || self.project_version as u64 > MAX_SAFE_INTEGER
            || !valid_hex(&self.identity_digest, 32)
            || !safe_positive(self.owner_policy_epoch)
            || !valid_proposal_id(&self.owner_policy_lineage)
            || !valid_hex(&self.owner_policy_digest, 32)
            || self.permission_mode != "full"
        {
            return false;
        }
        let canonical = format!(
            "eva-local-assistant-source-write-policy-v1\0{}\0{}\0{}\0{}\0{}\0full\0primary-root:write,edit",
            self.owner_policy_lineage, self.owner_policy_epoch,
            self.project_id, self.project_version, self.identity_digest,
        );
        crate::sha256_hex(canonical.as_bytes()) == self.owner_policy_digest
    }

    fn exact_project(
        &self,
        project: &crate::typed_agent_handoff_contract::ProjectHandoffIdentity,
    ) -> bool {
        self.project_id == project.project_id
            && self.project_version == project.project_version
            && self.identity_digest == project.identity_digest
    }

    fn binding<'a>(
        &'a self,
        connection: &'a str,
        parent_revision: u64,
    ) -> grants::WriteBinding<'a> {
        grants::WriteBinding {
            connection_id: connection,
            parent_revision,
            project_id: &self.project_id,
            project_version: self.project_version,
            identity_digest: &self.identity_digest,
            owner_policy_epoch: self.owner_policy_epoch,
            owner_policy_digest: &self.owner_policy_digest,
        }
    }
}

fn current_project(
    db: &LocalDatabase,
    id: &str,
) -> Result<crate::typed_agent_handoff_contract::ProjectHandoffIdentity, &'static str> {
    if !native_project_id(id) {
        return Err("project_not_available");
    }
    if !crate::ipc_bridge::ipc_bridge_ambient_workflow::local_assistant_project_admitted(
        db.connection(),
        id,
    )? {
        return Err("project_not_available");
    }
    let project = db
        .get_project(id)
        .map_err(|_| "storage_failed")?
        .ok_or("project_not_available")?;
    let identity = crate::typed_agent_handoff_contract::resolve_project_identity(&project)
        .map_err(|_| "project_not_available")?;
    if identity.project_version <= 0
        || identity.project_version as u64 > MAX_SAFE_INTEGER
        || !valid_hex(&identity.identity_digest, 32)
    {
        return Err("project_not_available");
    }
    Ok(identity)
}

fn parent(
    db: &Connection,
    connection: &str,
    expected: u64,
    now: i64,
) -> Result<evohime_service_contract::remote_conversation_channels::ChannelConnection, &'static str>
{
    if !valid_id(connection) || !safe_positive(expected) || now < 0 {
        return Err("invalid_request");
    }
    let record = load_active_connection(db, connection, now)?;
    let scope = active_scope(&record, now)?;
    if record.revision != expected
        || !scope.scope_kind.has_all_projects()
        || !scope.allow_ordinary_tasks
    {
        return Err("grant_not_active");
    }
    Ok(record)
}

fn schema(db: &Connection) -> Result<(), &'static str> {
    storage(grants::install_schema(db))?;
    storage(db.execute_batch(
        "CREATE TABLE IF NOT EXISTS local_assistant_owner_write_policies (
            project_id TEXT PRIMARY KEY, revision INTEGER NOT NULL CHECK(revision>0),
            enabled INTEGER NOT NULL CHECK(enabled IN (0,1)),
            project_version INTEGER NOT NULL, identity_digest TEXT NOT NULL,
            lineage TEXT NOT NULL, epoch INTEGER NOT NULL CHECK(epoch>0),
            digest TEXT NOT NULL, updated_at_ms INTEGER NOT NULL
        );
        CREATE TABLE IF NOT EXISTS local_assistant_owner_write_lineages (
            project_id TEXT NOT NULL, lineage TEXT NOT NULL,
            PRIMARY KEY(project_id,lineage)
        );",
    ))
}

#[derive(Debug)]
struct PolicyRecord {
    revision: u64,
    enabled: bool,
    snapshot: PolicySnapshot,
    updated_at_ms: i64,
}

fn policy(db: &Connection, project: &str) -> Result<Option<PolicyRecord>, &'static str> {
    storage(db.query_row(
        "SELECT revision,enabled,project_version,identity_digest,lineage,epoch,digest,updated_at_ms
         FROM local_assistant_owner_write_policies WHERE project_id=?1",
        [project],
        |r| Ok(PolicyRecord {
            revision: r.get(0)?, enabled: r.get(1)?,
            snapshot: PolicySnapshot {
                project_id: project.to_owned(), project_version: r.get(2)?, identity_digest: r.get(3)?,
                owner_policy_lineage: r.get(4)?, owner_policy_epoch: r.get(5)?,
                owner_policy_digest: r.get(6)?, permission_mode: "full".into(),
            },
            updated_at_ms: r.get(7)?,
        }),
    ).optional())
}

fn policy_revision(db: &Connection, project: &str) -> Result<u64, &'static str> {
    Ok(policy(db, project)?.map_or(0, |row| row.revision))
}

fn write_revision(db: &Connection, connection: &str, project: &str) -> Result<u64, &'static str> {
    storage(grants::revision(db, connection, project))?.ok_or("invalid_request")
}

fn next_revision(revision: u64) -> Result<u64, &'static str> {
    revision
        .checked_add(1)
        .filter(|next| safe_positive(*next))
        .ok_or("revision_exhausted")
}

// Revocations and the new policy share the same transaction. Each old grant
// becomes a retained tombstone, preventing a stale receipt from being restored.
fn revoke_project_grants(
    tx: &Transaction<'_>,
    project: &str,
    keep: Option<&str>,
    now: i64,
) -> Result<(), &'static str> {
    let bad: bool = storage(tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM local_assistant_project_write_grants
           WHERE project_id=?1 AND enabled=1 AND (?2 IS NULL OR connection_id<>?2)
             AND (revision>=?3 OR updated_at_ms>?4))",
        params![project, keep, MAX_SAFE_INTEGER, now],
        |r| r.get(0),
    ))?;
    if bad {
        return Err("revision_conflict");
    }
    storage(tx.execute(
        "UPDATE local_assistant_project_write_grants SET revision=revision+1,enabled=0,
          parent_revision=NULL,project_version=NULL,identity_digest=NULL,owner_policy_epoch=NULL,
          owner_policy_digest=NULL,expires_at_ms=NULL,updated_at_ms=?3
          WHERE project_id=?1 AND enabled=1 AND (?2 IS NULL OR connection_id<>?2)",
        params![project, keep, now],
    ))?;
    Ok(())
}

// The exact current active snapshot may be shared by multiple explicit
// connection grants. A changed snapshot invalidates all prior grants; a
// previously used non-current lineage can never be reactivated, even if a
// valid old preference file reappears. A revoked epoch cannot be reactivated.
fn attest_policy(
    tx: &Transaction<'_>,
    snapshot: &PolicySnapshot,
    expected: u64,
    connection: &str,
    now: i64,
) -> Result<u64, &'static str> {
    if !snapshot.valid() || now < 0 {
        return Err("invalid_policy");
    }
    let previous = policy(tx, &snapshot.project_id)?;
    if previous.as_ref().map_or(0, |row| row.revision) != expected {
        return Err("revision_conflict");
    }
    if let Some(old) = &previous {
        let previous_lineage: bool = storage(tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM local_assistant_owner_write_lineages WHERE project_id=?1 AND lineage=?2)",
            params![snapshot.project_id,old.snapshot.owner_policy_lineage], |r|r.get(0),
        ))?;
        if !previous_lineage || old.updated_at_ms > now || !old.snapshot.valid() {
            return Err("policy_stale");
        }
        if old.enabled && old.snapshot == *snapshot {
            return Ok(old.revision);
        }
        if old.snapshot.owner_policy_lineage == snapshot.owner_policy_lineage
            && snapshot.owner_policy_epoch <= old.snapshot.owner_policy_epoch
        {
            return Err("policy_stale");
        }
    } else {
        let count: u32 = storage(tx.query_row(
            "SELECT COUNT(*) FROM local_assistant_owner_write_policies",
            [],
            |r| r.get(0),
        ))?;
        if count >= MAX_POLICIES {
            return Err("policy_limit");
        }
    }
    if previous
        .as_ref()
        .is_none_or(|old| old.snapshot.owner_policy_lineage != snapshot.owner_policy_lineage)
    {
        let seen: bool = storage(tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM local_assistant_owner_write_lineages WHERE project_id=?1 AND lineage=?2)",
            params![snapshot.project_id, snapshot.owner_policy_lineage], |r|r.get(0),
        ))?;
        if seen {
            return Err("policy_stale");
        }
        let count: u32 = storage(tx.query_row(
            "SELECT COUNT(*) FROM local_assistant_owner_write_lineages",
            [],
            |r| r.get(0),
        ))?;
        if count >= MAX_LINEAGES {
            return Err("policy_limit");
        }
        storage(tx.execute(
            "INSERT INTO local_assistant_owner_write_lineages(project_id,lineage) VALUES(?1,?2)",
            params![snapshot.project_id, snapshot.owner_policy_lineage],
        ))?;
    }
    let next = next_revision(expected)?;
    // The target connection receives its own increment in grants::grant.
    revoke_project_grants(tx, &snapshot.project_id, Some(connection), now)?;
    let affected = storage(tx.execute(
        "INSERT INTO local_assistant_owner_write_policies
         (project_id,revision,enabled,project_version,identity_digest,lineage,epoch,digest,updated_at_ms)
         VALUES(?1,?2,1,?3,?4,?5,?6,?7,?8)
         ON CONFLICT(project_id) DO UPDATE SET revision=excluded.revision,enabled=1,
          project_version=excluded.project_version,identity_digest=excluded.identity_digest,
          lineage=excluded.lineage,epoch=excluded.epoch,digest=excluded.digest,updated_at_ms=excluded.updated_at_ms
         WHERE local_assistant_owner_write_policies.revision=?9",
        params![snapshot.project_id,next,snapshot.project_version,snapshot.identity_digest,
          snapshot.owner_policy_lineage,snapshot.owner_policy_epoch,snapshot.owner_policy_digest,now,expected],
    ))?;
    if affected != 1 {
        return Err("revision_conflict");
    }
    Ok(next)
}

#[derive(Clone)]
struct Challenge {
    owner_generation: String,
    owner_client: String,
    connection: String,
    parent_revision: u64,
    fingerprint: String,
    project: String,
    project_version: i64,
    identity_digest: String,
    expected_write_revision: u64,
    expected_policy_revision: u64,
    issued_at_ms: i64,
    expires_at_ms: i64,
    parent_expires_at_ms: i64,
}

/// Core-owned, bounded ephemeral consent challenges. Restart invalidates all
/// outstanding challenges; only the same attested owner socket can consume one.
#[derive(Default)]
pub(super) struct OwnerWriteChallenges {
    pending: HashMap<String, Challenge>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Confirm {
    pub challenge: String,
    pub fingerprint: String,
    pub expected_write_revision: u64,
    pub expected_policy_revision: u64,
    pub explicit_consent: bool,
    pub policy: PolicySnapshot,
}

impl OwnerWriteChallenges {
    /// Future trusted owner prepare: exact current grant and project; returns
    /// metadata for a native consent dialog, never a path or execution right.
    pub(super) fn prepare(
        &mut self,
        db: &LocalDatabase,
        client: &AuthenticatedIpcClient,
        connection: &str,
        parent_revision: u64,
        project: &str,
        clock: impl Fn() -> i64,
    ) -> Result<Value, &'static str> {
        owner(client)?;
        let identity = current_project(db, project)?;
        let now = clock();
        let record = parent(db.connection(), connection, parent_revision, now)?;
        schema(db.connection())?;
        let expected_write_revision = write_revision(db.connection(), connection, project)?;
        let expected_policy_revision = policy_revision(db.connection(), project)?;
        next_revision(expected_write_revision)?;
        next_revision(expected_policy_revision)?;
        self.pending.retain(|_, item| item.expires_at_ms > now);
        if self.pending.len() >= MAX_CHALLENGES {
            return Err("challenge_limit");
        }
        let challenge_id = uuid::Uuid::new_v4().to_string();
        let fingerprint = public_fingerprint(&record.external_identity)?;
        let deadline = record
            .expires_at_ms
            .min(now.saturating_add(CHALLENGE_TTL_MS));
        let challenge = Challenge {
            owner_generation: client.connection_generation.clone(),
            owner_client: client.client_id.clone(),
            connection: connection.into(),
            parent_revision,
            fingerprint: fingerprint.clone(),
            project: project.into(),
            project_version: identity.project_version,
            identity_digest: identity.identity_digest.clone(),
            expected_write_revision,
            expected_policy_revision,
            issued_at_ms: now,
            expires_at_ms: deadline,
            parent_expires_at_ms: record.expires_at_ms,
        };
        self.pending.insert(challenge_id.clone(), challenge);
        Ok(json!({
            "schema_version":1,"challenge":challenge_id,"fingerprint":fingerprint,
            "connection_id":connection,"parent_revision":parent_revision,"project_id":project,
            "project_label":identity.project_title,"project_version":identity.project_version,
            "identity_digest":identity.identity_digest,"expected_write_revision":expected_write_revision,
            "expected_policy_revision":expected_policy_revision,"challenge_expires_at_ms":deadline,
            "grant_expires_at_ms":record.expires_at_ms,"scope":"primary-root:write,edit",
        }))
    }

    /// Future owner commit: consume the exact same socket's one-time challenge,
    /// verify every fixed field and current active parent/project, then record
    /// policy + separate grant in one immediate transaction. No execution.
    pub(super) fn confirm(
        &mut self,
        db: &LocalDatabase,
        client: &AuthenticatedIpcClient,
        connection: &str,
        parent_revision: u64,
        input: Confirm,
        clock: impl Fn() -> i64,
    ) -> Result<Value, &'static str> {
        owner(client)?;
        let now = clock();
        if !valid_proposal_id(&input.challenge) {
            return Err("invalid_request");
        }
        let challenge = self
            .pending
            .get(&input.challenge)
            .ok_or("challenge_stale")?;
        if challenge.owner_generation != client.connection_generation
            || challenge.owner_client != client.client_id
        {
            return Err("challenge_stale");
        }
        let challenge = self
            .pending
            .remove(&input.challenge)
            .ok_or("challenge_stale")?;
        let snapshot = input.policy;
        if !input.explicit_consent
            || !snapshot.valid()
            || now < challenge.issued_at_ms
            || challenge.expires_at_ms <= now
            || challenge.connection != connection
            || challenge.parent_revision != parent_revision
            || challenge.fingerprint != input.fingerprint
            || challenge.project != snapshot.project_id
            || challenge.project_version != snapshot.project_version
            || challenge.identity_digest != snapshot.identity_digest
            || challenge.expected_write_revision != input.expected_write_revision
            || challenge.expected_policy_revision != input.expected_policy_revision
        {
            return Err("challenge_stale");
        }
        let identity = current_project(db, &snapshot.project_id)?;
        if !snapshot.exact_project(&identity) {
            return Err("project_changed");
        }
        schema(db.connection())?;
        let tx = storage(Transaction::new_unchecked(
            db.connection(),
            TransactionBehavior::Immediate,
        ))?;
        let now = clock();
        if now < challenge.issued_at_ms || challenge.expires_at_ms <= now {
            return Err("challenge_stale");
        }
        let record = parent(&tx, connection, parent_revision, now)?;
        if record.expires_at_ms != challenge.parent_expires_at_ms
            || public_fingerprint(&record.external_identity)? != input.fingerprint
            || write_revision(&tx, connection, &snapshot.project_id)?
                != input.expected_write_revision
        {
            return Err("revision_conflict");
        }
        let policy_revision = attest_policy(
            &tx,
            &snapshot,
            input.expected_policy_revision,
            connection,
            now,
        )?;
        let write_revision = storage(grants::grant(
            &tx,
            snapshot.binding(connection, parent_revision),
            input.expected_write_revision,
            now,
            record.expires_at_ms,
            record.expires_at_ms,
        ))?
        .filter(|revision| safe_positive(*revision))
        .ok_or("revision_conflict")?;
        storage(tx.commit())?;
        Ok(
            json!({"schema_version":1,"state":"recorded","connection_id":connection,
            "project_id":snapshot.project_id,"policy_revision":policy_revision,
            "write_revision":write_revision,"expires_at_ms":record.expires_at_ms,
            "write_execution_available":false}),
        )
    }
}

/// Future owner-only revocation of a separate connection/project capability.
/// A revoked/expired parent is still sufficient to identify the fingerprint,
/// not to grant. Tombstones fence outstanding confirmations.
pub(super) fn revoke(
    db: &LocalDatabase,
    client: &AuthenticatedIpcClient,
    connection: &str,
    fingerprint: &str,
    project: &str,
    expected_write_revision: u64,
    now: i64,
) -> Result<Value, &'static str> {
    owner(client)?;
    if !native_project_id(project) || now < 0 {
        return Err("invalid_request");
    }
    next_revision(expected_write_revision)?;
    schema(db.connection())?;
    let tx = storage(Transaction::new_unchecked(
        db.connection(),
        TransactionBehavior::Immediate,
    ))?;
    let (_, record) = load_connection(&tx, connection)?;
    if public_fingerprint(&record.external_identity)? != fingerprint {
        return Err("fingerprint_mismatch");
    }
    let revision = storage(grants::revoke(
        &tx,
        connection,
        project,
        expected_write_revision,
        now,
    ))?
    .ok_or("revision_conflict")?;
    storage(tx.commit())?;
    Ok(
        json!({"schema_version":1,"state":"revoked","connection_id":connection,"project_id":project,
        "write_revision":revision,"write_execution_available":false}),
    )
}

/// Future owner main policy invalidation after a mode/config/membership change.
/// This operation can only narrow. Its CAS binds the exact prior Core policy;
/// any pending challenge using that revision fails at commit. A later owner
/// decision needs a strictly newer epoch, or a previously unseen lineage.
pub(super) fn invalidate(
    db: &LocalDatabase,
    client: &AuthenticatedIpcClient,
    project: &str,
    expected_policy_revision: u64,
    expected_digest: &str,
    now: i64,
) -> Result<u64, &'static str> {
    owner(client)?;
    if !native_project_id(project) || !valid_hex(expected_digest, 32) || now < 0 {
        return Err("invalid_request");
    }
    schema(db.connection())?;
    let tx = storage(Transaction::new_unchecked(
        db.connection(),
        TransactionBehavior::Immediate,
    ))?;
    let old = policy(&tx, project)?.ok_or("policy_stale")?;
    if old.revision != expected_policy_revision
        || old.snapshot.owner_policy_digest != expected_digest
        || old.updated_at_ms > now
    {
        return Err("revision_conflict");
    }
    if !old.enabled {
        return Ok(old.revision);
    }
    let next = next_revision(old.revision)?;
    revoke_project_grants(&tx, project, None, now)?;
    let affected = storage(tx.execute(
        "UPDATE local_assistant_owner_write_policies SET enabled=0,revision=?2,updated_at_ms=?3
          WHERE project_id=?1 AND revision=?4 AND enabled=1",
        params![project, next, now, old.revision],
    ))?;
    if affected != 1 {
        return Err("revision_conflict");
    }
    storage(tx.commit())?;
    Ok(next)
}

/// Metadata-only owner inspection for recovery after an unknown confirmation
/// result. It cannot grant or execute, and requires the exact fingerprint.
pub(super) fn inspect(
    db: &LocalDatabase,
    client: &AuthenticatedIpcClient,
    connection: &str,
    fingerprint: &str,
    project: &str,
    now: i64,
) -> Result<Value, &'static str> {
    owner(client)?;
    if !native_project_id(project) || now < 0 {
        return Err("invalid_request");
    }
    let (_, record) = load_connection(db.connection(), connection)?;
    if public_fingerprint(&record.external_identity)? != fingerprint {
        return Err("fingerprint_mismatch");
    }
    schema(db.connection())?;
    let write = write_revision(db.connection(), connection, project)?;
    let policy = policy(db.connection(), project)?;
    let state: Option<(bool, i64)> = storage(
        db.connection()
            .query_row(
                "SELECT enabled,COALESCE(expires_at_ms,0) FROM local_assistant_project_write_grants
          WHERE connection_id=?1 AND project_id=?2",
                params![connection, project],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional(),
    )?;
    let recorded = if let Some(p) = policy.as_ref() {
        state.is_some_and(|(enabled, expiry)| enabled && expiry > now)
            && p.enabled
            && receipt_matches(
                db,
                connection,
                record.revision,
                &p.snapshot,
                p.revision,
                write,
                now,
            )?
    } else {
        false
    };
    let mut result = json!({"schema_version":1,"connection_id":connection,"project_id":project,
        "write_revision":write,"policy_revision":policy.as_ref().map_or(0,|p|p.revision),
        "state":if recorded {"recorded"} else if write==0 {"not_granted"} else {"inactive"},
        "write_execution_available":false});
    // Only the authenticated owner receives the exact live policy readback.
    // Inactive/expired policies must not be presented as a writable receipt.
    if recorded {
        let snapshot = &policy.as_ref().ok_or("storage_failed")?.snapshot;
        result["project_version"] = json!(snapshot.project_version);
        result["identity_digest"] = json!(snapshot.identity_digest);
        result["owner_policy_epoch"] = json!(snapshot.owner_policy_epoch);
        result["owner_policy_lineage"] = json!(snapshot.owner_policy_lineage);
        result["owner_policy_digest"] = json!(snapshot.owner_policy_digest);
        result["permission_mode"] = json!(snapshot.permission_mode);
    }
    Ok(result)
}

/// Storage fence only. Even a matching receipt must not authorize execution
/// without separately proving a live owner attestation and holding the shared
/// policy/mutation gate through the actual operation.
pub(super) fn receipt_matches(
    db: &LocalDatabase,
    connection: &str,
    parent_revision: u64,
    live: &PolicySnapshot,
    authority_revision: u64,
    grant_revision: u64,
    now: i64,
) -> Result<bool, &'static str> {
    if !live.valid()
        || !safe_positive(authority_revision)
        || !safe_positive(grant_revision)
        || parent(db.connection(), connection, parent_revision, now).is_err()
        || !current_project(db, &live.project_id).is_ok_and(|project| live.exact_project(&project))
    {
        return Ok(false);
    }
    // A missing table/record is not an entitlement. Do not initialize state
    // on the eventual runtime authorization path.
    let Some(current) = policy(db.connection(), &live.project_id)? else {
        return Ok(false);
    };
    if !current.enabled
        || current.revision != authority_revision
        || current.snapshot != *live
        || current.updated_at_ms > now
    {
        return Ok(false);
    }
    let lineage: bool = storage(db.connection().query_row(
        "SELECT EXISTS(SELECT 1 FROM local_assistant_owner_write_lineages WHERE project_id=?1 AND lineage=?2)",
        params![live.project_id,live.owner_policy_lineage], |r|r.get(0),
    ))?;
    if !lineage {
        return Ok(false);
    }
    storage(grants::receipt_matches(
        db.connection(),
        live.binding(connection, parent_revision),
        grant_revision,
        now,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::signature::{Ed25519KeyPair, KeyPair};

    fn owner_client() -> AuthenticatedIpcClient {
        AuthenticatedIpcClient {
            connection_generation: "owner-socket".into(),
            owner_shell_verified: true,
            client_id: "installed-owner".into(),
            client_role: "shell".into(),
            client_capabilities: vec![],
        }
    }

    fn pair(db: &LocalDatabase, allow_tasks: bool, key: &str) -> (String, String) {
        let bytes = Ed25519KeyPair::generate_pkcs8(&ring::rand::SystemRandom::new()).unwrap();
        let kp = Ed25519KeyPair::from_pkcs8(bytes.as_ref()).unwrap();
        let pending = super::super::request_pairing(
            db.connection(),
            &hex::encode(kp.public_key().as_ref()),
            key,
            10,
        )
        .unwrap();
        let id = pending["connection_id"].as_str().unwrap().to_owned();
        let fingerprint = pending["fingerprint"].as_str().unwrap().to_owned();
        let mut scope = super::super::all_projects_scope();
        scope.allow_ordinary_tasks = allow_tasks;
        super::super::approve_pairing(
            db.connection(),
            &id,
            1,
            &format!("approve-{key}"),
            &fingerprint,
            &scope,
            11,
        )
        .unwrap();
        (id, fingerprint)
    }

    fn snapshot(db: &LocalDatabase, project: &str, lineage: &str, epoch: u64) -> PolicySnapshot {
        let identity = current_project(db, project).unwrap();
        let digest=crate::sha256_hex(format!(
            "eva-local-assistant-source-write-policy-v1\0{lineage}\0{epoch}\0{project}\0{}\0{}\0full\0primary-root:write,edit",
            identity.project_version,identity.identity_digest
        ).as_bytes());
        PolicySnapshot {
            project_id: project.into(),
            project_version: identity.project_version,
            identity_digest: identity.identity_digest,
            owner_policy_epoch: epoch,
            owner_policy_lineage: lineage.into(),
            owner_policy_digest: digest,
            permission_mode: "full".into(),
        }
    }

    fn register(db: &LocalDatabase, path: &std::path::Path) -> String {
        std::fs::create_dir(path).unwrap();
        let path = path.to_str().unwrap();
        let id = format!(
            "shell-project-{}",
            crate::task_memory::project_scope_id(path)
        );
        let input =
            serde_json::from_value(json!({"title":"Project","workspace_path":path})).unwrap();
        crate::typed_agent_handoff_contract::register_shell_project(db, &id, 0, input).unwrap();
        id
    }

    fn confirmation(prepared: &Value, policy: PolicySnapshot) -> Confirm {
        Confirm {
            challenge: prepared["challenge"].as_str().unwrap().into(),
            fingerprint: prepared["fingerprint"].as_str().unwrap().into(),
            expected_write_revision: prepared["expected_write_revision"].as_u64().unwrap(),
            expected_policy_revision: prepared["expected_policy_revision"].as_u64().unwrap(),
            explicit_consent: true,
            policy,
        }
    }

    #[tokio::test]
    async fn only_same_attested_owner_can_record_one_explicit_cas_grant() {
        let dir = tempfile::tempdir().unwrap();
        let journal = crate::EventJournal::open(dir.path().join("events.db")).unwrap();
        let db = journal.database().lock().await;
        let project = register(&db, &dir.path().join("repo"));
        let (connection, fingerprint) = pair(&db, true, "pair-a");
        let (old, _) = pair(&db, false, "pair-old");
        let client = owner_client();
        let mut pending = OwnerWriteChallenges::default();
        let cli = AuthenticatedIpcClient {
            client_role: "cli".into(),
            owner_shell_verified: false,
            ..client.clone()
        };
        assert_eq!(
            pending.prepare(&db, &cli, &connection, 2, &project, || 12),
            Err("permission_denied")
        );
        assert_eq!(
            pending.prepare(&db, &client, &old, 2, &project, || 12),
            Err("grant_not_active")
        );
        let prepared = pending
            .prepare(&db, &client, &connection, 2, &project, || 12)
            .unwrap();
        let p = snapshot(&db, &project, &uuid::Uuid::new_v4().to_string(), 1);
        let other_socket = AuthenticatedIpcClient {
            connection_generation: "other".into(),
            ..client.clone()
        };
        assert_eq!(
            pending.confirm(
                &db,
                &other_socket,
                &connection,
                2,
                confirmation(&prepared, p.clone()),
                || 13
            ),
            Err("challenge_stale")
        );
        let result = pending
            .confirm(
                &db,
                &client,
                &connection,
                2,
                confirmation(&prepared, p.clone()),
                || 13,
            )
            .unwrap();
        assert_eq!(result["state"], "recorded");
        assert_eq!(result["write_execution_available"], false);
        assert!(receipt_matches(&db, &connection, 2, &p, 1, 1, 14).unwrap());
        assert_eq!(
            pending.confirm(
                &db,
                &client,
                &connection,
                2,
                confirmation(&prepared, p.clone()),
                || 14
            ),
            Err("challenge_stale")
        );
        let view = inspect(&db, &client, &connection, &fingerprint, &project, 14).unwrap();
        assert_eq!(view["state"], "recorded");
        assert_eq!(view["write_execution_available"], false);
        assert_eq!(view["project_version"], p.project_version);
        assert_eq!(view["identity_digest"], p.identity_digest);
        assert_eq!(view["owner_policy_epoch"], p.owner_policy_epoch);
        assert_eq!(view["owner_policy_lineage"], p.owner_policy_lineage);
        assert_eq!(view["owner_policy_digest"], p.owner_policy_digest);
        assert_eq!(view["permission_mode"], "full");
        assert_eq!(view["policy_revision"], 1);
        assert_eq!(view["write_revision"], 1);
        assert_eq!(
            inspect(&db, &cli, &connection, &fingerprint, &project, 14),
            Err("permission_denied")
        );
        assert!(!view.to_string().contains(dir.path().to_str().unwrap()));
    }

    #[tokio::test]
    async fn stale_challenge_wrong_policy_and_parent_revocation_fail_closed() {
        let dir = tempfile::tempdir().unwrap();
        let journal = crate::EventJournal::open(dir.path().join("events.db")).unwrap();
        let db = journal.database().lock().await;
        let project = register(&db, &dir.path().join("repo"));
        let (connection, _) = pair(&db, true, "pair-a");
        let client = owner_client();
        let mut pending = OwnerWriteChallenges::default();
        let p = snapshot(&db, &project, &uuid::Uuid::new_v4().to_string(), 1);
        let prepared = pending
            .prepare(&db, &client, &connection, 2, &project, || 12)
            .unwrap();
        let mut bad = p.clone();
        bad.permission_mode = "ask".into();
        assert_eq!(
            pending.confirm(
                &db,
                &client,
                &connection,
                2,
                confirmation(&prepared, bad),
                || 13
            ),
            Err("challenge_stale")
        );
        assert_eq!(
            pending.confirm(
                &db,
                &client,
                &connection,
                2,
                confirmation(&prepared, p.clone()),
                || 13
            ),
            Err("challenge_stale")
        );
        let expired = pending
            .prepare(&db, &client, &connection, 2, &project, || 14)
            .unwrap();
        assert_eq!(
            pending.confirm(
                &db,
                &client,
                &connection,
                2,
                confirmation(&expired, p.clone()),
                || 14 + CHALLENGE_TTL_MS
            ),
            Err("challenge_stale")
        );
        let after_expiry = 15 + CHALLENGE_TTL_MS;
        let prepared = pending
            .prepare(&db, &client, &connection, 2, &project, || after_expiry)
            .unwrap();
        super::super::revoke_grant(db.connection(), &connection, 2, "revoke", after_expiry + 1)
            .unwrap();
        assert!(pending
            .confirm(
                &db,
                &client,
                &connection,
                2,
                confirmation(&prepared, p.clone()),
                || after_expiry + 2
            )
            .is_err());
        assert!(!receipt_matches(&db, &connection, 2, &p, 1, 1, after_expiry + 2).unwrap());
    }

    #[tokio::test]
    async fn newer_epoch_atomically_fences_other_grants_and_single_revoke_fences_pending_consent() {
        let dir = tempfile::tempdir().unwrap();
        let journal = crate::EventJournal::open(dir.path().join("events.db")).unwrap();
        let db = journal.database().lock().await;
        let project = register(&db, &dir.path().join("repo"));
        let (a, af) = pair(&db, true, "pair-a");
        let (b, _) = pair(&db, true, "pair-b");
        let client = owner_client();
        let mut pending = OwnerWriteChallenges::default();
        let p = snapshot(&db, &project, &uuid::Uuid::new_v4().to_string(), 1);
        for connection in [&a, &b] {
            let prepared = pending
                .prepare(&db, &client, connection, 2, &project, || 12)
                .unwrap();
            pending
                .confirm(
                    &db,
                    &client,
                    connection,
                    2,
                    confirmation(&prepared, p.clone()),
                    || 13,
                )
                .unwrap();
        }
        let next = snapshot(&db, &project, &p.owner_policy_lineage, 2);
        let prepared = pending
            .prepare(&db, &client, &b, 2, &project, || 14)
            .unwrap();
        pending
            .confirm(
                &db,
                &client,
                &b,
                2,
                confirmation(&prepared, next.clone()),
                || 15,
            )
            .unwrap();
        assert!(!receipt_matches(&db, &a, 2, &p, 1, 1, 16).unwrap());
        assert_eq!(write_revision(db.connection(), &a, &project), Ok(2));
        assert!(receipt_matches(&db, &b, 2, &next, 2, 2, 16).unwrap());
        let stale = pending
            .prepare(&db, &client, &a, 2, &project, || 17)
            .unwrap();
        revoke(&db, &client, &a, &af, &project, 2, 18).unwrap();
        assert!(pending
            .confirm(
                &db,
                &client,
                &a,
                2,
                confirmation(&stale, next.clone()),
                || 19
            )
            .is_err());
        assert!(receipt_matches(&db, &b, 2, &next, 2, 2, 19).unwrap());
        assert!(!receipt_matches(&db, &a, 2, &next, 2, 2, 19).unwrap());
    }

    #[tokio::test]
    async fn owner_policy_invalidation_and_retired_lineage_fence_all_connections() {
        let dir = tempfile::tempdir().unwrap();
        let journal = crate::EventJournal::open(dir.path().join("events.db")).unwrap();
        let db = journal.database().lock().await;
        let project = register(&db, &dir.path().join("repo"));
        let (a, af) = pair(&db, true, "pair-a");
        let (b, _) = pair(&db, true, "pair-b");
        let client = owner_client();
        let mut pending = OwnerWriteChallenges::default();
        let p = snapshot(&db, &project, &uuid::Uuid::new_v4().to_string(), 1);
        for connection in [&a, &b] {
            let prepared = pending
                .prepare(&db, &client, connection, 2, &project, || 12)
                .unwrap();
            pending
                .confirm(
                    &db,
                    &client,
                    connection,
                    2,
                    confirmation(&prepared, p.clone()),
                    || 13,
                )
                .unwrap();
        }
        let stale = pending
            .prepare(&db, &client, &a, 2, &project, || 14)
            .unwrap();
        assert_eq!(
            invalidate(&db, &client, &project, 1, &p.owner_policy_digest, 15),
            Ok(2)
        );
        for connection in [&a, &b] {
            assert!(!receipt_matches(&db, connection, 2, &p, 1, 1, 16).unwrap());
            assert_eq!(write_revision(db.connection(), connection, &project), Ok(2));
        }
        assert!(pending
            .confirm(&db, &client, &a, 2, confirmation(&stale, p.clone()), || 16)
            .is_err());
        let prepared = pending
            .prepare(&db, &client, &a, 2, &project, || 17)
            .unwrap();
        assert_eq!(
            pending.confirm(
                &db,
                &client,
                &a,
                2,
                confirmation(&prepared, p.clone()),
                || 18
            ),
            Err("policy_stale")
        );
        let new = snapshot(&db, &project, &uuid::Uuid::new_v4().to_string(), 1);
        let prepared = pending
            .prepare(&db, &client, &a, 2, &project, || 19)
            .unwrap();
        pending
            .confirm(
                &db,
                &client,
                &a,
                2,
                confirmation(&prepared, new.clone()),
                || 20,
            )
            .unwrap();
        assert!(receipt_matches(&db, &a, 2, &new, 3, 3, 21).unwrap());
        let rolled_back = snapshot(&db, &project, &p.owner_policy_lineage, 2);
        let prepared = pending
            .prepare(&db, &client, &a, 2, &project, || 22)
            .unwrap();
        assert_eq!(
            pending.confirm(
                &db,
                &client,
                &a,
                2,
                confirmation(&prepared, rolled_back),
                || 23
            ),
            Err("policy_stale")
        );
        assert_eq!(
            revoke(&db, &client, &a, &af, &project, 3, 24).unwrap()["state"],
            "revoked"
        );
        assert!(!receipt_matches(&db, &a, 2, &new, 3, 3, 25).unwrap());
    }
}
