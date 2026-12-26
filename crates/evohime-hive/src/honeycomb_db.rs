//! Dedicated SQLite storage for the Hive city state (Plan 200, Single-Writer).
//!
//! Only `evohime-hive` writes to this database; `evohime-core` may open it
//! strictly in read-only mode via [`crate::honeycomb_db::HiveDatabase::open_read_only`]
//! (`PRAGMA query_only = ON`).
//! Schema migrations run transactionally after creating a backup of the
//! existing database file.

use std::path::{Path, PathBuf};

use evohime_hive_contract::honeycomb::{
    HoneycombAgent, HoneycombCity, HoneycombEdge, HoneycombHexCoord, HoneycombIntercityLink,
    HoneycombModuleNode, HoneycombMutationEvent, HoneycombPulseDispatch, HoneycombSector,
    HoneycombWorldDelta, HoneycombWorldState, HONEYCOMB_WORLD_SCHEMA_VERSION,
};
use rusqlite::backup::Backup;
use rusqlite::{params, Connection, OpenFlags};
use thiserror::Error;

/// Current SQLite schema version of the Hive database.
pub const HIVE_DB_SCHEMA_VERSION: u32 = 6;

/// Maximum number of delta events stored in the replay window.
const MAX_STORED_EVENTS: i64 = 2_000;

/// Evidence bound by the Hive runtime, never parsed from model-authored prose.
/// This verifies the paths present in the map, not an exhaustive inventory.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectSurveyBasis {
    /// Actual Git commit from which the isolated Survey workspace was created.
    pub git_commit: String,
    /// Digest binding the canonical base root to the stable project identifier.
    pub scope_digest: String,
    /// Root Survey task associated with the durable acceptance evidence.
    pub task_id: String,
    /// Worktree lease identified by the authenticated dispatch receipt.
    pub worktree_id: String,
    /// Terminal report status, distinct from completeness of the project map.
    pub report_status: SurveyReportStatus,
}

/// Coverage context for an accepted Survey artifact, not proof of exhaustive inventory.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SurveyReportStatus {
    /// The Survey task reported completion; listed paths were independently checked.
    CompletedReport,
    /// The task ended partially; only the separately validated map is retained.
    PartialArtifact,
}

/// Durable result of one Queen project survey.
///
/// The record is keyed by the stable `project_id` and carries the
/// repository fingerprint the summary was built from. Later observation cycles
/// can reuse the summary while the fingerprint is unchanged instead of paying
/// for a full re-study after every daemon restart.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectSurveyRecord {
    /// Stable project world identifier owning this survey.
    pub project_id: String,
    /// Canonical workspace path the survey belongs to.
    pub workspace_path: String,
    /// Repository fingerprint that the summary describes.
    pub fingerprint: String,
    /// Bounded Queen summary used as context by later cycles.
    pub summary: String,
    /// Runtime-owned provenance; legacy rows have no verified basis.
    pub basis: Option<ProjectSurveyBasis>,
    /// Unix milliseconds of the last update.
    pub updated_at_ms: i64,
    /// Monotonic revision of the survey record.
    pub revision: u64,
    /// Whether the survey belongs to a removed/archived project world.
    pub archived: bool,
}

fn decode_survey_basis(row: &rusqlite::Row<'_>) -> rusqlite::Result<Option<ProjectSurveyBasis>> {
    let revision: i64 = row.get(5)?;
    let basis_revision: Option<i64> = row.get(8)?;
    if basis_revision != Some(revision) {
        return Ok(None);
    }
    let Some(encoded) = row.get::<_, Option<String>>(7)? else {
        return Ok(None);
    };
    match serde_json::from_str(&encoded) {
        Ok(basis) => Ok(Some(basis)),
        Err(_) => {
            tracing::warn!("Ignoring malformed Hive Survey basis");
            Ok(None)
        }
    }
}

/// Typed error returned by [`HiveDatabase`] operations.
#[derive(Debug, Error)]
pub enum HiveDbError {
    /// SQLite driver or query failure.
    #[error("hive sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    /// Filesystem error while preparing the database directory or backup.
    #[error("hive db io error: {0}")]
    Io(#[from] std::io::Error),
    /// JSON serialization/deserialization failure.
    #[error("hive db json error: {0}")]
    Json(#[from] serde_json::Error),
    /// Invalid or corrupted database record.
    #[error("hive db data error: {0}")]
    Corrupt(String),
}

/// Single-writer SQLite handle owned by `evohime-hive`.
pub struct HiveDatabase {
    conn: Connection,
}

impl HiveDatabase {
    /// Opens (or creates) the Hive SQLite database in read-write WAL mode and
    /// applies transactional migrations with a pre-migration backup.
    pub fn open(path: &Path) -> Result<Self, HiveDbError> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        let mut conn = Connection::open(path)?;
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA foreign_keys = ON;",
        )?;
        migrate_if_needed(&mut conn, Some(path))?;
        Ok(Self { conn })
    }

    /// Opens an in-memory Hive database (for isolated tests).
    pub fn open_in_memory() -> Result<Self, HiveDbError> {
        let mut conn = Connection::open_in_memory()?;
        conn.execute_batch("PRAGMA foreign_keys = ON;")?;
        migrate_if_needed(&mut conn, None)?;
        Ok(Self { conn })
    }

    /// Opens an existing Hive database strictly in read-only mode (`query_only = ON`)
    /// for inspection by `evohime-core` without violating single-writer ownership.
    pub fn open_read_only(path: &Path) -> Result<Self, HiveDbError> {
        let conn = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        conn.execute_batch("PRAGMA query_only = ON;")?;
        Ok(Self { conn })
    }

    /// Loads the durable survey record for a project by its stable `project_id`.
    pub fn load_project_survey_by_id(
        &self,
        project_id: &str,
    ) -> Result<Option<ProjectSurveyRecord>, HiveDbError> {
        let mut stmt = self.conn.prepare(
            "SELECT project_id, workspace_path, fingerprint, summary, updated_at_ms, revision, archived, verified_basis, verified_basis_revision
             FROM hive_project_surveys
             WHERE project_id = ?1 AND archived = 0",
        )?;
        let mut rows = stmt.query_map([project_id], |row| {
            Ok(ProjectSurveyRecord {
                project_id: row.get(0)?,
                workspace_path: row.get(1)?,
                fingerprint: row.get(2)?,
                summary: row.get(3)?,
                updated_at_ms: row.get(4)?,
                revision: row.get::<_, i64>(5)?.max(0) as u64,
                archived: row.get::<_, i64>(6)? != 0,
                basis: decode_survey_basis(row)?,
            })
        })?;
        match rows.next() {
            Some(Ok(record)) => Ok(Some(record)),
            Some(Err(error)) => Err(HiveDbError::Sqlite(error)),
            None => Ok(None),
        }
    }

    /// Loads the most recently updated non-archived survey for a workspace path.
    pub fn load_project_survey(
        &self,
        workspace_path: &str,
    ) -> Result<Option<ProjectSurveyRecord>, HiveDbError> {
        let mut stmt = self.conn.prepare(
            "SELECT project_id, workspace_path, fingerprint, summary, updated_at_ms, revision, archived, verified_basis, verified_basis_revision
             FROM hive_project_surveys
             WHERE workspace_path = ?1 AND archived = 0
             ORDER BY updated_at_ms DESC, revision DESC, project_id
             LIMIT 1",
        )?;
        let mut rows = stmt.query_map([workspace_path], |row| {
            Ok(ProjectSurveyRecord {
                project_id: row.get(0)?,
                workspace_path: row.get(1)?,
                fingerprint: row.get(2)?,
                summary: row.get(3)?,
                updated_at_ms: row.get(4)?,
                revision: row.get::<_, i64>(5)?.max(0) as u64,
                archived: row.get::<_, i64>(6)? != 0,
                basis: decode_survey_basis(row)?,
            })
        })?;
        match rows.next() {
            Some(Ok(record)) => Ok(Some(record)),
            Some(Err(error)) => Err(HiveDbError::Sqlite(error)),
            None => Ok(None),
        }
    }

    /// Inserts or replaces the durable survey record keyed by `project_id`.
    ///
    /// The stored revision is incremented on every update so callers can detect
    /// a newer survey without comparing the full summary.
    pub fn save_project_survey(&self, record: &ProjectSurveyRecord) -> Result<(), HiveDbError> {
        let key = if record.project_id.trim().is_empty() {
            record.workspace_path.as_str()
        } else {
            record.project_id.as_str()
        };
        let basis = record
            .basis
            .as_ref()
            .map(serde_json::to_string)
            .transpose()?;
        self.conn.execute(
            "INSERT INTO hive_project_surveys (
                project_id, workspace_path, fingerprint, summary, updated_at_ms, revision, archived,
                verified_basis, verified_basis_revision
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8,
                CASE WHEN ?8 IS NULL THEN NULL ELSE ?6 END)
             ON CONFLICT(project_id) DO UPDATE SET
                workspace_path = excluded.workspace_path,
                fingerprint = excluded.fingerprint,
                summary = excluded.summary,
                updated_at_ms = excluded.updated_at_ms,
                revision = hive_project_surveys.revision + 1,
                archived = excluded.archived,
                verified_basis = excluded.verified_basis,
                verified_basis_revision = CASE WHEN excluded.verified_basis IS NULL THEN NULL
                    ELSE hive_project_surveys.revision + 1 END",
            params![
                key,
                record.workspace_path.as_str(),
                record.fingerprint.as_str(),
                record.summary.as_str(),
                record.updated_at_ms,
                record.revision.min(i64::MAX as u64) as i64,
                i64::from(record.archived),
                basis,
            ],
        )?;
        Ok(())
    }

    /// Marks the survey record for `project_id` as archived so future worlds
    /// for the same path start fresh without reusing old survey state.
    pub fn archive_project_survey(&self, project_id: &str) -> Result<(), HiveDbError> {
        self.conn.execute(
            "UPDATE hive_project_surveys SET archived = 1 WHERE project_id = ?1",
            [project_id],
        )?;
        Ok(())
    }

    /// Rebinds legacy workspace-keyed survey records to stable `project_id`s
    /// and archives any orphaned surveys without a matching registered project.
    pub fn migrate_surveys_to_projects(
        &mut self,
        projects: &[evohime_hive_contract::settings::HiveProject],
    ) -> Result<(), HiveDbError> {
        let mut stmt = self.conn.prepare(
            "SELECT project_id, workspace_path, fingerprint, summary, updated_at_ms, revision, archived, verified_basis, verified_basis_revision
             FROM hive_project_surveys
             WHERE archived = 0",
        )?;
        let rows = stmt
            .query_map([], |row| {
                Ok(ProjectSurveyRecord {
                    project_id: row.get(0)?,
                    workspace_path: row.get(1)?,
                    fingerprint: row.get(2)?,
                    summary: row.get(3)?,
                    updated_at_ms: row.get(4)?,
                    revision: row.get::<_, i64>(5)?.max(0) as u64,
                    archived: row.get::<_, i64>(6)? != 0,
                    basis: decode_survey_basis(row)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        drop(stmt);

        let tx = self.conn.transaction()?;
        for record in rows {
            if let Some(project) = projects.iter().find(|p| p.project_id == record.project_id) {
                if project.path != record.workspace_path {
                    tx.execute(
                        "UPDATE hive_project_surveys SET workspace_path = ?1, verified_basis = NULL, verified_basis_revision = NULL WHERE project_id = ?2",
                        params![project.path, record.project_id],
                    )?;
                }
                continue;
            }
            // Only schema v3 rows used a path as their key. A previous registration
            // of the same checkout must never replace the current project's map.
            let legacy_target = projects.iter().find(|project| {
                record.project_id == record.workspace_path
                    && evohime_hive_contract::settings::paths_refer_to_same_repo(
                        &project.path,
                        &record.workspace_path,
                    )
            });
            if let Some(project) = legacy_target {
                tx.execute(
                    "UPDATE hive_project_surveys SET project_id = ?1, workspace_path = ?2, verified_basis = NULL, verified_basis_revision = NULL
                     WHERE project_id = ?3 AND NOT EXISTS (
                         SELECT 1 FROM hive_project_surveys WHERE project_id = ?1
                     )",
                    params![project.project_id, project.path, record.project_id],
                )?;
            }
            // A successful rebind changed the key, so this only archives orphans.
            tx.execute(
                "UPDATE hive_project_surveys SET archived = 1 WHERE project_id = ?1",
                [record.project_id.as_str()],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Loads the persisted world state across all registered project cities.
    pub fn load_world_state(
        &self,
        paused: bool,
        queen_working: bool,
        active_dispatches: Vec<HoneycombPulseDispatch>,
    ) -> Result<HoneycombWorldState, HiveDbError> {
        let mut city_stmt = self.conn.prepare(
            "SELECT id, project_name, is_primary, has_queen_citadel, citadel_exits_count,
                    world_center_x, world_center_y, max_ring
             FROM hive_cities
             ORDER BY is_primary DESC, sort_order ASC, id ASC",
        )?;
        let city_rows = city_stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)? != 0,
                row.get::<_, i64>(3)? != 0,
                row.get::<_, u8>(4)?,
                row.get::<_, f64>(5)?,
                row.get::<_, f64>(6)?,
                row.get::<_, u16>(7)?,
            ))
        })?;

        let mut cities = Vec::new();
        let mut primary_city_id = String::new();

        for row in city_rows {
            let (
                id,
                project_name,
                is_primary,
                has_queen_citadel,
                citadel_exits_count,
                world_center_x,
                world_center_y,
                max_ring,
            ) = row?;

            if is_primary && primary_city_id.is_empty() {
                primary_city_id = id.clone();
            }

            let sectors = self.load_sectors_for_city(&id)?;
            let modules = self.load_modules_for_city(&id)?;
            let edges = self.load_edges_for_city(&id)?;

            cities.push(HoneycombCity {
                id,
                project_path: String::new(),
                project_name,
                is_primary,
                has_queen_citadel,
                queen_working: false,
                citadel_exits_count,
                world_center_x,
                world_center_y,
                max_ring,
                sectors,
                modules,
                edges,
            });
        }

        if primary_city_id.is_empty() {
            if let Some(first) = cities.first() {
                primary_city_id = first.id.clone();
            }
        }

        let mut link_stmt = self.conn.prepare(
            "SELECT id, from_city_id, to_city_id, from_ring, to_ring
             FROM hive_intercity_links
             ORDER BY id ASC",
        )?;
        let intercity_links = link_stmt
            .query_map([], |row| {
                Ok(HoneycombIntercityLink {
                    id: row.get(0)?,
                    from_city_id: row.get(1)?,
                    to_city_id: row.get(2)?,
                    from_ring: row.get(3)?,
                    to_ring: row.get(4)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;

        let revision = self.latest_revision()?;

        Ok(HoneycombWorldState {
            schema_version: HONEYCOMB_WORLD_SCHEMA_VERSION,
            paused,
            queen_working: !paused && queen_working,
            primary_city_id,
            cities,
            intercity_links,
            active_dispatches: if paused {
                Vec::new()
            } else {
                active_dispatches
            },
            revision,
        })
    }

    /// Persists the complete world state transactionally (cities, sectors, agents,
    /// modules, edges, intercity links, and current revision).
    pub fn save_world_state(&mut self, world: &HoneycombWorldState) -> Result<(), HiveDbError> {
        let tx = self.conn.transaction()?;

        tx.execute("DELETE FROM hive_edges", [])?;
        tx.execute("DELETE FROM hive_file_houses", [])?;
        tx.execute("DELETE FROM hive_modules", [])?;
        tx.execute("DELETE FROM hive_agents", [])?;
        tx.execute("DELETE FROM hive_sectors", [])?;
        tx.execute("DELETE FROM hive_intercity_links", [])?;
        tx.execute("DELETE FROM hive_cities", [])?;

        for (idx, city) in world.cities.iter().enumerate() {
            tx.execute(
                "INSERT INTO hive_cities (
                    id, project_name, is_primary, has_queen_citadel, citadel_exits_count,
                    world_center_x, world_center_y, max_ring, sort_order
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![
                    city.id,
                    city.project_name,
                    i64::from(city.is_primary),
                    i64::from(city.has_queen_citadel),
                    city.citadel_exits_count,
                    city.world_center_x,
                    city.world_center_y,
                    city.max_ring,
                    idx as i64,
                ],
            )?;

            for sector in &city.sectors {
                tx.execute(
                    "INSERT INTO hive_sectors (id, city_id, label, role, q, r, capacity)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                    params![
                        sector.id,
                        city.id,
                        sector.label,
                        sector.role,
                        sector.coord.q,
                        sector.coord.r,
                        sector.capacity,
                    ],
                )?;

                for agent in &sector.agents {
                    tx.execute(
                        "INSERT INTO hive_agents (
                            id, city_id, sector_id, name, role, topic, busy, active_trip_id
                         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                        params![
                            agent.id,
                            city.id,
                            sector.id,
                            agent.name,
                            agent.role,
                            agent.topic,
                            i64::from(agent.busy),
                            agent.active_trip_id,
                        ],
                    )?;
                }
            }

            for module in &city.modules {
                tx.execute(
                    "INSERT INTO hive_modules (
                        id, city_id, ring, q, r, name, kind, relative_path,
                        file_count, line_count, language, sector_id, sector_label, sector_hue
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
                    params![
                        module.id,
                        city.id,
                        module.ring,
                        module.coord.q,
                        module.coord.r,
                        module.name,
                        module.kind,
                        module.relative_path,
                        module.file_count,
                        module.line_count as i64,
                        module.language,
                        module.sector_id,
                        module.sector_label,
                        module.sector_hue,
                    ],
                )?;

                for (house_index, house_path) in module.file_houses.iter().enumerate() {
                    tx.execute(
                        "INSERT INTO hive_file_houses (
                            module_id, city_id, house_index, relative_path
                         ) VALUES (?1, ?2, ?3, ?4)",
                        params![module.id, city.id, house_index as i64, house_path],
                    )?;
                }
            }

            for edge in &city.edges {
                tx.execute(
                    "INSERT INTO hive_edges (id, city_id, from_id, to_id, kind, active)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    params![
                        edge.id,
                        city.id,
                        edge.from_id,
                        edge.to_id,
                        edge.kind,
                        i64::from(edge.active),
                    ],
                )?;
            }
        }

        for link in &world.intercity_links {
            tx.execute(
                "INSERT INTO hive_intercity_links (id, from_city_id, to_city_id, from_ring, to_ring)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![
                    link.id,
                    link.from_city_id,
                    link.to_city_id,
                    link.from_ring,
                    link.to_ring,
                ],
            )?;
        }

        tx.execute(
            "INSERT OR REPLACE INTO hive_schema_meta (key, value) VALUES ('world_revision', ?1)",
            params![world.revision.to_string()],
        )?;
        // Purge any orphaned events from a higher revision left over from an
        // earlier epoch so incremental deltas never replay stale avatars.
        tx.execute(
            "DELETE FROM hive_events WHERE revision > ?1",
            params![world.revision as i64],
        )?;

        tx.commit()?;
        Ok(())
    }

    /// Appends Queen mutation events for incremental pipe delta synchronization.
    pub fn append_mutation_events(
        &mut self,
        revision: u64,
        events: &[HoneycombMutationEvent],
        now_ms: i64,
    ) -> Result<(), HiveDbError> {
        if events.is_empty() {
            return Ok(());
        }
        let tx = self.conn.transaction()?;
        tx.execute(
            "DELETE FROM hive_events WHERE revision >= ?1",
            params![revision as i64],
        )?;
        for event in events {
            let payload = serde_json::to_string(event)?;
            tx.execute(
                "INSERT INTO hive_events (revision, event_json, created_at_ms)
                 VALUES (?1, ?2, ?3)",
                params![revision as i64, payload, now_ms],
            )?;
        }
        tx.execute(
            "DELETE FROM hive_events
             WHERE seq NOT IN (
                SELECT seq FROM hive_events ORDER BY seq DESC LIMIT ?1
             )",
            params![MAX_STORED_EVENTS],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Reads incremental mutation events since `from_revision`.
    pub fn read_delta_since(
        &self,
        from_revision: u64,
        max_events: usize,
    ) -> Result<HoneycombWorldDelta, HiveDbError> {
        let latest = self.latest_revision()?;
        if from_revision > latest {
            return Ok(HoneycombWorldDelta {
                schema_version: HONEYCOMB_WORLD_SCHEMA_VERSION,
                from_revision,
                to_revision: latest,
                events: Vec::new(),
                requires_full_resync: true,
                paused: None,
                queen_working: None,
            });
        }
        if from_revision == latest {
            return Ok(HoneycombWorldDelta {
                schema_version: HONEYCOMB_WORLD_SCHEMA_VERSION,
                from_revision,
                to_revision: latest,
                events: Vec::new(),
                requires_full_resync: false,
                paused: None,
                queen_working: None,
            });
        }
        let (min_stored_rev, max_stored_rev): (Option<i64>, Option<i64>) = self
            .conn
            .query_row(
                "SELECT MIN(revision), MAX(revision) FROM hive_events WHERE revision <= ?1",
                params![latest as i64],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap_or((None, None));

        if let Some(min_rev) = min_stored_rev {
            if (from_revision as i64) < min_rev.saturating_sub(1) {
                return Ok(HoneycombWorldDelta {
                    schema_version: HONEYCOMB_WORLD_SCHEMA_VERSION,
                    from_revision,
                    to_revision: latest,
                    events: Vec::new(),
                    requires_full_resync: true,
                    paused: None,
                    queen_working: None,
                });
            }
        }
        let has_trailing_direct_mutation = max_stored_rev
            .map(|max_rev| (max_rev as u64) < latest)
            .unwrap_or(true);
        if has_trailing_direct_mutation {
            return Ok(HoneycombWorldDelta {
                schema_version: HONEYCOMB_WORLD_SCHEMA_VERSION,
                from_revision,
                to_revision: latest,
                events: Vec::new(),
                requires_full_resync: true,
                paused: None,
                queen_working: None,
            });
        }

        let (stored_revision_count, stored_event_count): (i64, i64) = self.conn.query_row(
            "SELECT COUNT(DISTINCT revision), COUNT(*) FROM hive_events
             WHERE revision > ?1 AND revision <= ?2",
            params![from_revision as i64, latest as i64],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        let expected_revision_count = latest.saturating_sub(from_revision);
        if stored_revision_count as u64 != expected_revision_count
            || stored_event_count as u64 > max_events as u64
        {
            return Ok(HoneycombWorldDelta {
                schema_version: HONEYCOMB_WORLD_SCHEMA_VERSION,
                from_revision,
                to_revision: latest,
                events: Vec::new(),
                requires_full_resync: true,
                paused: None,
                queen_working: None,
            });
        }

        let mut stmt = self.conn.prepare(
            "SELECT event_json FROM hive_events
             WHERE revision > ?1 AND revision <= ?2
             ORDER BY seq ASC
             LIMIT ?3",
        )?;
        let rows = stmt.query_map(
            params![from_revision as i64, latest as i64, max_events as i64],
            |row| row.get::<_, String>(0),
        )?;

        let mut events = Vec::new();
        for row in rows {
            let json_str = row?;
            let event: HoneycombMutationEvent = serde_json::from_str(&json_str)?;
            events.push(event);
        }

        Ok(HoneycombWorldDelta {
            schema_version: HONEYCOMB_WORLD_SCHEMA_VERSION,
            from_revision,
            to_revision: latest,
            events,
            requires_full_resync: false,
            paused: None,
            queen_working: None,
        })
    }

    fn latest_revision(&self) -> Result<u64, HiveDbError> {
        let raw: Option<String> = self
            .conn
            .query_row(
                "SELECT value FROM hive_schema_meta WHERE key = 'world_revision'",
                [],
                |row| row.get(0),
            )
            .ok();
        Ok(raw.and_then(|s| s.parse::<u64>().ok()).unwrap_or(0))
    }

    fn load_sectors_for_city(&self, city_id: &str) -> Result<Vec<HoneycombSector>, HiveDbError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, label, role, q, r, capacity
             FROM hive_sectors
             WHERE city_id = ?1
             ORDER BY id ASC",
        )?;
        let rows = stmt.query_map([city_id], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, i32>(3)?,
                row.get::<_, i32>(4)?,
                row.get::<_, u16>(5)?,
            ))
        })?;

        let mut sectors = Vec::new();
        for row in rows {
            let (id, label, role, q, r, capacity) = row?;
            let agents = self.load_agents_for_sector(&id)?;
            sectors.push(HoneycombSector {
                id,
                city_id: city_id.to_string(),
                coord: HoneycombHexCoord { q, r },
                ring: 1,
                label,
                role,
                capacity,
                agents,
            });
        }
        Ok(sectors)
    }

    fn load_agents_for_sector(&self, sector_id: &str) -> Result<Vec<HoneycombAgent>, HiveDbError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, name, role, topic, busy, active_trip_id
             FROM hive_agents
             WHERE sector_id = ?1
             ORDER BY id ASC",
        )?;
        let rows = stmt.query_map([sector_id], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, i64>(4)? != 0,
                row.get::<_, Option<String>>(5)?,
            ))
        })?;

        let mut agents = Vec::new();
        for row in rows {
            let (id, name, role_raw, topic, busy, active_trip_id) = row?;
            agents.push(HoneycombAgent {
                id,
                name,
                role: role_raw,
                sector_id: sector_id.to_string(),
                topic,
                busy,
                active_trip_id,
            });
        }
        Ok(agents)
    }

    fn load_modules_for_city(
        &self,
        city_id: &str,
    ) -> Result<Vec<HoneycombModuleNode>, HiveDbError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, ring, q, r, name, kind, relative_path, file_count, line_count, language,
                    sector_id, sector_label, sector_hue
             FROM hive_modules
             WHERE city_id = ?1
             ORDER BY ring ASC, q ASC, id ASC",
        )?;
        let rows = stmt.query_map([city_id], |row| {
            Ok(HoneycombModuleNode {
                id: row.get(0)?,
                city_id: city_id.to_string(),
                ring: row.get(1)?,
                coord: HoneycombHexCoord {
                    q: row.get(2)?,
                    r: row.get(3)?,
                },
                name: row.get(4)?,
                kind: row.get(5)?,
                relative_path: row.get(6)?,
                file_count: row.get(7)?,
                line_count: row.get::<_, i64>(8)?.max(0) as u64,
                language: row.get(9)?,
                sector_id: row.get(10)?,
                sector_label: row.get(11)?,
                sector_hue: row.get(12)?,
                file_houses: Vec::new(),
            })
        })?;
        let mut modules = rows.collect::<Result<Vec<_>, _>>()?;

        let mut house_stmt = self.conn.prepare(
            "SELECT module_id, relative_path
             FROM hive_file_houses
             WHERE city_id = ?1
             ORDER BY module_id ASC, house_index ASC",
        )?;
        let house_rows = house_stmt.query_map([city_id], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        for (module_id, house_path) in house_rows.collect::<Result<Vec<_>, _>>()? {
            if let Some(module) = modules.iter_mut().find(|m| m.id == module_id) {
                module.file_houses.push(house_path);
            }
        }
        Ok(modules)
    }

    fn load_edges_for_city(&self, city_id: &str) -> Result<Vec<HoneycombEdge>, HiveDbError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, from_id, to_id, kind, active
             FROM hive_edges
             WHERE city_id = ?1
             ORDER BY id ASC",
        )?;
        let rows = stmt.query_map([city_id], |row| {
            Ok(HoneycombEdge {
                id: row.get(0)?,
                city_id: city_id.to_string(),
                from_id: row.get(1)?,
                to_id: row.get(2)?,
                kind: row.get(3)?,
                active: row.get::<_, i64>(4)? != 0,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(HiveDbError::from)
    }
}

fn backup_database_before_migration(src: &Connection, db_path: &Path) -> Result<(), HiveDbError> {
    let mut backup_os = db_path.as_os_str().to_os_string();
    backup_os.push(".pre-migrate.bak");
    let backup_path = PathBuf::from(backup_os);
    let mut dst = Connection::open(&backup_path)?;
    let backup = Backup::new(src, &mut dst)?;
    backup.run_to_completion(64, std::time::Duration::from_millis(10), None)?;
    Ok(())
}

fn migrate_if_needed(conn: &mut Connection, db_path: Option<&Path>) -> Result<(), HiveDbError> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS hive_schema_meta (
            key TEXT PRIMARY KEY,
            value TEXT NOT NULL
        );",
    )?;

    let current_ver: u32 = conn
        .query_row(
            "SELECT value FROM hive_schema_meta WHERE key = 'schema_version'",
            [],
            |row| row.get::<_, String>(0),
        )
        .ok()
        .and_then(|s| s.parse::<u32>().ok())
        .unwrap_or(0);

    if current_ver >= HIVE_DB_SCHEMA_VERSION {
        return Ok(());
    }

    if current_ver > 0 {
        if let Some(path) = db_path {
            backup_database_before_migration(conn, path)?;
        }
    }

    let tx = conn.transaction()?;
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS hive_cities (
            id TEXT PRIMARY KEY,
            project_name TEXT NOT NULL,
            is_primary INTEGER NOT NULL,
            has_queen_citadel INTEGER NOT NULL,
            citadel_exits_count INTEGER NOT NULL,
            world_center_x REAL NOT NULL,
            world_center_y REAL NOT NULL,
            max_ring INTEGER NOT NULL,
            sort_order INTEGER NOT NULL
        );
        CREATE TABLE IF NOT EXISTS hive_sectors (
            id TEXT PRIMARY KEY,
            city_id TEXT NOT NULL REFERENCES hive_cities(id) ON DELETE CASCADE,
            label TEXT NOT NULL,
            role TEXT NOT NULL,
            q INTEGER NOT NULL,
            r INTEGER NOT NULL,
            capacity INTEGER NOT NULL DEFAULT 3,
            UNIQUE(city_id, label)
        );
        CREATE TABLE IF NOT EXISTS hive_agents (
            id TEXT PRIMARY KEY,
            city_id TEXT NOT NULL REFERENCES hive_cities(id) ON DELETE CASCADE,
            sector_id TEXT NOT NULL REFERENCES hive_sectors(id) ON DELETE CASCADE,
            name TEXT NOT NULL,
            role TEXT NOT NULL,
            topic TEXT NOT NULL,
            busy INTEGER NOT NULL,
            active_trip_id TEXT
        );
        CREATE TABLE IF NOT EXISTS hive_modules (
            id TEXT PRIMARY KEY,
            city_id TEXT NOT NULL REFERENCES hive_cities(id) ON DELETE CASCADE,
            ring INTEGER NOT NULL,
            q INTEGER NOT NULL,
            r INTEGER NOT NULL,
            name TEXT NOT NULL,
            kind TEXT NOT NULL,
            relative_path TEXT NOT NULL,
            file_count INTEGER NOT NULL,
            line_count INTEGER NOT NULL,
            language TEXT NOT NULL,
            sector_id TEXT NOT NULL DEFAULT '',
            sector_label TEXT NOT NULL DEFAULT '',
            sector_hue INTEGER NOT NULL DEFAULT 0
        );
        CREATE TABLE IF NOT EXISTS hive_file_houses (
            module_id TEXT NOT NULL REFERENCES hive_modules(id) ON DELETE CASCADE,
            city_id TEXT NOT NULL REFERENCES hive_cities(id) ON DELETE CASCADE,
            house_index INTEGER NOT NULL,
            relative_path TEXT NOT NULL,
            PRIMARY KEY (module_id, house_index)
        );
        CREATE TABLE IF NOT EXISTS hive_edges (
            id TEXT PRIMARY KEY,
            city_id TEXT NOT NULL REFERENCES hive_cities(id) ON DELETE CASCADE,
            from_id TEXT NOT NULL,
            to_id TEXT NOT NULL,
            kind TEXT NOT NULL,
            active INTEGER NOT NULL
        );
        CREATE TABLE IF NOT EXISTS hive_intercity_links (
            id TEXT PRIMARY KEY,
            from_city_id TEXT NOT NULL,
            to_city_id TEXT NOT NULL,
            from_ring INTEGER NOT NULL,
            to_ring INTEGER NOT NULL
        );
        CREATE TABLE IF NOT EXISTS hive_events (
            seq INTEGER PRIMARY KEY AUTOINCREMENT,
            revision INTEGER NOT NULL,
            event_json TEXT NOT NULL,
            created_at_ms INTEGER NOT NULL
        );
        CREATE TABLE IF NOT EXISTS hive_project_surveys (
            project_id TEXT PRIMARY KEY,
            workspace_path TEXT NOT NULL,
            fingerprint TEXT NOT NULL,
            summary TEXT NOT NULL,
            updated_at_ms INTEGER NOT NULL,
            revision INTEGER NOT NULL,
            archived INTEGER NOT NULL DEFAULT 0
        );",
    )?;
    if current_ver > 0 && current_ver < 4 {
        let has_project_id: bool = tx
            .prepare("PRAGMA table_info(hive_project_surveys)")?
            .query_map([], |row| row.get::<_, String>(1))?
            .filter_map(Result::ok)
            .any(|name| name == "project_id");
        if !has_project_id {
            tx.execute_batch(
                "ALTER TABLE hive_project_surveys RENAME TO hive_project_surveys_v3_legacy;
                 CREATE TABLE hive_project_surveys (
                     project_id TEXT PRIMARY KEY,
                     workspace_path TEXT NOT NULL,
                     fingerprint TEXT NOT NULL,
                     summary TEXT NOT NULL,
                     updated_at_ms INTEGER NOT NULL,
                     revision INTEGER NOT NULL,
                     archived INTEGER NOT NULL DEFAULT 0
                 );
                 INSERT INTO hive_project_surveys (
                     project_id, workspace_path, fingerprint, summary, updated_at_ms, revision, archived
                 )
                 SELECT workspace_path, workspace_path, fingerprint, summary, updated_at_ms, revision, 0
                 FROM hive_project_surveys_v3_legacy;
                 DROP TABLE hive_project_surveys_v3_legacy;",
            )?;
        }
    }
    if current_ver > 0 && current_ver < 5 {
        let sector_columns: std::collections::BTreeSet<String> = tx
            .prepare("PRAGMA table_info(hive_sectors)")?
            .query_map([], |row| row.get::<_, String>(1))?
            .filter_map(Result::ok)
            .collect();
        if !sector_columns.contains("capacity") {
            tx.execute_batch(
                "ALTER TABLE hive_sectors ADD COLUMN capacity INTEGER NOT NULL DEFAULT 3;",
            )?;
        }
        let module_columns: std::collections::BTreeSet<String> = tx
            .prepare("PRAGMA table_info(hive_modules)")?
            .query_map([], |row| row.get::<_, String>(1))?
            .filter_map(Result::ok)
            .collect();
        if !module_columns.contains("sector_id") {
            tx.execute_batch(
                "ALTER TABLE hive_modules ADD COLUMN sector_id TEXT NOT NULL DEFAULT '';",
            )?;
        }
        if !module_columns.contains("sector_label") {
            tx.execute_batch(
                "ALTER TABLE hive_modules ADD COLUMN sector_label TEXT NOT NULL DEFAULT '';",
            )?;
        }
        if !module_columns.contains("sector_hue") {
            tx.execute_batch(
                "ALTER TABLE hive_modules ADD COLUMN sector_hue INTEGER NOT NULL DEFAULT 0;",
            )?;
        }
    }
    let survey_columns: std::collections::BTreeSet<String> = tx
        .prepare("PRAGMA table_info(hive_project_surveys)")?
        .query_map([], |row| row.get::<_, String>(1))?
        .filter_map(Result::ok)
        .collect();
    if !survey_columns.contains("verified_basis") {
        tx.execute_batch("ALTER TABLE hive_project_surveys ADD COLUMN verified_basis TEXT;")?;
    }
    if !survey_columns.contains("verified_basis_revision") {
        tx.execute_batch(
            "ALTER TABLE hive_project_surveys ADD COLUMN verified_basis_revision INTEGER;",
        )?;
    }
    tx.execute(
        "INSERT OR REPLACE INTO hive_schema_meta (key, value) VALUES ('schema_version', ?1)",
        params![HIVE_DB_SCHEMA_VERSION.to_string()],
    )?;
    tx.commit()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn v5_summary_even_with_forged_marker_has_no_runtime_basis() {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE hive_schema_meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
             INSERT INTO hive_schema_meta VALUES ('schema_version', '5');
             CREATE TABLE hive_project_surveys (
                project_id TEXT PRIMARY KEY, workspace_path TEXT NOT NULL,
                fingerprint TEXT NOT NULL, summary TEXT NOT NULL,
                updated_at_ms INTEGER NOT NULL, revision INTEGER NOT NULL,
                archived INTEGER NOT NULL DEFAULT 0
             );
             INSERT INTO hive_project_surveys VALUES (
                'p', 'repo', 'fp', 'survey_basis_v1 invented', 1, 1, 0
             );",
        )
        .unwrap();
        migrate_if_needed(&mut conn, None).unwrap();
        let db = HiveDatabase { conn };
        let row = db.load_project_survey_by_id("p").unwrap().unwrap();
        assert_eq!(row.summary, "survey_basis_v1 invented");
        assert!(row.basis.is_none());
    }

    #[test]
    fn runtime_basis_binds_summary_revision_and_survives_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("hive.db");
        let basis = ProjectSurveyBasis {
            git_commit: "a".repeat(40),
            scope_digest: "scope".into(),
            task_id: "eva-pulse-test".into(),
            worktree_id: "worktree".into(),
            report_status: SurveyReportStatus::PartialArtifact,
        };
        let row = ProjectSurveyRecord {
            project_id: "p".into(),
            workspace_path: "repo".into(),
            fingerprint: "fp".into(),
            summary: "partial map".into(),
            basis: Some(basis.clone()),
            updated_at_ms: 1,
            revision: 1,
            archived: false,
        };
        let db = HiveDatabase::open(&path).unwrap();
        db.save_project_survey(&row).unwrap();
        db.save_project_survey(&row).unwrap();
        drop(db);
        let db = HiveDatabase::open(&path).unwrap();
        let stored = db.load_project_survey_by_id("p").unwrap().unwrap();
        assert_eq!(stored.revision, 2);
        assert_eq!(stored.basis, Some(basis.clone()));

        // A downgraded v5 writer increments revision but knows nothing about
        // the additional columns. The old private receipt cannot authorize its
        // new model-provided text.
        db.conn.execute(
            "UPDATE hive_project_surveys SET summary = 'other', revision = revision + 1 WHERE project_id = 'p'",
            [],
        ).unwrap();
        assert!(db
            .load_project_survey_by_id("p")
            .unwrap()
            .unwrap()
            .basis
            .is_none());

        db.save_project_survey(&row).unwrap();
        db.conn.execute(
            "UPDATE hive_project_surveys SET verified_basis = 'malformed' WHERE project_id = 'p'",
            [],
        ).unwrap();
        assert!(db
            .load_project_survey_by_id("p")
            .unwrap()
            .unwrap()
            .basis
            .is_none());

        db.save_project_survey(&row).unwrap();
        let mut db = db;
        db.migrate_surveys_to_projects(&[evohime_hive_contract::settings::HiveProject {
            project_id: "p".into(),
            path: "other-repo".into(),
            name: "Moved".into(),
            permissions: Default::default(),
            max_parallel_subagents: None,
        }])
        .unwrap();
        let moved = db.load_project_survey_by_id("p").unwrap().unwrap();
        assert_eq!(moved.summary, "partial map");
        assert!(moved.basis.is_none());
    }

    #[test]
    fn migration_preserves_legacy_sector_capacity() {
        let mut conn = Connection::open_in_memory().expect("open in-memory database");
        conn.execute_batch(
            "CREATE TABLE hive_schema_meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
             INSERT INTO hive_schema_meta (key, value) VALUES ('schema_version', '4');
             CREATE TABLE hive_sectors (
                 id TEXT PRIMARY KEY,
                 city_id TEXT NOT NULL,
                 label TEXT NOT NULL,
                 role TEXT NOT NULL,
                 q INTEGER NOT NULL,
                 r INTEGER NOT NULL
             );
             INSERT INTO hive_sectors (id, city_id, label, role, q, r)
                 VALUES ('sector-legacy', 'city-primary', 'Исполнители', 'executor', 0, 1);
             CREATE TABLE hive_modules (
                 id TEXT PRIMARY KEY,
                 city_id TEXT NOT NULL,
                 ring INTEGER NOT NULL,
                 q INTEGER NOT NULL,
                 r INTEGER NOT NULL,
                 name TEXT NOT NULL,
                 kind TEXT NOT NULL,
                 relative_path TEXT NOT NULL,
                 file_count INTEGER NOT NULL,
                 line_count INTEGER NOT NULL,
                 language TEXT NOT NULL
             );",
        )
        .expect("create legacy schema");

        migrate_if_needed(&mut conn, None).expect("migrate legacy schema");

        let capacity = conn
            .query_row(
                "SELECT capacity FROM hive_sectors WHERE id = 'sector-legacy'",
                [],
                |row| row.get::<_, u16>(0),
            )
            .expect("read migrated sector capacity");
        assert_eq!(capacity, 3);
    }

    #[test]
    fn round_trips_world_state_and_enforces_read_only_for_core() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db_path = dir.path().join("hive.db");

        let mut db = HiveDatabase::open(&db_path).expect("open rw");
        let world = HoneycombWorldState {
            schema_version: HONEYCOMB_WORLD_SCHEMA_VERSION,
            paused: false,
            queen_working: true,
            primary_city_id: "city-primary".to_string(),
            cities: vec![HoneycombCity {
                id: "city-primary".to_string(),
                project_path: String::new(),
                project_name: "EvoHime".to_string(),
                is_primary: true,
                has_queen_citadel: true,
                queen_working: true,
                citadel_exits_count: 2,
                world_center_x: 0.0,
                world_center_y: 0.0,
                max_ring: 1,
                sectors: vec![HoneycombSector {
                    id: "city-primary:sector:0".to_string(),
                    city_id: "city-primary".to_string(),
                    coord: HoneycombHexCoord { q: 0, r: 1 },
                    ring: 1,
                    label: "Интеграция Android".to_string(),
                    role: "android_integration".to_string(),
                    capacity: 8,
                    agents: vec![HoneycombAgent {
                        id: "agent-1".to_string(),
                        name: "Агент #1".to_string(),
                        role: "android_integration".to_string(),
                        sector_id: "city-primary:sector:0".to_string(),
                        topic: "Индексация".to_string(),
                        busy: true,
                        active_trip_id: Some("trip-1".to_string()),
                    }],
                }],
                modules: vec![],
                edges: vec![],
            }],
            intercity_links: vec![],
            active_dispatches: vec![],
            revision: 7,
        };
        db.save_world_state(&world).expect("save world");

        // Core opens strictly read-only.
        let ro_db = HiveDatabase::open_read_only(&db_path).expect("open ro");
        let loaded = ro_db
            .load_world_state(true, false, vec![])
            .expect("load ro");
        assert_eq!(loaded.revision, 7);
        assert!(loaded.paused);
        assert!(loaded.active_dispatches.is_empty());
        assert_eq!(loaded.cities[0].sectors[0].label, "Интеграция Android");
        assert_eq!(loaded.cities[0].sectors[0].role, "android_integration");
        assert_eq!(loaded.cities[0].sectors[0].capacity, 8);

        // Writing on read-only connection must fail.
        let write_attempt = ro_db.conn.execute("DELETE FROM hive_cities", []);
        assert!(write_attempt.is_err());
    }

    #[test]
    fn round_trips_module_file_houses() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db_path = dir.path().join("hive.db");

        let mut db = HiveDatabase::open(&db_path).expect("open rw");
        let world = HoneycombWorldState {
            schema_version: HONEYCOMB_WORLD_SCHEMA_VERSION,
            paused: true,
            queen_working: false,
            primary_city_id: "city-primary".to_string(),
            cities: vec![HoneycombCity {
                id: "city-primary".to_string(),
                project_path: String::new(),
                project_name: "EvoHime".to_string(),
                is_primary: true,
                has_queen_citadel: true,
                queen_working: false,
                citadel_exits_count: 1,
                world_center_x: 0.0,
                world_center_y: 0.0,
                max_ring: 2,
                sectors: vec![],
                modules: vec![HoneycombModuleNode {
                    id: "city-primary:mod:crates/evohime-hive".to_string(),
                    city_id: "city-primary".to_string(),
                    coord: HoneycombHexCoord { q: 0, r: 2 },
                    ring: 2,
                    name: "evohime-hive".to_string(),
                    kind: "citadel".to_string(),
                    sector_id: "runtime".to_string(),
                    sector_label: "Runtime".to_string(),
                    sector_hue: 190,
                    relative_path: "crates/evohime-hive".to_string(),
                    file_count: 3,
                    line_count: 1_500,
                    language: "rust".to_string(),
                    file_houses: vec![
                        "crates/evohime-hive/src/lib.rs".to_string(),
                        "crates/evohime-hive/src/honeycomb_engine.rs".to_string(),
                    ],
                }],
                edges: vec![],
            }],
            intercity_links: vec![],
            active_dispatches: vec![],
            revision: 3,
        };
        db.save_world_state(&world).expect("save world");

        let ro_db = HiveDatabase::open_read_only(&db_path).expect("open ro");
        let loaded = ro_db
            .load_world_state(true, false, vec![])
            .expect("load ro");
        let module = &loaded.cities[0].modules[0];
        assert_eq!(module.file_houses.len(), 2);
        assert_eq!(module.file_houses[0], "crates/evohime-hive/src/lib.rs");
        assert_eq!(
            module.file_houses[1],
            "crates/evohime-hive/src/honeycomb_engine.rs"
        );
        assert_eq!(module.sector_id, "runtime");
        assert_eq!(module.sector_label, "Runtime");
        assert_eq!(module.sector_hue, 190);
    }

    #[test]
    fn round_trips_project_survey_and_increments_revision() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = HiveDatabase::open(&dir.path().join("hive.db")).expect("open rw");
        let workspace = "D:/eva-workspace";

        assert!(db
            .load_project_survey(workspace)
            .expect("load missing")
            .is_none());

        db.save_project_survey(&ProjectSurveyRecord {
            basis: None,
            project_id: "proj-eva".to_string(),
            workspace_path: workspace.to_string(),
            fingerprint: "commit:clean".to_string(),
            summary: "Первый обзор проекта".to_string(),
            updated_at_ms: 10,
            revision: 1,
            archived: false,
        })
        .expect("save first");
        let first = db
            .load_project_survey_by_id("proj-eva")
            .expect("load first")
            .expect("record");
        assert_eq!(first.fingerprint, "commit:clean");
        assert_eq!(first.summary, "Первый обзор проекта");
        assert_eq!(first.revision, 1);

        db.save_project_survey(&ProjectSurveyRecord {
            basis: None,
            project_id: "proj-eva".to_string(),
            workspace_path: workspace.to_string(),
            fingerprint: "commit-2:clean".to_string(),
            summary: "Обновлённый обзор проекта".to_string(),
            updated_at_ms: 20,
            revision: 1,
            archived: false,
        })
        .expect("save second");
        let second = db
            .load_project_survey(workspace)
            .expect("load second")
            .expect("record");
        assert_eq!(second.fingerprint, "commit-2:clean");
        assert_eq!(second.summary, "Обновлённый обзор проекта");
        assert_eq!(second.revision, 2);
    }

    #[test]
    fn migration_never_overwrites_a_registered_survey_with_an_old_or_legacy_row() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut db = HiveDatabase::open(&dir.path().join("hive.db")).expect("open");
        let path = dir.path().to_string_lossy().into_owned();
        let project = evohime_hive_contract::settings::HiveProject {
            project_id: "current".into(),
            path: path.clone(),
            name: "Current".into(),
            permissions: Default::default(),
            max_parallel_subagents: None,
        };
        for id in ["current", "old", path.as_str()] {
            db.save_project_survey(&ProjectSurveyRecord {
                basis: None,
                project_id: id.into(),
                workspace_path: path.clone(),
                fingerprint: id.into(),
                summary: id.into(),
                updated_at_ms: 1,
                revision: 1,
                archived: false,
            })
            .expect("save");
        }
        db.migrate_surveys_to_projects(&[project]).expect("migrate");
        assert_eq!(
            db.load_project_survey_by_id("current")
                .expect("load")
                .expect("current")
                .fingerprint,
            "current"
        );
        for id in ["old", path.as_str()] {
            assert!(db.load_project_survey_by_id(id).expect("read").is_none());
        }
    }

    #[test]
    fn directory_move_preserves_survey_and_reregister_starts_fresh() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut db = HiveDatabase::open(&dir.path().join("hive.db")).expect("open rw");
        let path_old = dir.path().join("alpha_old").to_string_lossy().into_owned();
        let path_new = dir.path().join("alpha_new").to_string_lossy().into_owned();

        db.save_project_survey(&ProjectSurveyRecord {
            basis: None,
            project_id: "proj-alpha".to_string(),
            workspace_path: path_old.clone(),
            fingerprint: "fp-1".to_string(),
            summary: "Обзор Alpha".to_string(),
            updated_at_ms: 100,
            revision: 1,
            archived: false,
        })
        .expect("save alpha");

        // Перенос каталога: project_id прежний, путь обновлён -> Survey сохраняется.
        let moved = vec![evohime_hive_contract::settings::HiveProject {
            project_id: "proj-alpha".to_string(),
            path: path_new.clone(),
            name: "Alpha".to_string(),
            permissions: Default::default(),
            max_parallel_subagents: None,
        }];
        db.migrate_surveys_to_projects(&moved)
            .expect("migrate moved");
        let loaded = db
            .load_project_survey_by_id("proj-alpha")
            .expect("load moved")
            .expect("survey preserved");
        assert_eq!(loaded.workspace_path, path_new);
        assert_eq!(loaded.summary, "Обзор Alpha");

        // Удаление и повторная регистрация того же checkout с новым project_id.
        db.archive_project_survey("proj-alpha")
            .expect("archive old");
        assert!(db
            .load_project_survey_by_id("proj-alpha")
            .expect("archived hidden")
            .is_none());
        assert!(db
            .load_project_survey_by_id("proj-alpha-v2")
            .expect("new world empty")
            .is_none());
    }

    #[test]
    fn delta_does_not_replay_orphaned_future_revision_events_and_save_world_purges_them() {
        let mut db = HiveDatabase::open_in_memory().expect("open");
        let stale_event = HoneycombMutationEvent::AgentSpawn {
            city_id: "city-eva".to_string(),
            sector_id: "sector-old".to_string(),
            agent: HoneycombAgent {
                id: "agent-99".to_string(),
                name: "Агент agent-99".to_string(),
                role: "android_qa".to_string(),
                sector_id: "sector-old".to_string(),
                topic: "stale".to_string(),
                busy: false,
                active_trip_id: None,
            },
        };
        // Simulate stale events left over from a previous higher-revision epoch.
        db.append_mutation_events(120, &[stale_event], 1_000)
            .expect("append stale");
        db.conn
            .execute(
                "INSERT OR REPLACE INTO hive_schema_meta (key, value) VALUES ('world_revision', '108')",
                [],
            )
            .expect("set lower world_revision");

        let delta = db.read_delta_since(108, 256).expect("read delta");
        assert!(!delta.requires_full_resync);
        assert_eq!(delta.to_revision, 108);
        assert!(delta.events.is_empty());

        let ahead = db.read_delta_since(115, 256).expect("read ahead delta");
        assert!(ahead.requires_full_resync);
        assert!(ahead.events.is_empty());

        let world = HoneycombWorldState {
            schema_version: HONEYCOMB_WORLD_SCHEMA_VERSION,
            revision: 108,
            primary_city_id: "city-eva".to_string(),
            paused: false,
            queen_working: false,
            cities: Vec::new(),
            intercity_links: Vec::new(),
            active_dispatches: Vec::new(),
        };
        db.save_world_state(&world)
            .expect("save_world_state purges stale");
        let remaining: i64 = db
            .conn
            .query_row(
                "SELECT COUNT(*) FROM hive_events WHERE revision > 108",
                [],
                |row| row.get(0),
            )
            .expect("count");
        assert_eq!(remaining, 0);
    }

    #[test]
    fn delta_requires_full_resync_when_an_interior_revision_has_no_events() {
        let mut db = HiveDatabase::open_in_memory().expect("open");
        let event = HoneycombMutationEvent::PulseArrived {
            dispatch_id: "trip-1".to_string(),
        };
        db.append_mutation_events(109, std::slice::from_ref(&event), 1_000)
            .expect("append first event");
        db.append_mutation_events(111, &[event], 1_001)
            .expect("append later event");
        db.conn
            .execute(
                "INSERT OR REPLACE INTO hive_schema_meta (key, value) VALUES ('world_revision', '111')",
                [],
            )
            .expect("set current revision");

        let delta = db.read_delta_since(108, 256).expect("read delta");

        assert!(delta.requires_full_resync);
        assert!(delta.events.is_empty());
        assert_eq!(delta.to_revision, 111);
    }
}
