//! Queen's Honeycomb pipeline engine: role relay, sector lifecycle,
//! cooled-down city remodeling, and provider-limit parking (Plan 200).

use std::collections::{BTreeSet, HashMap};
use std::path::Path;

use evohime_hive_contract::honeycomb::{
    HoneycombAgent, HoneycombAgentRole, HoneycombCity, HoneycombEdge, HoneycombHexCoord,
    HoneycombModuleNode, HoneycombMutationEvent, HoneycombPulseDispatch, HoneycombPulseKind,
    HoneycombSector, HoneycombTripStatus, HoneycombWorldState, HONEYCOMB_MAX_CITADEL_EXITS,
    HONEYCOMB_MIN_CITADEL_EXITS, HONEYCOMB_WORLD_SCHEMA_VERSION,
};

use crate::city_map::{
    fnv1a_128, inspect_hive_city_blueprint, normalized_blueprint_paths, HiveCityBlueprint,
    MAX_AI_WORKER_GROUP_CAPACITY,
};
use crate::honeycomb_db::{HiveDatabase, HiveDbError};

/// Minimum cooldown between full project city remodel passes (5 minutes).
pub const REMODEL_COOLDOWN_MS: i64 = 300_000;

/// Relay pipeline stage in the Queen's cycle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RelayStage {
    /// Executor carries out a task and produces a report.
    Execution,
    /// Analyst studies the report and produces an analysis.
    Analysis,
    /// Strategist evaluates the analysis and produces a decision.
    Strategy,
    /// Decision coordinator routes the decision to next tasks or city growth.
    DecisionCoordination,
}

impl RelayStage {
    /// Returns the default worker-role slug for legacy callers.
    pub const fn role(self) -> &'static str {
        match self {
            Self::Execution => "executor",
            Self::Analysis => "analyst",
            Self::Strategy => "strategist",
            Self::DecisionCoordination => "decision_coordinator",
        }
    }

    /// Returns the pulse kind sent from the Queen to the agent at this stage.
    pub const fn inbound_pulse_kind(self) -> HoneycombPulseKind {
        match self {
            Self::Execution => HoneycombPulseKind::Task,
            Self::Analysis => HoneycombPulseKind::Report,
            Self::Strategy => HoneycombPulseKind::Analysis,
            Self::DecisionCoordination => HoneycombPulseKind::Decision,
        }
    }

    /// Returns the pulse kind returned from the agent to the Queen upon stage completion.
    pub const fn return_pulse_kind(self) -> HoneycombPulseKind {
        match self {
            Self::Execution => HoneycombPulseKind::Report,
            Self::Analysis => HoneycombPulseKind::Analysis,
            Self::Strategy => HoneycombPulseKind::Decision,
            Self::DecisionCoordination => HoneycombPulseKind::Task,
        }
    }

    /// Advances to the next stage in the Queen's relay cycle.
    pub const fn next(self) -> Self {
        match self {
            Self::Execution => Self::Analysis,
            Self::Analysis => Self::Strategy,
            Self::Strategy => Self::DecisionCoordination,
            Self::DecisionCoordination => Self::Execution,
        }
    }
}

/// Idle lifetime after which an unused Honeycomb agent with stale context
/// is eligible for automatic retirement (30 minutes).
pub const AGENT_IDLE_RETIRE_TTL_MS: i64 = 30 * 60 * 1_000;

const MAX_SCOPED_VISUAL_SEEN_TASKS: usize = 16_384;

/// Recognizes the exact modern Core child identity, including its role and
/// canonical v4 UUID. Used for persisted/completed scoped nodes as well as
/// current bindings, so legacy name-based lookup cannot hijack them.
fn scoped_visual_task_role(task_id: &str) -> Option<&str> {
    if task_id.len() > 512 || task_id.chars().any(char::is_control) {
        return None;
    }
    let (parent, suffix) = task_id.rsplit_once(":role-")?;
    if parent.is_empty() {
        return None;
    }
    let split = suffix.len().checked_sub(37)?;
    let role = suffix.get(..split)?;
    let uuid_raw = suffix.get(split..)?.strip_prefix('-')?;
    if !(2..=48).contains(&role.len())
        || !role.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'_' | b'-')
        })
    {
        return None;
    }
    let uuid = uuid::Uuid::parse_str(uuid_raw).ok()?;
    (uuid.get_version_num() == 4 && uuid.hyphenated().to_string() == uuid_raw).then_some(role)
}

/// Modern child identities are never eligible for legacy name-based visual
/// synthesis, even if a damaged or incomplete snapshot contains the marker.
pub fn is_modern_visual_task_id(task_id: &str) -> bool {
    task_id.contains(":role-")
}

/// Existing physical directory identity used by scoped visual associations.
/// Linux paths remain exact; Windows matching follows case-insensitive paths.
pub fn scoped_visual_path_identity(raw: &str) -> Option<std::path::PathBuf> {
    let path = Path::new(raw);
    if !path.is_absolute() {
        return None;
    }
    let canonical = std::fs::canonicalize(path).ok()?;
    if !canonical.is_dir() {
        return None;
    }
    #[cfg(windows)]
    {
        Some(std::path::PathBuf::from(canonical.to_str()?.to_lowercase()))
    }
    #[cfg(not(windows))]
    {
        Some(canonical)
    }
}

fn scoped_visual_binding_matches_path(
    bound_path: &str,
    bound_identity: Option<&Path>,
    current_path: &str,
) -> bool {
    if bound_path.is_empty() && current_path.is_empty() {
        return true;
    }
    bound_identity.is_some_and(|identity| {
        scoped_visual_path_identity(current_path).as_deref() == Some(identity)
    })
}

fn same_scoped_visual_project_path(left: &str, right: &str) -> bool {
    if left == right {
        return true;
    }
    match (
        scoped_visual_path_identity(left),
        scoped_visual_path_identity(right),
    ) {
        (Some(left), Some(right)) => left == right,
        _ => false,
    }
}

fn human_agent_name(role: &str, topic: &str) -> String {
    let trimmed = topic.trim();
    if !trimmed.is_empty() {
        return trimmed.to_owned();
    }
    role.replace(['_', '-'], " ")
}

fn is_technical_agent_name(name: &str) -> bool {
    let trimmed = name.trim();
    trimmed.is_empty() || trimmed.starts_with("Агент agent-") || trimmed.starts_with("agent-")
}

/// Queen-owned Honeycomb state machine persisted in [`HiveDatabase`].
pub struct HoneycombEngine {
    db: HiveDatabase,
    world: HoneycombWorldState,
    last_remodel_at_ms: HashMap<String, i64>,
    last_structure_hashes: HashMap<String, String>,
    last_blueprint_hashes: HashMap<String, String>,
    trip_arrivals_ms: HashMap<String, i64>,
    return_trip_ids: BTreeSet<String>,
    agent_last_active_ms: HashMap<String, i64>,
    paused_since_ms: Option<i64>,
    worker_sector_capacity_limit: u16,
    scoped_visual_agents:
        HashMap<String, (String, String, String, Option<std::path::PathBuf>, String)>,
    // Non-evicting process-lifetime tombstones. Retiring a visual node must
    // not allow a delayed scoped dispatch to recreate it.
    scoped_visual_seen_tasks: BTreeSet<String>,
    // Closed bindings retain their canonical identity until the return is gone.
    scoped_visual_returns: HashMap<String, String>,
    // Process-local proof of the physical checkout that supplied the module map.
    scoped_visual_remodeled_paths: HashMap<String, std::path::PathBuf>,
}

impl HoneycombEngine {
    /// Loads existing world state from `db` or initializes a zero-start world
    /// (single Queen Citadel in the primary city).
    pub fn open(db: HiveDatabase, watched_repositories: &[String]) -> Result<Self, HiveDbError> {
        Self::open_inner(db, Some(watched_repositories))
    }

    /// Opens a logical-project world without replacing its persisted cities.
    /// The catalog owner must synchronize its stable project IDs separately.
    pub fn open_logical_world(db: HiveDatabase) -> Result<Self, HiveDbError> {
        Self::open_inner(db, None)
    }

    fn open_inner(
        db: HiveDatabase,
        watched_repositories: Option<&[String]>,
    ) -> Result<Self, HiveDbError> {
        let mut world = db.load_world_state(true, false, Vec::new())?;
        if world.cities.is_empty() {
            world = init_zero_world(watched_repositories.unwrap_or(&[]));
        }
        let mut engine = Self {
            db,
            world,
            last_remodel_at_ms: HashMap::new(),
            last_structure_hashes: HashMap::new(),
            last_blueprint_hashes: HashMap::new(),
            trip_arrivals_ms: HashMap::new(),
            return_trip_ids: BTreeSet::new(),
            agent_last_active_ms: HashMap::new(),
            paused_since_ms: None,
            worker_sector_capacity_limit: 1,
            scoped_visual_agents: HashMap::new(),
            scoped_visual_seen_tasks: BTreeSet::new(),
            scoped_visual_returns: HashMap::new(),
            scoped_visual_remodeled_paths: HashMap::new(),
        };
        let mut renamed_agents = false;
        for city in &mut engine.world.cities {
            for sector in &mut city.sectors {
                for agent in &mut sector.agents {
                    if is_technical_agent_name(&agent.name) {
                        agent.name = human_agent_name(&agent.role, &agent.topic);
                        renamed_agents = true;
                    }
                }
            }
        }
        // Trip deadlines are process-local. Persisted dispatches from an
        // earlier daemon generation can never arrive, so park those agents and
        // remove the stale vehicles before publishing the first world snapshot.
        let has_runtime_state = renamed_agents
            || !engine.world.active_dispatches.is_empty()
            || engine.world.cities.iter().any(|city| {
                city.sectors.iter().any(|sector| {
                    sector
                        .agents
                        .iter()
                        .any(|agent| agent.busy || agent.active_trip_id.is_some())
                })
            });
        if has_runtime_state {
            engine.world.active_dispatches.clear();
            for city in &mut engine.world.cities {
                for sector in &mut city.sectors {
                    for agent in &mut sector.agents {
                        agent.active_trip_id = None;
                        agent.busy = false;
                    }
                }
            }
            engine.world.revision = engine.world.revision.saturating_add(1);
        }
        if let Some(repositories) = watched_repositories {
            engine.sync_projects(repositories)?;
        }
        engine.recompute_intercity_layout();
        engine.db.save_world_state(&engine.world)?;
        Ok(engine)
    }

    /// Returns a read-only reference to the current world state.
    pub fn world(&self) -> &HoneycombWorldState {
        &self.world
    }

    /// Returns a read-only reference to the underlying database handle.
    pub fn database(&self) -> &HiveDatabase {
        &self.db
    }

    /// Applies the configured Hive concurrency ceiling to newly created worker sectors.
    pub fn set_worker_sector_capacity_limit(&mut self, capacity: u32) {
        self.worker_sector_capacity_limit =
            u16::try_from(capacity.min(u32::from(MAX_AI_WORKER_GROUP_CAPACITY)))
                .unwrap_or(MAX_AI_WORKER_GROUP_CAPACITY)
                .max(1);
    }

    /// Returns the configured capacity limit for AI-designed worker groups.
    pub fn worker_sector_capacity_limit(&self) -> u16 {
        self.worker_sector_capacity_limit
    }

    /// Updates pause / provider-limit state. When paused or limited, all vehicles
    /// are parked inside their sectors (`active_dispatches` becomes empty).
    pub fn set_active_mode(
        &mut self,
        autonomy_enabled: bool,
        waiting_for_limits: bool,
        queen_working: bool,
    ) -> Result<(), HiveDbError> {
        let paused = !autonomy_enabled || waiting_for_limits;
        let next_queen_working = !paused && queen_working;
        let should_park = paused || !next_queen_working;
        let changed = self.world.paused != paused
            || self.world.queen_working != next_queen_working
            || (should_park && !self.world.active_dispatches.is_empty());

        self.world.paused = paused;
        self.world.queen_working = next_queen_working;
        if should_park {
            for city in &mut self.world.cities {
                city.queen_working = false;
            }
            self.clear_active_dispatches();
        }
        if changed {
            self.world.revision = self.world.revision.saturating_add(1);
            self.db.save_world_state(&self.world)?;
        }
        Ok(())
    }

    /// Updates per-city Queen working indicators so each project sandbox shows
    /// its own Queen status independently.
    pub fn set_cities_queen_working(
        &mut self,
        active_city_ids: &BTreeSet<String>,
    ) -> Result<(), HiveDbError> {
        let mut changed = false;
        for city in &mut self.world.cities {
            let next = !self.world.paused && active_city_ids.contains(&city.id);
            if city.queen_working != next {
                city.queen_working = next;
                changed = true;
            }
        }
        let any_working = self.world.cities.iter().any(|c| c.queen_working);
        if self.world.queen_working != any_working {
            self.world.queen_working = any_working;
            changed = true;
        }
        if changed {
            self.world.revision = self.world.revision.saturating_add(1);
            self.db.save_world_state(&self.world)?;
        }
        Ok(())
    }

    /// Synchronizes pause-adjusted travel timers with the current wall-clock time.
    pub fn sync_pause_clock(&mut self, now_ms: i64) {
        if self.world.paused {
            if self.paused_since_ms.is_none() {
                self.paused_since_ms = Some(now_ms);
            }
        } else if let Some(paused_at) = self.paused_since_ms.take() {
            let pause_delta = now_ms.saturating_sub(paused_at).max(0);
            for arrival in self.trip_arrivals_ms.values_mut() {
                *arrival = arrival.saturating_add(pause_delta);
            }
        }
    }

    /// Dispatches (or reuses) a vehicle for a delegated Hive role and returns its
    /// arrival status and estimated travel duration (including road distance
    /// and traffic-light waits).
    pub fn dispatch_for_delegation(
        &mut self,
        role: &str,
        topic: &str,
        now_ms: i64,
    ) -> Result<HoneycombTripStatus, HiveDbError> {
        if self.world.paused {
            self.set_active_mode(true, false, true)?;
        }
        self.sync_pause_clock(now_ms);
        let stage = relay_stage_for_role_slug(role);
        let primary_id = self.world.primary_city_id.clone();
        let _ = self.dispatch_relay_step_for_role_in_city(
            &primary_id,
            role,
            stage,
            topic,
            None,
            now_ms,
        )?;

        let target_role = role.trim().to_ascii_lowercase();
        let matched = self
            .world
            .cities
            .iter()
            .find(|c| c.id == primary_id)
            .and_then(|city| {
                city.sectors
                    .iter()
                    .enumerate()
                    .filter(|(_, s)| s.role == target_role)
                    .find_map(|(sector_idx, s)| {
                        s.agents
                            .iter()
                            .find(|a| a.topic == topic && scoped_visual_task_role(&a.id).is_none())
                            .map(|a| {
                                (
                                    a.id.clone(),
                                    a.active_trip_id.clone(),
                                    sector_idx,
                                    city.sectors.len(),
                                )
                            })
                    })
            });

        let Some((agent_id, active_trip_id, sector_idx, sector_count)) = matched else {
            return Ok(HoneycombTripStatus {
                trip_id: String::new(),
                agent_id: String::new(),
                arrived: true,
                eta_ms: 0,
            });
        };
        let trip_id = active_trip_id.unwrap_or_else(|| format!("trip-{agent_id}"));
        if !self.trip_arrivals_ms.contains_key(&trip_id) {
            let travel_ms = self.estimate_trip_travel_ms(sector_idx, sector_count, now_ms);
            self.trip_arrivals_ms
                .insert(trip_id.clone(), now_ms.saturating_add(travel_ms));
        }
        Ok(self.build_trip_status(&trip_id, &agent_id, now_ms))
    }

    /// Polls whether the vehicle for `trip_id` has arrived at its destination cell.
    /// Once arrived, clears the active dispatch so the vehicle parks until the next leg.
    pub fn poll_trip_arrival(&mut self, trip_id: &str, now_ms: i64) -> HoneycombTripStatus {
        self.sync_pause_clock(now_ms);
        let agent_id = self
            .world
            .active_dispatches
            .iter()
            .find(|d| d.id == trip_id)
            .map(|d| d.agent_id.clone())
            .unwrap_or_default();
        let status = self.build_trip_status(trip_id, &agent_id, now_ms);
        if status.arrived {
            self.finish_arrived_trip(trip_id, now_ms);
        }
        status
    }

    /// Dispatch a precisely identified child of a registered project. The
    /// daemon resolves the registered project to this exact city before calling.
    /// The task identifier is the node identity, not its human-readable topic.
    pub fn dispatch_scoped_delegation(
        &mut self,
        project_id: &str,
        city_id: &str,
        task_id: &str,
        role: &str,
        topic: &str,
        now_ms: i64,
    ) -> Result<HoneycombTripStatus, HiveDbError> {
        let target_role = role.trim().to_ascii_lowercase();
        if project_id.is_empty()
            || !evohime_hive_contract::control::scoped_visual_task_id_fits_projection(task_id)
            || scoped_visual_task_role(task_id) != Some(target_role.as_str())
            || target_role.is_empty()
            || topic.trim().is_empty()
            || self
                .world
                .cities
                .iter()
                .filter(|city| city.id == city_id)
                .count()
                != 1
        {
            return Ok(Self::no_visual_trip());
        }
        // Never attach a late/replayed dispatch to a previous task or another
        // project, including persisted nodes from a prior daemon process.
        let cities = &self.world.cities;
        let returns = &self.scoped_visual_returns;
        self.scoped_visual_agents
            .retain(|agent_id, (_, city_id, _, _, _)| {
                returns.contains_key(agent_id)
                    || cities.iter().any(|city| {
                        city.id == *city_id
                            && city.sectors.iter().any(|sector| {
                                sector.agents.iter().any(|agent| agent.id == *agent_id)
                            })
                    })
            });
        let Some(project_path) = self
            .world
            .cities
            .iter()
            .find(|city| city.id == city_id)
            .map(|city| city.project_path.clone())
        else {
            return Ok(Self::no_visual_trip());
        };
        let project_identity = scoped_visual_path_identity(&project_path);
        if self
            .scoped_visual_agents
            .values()
            .any(|(_, bound_city, path, identity, _)| {
                bound_city == city_id
                    && !scoped_visual_binding_matches_path(path, identity.as_deref(), &project_path)
            })
            || (!project_path.is_empty() && project_identity.is_none())
        {
            return Ok(Self::no_visual_trip());
        }
        if self.scoped_visual_agents.len() >= 1024
            || self.scoped_visual_seen_tasks.len() >= MAX_SCOPED_VISUAL_SEEN_TASKS
            || self.scoped_visual_seen_tasks.contains(task_id)
            || self.world.cities.iter().any(|city| {
                city.sectors
                    .iter()
                    .any(|sector| sector.agents.iter().any(|agent| agent.id == task_id))
            })
        {
            return Ok(Self::no_visual_trip());
        }
        // Record before any world mutation: a failed visual write is not safe
        // to replay automatically. Saturation is intentional fail-closed.
        self.scoped_visual_seen_tasks.insert(task_id.to_owned());
        if self.world.paused {
            self.set_active_mode(true, false, true)?;
        }
        self.sync_pause_clock(now_ms);
        let stage = relay_stage_for_role_slug(role);
        let events = self.dispatch_relay_step_for_role_in_city_internal(
            city_id,
            role,
            stage,
            topic,
            None,
            now_ms,
            Some(task_id),
        )?;
        let trip_id = events.iter().find_map(|event| match event {
            HoneycombMutationEvent::PulseDispatch { dispatch }
                if dispatch.city_id == city_id && dispatch.agent_id == task_id =>
            {
                Some(dispatch.id.clone())
            }
            _ => None,
        });
        let Some(trip_id) = trip_id else {
            return Ok(Self::no_visual_trip());
        };
        self.scoped_visual_agents.insert(
            task_id.to_owned(),
            (
                project_id.to_owned(),
                city_id.to_owned(),
                project_path,
                project_identity,
                target_role,
            ),
        );
        Ok(self.build_trip_status(&trip_id, task_id, now_ms))
    }

    fn no_visual_trip() -> HoneycombTripStatus {
        HoneycombTripStatus {
            trip_id: String::new(),
            agent_id: String::new(),
            arrived: true,
            eta_ms: 0,
        }
    }

    fn scoped_visual_location(
        &self,
        project_id: &str,
        city_id: &str,
        task_id: &str,
        role: &str,
    ) -> Option<(String, String, String, usize, usize)> {
        if self.scoped_visual_returns.contains_key(task_id) {
            return None;
        }
        let (bound_project, bound_city, bound_path, bound_identity, bound_role) =
            self.scoped_visual_agents.get(task_id)?;
        if bound_project != project_id || bound_city != city_id || bound_role != role {
            return None;
        }
        let city = self.world.cities.iter().find(|city| {
            city.id == city_id
                && scoped_visual_binding_matches_path(
                    bound_path,
                    bound_identity.as_deref(),
                    &city.project_path,
                )
        })?;
        let mut matches = city
            .sectors
            .iter()
            .enumerate()
            .filter(|(_, sector)| sector.role == role)
            .flat_map(|(index, sector)| {
                sector
                    .agents
                    .iter()
                    .filter(move |agent| agent.id == task_id && agent.role == role)
                    .map(move |agent| {
                        (
                            city.id.clone(),
                            agent.id.clone(),
                            sector.id.clone(),
                            index,
                            city.sectors.len(),
                        )
                    })
            });
        let result = matches.next()?;
        matches.next().is_none().then_some(result)
    }

    /// Dispatches a return vehicle from the delegated agent's cell back to the Queen
    /// Citadel carrying the stage output (`report`, `analysis`, or `decision`).
    pub fn complete_delegation(
        &mut self,
        role: &str,
        topic: &str,
        now_ms: i64,
    ) -> Result<HoneycombTripStatus, HiveDbError> {
        self.complete_delegation_internal(role, topic, now_ms, None)
    }

    /// Complete only the accepted task's own vehicle.
    pub fn complete_scoped_delegation(
        &mut self,
        project_id: &str,
        city_id: &str,
        task_id: &str,
        role: &str,
        now_ms: i64,
    ) -> Result<HoneycombTripStatus, HiveDbError> {
        let target_role = role.trim().to_ascii_lowercase();
        if self
            .scoped_visual_location(project_id, city_id, task_id, &target_role)
            .is_none()
        {
            return Ok(Self::no_visual_trip());
        }
        // An exact completion while paused closes its binding, but creates
        // no return animation and cannot wake the paused world later.
        if self.world.paused {
            self.scoped_visual_agents.remove(task_id);
            return Ok(Self::no_visual_trip());
        }
        let result = self.complete_delegation_internal(
            role,
            "",
            now_ms,
            Some((project_id, city_id, task_id)),
        )?;
        if !result.trip_id.is_empty() && result.agent_id == task_id {
            self.scoped_visual_returns
                .insert(task_id.to_owned(), result.trip_id.clone());
        }
        Ok(result)
    }

    fn complete_delegation_internal(
        &mut self,
        role: &str,
        topic: &str,
        now_ms: i64,
        scope: Option<(&str, &str, &str)>,
    ) -> Result<HoneycombTripStatus, HiveDbError> {
        if self.world.paused {
            return Ok(HoneycombTripStatus {
                trip_id: String::new(),
                agent_id: String::new(),
                arrived: true,
                eta_ms: 0,
            });
        }
        self.sync_pause_clock(now_ms);
        let stage = relay_stage_for_role_slug(role);
        let target_role = role.trim().to_ascii_lowercase();
        let matched = if let Some((project_id, city_id, task_id)) = scope {
            self.scoped_visual_location(project_id, city_id, task_id, &target_role)
        } else {
            self.world
                .cities
                .iter()
                .find_map(|city| {
                    city.sectors
                        .iter()
                        .enumerate()
                        .filter(|(_, s)| s.role == target_role)
                        .find_map(|(sector_idx, s)| {
                            s.agents
                                .iter()
                                .find(|a| {
                                    a.topic == topic && scoped_visual_task_role(&a.id).is_none()
                                })
                                .map(|a| {
                                    (
                                        city.id.clone(),
                                        a.id.clone(),
                                        s.id.clone(),
                                        sector_idx,
                                        city.sectors.len(),
                                    )
                                })
                        })
                })
                .or_else(|| {
                    let primary_id = self.world.primary_city_id.clone();
                    self.world
                        .cities
                        .iter()
                        .find(|c| c.id == primary_id)
                        .and_then(|city| {
                            city.sectors
                                .iter()
                                .enumerate()
                                .filter(|(_, s)| s.role == target_role)
                                .find_map(|(sector_idx, s)| {
                                    s.agents
                                        .iter()
                                        .find(|a| scoped_visual_task_role(&a.id).is_none())
                                        .map(|a| {
                                            (
                                                city.id.clone(),
                                                a.id.clone(),
                                                s.id.clone(),
                                                sector_idx,
                                                city.sectors.len(),
                                            )
                                        })
                                })
                        })
                })
        };
        let Some((target_city_id, agent_id, sector_id, sector_idx, sector_count)) = matched else {
            return Ok(HoneycombTripStatus {
                trip_id: String::new(),
                agent_id: String::new(),
                arrived: true,
                eta_ms: 0,
            });
        };

        // Remove any prior active dispatch for this agent before starting the return trip.
        self.clear_agent_dispatches(&agent_id, now_ms)?;

        let trip_id = self.alloc_id("return");
        let dispatch = HoneycombPulseDispatch {
            id: trip_id.clone(),
            city_id: target_city_id.clone(),
            agent_id: agent_id.clone(),
            role: target_role,
            pulse_kind: stage.return_pulse_kind(),
            from_node_id: sector_id,
            to_node_id: format!("{target_city_id}:citadel"),
            file_path: None,
            access_kind: None,
            started_at_ms: now_ms,
        };

        if let Some(city) = self
            .world
            .cities
            .iter_mut()
            .find(|c| c.id == target_city_id)
        {
            for sector in &mut city.sectors {
                if let Some(agent) = sector.agents.iter_mut().find(|a| a.id == agent_id) {
                    agent.busy = true;
                    agent.active_trip_id = Some(trip_id.clone());
                }
            }
        }

        let travel_ms = self.estimate_trip_travel_ms(sector_idx, sector_count, now_ms);
        self.agent_last_active_ms.insert(agent_id.clone(), now_ms);
        self.trip_arrivals_ms
            .insert(trip_id.clone(), now_ms.saturating_add(travel_ms));
        self.return_trip_ids.insert(trip_id.clone());
        self.world.active_dispatches.push(dispatch.clone());
        self.commit_events(
            &[HoneycombMutationEvent::PulseDispatch { dispatch }],
            now_ms,
        )?;
        Ok(self.build_trip_status(&trip_id, &agent_id, now_ms))
    }

    /// Dispatches the agent's file-access pulse to the project module that owns
    /// `file_path` and back. Unmapped paths do not target an unrelated module. The
    /// round-trip is one dispatch: the renderer animates both legs before arrival.
    pub fn dispatch_file_access(
        &mut self,
        role: &str,
        topic: &str,
        file_path: &str,
        access_kind: &str,
        now_ms: i64,
    ) -> Result<HoneycombTripStatus, HiveDbError> {
        self.dispatch_file_access_internal(role, topic, file_path, access_kind, now_ms, None)
    }

    /// Present only a real file access by the exact admitted task.
    #[allow(clippy::too_many_arguments)]
    pub fn dispatch_scoped_file_access(
        &mut self,
        project_id: &str,
        city_id: &str,
        task_id: &str,
        role: &str,
        file_path: &str,
        access_kind: &str,
        now_ms: i64,
    ) -> Result<HoneycombTripStatus, HiveDbError> {
        let Some(file_path) = evohime_hive_contract::control::normalized_scoped_visual_file_path(
            file_path,
            access_kind,
        ) else {
            return Ok(Self::no_visual_trip());
        };
        let target_role = role.trim().to_ascii_lowercase();
        if self
            .scoped_visual_location(project_id, city_id, task_id, &target_role)
            .is_none()
        {
            return Ok(Self::no_visual_trip());
        }
        // A persisted or reassigned city module map is not evidence that its
        // files belong to this checkout. Only a verified current remodel can
        // authorize a pathful project's scoped module route; the explicit
        // workspace sentinel targets the citadel and does not use a module.
        if file_path != "workspace"
            && self
                .world
                .cities
                .iter()
                .find(|city| city.id == city_id)
                .is_some_and(|city| {
                    !city.project_path.is_empty()
                        && !self.scoped_visual_remodeled_paths.get(city_id).is_some_and(
                            |identity| {
                                scoped_visual_path_identity(&city.project_path).as_ref()
                                    == Some(identity)
                            },
                        )
                })
        {
            return Ok(Self::no_visual_trip());
        }
        self.dispatch_file_access_internal(
            role,
            "",
            &file_path,
            access_kind,
            now_ms,
            Some((project_id, city_id, task_id)),
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn dispatch_file_access_internal(
        &mut self,
        role: &str,
        topic: &str,
        file_path: &str,
        access_kind: &str,
        now_ms: i64,
        scope: Option<(&str, &str, &str)>,
    ) -> Result<HoneycombTripStatus, HiveDbError> {
        if self.world.paused {
            self.set_active_mode(true, false, true)?;
        }
        self.sync_pause_clock(now_ms);
        let target_role = role.trim().to_ascii_lowercase();

        // Find the agent's cell across any project city; fall back to primary city.
        let matched = if let Some((project_id, city_id, task_id)) = scope {
            self.scoped_visual_location(project_id, city_id, task_id, &target_role)
        } else {
            self.world
                .cities
                .iter()
                .find_map(|city| {
                    city.sectors
                        .iter()
                        .enumerate()
                        .filter(|(_, s)| s.role == target_role)
                        .find_map(|(sector_idx, s)| {
                            s.agents
                                .iter()
                                .find(|a| {
                                    a.topic == topic && scoped_visual_task_role(&a.id).is_none()
                                })
                                .map(|a| {
                                    (
                                        city.id.clone(),
                                        a.id.clone(),
                                        s.id.clone(),
                                        sector_idx,
                                        city.sectors.len(),
                                    )
                                })
                        })
                })
                .or_else(|| {
                    let primary_id = self.world.primary_city_id.clone();
                    self.world
                        .cities
                        .iter()
                        .find(|c| c.id == primary_id)
                        .and_then(|city| {
                            city.sectors
                                .iter()
                                .enumerate()
                                .filter(|(_, s)| s.role == target_role)
                                .find_map(|(sector_idx, s)| {
                                    s.agents
                                        .iter()
                                        .find(|a| scoped_visual_task_role(&a.id).is_none())
                                        .map(|a| {
                                            (
                                                city.id.clone(),
                                                a.id.clone(),
                                                s.id.clone(),
                                                sector_idx,
                                                city.sectors.len(),
                                            )
                                        })
                                })
                        })
                })
        };
        let Some((target_city_id, agent_id, sector_id, _sector_idx, _sector_count)) = matched
        else {
            return Ok(HoneycombTripStatus {
                trip_id: String::new(),
                agent_id: String::new(),
                arrived: true,
                eta_ms: 0,
            });
        };

        // Pick only the module building whose relative path owns the accessed
        // file. Falling back to an unrelated large module would misrepresent the
        // real tool call on the live city map.
        let target_module = self
            .world
            .cities
            .iter()
            .find(|c| c.id == target_city_id)
            .map(|city| {
                let normalized = file_path.replace('\\', "/");
                if normalized == "workspace" {
                    return Some(format!("{target_city_id}:citadel"));
                }
                city.modules
                    .iter()
                    .filter(|module| module_path_owns_file(&normalized, &module.relative_path))
                    .max_by_key(|m| m.relative_path.len())
                    .map(|m| m.id.clone())
            })
            .unwrap_or(None);
        let Some(module_id) = target_module else {
            return Ok(HoneycombTripStatus {
                trip_id: String::new(),
                agent_id: String::new(),
                arrived: true,
                eta_ms: 0,
            });
        };

        // One agent owns one moving vehicle, even when file-access requests
        // arrive before its previous trip has completed.
        self.clear_agent_dispatches(&agent_id, now_ms)?;

        let trip_id = self.alloc_id("file");
        let dispatch = HoneycombPulseDispatch {
            id: trip_id.clone(),
            city_id: target_city_id.clone(),
            agent_id: agent_id.clone(),
            role: target_role,
            pulse_kind: HoneycombPulseKind::FileAccess,
            from_node_id: sector_id,
            to_node_id: module_id.clone(),
            file_path: Some(file_path.to_string()),
            access_kind: Some(access_kind.to_string()),
            started_at_ms: now_ms,
        };
        let _ = access_kind;

        if let Some(city) = self
            .world
            .cities
            .iter_mut()
            .find(|c| c.id == target_city_id)
        {
            for sector in &mut city.sectors {
                if let Some(agent) = sector.agents.iter_mut().find(|a| a.id == agent_id) {
                    agent.busy = true;
                    agent.active_trip_id = Some(trip_id.clone());
                }
            }
        }

        // One round trip: agent cell -> module -> agent cell. Travel time scales
        // with the number of ring hops between the agent sector (ring 1) and the
        // module ring, clamped to keep the file gate responsive.
        let module_ring = self
            .world
            .cities
            .iter()
            .find(|c| c.id == target_city_id)
            .and_then(|city| city.modules.iter().find(|m| m.id == module_id))
            .map(|m| u64::from(m.ring))
            .unwrap_or(2);
        let travel_ms = (1_200 + module_ring.saturating_sub(1) * 900).clamp(1_200, 9_000) as i64;
        self.agent_last_active_ms.insert(agent_id.clone(), now_ms);
        self.trip_arrivals_ms
            .insert(trip_id.clone(), now_ms.saturating_add(travel_ms));
        self.world.active_dispatches.push(dispatch.clone());
        self.commit_events(
            &[HoneycombMutationEvent::PulseDispatch { dispatch }],
            now_ms,
        )?;
        Ok(self.build_trip_status(&trip_id, &agent_id, now_ms))
    }

    /// Clears any dispatched trips whose travel deadline has elapsed.
    pub fn sweep_arrived_trips(&mut self, now_ms: i64) {
        if self.world.paused {
            return;
        }
        self.sync_pause_clock(now_ms);
        let expired: Vec<String> = self
            .trip_arrivals_ms
            .iter()
            .filter(|&(_, &arrival_ms)| now_ms >= arrival_ms)
            .map(|(trip_id, _)| trip_id.clone())
            .collect();
        for trip_id in expired {
            self.finish_arrived_trip(&trip_id, now_ms);
        }
    }

    fn clear_agent_dispatches(&mut self, agent_id: &str, now_ms: i64) -> Result<(), HiveDbError> {
        let stale_ids = self
            .world
            .active_dispatches
            .iter()
            .filter(|dispatch| dispatch.agent_id == agent_id)
            .map(|dispatch| dispatch.id.clone())
            .collect::<Vec<_>>();
        if stale_ids.is_empty() {
            return Ok(());
        }
        self.world
            .active_dispatches
            .retain(|dispatch| dispatch.agent_id != agent_id);
        for stale_id in &stale_ids {
            self.trip_arrivals_ms.remove(stale_id);
            self.return_trip_ids.remove(stale_id);
        }
        for city in &mut self.world.cities {
            for sector in &mut city.sectors {
                for agent in &mut sector.agents {
                    if agent.id == agent_id {
                        agent.active_trip_id = None;
                    }
                }
            }
        }
        let events = stale_ids
            .into_iter()
            .map(|dispatch_id| HoneycombMutationEvent::PulseArrived { dispatch_id })
            .collect::<Vec<_>>();
        self.commit_events(&events, now_ms)
    }

    fn clear_active_dispatches(&mut self) {
        self.world.active_dispatches.clear();
        for (task_id, _) in self.scoped_visual_returns.drain() {
            self.scoped_visual_agents.remove(&task_id);
        }
        for city in &mut self.world.cities {
            for sector in &mut city.sectors {
                for agent in &mut sector.agents {
                    agent.busy = false;
                    agent.active_trip_id = None;
                }
            }
        }
    }

    /// Returns `true` when the primary city already contains an agent with `(role, topic)`.
    pub fn has_agent(&self, role: &str, topic: &str) -> bool {
        self.has_agent_in_city(&self.world.primary_city_id, role, topic)
    }

    /// Returns `true` when `city_id` already contains an agent with `(role, topic)`.
    pub fn has_agent_in_city(&self, city_id: &str, role: &str, topic: &str) -> bool {
        self.world
            .cities
            .iter()
            .find(|c| c.id == city_id)
            .map(|city| {
                city.sectors
                    .iter()
                    .filter(|s| s.role == role)
                    .any(|s| s.agents.iter().any(|a| a.topic == topic))
            })
            .unwrap_or(false)
    }

    /// Legacy-only lookup for the maintenance projection. A modern scoped
    /// task with the same display name never satisfies legacy identity.
    pub fn has_legacy_agent_in_city(&self, city_id: &str, role: &str, topic: &str) -> bool {
        self.world
            .cities
            .iter()
            .find(|city| city.id == city_id)
            .is_some_and(|city| {
                city.sectors
                    .iter()
                    .filter(|sector| sector.role == role)
                    .any(|sector| {
                        sector.agents.iter().any(|agent| {
                            scoped_visual_task_role(&agent.id).is_none() && agent.topic == topic
                        })
                    })
            })
    }

    fn finish_arrived_trip(&mut self, trip_id: &str, now_ms: i64) {
        if self.world.paused {
            return;
        }
        let Some(&arrival_ms) = self.trip_arrivals_ms.get(trip_id) else {
            return;
        };
        if now_ms < arrival_ms {
            return;
        }
        self.trip_arrivals_ms.remove(trip_id);
        let is_return = self.return_trip_ids.remove(trip_id);
        let Some(pos) = self
            .world
            .active_dispatches
            .iter()
            .position(|d| d.id == trip_id)
        else {
            return;
        };
        let removed = self.world.active_dispatches.remove(pos);
        if is_return
            && self
                .scoped_visual_returns
                .get(&removed.agent_id)
                .is_some_and(|id| id == trip_id)
        {
            self.scoped_visual_returns.remove(&removed.agent_id);
            self.scoped_visual_agents.remove(&removed.agent_id);
        }
        for city in &mut self.world.cities {
            for sector in &mut city.sectors {
                if let Some(agent) = sector.agents.iter_mut().find(|a| a.id == removed.agent_id) {
                    if agent.active_trip_id.as_deref() == Some(trip_id) {
                        agent.active_trip_id = None;
                    }
                    if is_return {
                        agent.busy = false;
                    }
                }
            }
        }
        self.world.revision = self.world.revision.saturating_add(1);
        let _ = self.db.append_mutation_events(
            self.world.revision,
            &[HoneycombMutationEvent::PulseArrived {
                dispatch_id: trip_id.to_owned(),
            }],
            now_ms,
        );
        let _ = self.db.save_world_state(&self.world);
    }

    fn build_trip_status(&self, trip_id: &str, agent_id: &str, now_ms: i64) -> HoneycombTripStatus {
        let Some(&arrival_ms) = self.trip_arrivals_ms.get(trip_id) else {
            return HoneycombTripStatus {
                trip_id: trip_id.to_owned(),
                agent_id: agent_id.to_owned(),
                arrived: true,
                eta_ms: 0,
            };
        };
        if self.world.paused {
            let remaining = arrival_ms
                .saturating_sub(self.paused_since_ms.unwrap_or(now_ms))
                .max(0) as u64;
            return HoneycombTripStatus {
                trip_id: trip_id.to_owned(),
                agent_id: agent_id.to_owned(),
                arrived: false,
                eta_ms: remaining.max(250),
            };
        }
        let remaining = arrival_ms.saturating_sub(now_ms).max(0) as u64;
        HoneycombTripStatus {
            trip_id: trip_id.to_owned(),
            agent_id: agent_id.to_owned(),
            arrived: remaining == 0,
            eta_ms: remaining,
        }
    }

    fn estimate_trip_travel_ms(&self, sector_idx: usize, sector_count: usize, now_ms: i64) -> i64 {
        const VEHICLE_SPEED_PX_PER_SEC: f64 = 105.0;
        const TRAFFIC_LIGHT_CYCLE_MS: i64 = 10_000;
        let primary = self
            .world
            .cities
            .iter()
            .find(|c| c.id == self.world.primary_city_id);
        let module_count = primary.map(|c| c.modules.len()).unwrap_or(0);
        let expansion = if module_count > 12 {
            ((module_count - 12) as f64) * 5.0
        } else {
            0.0
        };
        let ring1_road_radius = 122.0 + expansion;
        let radial_len = (ring1_road_radius - 38.0).max(40.0);
        let arc_fraction = ((sector_idx + 1) as f64) / ((sector_count.max(1) + 1) as f64);
        let ring_arc_len =
            std::f64::consts::PI * 2.0 * ring1_road_radius * (arc_fraction * 0.5).clamp(0.12, 0.55);
        let driveway_len = 54.0;
        let drive_ms = (((radial_len + ring_arc_len + driveway_len) / VEHICLE_SPEED_PX_PER_SEC)
            * 1000.0)
            .round() as i64;

        // Account for the radial intersection traffic-light phase (radial green: 5.0s..9.2s of 10s cycle).
        let phase_ms = now_ms.rem_euclid(TRAFFIC_LIGHT_CYCLE_MS);
        let radial_wait_ms = if (5_000..9_200).contains(&phase_ms) {
            0
        } else if phase_ms < 5_000 {
            5_000 - phase_ms
        } else {
            TRAFFIC_LIGHT_CYCLE_MS - phase_ms + 5_000
        };
        (drive_ms + radial_wait_ms).clamp(1_200, 18_000)
    }

    /// Synchronizes configured project cities while keeping the single Queen
    /// Citadel in the first registered project.
    pub fn sync_projects(&mut self, watched_repositories: &[String]) -> Result<(), HiveDbError> {
        self.sync_desired_projects(collect_desired_projects(watched_repositories))
    }

    /// Synchronizes pathless logical project cities using caller-owned stable IDs.
    /// Project names may change without replacing cities or their agents.
    /// This does not grant filesystem access or start any agents.
    pub fn sync_logical_projects(
        &mut self,
        projects: &[(String, String)],
    ) -> Result<(), HiveDbError> {
        let mut ids = BTreeSet::new();
        if projects.is_empty()
            || projects.len() > 256
            || projects.iter().any(|(id, name)| {
                id.is_empty()
                    || id.len() > 80
                    || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                    || !ids.insert(id.as_str())
                    || name.trim().is_empty()
                    || name.len() > 320
                    || name.chars().any(char::is_control)
            })
        {
            return Err(HiveDbError::Corrupt(
                "invalid logical project catalog".into(),
            ));
        }
        let desired = projects
            .iter()
            .map(|(id, name)| (format!("city-logical-{id}"), name.clone(), String::new()))
            .collect();
        self.sync_desired_projects(desired)
    }

    fn sync_desired_projects(
        &mut self,
        desired: Vec<(String, String, String)>,
    ) -> Result<(), HiveDbError> {
        if desired.is_empty() {
            return Ok(());
        }

        let unchanged = self.world.cities.len() == desired.len()
            && self
                .world
                .cities
                .iter()
                .zip(desired.iter())
                .enumerate()
                .all(|(idx, (city, (desired_id, desired_name, desired_path)))| {
                    let is_primary = idx == 0;
                    city.id == *desired_id
                        && city.project_name == *desired_name
                        && city.project_path == *desired_path
                        && city.is_primary == is_primary
                        && city.has_queen_citadel
                });
        // A path can resolve to a different directory without a spelling
        // change (e.g. retargeted symlink). Compare active binding's saved
        // canonical identity, not two fresh resolutions of the same text.
        let mut rebound_scoped_cities: BTreeSet<String> = self
            .scoped_visual_agents
            .values()
            .filter(|(_, city_id, path, identity, _)| {
                !desired.iter().any(|(id, _, next)| {
                    id == city_id
                        && scoped_visual_binding_matches_path(path, identity.as_deref(), next)
                })
            })
            .map(|(_, city_id, _, _, _)| city_id.clone())
            .collect();
        rebound_scoped_cities.extend(
            self.scoped_visual_remodeled_paths
                .iter()
                .filter(|(city_id, identity)| {
                    !desired.iter().any(|(id, _, next)| {
                        id == *city_id
                            && scoped_visual_path_identity(next).as_ref() == Some(*identity)
                    })
                })
                .map(|(city_id, _)| city_id.clone()),
        );
        if unchanged
            && self.world.primary_city_id == desired[0].0
            && self.world.intercity_links.is_empty()
            && rebound_scoped_cities.is_empty()
        {
            return Ok(());
        }

        // Legacy city-repo-N IDs may be reassigned when repository order
        // changes. A scoped node is bound to the old project, not that index.
        // Prepare the full next world and remove only affected scoped visual
        // entities; publish state and clear transient bindings after SQLite
        // accepts the replacement.
        let mut invalidated_cities: BTreeSet<String> = self
            .world
            .cities
            .iter()
            .filter(|city| {
                !desired.iter().any(|(id, _, path)| {
                    id == &city.id && same_scoped_visual_project_path(&city.project_path, path)
                })
            })
            .map(|city| city.id.clone())
            .collect();
        invalidated_cities.extend(rebound_scoped_cities);
        let mut removed_scoped: BTreeSet<(String, String)> = self
            .world
            .cities
            .iter()
            .filter(|city| invalidated_cities.contains(&city.id))
            .flat_map(|city| {
                city.sectors.iter().flat_map(move |sector| {
                    sector
                        .agents
                        .iter()
                        .filter(|agent| scoped_visual_task_role(&agent.id).is_some())
                        .map(move |agent| (city.id.clone(), agent.id.clone()))
                })
            })
            .collect();
        for (task_id, (_, city_id, _, _, _)) in &self.scoped_visual_agents {
            if invalidated_cities.contains(city_id) {
                removed_scoped.insert((city_id.clone(), task_id.clone()));
            }
        }
        // A blueprint change can have removed the avatar before its
        // presentation trip was swept. Quarantine that exact scoped route too.
        for dispatch in &self.world.active_dispatches {
            if invalidated_cities.contains(&dispatch.city_id)
                && scoped_visual_task_role(&dispatch.agent_id).is_some()
            {
                removed_scoped.insert((dispatch.city_id.clone(), dispatch.agent_id.clone()));
            }
        }
        let removed_trips: BTreeSet<String> = self
            .world
            .active_dispatches
            .iter()
            .filter(|dispatch| {
                removed_scoped.contains(&(dispatch.city_id.clone(), dispatch.agent_id.clone()))
            })
            .map(|dispatch| dispatch.id.clone())
            .collect();
        let mut candidate = self.world.clone();
        let desired_ids: BTreeSet<String> = desired.iter().map(|(id, _, _)| id.clone()).collect();
        candidate
            .cities
            .retain(|city| desired_ids.contains(&city.id));
        for city in &mut candidate.cities {
            if invalidated_cities.contains(&city.id) {
                for sector in &mut city.sectors {
                    sector
                        .agents
                        .retain(|agent| scoped_visual_task_role(&agent.id).is_none());
                }
            }
        }
        candidate.active_dispatches.retain(|dispatch| {
            !removed_scoped.contains(&(dispatch.city_id.clone(), dispatch.agent_id.clone()))
        });

        for (idx, (city_id, project_name, project_path)) in desired.iter().enumerate() {
            let is_primary = idx == 0;
            if let Some(existing) = candidate.cities.iter_mut().find(|c| c.id == *city_id) {
                existing.project_name = project_name.clone();
                existing.project_path = project_path.clone();
                existing.is_primary = is_primary;
                existing.has_queen_citadel = true;
            } else {
                candidate.cities.push(HoneycombCity {
                    id: city_id.clone(),
                    project_path: project_path.clone(),
                    project_name: project_name.clone(),
                    is_primary,
                    has_queen_citadel: true,
                    queen_working: false,
                    citadel_exits_count: 1,
                    world_center_x: 0.0,
                    world_center_y: 0.0,
                    max_ring: 0,
                    sectors: Vec::new(),
                    modules: Vec::new(),
                    edges: Vec::new(),
                });
            }
            if is_primary {
                candidate.primary_city_id = city_id.clone();
            }
        }

        if candidate
            .cities
            .iter()
            .any(|city| city.id.starts_with("city-logical-"))
        {
            candidate.cities.sort_by_key(|city| {
                desired
                    .iter()
                    .position(|(id, _, _)| id == &city.id)
                    .unwrap_or(usize::MAX)
            });
        }
        Self::recompute_world_intercity_layout(&mut candidate);
        candidate.revision = candidate.revision.saturating_add(1);
        self.db.save_world_state(&candidate)?;
        self.world = candidate;
        for (_, agent_id) in removed_scoped {
            self.scoped_visual_agents.remove(&agent_id);
            self.scoped_visual_returns.remove(&agent_id);
            self.agent_last_active_ms.remove(&agent_id);
        }
        for city_id in invalidated_cities {
            self.last_remodel_at_ms.remove(&city_id);
            self.last_structure_hashes.remove(&city_id);
            self.last_blueprint_hashes.remove(&city_id);
            self.scoped_visual_remodeled_paths.remove(&city_id);
        }
        for trip_id in removed_trips {
            self.trip_arrivals_ms.remove(&trip_id);
            self.return_trip_ids.remove(&trip_id);
        }
        Ok(())
    }

    /// Runs one Queen relay step in the primary city.
    pub fn dispatch_relay_step(
        &mut self,
        stage: RelayStage,
        topic: &str,
        target_module_id: Option<&str>,
        now_ms: i64,
    ) -> Result<Vec<HoneycombMutationEvent>, HiveDbError> {
        let primary_id = self.world.primary_city_id.clone();
        self.dispatch_relay_step_for_role_in_city(
            &primary_id,
            stage.role(),
            stage,
            topic,
            target_module_id,
            now_ms,
        )
    }

    /// Runs one Queen relay step inside the specified project city (`city_id`):
    /// reuses an agent with matching `(role, topic)` or spawns one into an
    /// existing/new homogeneous sector, then dispatches a vehicle.
    pub fn dispatch_relay_step_in_city(
        &mut self,
        city_id: &str,
        stage: RelayStage,
        topic: &str,
        target_module_id: Option<&str>,
        now_ms: i64,
    ) -> Result<Vec<HoneycombMutationEvent>, HiveDbError> {
        self.dispatch_relay_step_for_role_in_city(
            city_id,
            stage.role(),
            stage,
            topic,
            target_module_id,
            now_ms,
        )
    }

    /// Runs one worker-selected relay step using the model-selected role slug.
    pub fn dispatch_relay_step_for_role_in_city(
        &mut self,
        city_id: &str,
        role_id: &str,
        stage: RelayStage,
        topic: &str,
        target_module_id: Option<&str>,
        now_ms: i64,
    ) -> Result<Vec<HoneycombMutationEvent>, HiveDbError> {
        self.dispatch_relay_step_for_role_in_city_internal(
            city_id,
            role_id,
            stage,
            topic,
            target_module_id,
            now_ms,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn dispatch_relay_step_for_role_in_city_internal(
        &mut self,
        city_id: &str,
        role_id: &str,
        stage: RelayStage,
        topic: &str,
        target_module_id: Option<&str>,
        now_ms: i64,
        scoped_task: Option<&str>,
    ) -> Result<Vec<HoneycombMutationEvent>, HiveDbError> {
        if self.world.paused {
            return Ok(Vec::new());
        }
        let role = role_id.trim().to_ascii_lowercase();
        if role.is_empty() {
            return Ok(Vec::new());
        }

        let target_city_id = if self.world.cities.iter().any(|c| c.id == city_id) {
            city_id.to_owned()
        } else if scoped_task.is_some() {
            return Ok(Vec::new());
        } else {
            self.world.primary_city_id.clone()
        };
        let mut events = Vec::new();

        // 1. Try reusing an existing agent with matching `(role, topic)`.
        let mut chosen_agent_id: Option<String> = None;
        let mut chosen_sector_id: Option<String> = None;

        if let Some(city) = self.world.cities.iter().find(|c| c.id == target_city_id) {
            for sector in &city.sectors {
                if sector.role != role {
                    continue;
                }
                if let Some(existing) = sector.agents.iter().find(|a| {
                    scoped_task.is_none()
                        && a.topic == topic
                        && scoped_visual_task_role(&a.id).is_none()
                }) {
                    chosen_agent_id = Some(existing.id.clone());
                    chosen_sector_id = Some(sector.id.clone());
                    break;
                }
            }
        }

        // 2. Otherwise find a homogeneous sector with free capacity or create one with a unique name.
        if chosen_agent_id.is_none() {
            let new_agent_id = scoped_task
                .map(str::to_owned)
                .unwrap_or_else(|| self.alloc_id("agent"));
            let sector_id = self.ensure_sector_for_role(&target_city_id, &role, &mut events)?;
            let agent = HoneycombAgent {
                id: new_agent_id.clone(),
                name: human_agent_name(&role, topic),
                role: role.clone(),
                sector_id: sector_id.clone(),
                topic: topic.to_string(),
                busy: true,
                active_trip_id: None,
            };
            self.agent_last_active_ms
                .insert(new_agent_id.clone(), now_ms);
            if let Some(city) = self
                .world
                .cities
                .iter_mut()
                .find(|c| c.id == target_city_id)
            {
                if let Some(sector) = city.sectors.iter_mut().find(|s| s.id == sector_id) {
                    sector.agents.push(agent.clone());
                }
            }
            events.push(HoneycombMutationEvent::AgentSpawn {
                city_id: target_city_id.clone(),
                sector_id: sector_id.clone(),
                agent,
            });
            chosen_agent_id = Some(new_agent_id);
            chosen_sector_id = Some(sector_id);
        }

        let (agent_id, sector_id) = match (chosen_agent_id, chosen_sector_id) {
            (Some(a), Some(s)) => (a, s),
            _ => return Ok(events),
        };
        self.agent_last_active_ms.insert(agent_id.clone(), now_ms);

        if self
            .world
            .active_dispatches
            .iter()
            .any(|existing| existing.agent_id == agent_id)
        {
            if !events.is_empty() {
                self.commit_events(&events, now_ms)?;
            }
            return Ok(events);
        }

        self.clear_agent_dispatches(&agent_id, now_ms)?;

        let trip_id = self.alloc_id("trip");
        let citadel_node = format!("{target_city_id}:citadel");
        let destination = target_module_id
            .map(ToString::to_string)
            .unwrap_or_else(|| sector_id.clone());

        let dispatch = HoneycombPulseDispatch {
            id: trip_id.clone(),
            city_id: target_city_id.clone(),
            agent_id: agent_id.clone(),
            role,
            pulse_kind: stage.inbound_pulse_kind(),
            from_node_id: citadel_node,
            to_node_id: destination,
            file_path: None,
            access_kind: None,
            started_at_ms: now_ms,
        };

        let mut sector_idx = 0usize;
        let mut sector_count = 1usize;
        if let Some(city) = self
            .world
            .cities
            .iter_mut()
            .find(|c| c.id == target_city_id)
        {
            sector_count = city.sectors.len().max(1);
            for (idx, sector) in city.sectors.iter_mut().enumerate() {
                if sector.id == sector_id {
                    sector_idx = idx;
                }
                if let Some(agent) = sector.agents.iter_mut().find(|a| a.id == agent_id) {
                    agent.busy = true;
                    agent.active_trip_id = Some(trip_id.clone());
                }
            }
            city.citadel_exits_count = compute_citadel_exits(city);
        }

        let travel_ms = self.estimate_trip_travel_ms(sector_idx, sector_count, now_ms);
        self.trip_arrivals_ms
            .insert(trip_id.clone(), now_ms.saturating_add(travel_ms));
        self.world.active_dispatches.push(dispatch.clone());
        events.push(HoneycombMutationEvent::PulseDispatch { dispatch });
        self.commit_events(&events, now_ms)?;
        Ok(events)
    }

    /// Retires an obsolete agent and deletes its sector if the sector becomes empty.
    pub fn retire_agent(
        &mut self,
        agent_id: &str,
        now_ms: i64,
    ) -> Result<Vec<HoneycombMutationEvent>, HiveDbError> {
        let mut events = Vec::new();
        for city in &mut self.world.cities {
            let mut empty_sector_ids = Vec::new();
            for sector in &mut city.sectors {
                let before = sector.agents.len();
                sector.agents.retain(|a| a.id != agent_id);
                if sector.agents.len() < before {
                    events.push(HoneycombMutationEvent::AgentRetire {
                        city_id: city.id.clone(),
                        agent_id: agent_id.to_string(),
                    });
                    if sector.agents.is_empty() {
                        empty_sector_ids.push(sector.id.clone());
                    }
                }
            }
            if !empty_sector_ids.is_empty() {
                city.sectors.retain(|s| !empty_sector_ids.contains(&s.id));
                for sector_id in empty_sector_ids {
                    events.push(HoneycombMutationEvent::SectorRemove {
                        city_id: city.id.clone(),
                        sector_id,
                    });
                }
            }
            if city.has_queen_citadel {
                city.citadel_exits_count = compute_citadel_exits(city);
            }
        }
        self.world
            .active_dispatches
            .retain(|d| d.agent_id != agent_id);
        self.agent_last_active_ms.remove(agent_id);
        self.scoped_visual_agents.remove(agent_id);
        self.scoped_visual_returns.remove(agent_id);
        if !events.is_empty() {
            self.commit_events(&events, now_ms)?;
        }
        Ok(events)
    }

    /// Returns ids of agents that are no longer active and have been idle for
    /// at least `idle_ttl_ms` (stale context), while keeping recently used
    /// agents available for reuse. Active agents refresh their activity
    /// timestamp; finished agents are marked idle (`busy = false`) until their
    /// next task or eventual retirement.
    pub fn stale_idle_agent_ids(
        &mut self,
        active_keep: &[(HoneycombAgentRole, String)],
        now_ms: i64,
        idle_ttl_ms: i64,
    ) -> Vec<String> {
        let mut stale = Vec::new();
        let primary_id = self.world.primary_city_id.clone();
        let Some(city) = self.world.cities.iter_mut().find(|c| c.id == primary_id) else {
            return stale;
        };
        for sector in &mut city.sectors {
            for agent in &mut sector.agents {
                if scoped_visual_task_role(&agent.id).is_some() {
                    continue;
                }
                let is_active = agent.active_trip_id.is_some()
                    || active_keep
                        .iter()
                        .any(|(role, topic)| role == &agent.role && topic == &agent.topic);
                if is_active {
                    self.agent_last_active_ms.insert(agent.id.clone(), now_ms);
                    continue;
                }
                agent.busy = false;
                let last_active = *self
                    .agent_last_active_ms
                    .entry(agent.id.clone())
                    .or_insert(now_ms);
                if now_ms.saturating_sub(last_active) >= idle_ttl_ms {
                    stale.push(agent.id.clone());
                }
            }
        }
        stale
    }

    /// Scoped tasks are kept by exact selected city and task identity rather
    /// than global role/topic. Snapshot-only tasks never create a route here.
    pub fn stale_scoped_idle_agent_ids(
        &mut self,
        active_keep: &BTreeSet<(String, String)>,
        now_ms: i64,
        idle_ttl_ms: i64,
    ) -> Result<Vec<String>, HiveDbError> {
        let mut stale = Vec::new();
        let mut park = BTreeSet::new();
        let mut active_updates = Vec::new();
        let routes = &self.world.active_dispatches;
        for city in &self.world.cities {
            for sector in &city.sectors {
                for agent in &sector.agents {
                    if scoped_visual_task_role(&agent.id).is_none() {
                        continue;
                    }
                    let real_trip = agent.active_trip_id.as_deref().is_some_and(|trip_id| {
                        routes.iter().any(|dispatch| {
                            dispatch.id == trip_id
                                && dispatch.city_id == city.id
                                && dispatch.agent_id == agent.id
                        })
                    });
                    let is_active =
                        real_trip || active_keep.contains(&(city.id.clone(), agent.id.clone()));
                    if is_active {
                        active_updates.push(agent.id.clone());
                        continue;
                    }
                    if agent.busy || agent.active_trip_id.is_some() {
                        park.insert((city.id.clone(), agent.id.clone()));
                    }
                    let last_active = self.agent_last_active_ms.get(&agent.id).copied();
                    if last_active.is_none() {
                        active_updates.push(agent.id.clone());
                    }
                    if now_ms.saturating_sub(last_active.unwrap_or(now_ms)) >= idle_ttl_ms {
                        stale.push(agent.id.clone());
                    }
                }
            }
        }
        // An authoritative activity snapshot with no exact task and no real
        // trip may park the visual node before TTL. Publish a new durable
        // revision only when a node actually changes; never park true trips.
        if !park.is_empty() {
            let mut candidate = self.world.clone();
            for city in &mut candidate.cities {
                for sector in &mut city.sectors {
                    for agent in &mut sector.agents {
                        if park.contains(&(city.id.clone(), agent.id.clone())) {
                            agent.busy = false;
                            agent.active_trip_id = None;
                        }
                    }
                }
            }
            candidate.revision = candidate.revision.saturating_add(1);
            self.db.save_world_state(&candidate)?;
            self.world = candidate;
        }
        for agent_id in active_updates {
            self.agent_last_active_ms.insert(agent_id, now_ms);
        }
        Ok(stale)
    }

    /// Ids of honeycomb agents whose `(role, topic)` no longer matches any
    /// entry of `keep`. The visualization must show only agents that are
    /// active or still to be reused; every other avatar is obsolete and the
    /// caller retires it (together with its conversation context) via
    /// [`HoneycombEngine::retire_agent`].
    pub fn stale_agent_ids(&self, keep: &[(HoneycombAgentRole, String)]) -> Vec<String> {
        let mut stale = Vec::new();
        let Some(city) = self
            .world
            .cities
            .iter()
            .find(|city| city.id == self.world.primary_city_id)
        else {
            return stale;
        };
        for sector in &city.sectors {
            for agent in &sector.agents {
                let kept = keep
                    .iter()
                    .any(|(role, topic)| role == &agent.role && topic == &agent.topic);
                if !kept {
                    stale.push(agent.id.clone());
                }
            }
        }
        stale
    }

    /// Leaves the city without project modules until an AI-authored blueprint exists.
    pub fn remodel_city_from_checkout(
        &mut self,
        city_id: &str,
        checkout_path: &Path,
        now_ms: i64,
    ) -> Result<bool, HiveDbError> {
        self.remodel_city_from_checkout_with_blueprint(city_id, checkout_path, now_ms, None)
    }

    /// Applies a safe, AI-authored city and worker plan to the selected project.
    pub fn remodel_city_from_checkout_with_blueprint(
        &mut self,
        city_id: &str,
        checkout_path: &Path,
        now_ms: i64,
        blueprint: Option<&HiveCityBlueprint>,
    ) -> Result<bool, HiveDbError> {
        const AWAITING_AI_BLUEPRINT: &str = "awaiting_ai_blueprint";
        let Some(design) = blueprint else {
            if self
                .last_blueprint_hashes
                .get(city_id)
                .is_some_and(|hash| hash == AWAITING_AI_BLUEPRINT)
            {
                return Ok(false);
            }
            let mut candidate = self.world.clone();
            let Some(city) = candidate.cities.iter_mut().find(|city| city.id == city_id) else {
                return Ok(false);
            };
            let changed =
                !city.modules.is_empty() || !city.edges.is_empty() || !city.sectors.is_empty();
            city.modules.clear();
            city.edges.clear();
            city.sectors.clear();
            city.max_ring = 0;
            if changed {
                candidate.revision = candidate.revision.saturating_add(1);
                self.db.save_world_state(&candidate)?;
                self.world = candidate;
            }
            // Cooldown/provenance belong to the successful durable state.
            self.last_blueprint_hashes
                .insert(city_id.to_owned(), AWAITING_AI_BLUEPRINT.to_owned());
            self.last_remodel_at_ms.insert(city_id.to_owned(), now_ms);
            self.last_structure_hashes.remove(city_id);
            self.scoped_visual_remodeled_paths.remove(city_id);
            return Ok(changed);
        };

        let Some(design) = normalized_blueprint_paths(design) else {
            tracing::warn!(city_id = %city_id, "AI city blueprint references an invalid module path");
            return Ok(false);
        };
        let inspected_identity = scoped_visual_path_identity(&checkout_path.to_string_lossy());
        let Some(inventory) = inspect_hive_city_blueprint(checkout_path, &design) else {
            tracing::warn!(city_id = %city_id, "AI city blueprint is invalid or references an unsafe project path");
            return Ok(false);
        };
        let bytes = serde_json::to_vec(&(&design, &inventory, self.worker_sector_capacity_limit))?;
        let blueprint_fingerprint = format!("{:032x}", fnv1a_128(&serde_json::to_vec(&design)?));
        let structure_hash = format!("{:032x}", fnv1a_128(&bytes));
        let blueprint_changed = self
            .last_blueprint_hashes
            .get(city_id)
            .is_some_and(|previous| previous != &blueprint_fingerprint);
        if !blueprint_changed {
            if let Some(&last_ms) = self.last_remodel_at_ms.get(city_id) {
                if now_ms.saturating_sub(last_ms) < REMODEL_COOLDOWN_MS {
                    return Ok(false);
                }
            }
        }

        let Some(existing_city) = self.world.cities.iter().find(|city| city.id == city_id) else {
            return Ok(false);
        };
        if self.last_structure_hashes.get(city_id) == Some(&structure_hash) {
            self.last_remodel_at_ms.insert(city_id.to_owned(), now_ms);
            self.last_blueprint_hashes
                .insert(city_id.to_owned(), blueprint_fingerprint);
            return Ok(false);
        }

        let sector_by_id: HashMap<&str, &crate::city_map::HiveCityBlueprintSector> = design
            .sectors
            .iter()
            .map(|sector| (sector.id.as_str(), sector))
            .collect();
        let stats_by_path: HashMap<_, _> = inventory
            .modules
            .iter()
            .map(|module| (module.path.as_str(), module))
            .collect();
        let sector_order: HashMap<&str, usize> = design
            .sectors
            .iter()
            .enumerate()
            .map(|(index, sector)| (sector.id.as_str(), index))
            .collect();
        let mut module_offsets: HashMap<&str, i32> = HashMap::new();
        let mut modules = Vec::with_capacity(design.modules.len());
        for module in &design.modules {
            let Some(stats) = stats_by_path.get(module.path.as_str()) else {
                continue;
            };
            let Some(sector) = sector_by_id.get(module.sector_id.as_str()) else {
                continue;
            };
            let ring = u16::try_from(
                sector_order
                    .get(module.sector_id.as_str())
                    .copied()
                    .unwrap_or(0)
                    .saturating_add(2),
            )
            .unwrap_or(u16::MAX);
            let q = module_offsets.entry(sector.id.as_str()).or_insert(0);
            modules.push(HoneycombModuleNode {
                id: format!("{city_id}:mod:{}", module.path),
                city_id: city_id.to_string(),
                coord: HoneycombHexCoord {
                    q: *q,
                    r: i32::from(ring),
                },
                ring,
                name: module.name.trim().to_owned(),
                kind: module.kind.trim().to_owned(),
                sector_id: sector.id.clone(),
                sector_label: sector.label.trim().to_owned(),
                sector_hue: sector.accent_hue,
                relative_path: module.path.clone(),
                file_count: stats.file_count,
                line_count: stats.line_count,
                language: module.language.trim().to_owned(),
                file_houses: stats.file_houses.clone(),
            });
            *q = q.saturating_add(1);
        }

        let edges: Vec<HoneycombEdge> = design
            .edges
            .iter()
            .enumerate()
            .map(|(idx, edge)| HoneycombEdge {
                id: format!("{city_id}:edge:{idx}"),
                city_id: city_id.to_string(),
                from_id: format!("{city_id}:mod:{}", edge.from),
                to_id: format!("{city_id}:mod:{}", edge.to),
                kind: edge.kind.clone(),
                active: !self.world.paused,
            })
            .collect();

        let old_sectors = existing_city.sectors.clone();
        let mut sectors = Vec::with_capacity(design.worker_groups.len());
        for (index, group) in design.worker_groups.iter().enumerate() {
            let capacity = group
                .capacity
                .min(self.worker_sector_capacity_limit)
                .clamp(1, MAX_AI_WORKER_GROUP_CAPACITY);
            let existing = old_sectors
                .iter()
                .find(|sector| sector.role == group.role_id)
                .cloned();
            let mut sector = existing.unwrap_or_else(|| HoneycombSector {
                id: self.alloc_id("sector"),
                city_id: city_id.to_string(),
                coord: HoneycombHexCoord {
                    q: index as i32,
                    r: 1,
                },
                ring: 1,
                label: group.label.trim().to_owned(),
                role: group.role_id.clone(),
                capacity,
                agents: Vec::new(),
            });
            sector.city_id = city_id.to_string();
            sector.coord = HoneycombHexCoord {
                q: index as i32,
                r: 1,
            };
            sector.label = group.label.trim().to_owned();
            sector.role = group.role_id.clone();
            sector.capacity = capacity;
            sector.agents.retain(|agent| agent.role == group.role_id);
            sectors.push(sector);
        }
        let mut used_sector_labels: BTreeSet<String> =
            sectors.iter().map(|sector| sector.label.clone()).collect();
        for mut old in old_sectors {
            if !design
                .worker_groups
                .iter()
                .any(|group| group.role_id == old.role)
                && old
                    .agents
                    .iter()
                    .any(|agent| agent.busy || agent.active_trip_id.is_some())
            {
                if !used_sector_labels.insert(old.label.clone()) {
                    old.label = pick_unique_sector_label(&old.role, &used_sector_labels);
                    used_sector_labels.insert(old.label.clone());
                }
                sectors.push(old);
            }
        }

        // Prepare the entire world separately. A failed SQLite transaction
        // must not publish conflicting sectors or poison the retry cooldown.
        let mut candidate = self.world.clone();
        if let Some(city_mut) = candidate.cities.iter_mut().find(|c| c.id == city_id) {
            let max_mod_ring = modules.iter().map(|module| module.ring).max().unwrap_or(0);
            city_mut.max_ring = max_mod_ring.max(if sectors.is_empty() { 0 } else { 1 });
            city_mut.sectors = sectors;
            city_mut.modules = modules;
            city_mut.edges = edges;
        }
        Self::recompute_world_intercity_layout(&mut candidate);
        candidate.revision = candidate.revision.saturating_add(1);
        self.db.save_world_state(&candidate)?;
        self.world = candidate;
        self.last_remodel_at_ms.insert(city_id.to_string(), now_ms);
        self.last_blueprint_hashes
            .insert(city_id.to_string(), blueprint_fingerprint);
        self.last_structure_hashes
            .insert(city_id.to_string(), structure_hash);
        // Record only successful durable remodels of the actual registered
        // checkout. No proof survives a daemon restart or city reassignment.
        self.scoped_visual_remodeled_paths.remove(city_id);
        if let Some(city) = self.world.cities.iter().find(|city| city.id == city_id) {
            if let Some(identity) = scoped_visual_path_identity(&city.project_path) {
                if inspected_identity.as_ref() == Some(&identity)
                    && scoped_visual_path_identity(&checkout_path.to_string_lossy()).as_ref()
                        == Some(&identity)
                {
                    self.scoped_visual_remodeled_paths
                        .insert(city_id.to_owned(), identity);
                }
            }
        }
        Ok(true)
    }

    fn ensure_sector_for_role(
        &mut self,
        city_id: &str,
        role: &str,
        events: &mut Vec<HoneycombMutationEvent>,
    ) -> Result<String, HiveDbError> {
        let sector_id_existing =
            self.world
                .cities
                .iter()
                .find(|c| c.id == city_id)
                .and_then(|city| {
                    city.sectors
                        .iter()
                        .find(|s| s.role == role && s.agents.len() < usize::from(s.capacity))
                        .map(|s| s.id.clone())
                });

        if let Some(id) = sector_id_existing {
            return Ok(id);
        }

        let used_labels: BTreeSet<String> = self
            .world
            .cities
            .iter()
            .find(|c| c.id == city_id)
            .map(|c| c.sectors.iter().map(|s| s.label.clone()).collect())
            .unwrap_or_default();

        let label = pick_unique_sector_label(role, &used_labels);
        let sector_id = self.alloc_id("sector");
        let coord_q = used_labels.len() as i32;
        let sector = HoneycombSector {
            id: sector_id.clone(),
            city_id: city_id.to_string(),
            coord: HoneycombHexCoord { q: coord_q, r: 1 },
            ring: 1,
            label,
            role: role.to_owned(),
            capacity: self.worker_sector_capacity_limit,
            agents: Vec::new(),
        };

        if let Some(city) = self.world.cities.iter_mut().find(|c| c.id == city_id) {
            city.sectors.push(sector.clone());
            if city.max_ring < 1 {
                city.max_ring = 1;
            }
        }
        events.push(HoneycombMutationEvent::SectorCreate {
            city_id: city_id.to_string(),
            sector,
        });
        Ok(sector_id)
    }

    fn recompute_intercity_layout(&mut self) {
        Self::recompute_world_intercity_layout(&mut self.world);
    }

    fn recompute_world_intercity_layout(world: &mut HoneycombWorldState) {
        // Each project city is an isolated sandbox: never create intercity links.
        world.intercity_links.clear();
        if world.cities.len() <= 1 {
            return;
        }
        let primary_id = world.primary_city_id.clone();
        let primary_city = world.cities.iter().find(|c| c.id == primary_id);
        let primary_outer_r = primary_city.map(city_outer_hex_radius).unwrap_or(0.0);

        let max_ext_outer_r = world
            .cities
            .iter()
            .filter(|c| c.id != primary_id)
            .map(city_outer_hex_radius)
            .fold(0.0_f64, f64::max);

        let ext_count = world.cities.len().saturating_sub(1);
        let min_dist_from_primary = primary_outer_r + max_ext_outer_r + INTERCITY_GAP_PX;
        let min_dist_between_exts = if ext_count >= 2 {
            (max_ext_outer_r * 2.0 + INTERCITY_GAP_PX)
                / (2.0 * (std::f64::consts::PI / (ext_count as f64)).sin())
        } else {
            0.0
        };
        let distance = min_dist_from_primary.max(min_dist_between_exts);
        let mut ext_idx = 0_usize;

        for city in &mut world.cities {
            if city.id == primary_id {
                city.world_center_x = 0.0;
                city.world_center_y = 0.0;
                continue;
            }
            let angle = (ext_idx as f64) * std::f64::consts::TAU / (ext_count.max(1) as f64);
            city.world_center_x = angle.cos() * distance;
            city.world_center_y = angle.sin() * distance;
            ext_idx += 1;
        }
    }

    fn commit_events(
        &mut self,
        events: &[HoneycombMutationEvent],
        now_ms: i64,
    ) -> Result<(), HiveDbError> {
        self.world.revision = self.world.revision.saturating_add(1);
        self.db
            .append_mutation_events(self.world.revision, events, now_ms)?;
        self.db.save_world_state(&self.world)?;
        Ok(())
    }

    fn alloc_id(&self, prefix: &str) -> String {
        // IDs are opaque and global in SQLite, not local role/group names.
        // Preserve old IDs verbatim; new process generations must not restart
        // the numeric sequence and reuse an existing project or event ID.
        loop {
            let id = format!("{prefix}-{}", uuid::Uuid::new_v4().simple());
            let retained = self.world.cities.iter().any(|city| {
                city.id == id
                    || city.sectors.iter().any(|sector| {
                        sector.id == id || sector.agents.iter().any(|agent| agent.id == id)
                    })
                    || city.modules.iter().any(|module| module.id == id)
                    || city.edges.iter().any(|edge| edge.id == id)
            }) || self
                .world
                .active_dispatches
                .iter()
                .any(|dispatch| dispatch.id == id)
                || self.world.intercity_links.iter().any(|link| link.id == id);
            if !retained {
                return id;
            }
        }
    }
}

const CITADEL_HEX_RADIUS: f64 = 48.0;
const CELL_HEX_RADIUS: f64 = 30.0;
const RING_BASE_RADIUS: f64 = 84.0;
const RING_STEP: f64 = 112.0;
const INTERCITY_GAP_PX: f64 = 180.0;

fn select_citadel_exit_face_indices(exits_count: u8) -> &'static [usize] {
    match exits_count.clamp(1, 6) {
        1 => &[0],
        2 => &[0, 3],
        3 => &[0, 2, 4],
        4 => &[0, 1, 3, 4],
        5 => &[0, 1, 2, 3, 4],
        _ => &[0, 1, 2, 3, 4, 5],
    }
}

fn city_ring_expansion(city: &HoneycombCity) -> f64 {
    let sector_count = city.sectors.len();
    if sector_count == 0 {
        return 0.0;
    }
    let exits = if city.has_queen_citadel {
        city.citadel_exits_count.clamp(1, 6)
    } else {
        2
    };
    let face_angles = [
        std::f64::consts::FRAC_PI_6,
        std::f64::consts::FRAC_PI_2,
        5.0 * std::f64::consts::FRAC_PI_6,
        7.0 * std::f64::consts::FRAC_PI_6,
        3.0 * std::f64::consts::FRAC_PI_2,
        11.0 * std::f64::consts::FRAC_PI_6,
    ];
    let mut rays: Vec<f64> = select_citadel_exit_face_indices(exits)
        .iter()
        .map(|&idx| face_angles[idx].rem_euclid(std::f64::consts::TAU))
        .collect();
    rays.sort_by(|a, b| a.total_cmp(b));

    let mut spans = Vec::with_capacity(rays.len().max(1));
    if rays.is_empty() {
        spans.push(std::f64::consts::TAU);
    } else {
        for i in 0..rays.len() {
            let a = rays[i];
            let b = rays[(i + 1) % rays.len()];
            spans.push(if b > a {
                b - a
            } else {
                std::f64::consts::TAU - a + b
            });
        }
    }

    let mut counts = vec![0_usize; spans.len()];
    for _ in 0..sector_count {
        let mut best_idx = 0;
        let mut best_score = -1.0_f64;
        for (p, &span) in spans.iter().enumerate() {
            let score = span / ((counts[p] + 1) as f64);
            if score > best_score {
                best_score = score;
                best_idx = p;
            }
        }
        counts[best_idx] += 1;
    }

    let mut required_radius = 0.0_f64;
    for (p, &count) in counts.iter().enumerate() {
        if count == 0 {
            continue;
        }
        let min_arc_len = (count as f64) * 176.0 + 56.0;
        required_radius = required_radius.max(min_arc_len / spans[p].max(0.2));
    }
    (required_radius - (RING_BASE_RADIUS + RING_STEP)).max(0.0)
}

fn city_outer_hex_radius(city: &HoneycombCity) -> f64 {
    let module_max_ring = city.modules.iter().map(|m| m.ring).max().unwrap_or(0);
    let sector_min_ring = if city.sectors.is_empty() { 0 } else { 1 };
    let max_ring = city.max_ring.max(sector_min_ring).max(module_max_ring);
    let content_radius = if max_ring == 0 {
        CITADEL_HEX_RADIUS + 28.0
    } else {
        let expansion = city_ring_expansion(city);
        RING_BASE_RADIUS + (max_ring as f64) * RING_STEP + expansion + CELL_HEX_RADIUS + 20.0
    };
    content_radius / (std::f64::consts::FRAC_PI_6).cos()
}

/// Maps a delegated role slug (English or Russian) to its [`RelayStage`].
pub fn relay_stage_for_role_slug(role: &str) -> RelayStage {
    let lower = role.trim().to_ascii_lowercase();
    if lower.contains("analyst")
        || lower.contains("reviewer")
        || lower.contains("аналит")
        || lower.contains("ревиз")
    {
        RelayStage::Analysis
    } else if lower.contains("plan")
        || lower.contains("architect")
        || lower.contains("стратег")
        || lower.contains("архитект")
    {
        RelayStage::Strategy
    } else if lower.contains("release")
        || lower.contains("coord")
        || lower.contains("интегр")
        || lower.contains("релиз")
    {
        RelayStage::DecisionCoordination
    } else {
        RelayStage::Execution
    }
}

fn pick_unique_sector_label(role: &str, used: &BTreeSet<String>) -> String {
    let primary = role.replace(['_', '-'], " ");
    if !used.contains(&primary) {
        return primary;
    }
    let mut index = 2usize;
    loop {
        let candidate = format!("{primary} {index}");
        if !used.contains(&candidate) {
            return candidate;
        }
        index += 1;
    }
}

fn compute_citadel_exits(city: &HoneycombCity) -> u8 {
    let total_agents: usize = city.sectors.iter().map(|s| s.agents.len()).sum();
    let exits = total_agents.div_ceil(2);
    (exits as u8).clamp(HONEYCOMB_MIN_CITADEL_EXITS, HONEYCOMB_MAX_CITADEL_EXITS)
}

fn collect_desired_projects(watched_repositories: &[String]) -> Vec<(String, String, String)> {
    let mut out = Vec::new();
    let mut seen_paths: Vec<String> = Vec::new();
    for repo in watched_repositories {
        let trimmed = repo.trim();
        if trimmed.is_empty()
            || seen_paths
                .iter()
                .any(|existing| crate::settings::paths_refer_to_same_repo(existing, trimmed))
        {
            continue;
        }
        seen_paths.push(trimmed.to_string());
        let id = format!("city-repo-{}", out.len());
        out.push((
            id,
            project_name_from_path(trimmed, "Project"),
            trimmed.to_owned(),
        ));
    }
    if out.is_empty() {
        out.push(("city-0".to_string(), "Hive".to_string(), String::new()));
    }
    out
}

fn project_name_from_path(raw: &str, fallback: &str) -> String {
    Path::new(raw.trim())
        .file_name()
        .and_then(|s| s.to_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(fallback)
        .to_string()
}

fn module_path_owns_file(file_path: &str, module_path: &str) -> bool {
    let normalized_module = module_path.replace('\\', "/");
    let module_root = normalized_module.trim_matches('/');
    if module_root.is_empty() || module_root == "." {
        return true;
    }
    file_path == module_root
        || file_path
            .strip_prefix(module_root)
            .is_some_and(|suffix| suffix.starts_with('/'))
}

fn init_zero_world(watched_repositories: &[String]) -> HoneycombWorldState {
    let projects = collect_desired_projects(watched_repositories);
    let mut cities = Vec::new();
    let mut primary_city_id = String::new();

    for (idx, (id, name, project_path)) in projects.into_iter().enumerate() {
        let is_primary = idx == 0;
        if is_primary {
            primary_city_id = id.clone();
        }
        cities.push(HoneycombCity {
            id,
            project_path,
            project_name: name,
            is_primary,
            has_queen_citadel: true,
            queen_working: false,
            citadel_exits_count: 1,
            world_center_x: 0.0,
            world_center_y: 0.0,
            max_ring: 0,
            sectors: Vec::new(),
            modules: Vec::new(),
            edges: Vec::new(),
        });
    }

    HoneycombWorldState {
        schema_version: HONEYCOMB_WORLD_SCHEMA_VERSION,
        paused: true,
        queen_working: false,
        primary_city_id,
        cities,
        intercity_links: Vec::new(),
        active_dispatches: Vec::new(),
        revision: 1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn logical_cities_keep_identity_across_rename_order_and_restart() {
        let root = tempfile::tempdir().expect("tempdir");
        let path = root.path().join("hive.db");
        let mut engine =
            HoneycombEngine::open_logical_world(HiveDatabase::open(&path).expect("db"))
                .expect("open");
        let initial = vec![
            ("local".into(), "Personal".into()),
            ("p2".into(), "Work".into()),
        ];
        engine.sync_logical_projects(&initial).expect("sync");
        engine.set_active_mode(true, false, true).expect("active");
        engine
            .dispatch_relay_step_in_city(
                "city-logical-p2",
                RelayStage::Analysis,
                "Review",
                None,
                1000,
            )
            .expect("agent");
        engine.set_active_mode(false, false, false).expect("park");
        let changed = vec![
            ("p2".into(), "Renamed".into()),
            ("local".into(), "Personal".into()),
        ];
        engine
            .sync_logical_projects(&changed)
            .expect("rename and reorder");
        assert_eq!(engine.world().primary_city_id, "city-logical-p2");
        assert_eq!(engine.world().cities[0].project_name, "Renamed");
        assert!(engine.has_agent_in_city("city-logical-p2", "analyst", "Review"));
        assert!(engine
            .world()
            .cities
            .iter()
            .all(|c| c.project_path.is_empty()));
        let rev = engine.world().revision;
        engine.sync_logical_projects(&changed).expect("unchanged");
        assert_eq!(engine.world().revision, rev);
        assert!(engine
            .sync_logical_projects(&[("p2".into(), "A".into()), ("p2".into(), "B".into())])
            .is_err());
        drop(engine);
        let reopened = HoneycombEngine::open_logical_world(HiveDatabase::open(&path).expect("db"))
            .expect("reopen");
        assert_eq!(reopened.world().cities.len(), 2);
        assert!(reopened.has_agent_in_city("city-logical-p2", "analyst", "Review"));
        assert_eq!(reopened.world().cities[0].project_name, "Renamed");
        assert!(!reopened.world().queen_working);
    }

    #[test]
    fn module_file_ownership_uses_path_segment_boundaries() {
        assert!(module_path_owns_file("docs/README.md", "docs"));
        assert!(module_path_owns_file("docs", "docs/"));
        assert!(!module_path_owns_file("docs-old/README.md", "docs"));
        assert!(module_path_owns_file("app/src/Main.kt", "."));
    }

    #[test]
    fn zero_start_creates_only_single_queen_citadel_in_primary_city() {
        let db = HiveDatabase::open_in_memory().expect("in-memory db");
        let engine = HoneycombEngine::open(
            db,
            &[
                "C:/Projects/CodexGUI".to_string(),
                "C:/Projects/MemPulse".to_string(),
            ],
        )
        .expect("open engine");

        let world = engine.world();
        assert_eq!(world.cities.len(), 2);
        assert!(world.cities[0].has_queen_citadel);
        assert_eq!(world.cities[0].project_name, "CodexGUI");
        assert!(world.cities[1].has_queen_citadel);
        assert!(world.intercity_links.is_empty());
        assert!(world.cities[0].sectors.is_empty());
        assert!(world.active_dispatches.is_empty());
    }

    #[test]
    fn stale_agents_are_retired_together_with_their_context() {
        let db = HiveDatabase::open_in_memory().expect("in-memory db");
        let mut engine = HoneycombEngine::open(db, &[]).expect("open");
        engine.set_active_mode(true, false, true).expect("active");

        engine
            .dispatch_relay_step(RelayStage::Execution, "индексация", None, 1_000)
            .expect("exec spawn");
        engine
            .dispatch_relay_step(RelayStage::Execution, "другая тема", None, 2_000)
            .expect("second spawn");

        // Активен только агент с темой «индексация» — второй устарел.
        let keep = vec![(
            RelayStage::Execution.role().to_string(),
            "индексация".to_string(),
        )];
        let stale = engine.stale_agent_ids(&keep);
        assert_eq!(stale.len(), 1);

        let events = engine
            .retire_agent(&stale[0], 3_000)
            .expect("retire stale agent");
        assert!(events
            .iter()
            .any(|event| matches!(event, HoneycombMutationEvent::AgentRetire { .. })));
        let agents = engine
            .world()
            .cities
            .iter()
            .flat_map(|city| city.sectors.iter())
            .flat_map(|sector| sector.agents.iter())
            .cloned()
            .collect::<Vec<_>>();
        assert_eq!(agents.len(), 1);
        assert_eq!(agents[0].topic, "индексация");
        // Пустой сектор удалён вместе с агентом, не остаётся висеть.
        assert!(engine
            .world()
            .cities
            .iter()
            .all(|city| city.sectors.iter().all(|sector| !sector.agents.is_empty())));
        // Маршруты устаревшего агента тоже убраны.
        assert!(engine
            .world()
            .active_dispatches
            .iter()
            .all(|dispatch| dispatch.agent_id != stale[0]));
    }

    #[test]
    fn relay_pipeline_enforces_homogeneous_sectors_and_parks_on_pause() {
        let db = HiveDatabase::open_in_memory().expect("in-memory db");
        let mut engine = HoneycombEngine::open(db, &[]).expect("open");
        engine.set_active_mode(true, false, true).expect("active");

        engine
            .dispatch_relay_step(RelayStage::Execution, "индексация", None, 1_000)
            .expect("exec");
        engine
            .dispatch_relay_step(RelayStage::Analysis, "отчёт-1", None, 2_000)
            .expect("analysis");
        assert_eq!(engine.world().cities[0].sectors.len(), 2);
        assert_eq!(engine.world().active_dispatches.len(), 2);

        // Pausing must clear active dispatches (vehicles parked in homes)
        // and force incremental delta readers to resync the paused state.
        let rev_before_pause = engine.world().revision;
        engine.set_active_mode(false, false, false).expect("pause");
        assert!(engine.world().paused);
        assert!(engine.world().active_dispatches.is_empty());
        let delta = engine
            .database()
            .read_delta_since(rev_before_pause, 256)
            .expect("delta");
        assert!(delta.requires_full_resync);
    }

    #[test]
    fn restart_discards_process_local_trip_deadlines_and_parks_agents() {
        let directory = tempfile::tempdir().expect("temp directory");
        let db_path = directory.path().join("hive.db");
        {
            let db = HiveDatabase::open(&db_path).expect("database");
            let mut engine = HoneycombEngine::open(db, &[]).expect("engine");
            engine
                .set_active_mode(true, false, true)
                .expect("activate hive");
            engine
                .dispatch_relay_step(RelayStage::Execution, "documentation research", None, 1_000)
                .expect("dispatch");
            assert_eq!(engine.world().active_dispatches.len(), 1);
        }

        let db = HiveDatabase::open(&db_path).expect("reopen database");
        let engine = HoneycombEngine::open(db, &[]).expect("restart");
        assert!(engine.world().active_dispatches.is_empty());
        assert!(engine.world().cities[0]
            .sectors
            .iter()
            .flat_map(|sector| &sector.agents)
            .all(|agent| !agent.busy && agent.active_trip_id.is_none()));
    }

    #[test]
    fn intercity_layout_keeps_gap_between_large_city_fences() {
        let db = HiveDatabase::open_in_memory().expect("in-memory db");
        let mut engine = HoneycombEngine::open(
            db,
            &[
                "C:/Projects/Primary".to_string(),
                "C:/Projects/Secondary".to_string(),
            ],
        )
        .expect("open engine");

        for city in &mut engine.world.cities {
            city.max_ring = 4;
        }
        engine.recompute_intercity_layout();

        let primary = &engine.world().cities[0];
        let secondary = &engine.world().cities[1];
        let dist = (secondary.world_center_x - primary.world_center_x)
            .hypot(secondary.world_center_y - primary.world_center_y);
        let min_non_overlapping = city_outer_hex_radius(primary) + city_outer_hex_radius(secondary);
        assert!(
            dist >= min_non_overlapping + INTERCITY_GAP_PX - 1e-6,
            "cities overlap: dist={dist}, sum_radii={min_non_overlapping}"
        );
    }

    #[test]
    fn sync_projects_keeps_first_project_primary_without_duplicates() {
        let db = HiveDatabase::open_in_memory().expect("in-memory db");
        let mut engine =
            HoneycombEngine::open(db, &[r"C:\github\EvoHime".to_string()]).expect("open engine");
        assert_eq!(engine.world().cities.len(), 1);
        assert_eq!(engine.world().cities[0].id, "city-repo-0");
        assert_eq!(engine.world().cities[0].project_name, "EvoHime");
        assert_eq!(engine.world().cities[0].project_path, r"C:\github\EvoHime");
        assert!(engine.world().cities[0].has_queen_citadel);

        engine
            .sync_projects(&[
                r"C:\github\EvoHime\".to_string(),
                r"C:\github\OtherRepo".to_string(),
                r"C:\github\OtherRepo".to_string(),
            ])
            .expect("sync projects");
        assert_eq!(engine.world().cities.len(), 2);
        assert_eq!(engine.world().cities[0].id, "city-repo-0");
        assert_eq!(engine.world().cities[1].id, "city-repo-1");
        assert_eq!(engine.world().cities[1].project_name, "OtherRepo");
        assert_eq!(
            engine.world().cities[1].project_path,
            r"C:\github\OtherRepo"
        );
    }

    #[test]
    fn repeated_dispatch_for_same_agent_keeps_single_vehicle() {
        let db = HiveDatabase::open_in_memory().expect("in-memory db");
        let mut engine = HoneycombEngine::open(db, &[]).expect("open");
        engine.set_active_mode(true, false, true).expect("active");

        engine
            .dispatch_relay_step(RelayStage::Execution, "индексация", None, 1_000)
            .expect("first dispatch");
        engine
            .dispatch_relay_step(RelayStage::Execution, "индексация", None, 2_000)
            .expect("second dispatch");
        engine
            .dispatch_relay_step(RelayStage::Execution, "индексация", None, 3_000)
            .expect("third dispatch");

        assert_eq!(engine.world().cities[0].sectors.len(), 1);
        assert_eq!(engine.world().cities[0].sectors[0].agents.len(), 1);
        assert_eq!(engine.world().active_dispatches.len(), 1);
    }

    #[test]
    fn delegated_trip_waits_for_travel_time_and_pauses_when_hive_paused() {
        let db = HiveDatabase::open_in_memory().expect("in-memory db");
        let mut engine = HoneycombEngine::open(db, &[]).expect("open");
        let initial = engine
            .dispatch_for_delegation("researcher", "план-1", 5_000)
            .expect("dispatch");
        assert!(!initial.arrived);
        assert!(initial.eta_ms >= 1_200);

        let mid = engine.poll_trip_arrival(&initial.trip_id, 5_500);
        assert!(!mid.arrived);
        assert!(mid.eta_ms < initial.eta_ms);

        // Pausing shifts arrival deadline forward so paused time does not count as travel.
        engine.set_active_mode(false, false, false).expect("pause");
        let paused = engine.poll_trip_arrival(&initial.trip_id, 6_000);
        assert!(!paused.arrived);
        engine.set_active_mode(true, false, true).expect("resume");
        engine.sync_pause_clock(10_000);

        let resumed_early = engine.poll_trip_arrival(&initial.trip_id, 11_000);
        assert!(!resumed_early.arrived);

        let done = engine.poll_trip_arrival(&initial.trip_id, 60_000);
        assert!(done.arrived);
        assert_eq!(done.eta_ms, 0);
        assert!(engine.world().active_dispatches.is_empty());
    }

    #[test]
    fn arrived_trip_publishes_vehicle_arrived_delta_event() {
        let db = HiveDatabase::open_in_memory().expect("in-memory db");
        let mut engine = HoneycombEngine::open(db, &[]).expect("open");
        let initial = engine
            .dispatch_for_delegation("researcher", "план-1", 5_000)
            .expect("dispatch");
        let revision_after_dispatch = engine.world().revision;
        let _ = engine.poll_trip_arrival(&initial.trip_id, 60_000);
        assert!(engine.world().active_dispatches.is_empty());

        // The delta stream must remove a finished one-shot trip, otherwise the
        // renderer keeps the car on the roads until a full resync.
        let delta = engine
            .database()
            .read_delta_since(revision_after_dispatch, 256)
            .expect("delta");
        assert!(!delta.requires_full_resync);
        assert!(delta.events.iter().any(
            |event| matches!(event, HoneycombMutationEvent::PulseArrived { dispatch_id } if dispatch_id == &initial.trip_id)
        ));
    }

    #[test]
    fn delegation_round_trip_drives_outbound_and_return_with_matching_role() {
        let db = HiveDatabase::open_in_memory().expect("in-memory db");
        let mut engine = HoneycombEngine::open(db, &[]).expect("open");

        let outbound = engine
            .dispatch_for_delegation("researcher", "Исследователь Марк", 1_000)
            .expect("outbound");
        assert!(!outbound.arrived);
        assert_eq!(engine.world().active_dispatches.len(), 1);
        let out_dispatch = &engine.world().active_dispatches[0];
        assert_eq!(out_dispatch.role, "researcher");
        assert_eq!(out_dispatch.pulse_kind, HoneycombPulseKind::Task);
        assert_eq!(out_dispatch.from_node_id, "city-0:citadel");
        let sector_id = out_dispatch.to_node_id.clone();

        let arrived = engine.poll_trip_arrival(&outbound.trip_id, 60_000);
        assert!(arrived.arrived);
        assert!(engine.world().active_dispatches.is_empty());

        let ret = engine
            .complete_delegation("researcher", "Исследователь Марк", 61_000)
            .expect("return trip");
        assert!(!ret.arrived);
        assert_eq!(engine.world().active_dispatches.len(), 1);
        let ret_dispatch = &engine.world().active_dispatches[0];
        assert_eq!(ret_dispatch.role, "researcher");
        assert_eq!(ret_dispatch.pulse_kind, HoneycombPulseKind::Report);
        assert_eq!(ret_dispatch.from_node_id, sector_id);
        assert_eq!(ret_dispatch.to_node_id, "city-0:citadel");

        let ret_done = engine.poll_trip_arrival(&ret.trip_id, 120_000);
        assert!(ret_done.arrived);
        assert!(engine.world().active_dispatches.is_empty());
        let agent = &engine.world().cities[0].sectors[0].agents[0];
        assert!(!agent.busy);
        assert!(agent.active_trip_id.is_none());
    }

    #[test]
    fn file_access_round_trip_gates_arrival_until_car_returns() {
        let db = HiveDatabase::open_in_memory().expect("in-memory db");
        let mut engine = HoneycombEngine::open(db, &[]).expect("open");
        engine.set_active_mode(true, false, true).expect("active");

        let outbound = engine
            .dispatch_for_delegation("researcher", "Исследователь Марк", 1_000)
            .expect("outbound");
        let arrived = engine.poll_trip_arrival(&outbound.trip_id, 60_000);
        assert!(arrived.arrived);

        // Модуль для маршрута выбирает AI blueprint; одного сканирования недостаточно.
        let checkout_root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .and_then(std::path::Path::parent)
            .expect("workspace root");
        let blueprint = crate::city_map::parse_hive_city_blueprint(
            r#"<hive_city_blueprint>{"schema_version":2,"modules":[{"path":"crates/evohime-hive","name":"Hive Runtime","kind":"runtime_service","sector_id":"runtime","language":"rust"}],"sectors":[{"id":"runtime","label":"Runtime","accent_hue":210}],"worker_groups":[{"role_id":"researcher","label":"Исследователи","objective":"Исследовать проект","module_paths":["crates/evohime-hive"],"capacity":4}],"edges":[]}</hive_city_blueprint>"#,
        )
        .expect("parse AI blueprint");
        engine
            .remodel_city_from_checkout_with_blueprint(
                "city-0",
                checkout_root,
                61_000,
                Some(&blueprint),
            )
            .expect("remodel");
        assert!(!engine.world().cities[0].modules.is_empty());

        let trip = engine
            .dispatch_file_access(
                "researcher",
                "Исследователь Марк",
                "crates/evohime-hive/src/lib.rs",
                "read",
                62_000,
            )
            .expect("file access dispatch");
        assert!(!trip.arrived);
        assert_eq!(engine.world().active_dispatches.len(), 1);
        let dispatch = &engine.world().active_dispatches[0];
        assert_eq!(dispatch.pulse_kind, HoneycombPulseKind::FileAccess);
        assert_eq!(
            dispatch.file_path.as_deref(),
            Some("crates/evohime-hive/src/lib.rs")
        );
        // Личная машина: прежних dispatch того же агента больше нет.
        assert!(engine
            .world()
            .active_dispatches
            .iter()
            .all(|d| d.id == trip.trip_id));

        // До истечения ETA файл «не прочитан» (поездка не завершена).
        let mid = engine.poll_trip_arrival(&trip.trip_id, 63_000);
        assert!(!mid.arrived);

        let done = engine.poll_trip_arrival(&trip.trip_id, 120_000);
        assert!(done.arrived);
        assert!(engine.world().active_dispatches.is_empty());
    }

    fn survey_fixture_blueprint() -> HiveCityBlueprint {
        crate::city_map::parse_hive_city_blueprint(
            r#"<hive_city_blueprint>{"schema_version":2,"modules":[{"path":"src","name":"Source","kind":"code","sector_id":"source","language":"rust"}],"sectors":[{"id":"source","label":"Source","accent_hue":180}],"worker_groups":[{"role_id":"researcher","label":"Researchers","objective":"Inspect source","module_paths":["src"],"capacity":2}],"edges":[]}</hive_city_blueprint>"#,
        )
        .expect("valid common survey blueprint")
    }

    #[test]
    fn reopened_world_keeps_legacy_sector_ids_and_builds_same_role_in_other_project() {
        let root = tempfile::tempdir().expect("db fixture");
        let path = root.path().join("hive.db");
        let checkout_a = tempfile::tempdir().expect("project a");
        let checkout_b = tempfile::tempdir().expect("project b");
        for checkout in [&checkout_a, &checkout_b] {
            std::fs::create_dir_all(checkout.path().join("src")).expect("module");
            std::fs::write(checkout.path().join("src/lib.rs"), "pub fn example() {}\n")
                .expect("file");
        }
        let projects = vec![
            ("a".into(), "Project A".into()),
            ("b".into(), "Project B".into()),
        ];
        let mut engine =
            HoneycombEngine::open_logical_world(HiveDatabase::open(&path).expect("db"))
                .expect("open");
        engine.sync_logical_projects(&projects).expect("projects");
        let blueprint = survey_fixture_blueprint();
        engine
            .remodel_city_from_checkout_with_blueprint(
                "city-logical-a",
                checkout_a.path(),
                1_000,
                Some(&blueprint),
            )
            .expect("survey a");
        // Persist the exact legacy format produced by the pre-fix allocator.
        // No agents exist yet, so the sector has no dependent foreign keys.
        engine.world.cities[0].sectors[0].id = "sector-1".into();
        engine
            .db
            .save_world_state(&engine.world)
            .expect("legacy whole world");
        drop(engine);

        let mut engine =
            HoneycombEngine::open_logical_world(HiveDatabase::open(&path).expect("db"))
                .expect("reopen");
        assert_eq!(engine.world.cities[0].sectors[0].id, "sector-1");
        assert!(engine
            .remodel_city_from_checkout_with_blueprint(
                "city-logical-b",
                checkout_b.path(),
                2_000,
                Some(&blueprint),
            )
            .expect("survey b after restart"));
        let b_id = engine.world.cities[1].sectors[0].id.clone();
        assert_ne!(b_id, "sector-1");
        assert!(b_id.starts_with("sector-"));
        assert_eq!(engine.world.cities[0].sectors[0].id, "sector-1");
        assert_eq!(engine.world.cities[0].sectors[0].role, "researcher");
        assert_eq!(engine.world.cities[1].sectors[0].role, "researcher");
        let a_modules = serde_json::to_value(&engine.world.cities[0].modules).expect("modules");
        let mut revised = blueprint.clone();
        revised.worker_groups[0].label = "Updated researchers".into();
        assert!(engine
            .remodel_city_from_checkout_with_blueprint(
                "city-logical-b",
                checkout_b.path(),
                2_001,
                Some(&revised),
            )
            .expect("re-survey changed group"));
        assert_eq!(engine.world.cities[1].sectors[0].id, b_id);
        assert_eq!(engine.world.cities[0].sectors[0].id, "sector-1");
        assert_eq!(
            serde_json::to_value(&engine.world.cities[0].modules).expect("a remains"),
            a_modules
        );
        drop(engine);
        let reopened = HoneycombEngine::open_logical_world(HiveDatabase::open(&path).expect("db"))
            .expect("reopen final");
        assert_eq!(reopened.world.cities[0].sectors[0].id, "sector-1");
        assert_eq!(reopened.world.cities[1].sectors[0].id, b_id);
        assert_eq!(
            reopened.world.cities[1].sectors[0].label,
            "Updated researchers"
        );
    }

    #[test]
    fn scoped_visual_routes_distinguish_same_role_and_topic_across_projects() {
        let root = tempfile::tempdir().expect("project checkout");
        std::fs::create_dir_all(root.path().join("src")).expect("module");
        std::fs::write(root.path().join("src/lib.rs"), "pub fn example() {}\n").expect("file");
        let mut engine =
            HoneycombEngine::open_logical_world(HiveDatabase::open_in_memory().expect("db"))
                .expect("open");
        engine
            .sync_logical_projects(&[
                ("a".into(), "Project A".into()),
                ("b".into(), "Project B".into()),
            ])
            .expect("projects");
        let blueprint = survey_fixture_blueprint();
        for city_id in ["city-logical-a", "city-logical-b"] {
            engine
                .remodel_city_from_checkout_with_blueprint(
                    city_id,
                    root.path(),
                    1_000,
                    Some(&blueprint),
                )
                .expect("survey");
        }
        let task_a = "parent:role-researcher-11111111-1111-4111-8111-111111111111";
        let task_b = "parent:role-researcher-22222222-2222-4222-8222-222222222222";
        let first = engine
            .dispatch_scoped_delegation(
                "a",
                "city-logical-a",
                task_a,
                "researcher",
                "Same topic",
                2_000,
            )
            .expect("a");
        let second = engine
            .dispatch_scoped_delegation(
                "b",
                "city-logical-b",
                task_b,
                "researcher",
                "Same topic",
                2_001,
            )
            .expect("b");
        assert_eq!(first.agent_id, task_a);
        assert_eq!(second.agent_id, task_b);
        assert!(engine
            .world
            .active_dispatches
            .iter()
            .any(|d| d.agent_id == task_a && d.city_id == "city-logical-a"));
        assert!(engine
            .world
            .active_dispatches
            .iter()
            .any(|d| d.agent_id == task_b && d.city_id == "city-logical-b"));
        let first_id = first.trip_id;
        let wrong = engine
            .dispatch_scoped_file_access(
                "a",
                "city-logical-a",
                task_b,
                "researcher",
                "src/lib.rs",
                "read",
                2_002,
            )
            .expect("wrong scope");
        assert!(wrong.trip_id.is_empty());
        let wrong_project = engine
            .complete_scoped_delegation("a", "city-logical-b", task_b, "researcher", 2_003)
            .expect("wrong project");
        assert!(wrong_project.trip_id.is_empty());
        let duplicate = engine
            .dispatch_scoped_delegation(
                "b",
                "city-logical-b",
                task_b,
                "researcher",
                "Same topic",
                2_004,
            )
            .expect("duplicate");
        assert!(duplicate.trip_id.is_empty());
        let revision = engine.world.revision;
        for (path, kind) in [
            (r"C:\Private\secret", "read"),
            ("../secret", "read"),
            ("src/.. /secret", "read"),
            ("src/lib.rs", "invalid"),
        ] {
            assert!(engine
                .dispatch_scoped_file_access(
                    "b",
                    "city-logical-b",
                    task_b,
                    "researcher",
                    path,
                    kind,
                    2_005
                )
                .expect("rejected path")
                .trip_id
                .is_empty());
            assert_eq!(engine.world.revision, revision);
            assert!(engine
                .world
                .active_dispatches
                .iter()
                .any(|d| d.id == second.trip_id));
        }
        let file = engine
            .dispatch_scoped_file_access(
                "b",
                "city-logical-b",
                task_b,
                "researcher",
                r".\src\lib.rs",
                "read",
                2_005,
            )
            .expect("b file");
        assert_eq!(file.agent_id, task_b);
        let route = engine
            .world
            .active_dispatches
            .iter()
            .find(|d| d.id == file.trip_id)
            .expect("route");
        assert_eq!(route.city_id, "city-logical-b");
        assert!(route.to_node_id.starts_with("city-logical-b:mod:"));
        assert_eq!(route.file_path.as_deref(), Some("src/lib.rs"));
        assert!(engine
            .world
            .active_dispatches
            .iter()
            .any(|d| d.id == first_id && d.agent_id == task_a));
        let returned = engine
            .complete_scoped_delegation("b", "city-logical-b", task_b, "researcher", 2_006)
            .expect("return");
        assert_eq!(returned.agent_id, task_b);
        let late = engine
            .dispatch_scoped_file_access(
                "b",
                "city-logical-b",
                task_b,
                "researcher",
                "src/lib.rs",
                "read",
                2_007,
            )
            .expect("late");
        assert!(late.trip_id.is_empty());
        assert!(engine
            .world
            .active_dispatches
            .iter()
            .any(|d| d.id == returned.trip_id));
        assert!(engine.scoped_visual_agents.contains_key(task_b));
        assert!(engine
            .complete_scoped_delegation("b", "city-logical-b", task_b, "researcher", 2_007)
            .expect("late completion")
            .trip_id
            .is_empty());
        assert!(engine.poll_trip_arrival(&returned.trip_id, 22_007).arrived);
        assert!(!engine.scoped_visual_agents.contains_key(task_b));
        assert!(!engine.scoped_visual_returns.contains_key(task_b));
        let malformed = engine
            .dispatch_scoped_delegation(
                "b",
                "city-logical-b",
                "bad-task",
                "researcher",
                "Same topic",
                2_008,
            )
            .expect("malformed");
        assert!(malformed.trip_id.is_empty());
        // Completing a modern binding does not turn its node into a legacy
        // worker addressable by a human-readable topic.
        assert!(engine
            .complete_delegation("researcher", "Same topic", 2_009)
            .expect("legacy return")
            .trip_id
            .is_empty());
        assert!(engine
            .dispatch_file_access("researcher", "Same topic", "src/lib.rs", "read", 2_010)
            .expect("legacy file")
            .trip_id
            .is_empty());
        engine.retire_agent(task_b, 2_011).expect("retire");
        assert!(engine
            .dispatch_scoped_delegation(
                "a",
                "city-logical-a",
                task_b,
                "researcher",
                "Same topic",
                2_012
            )
            .expect("wrong project replay")
            .trip_id
            .is_empty());
        assert!(engine
            .dispatch_scoped_delegation(
                "b",
                "city-logical-b",
                task_b,
                "researcher",
                "Same topic",
                2_013
            )
            .expect("same project replay")
            .trip_id
            .is_empty());
        assert!(!engine
            .world
            .cities
            .iter()
            .flat_map(|city| city.sectors.iter())
            .flat_map(|sector| sector.agents.iter())
            .any(|agent| agent.id == task_b));
    }

    #[test]
    fn scoped_visual_binding_is_not_recreated_from_persisted_task_nodes() {
        let root = tempfile::tempdir().expect("db fixture");
        let path = root.path().join("hive.db");
        let mut engine =
            HoneycombEngine::open_logical_world(HiveDatabase::open(&path).expect("db"))
                .expect("open");
        engine
            .sync_logical_projects(&[("a".into(), "A".into())])
            .expect("project");
        let task = "parent:role-researcher-33333333-3333-4333-8333-333333333333";
        let dispatched = engine
            .dispatch_scoped_delegation(
                "a",
                "city-logical-a",
                task,
                "researcher",
                "Same topic",
                1_000,
            )
            .expect("dispatch");
        assert_eq!(dispatched.agent_id, task);
        drop(engine);
        let mut engine =
            HoneycombEngine::open_logical_world(HiveDatabase::open(&path).expect("db"))
                .expect("reopen");
        assert!(engine.world.cities[0]
            .sectors
            .iter()
            .flat_map(|sector| sector.agents.iter())
            .any(|agent| agent.id == task));
        assert!(engine
            .complete_scoped_delegation("a", "city-logical-a", task, "researcher", 2_000)
            .expect("late")
            .trip_id
            .is_empty());
        assert!(engine
            .dispatch_scoped_delegation(
                "a",
                "city-logical-a",
                task,
                "researcher",
                "Same topic",
                2_001
            )
            .expect("replay")
            .trip_id
            .is_empty());
        assert!(engine.world.active_dispatches.is_empty());
        assert!(engine
            .dispatch_file_access("researcher", "Same topic", "src/lib.rs", "read", 2_002)
            .expect("legacy late file")
            .trip_id
            .is_empty());
        assert!(engine
            .complete_delegation("researcher", "Same topic", 2_003)
            .expect("legacy late return")
            .trip_id
            .is_empty());
        assert!(engine.world.active_dispatches.is_empty());
    }

    #[test]
    fn scoped_retirement_uses_exact_city_and_task_and_keeps_real_trip() {
        let mut engine =
            HoneycombEngine::open_logical_world(HiveDatabase::open_in_memory().expect("db"))
                .expect("open");
        engine
            .sync_logical_projects(&[("a".into(), "A".into()), ("b".into(), "B".into())])
            .expect("projects");
        let a = "parent:role-researcher-55555555-5555-4555-8555-555555555555";
        let b = "parent:role-researcher-66666666-6666-4666-8666-666666666666";
        let a_trip = engine
            .dispatch_scoped_delegation("a", "city-logical-a", a, "researcher", "Same", 1_000)
            .expect("a");
        let b_trip = engine
            .dispatch_scoped_delegation("b", "city-logical-b", b, "researcher", "Same", 1_001)
            .expect("b");
        let now = 1_001 + AGENT_IDLE_RETIRE_TTL_MS;
        let empty = BTreeSet::new();
        // An actual trip must not be retired just because the activity
        // snapshot briefly misses the corresponding child.
        assert!(engine
            .stale_scoped_idle_agent_ids(&empty, now, AGENT_IDLE_RETIRE_TTL_MS)
            .expect("active trips")
            .is_empty());
        assert!(engine
            .world
            .cities
            .iter()
            .flat_map(|city| city.sectors.iter())
            .flat_map(|sector| sector.agents.iter())
            .filter(|agent| agent.id == a || agent.id == b)
            .all(|agent| agent.busy));
        assert!(engine.poll_trip_arrival(&a_trip.trip_id, now + 1).arrived);
        assert!(engine.poll_trip_arrival(&b_trip.trip_id, now + 1).arrived);
        let mut keep = BTreeSet::new();
        keep.insert(("city-logical-b".to_owned(), b.to_owned()));
        // Wrong city does not keep A; identical role/topic also cannot keep A.
        keep.insert(("city-logical-b".to_owned(), a.to_owned()));
        let later = now + AGENT_IDLE_RETIRE_TTL_MS + 2;
        assert_eq!(
            engine
                .stale_scoped_idle_agent_ids(&keep, later, AGENT_IDLE_RETIRE_TTL_MS)
                .expect("scoped idle"),
            vec![a.to_owned()]
        );
        assert!(engine
            .stale_idle_agent_ids(&[], later, AGENT_IDLE_RETIRE_TTL_MS)
            .is_empty());
        let durable = engine
            .db
            .load_world_state(true, false, Vec::new())
            .expect("durable parked state");
        let a_node = durable
            .cities
            .iter()
            .flat_map(|city| city.sectors.iter())
            .flat_map(|sector| sector.agents.iter())
            .find(|agent| agent.id == a)
            .expect("a node");
        let b_node = durable
            .cities
            .iter()
            .flat_map(|city| city.sectors.iter())
            .flat_map(|sector| sector.agents.iter())
            .find(|agent| agent.id == b)
            .expect("b node");
        assert!(!a_node.busy && a_node.active_trip_id.is_none());
        assert!(b_node.busy);
    }

    #[test]
    fn scoped_project_reorder_and_removal_quarantine_old_visual_nodes_atomically() {
        let root = tempfile::tempdir().expect("db fixture");
        let a = tempfile::tempdir().expect("project a");
        let b = tempfile::tempdir().expect("project b");
        let a_path = a.path().to_str().expect("a path").to_owned();
        let b_path = b.path().to_str().expect("b path").to_owned();
        let db_path = root.path().join("hive.db");
        let mut engine = HoneycombEngine::open(
            HiveDatabase::open(&db_path).expect("db"),
            &[a_path.clone(), b_path.clone()],
        )
        .expect("open");
        let a_city = engine.world.cities[0].id.clone();
        let b_city = engine.world.cities[1].id.clone();
        let task_a = "parent:role-researcher-99999999-9999-4999-8999-999999999999";
        let task_b = "parent:role-researcher-aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
        let task_c = "parent:role-researcher-bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";
        let trip_a = engine
            .dispatch_scoped_delegation("a", &a_city, task_a, "researcher", "Same", 1_000)
            .expect("a");
        let trip_b = engine
            .dispatch_scoped_delegation("b", &b_city, task_b, "researcher", "Same", 1_001)
            .expect("b");
        assert_eq!(trip_a.agent_id, task_a);
        assert_eq!(trip_b.agent_id, task_b);
        let legacy = engine
            .dispatch_for_delegation("researcher", "Same", 1_002)
            .expect("legacy");
        assert!(!legacy.agent_id.is_empty() && legacy.agent_id != task_a);

        let equivalent_spelling = a.path().join(".").to_string_lossy().into_owned();
        engine
            .sync_desired_projects(vec![
                (a_city.clone(), "A".into(), equivalent_spelling),
                (b_city.clone(), "B".into(), b_path.clone()),
            ])
            .expect("equivalent directory spelling");
        assert!(engine
            .scoped_visual_location("a", &a_city, task_a, "researcher")
            .is_some());
        assert!(engine
            .world
            .active_dispatches
            .iter()
            .any(|d| d.id == trip_a.trip_id));
        let before = engine.world.clone();
        let bindings = engine.scoped_visual_agents.clone();
        let arrivals = engine.trip_arrivals_ms.clone();
        let seen = engine.scoped_visual_seen_tasks.clone();
        let conn = rusqlite::Connection::open(&db_path).expect("isolated test db");
        conn.execute_batch(
            "CREATE TRIGGER reject_scoped_remap BEFORE DELETE ON hive_agents
             BEGIN SELECT RAISE(ABORT, 'fixture remap failure'); END;",
        )
        .expect("failure");
        assert!(engine
            .sync_projects(&[b_path.clone(), a_path.clone()])
            .is_err());
        assert_eq!(engine.world, before);
        assert_eq!(engine.scoped_visual_agents, bindings);
        assert_eq!(engine.trip_arrivals_ms, arrivals);
        assert_eq!(engine.scoped_visual_seen_tasks, seen);
        conn.execute_batch("DROP TRIGGER reject_scoped_remap")
            .expect("remove failure");

        engine
            .sync_projects(&[b_path.clone(), a_path.clone()])
            .expect("reorder");
        for old in [task_a, task_b] {
            assert!(!engine
                .world
                .cities
                .iter()
                .flat_map(|city| city.sectors.iter())
                .flat_map(|sector| sector.agents.iter())
                .any(|agent| agent.id == old));
            assert!(!engine
                .world
                .active_dispatches
                .iter()
                .any(|dispatch| dispatch.agent_id == old));
            assert!(!engine.scoped_visual_agents.contains_key(old));
            assert!(engine.scoped_visual_seen_tasks.contains(old));
        }
        assert!(!engine.trip_arrivals_ms.contains_key(&trip_a.trip_id));
        assert!(!engine.trip_arrivals_ms.contains_key(&trip_b.trip_id));
        assert!(engine
            .world
            .cities
            .iter()
            .flat_map(|city| city.sectors.iter())
            .flat_map(|sector| sector.agents.iter())
            .any(|agent| agent.id == legacy.agent_id));
        assert!(engine
            .complete_scoped_delegation("a", &a_city, task_a, "researcher", 2_000)
            .expect("late return")
            .trip_id
            .is_empty());
        assert!(engine
            .dispatch_scoped_file_access(
                "b",
                &a_city,
                task_b,
                "researcher",
                "workspace",
                "read",
                2_001
            )
            .expect("late access")
            .trip_id
            .is_empty());
        let next = engine
            .dispatch_scoped_delegation("b", &a_city, task_c, "researcher", "Same", 2_002)
            .expect("new b");
        assert_eq!(next.agent_id, task_c);
        engine.sync_projects(&[a_path]).expect("remove b");
        assert!(!engine
            .world
            .active_dispatches
            .iter()
            .any(|d| d.agent_id == task_c));
        assert!(!engine.scoped_visual_agents.contains_key(task_c));
        assert!(engine.scoped_visual_seen_tasks.contains(task_c));
        assert!(engine
            .dispatch_scoped_delegation("a", &a_city, task_c, "researcher", "Same", 2_003)
            .expect("late replay")
            .trip_id
            .is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn scoped_visual_binding_is_revoked_when_same_path_symlink_retargets() {
        let root = tempfile::tempdir().expect("root");
        let a = root.path().join("a");
        let b = root.path().join("b");
        let alias = root.path().join("alias");
        std::fs::create_dir(&a).expect("a");
        std::fs::create_dir(&b).expect("b");
        std::os::unix::fs::symlink(&a, &alias).expect("alias a");
        let mut engine = HoneycombEngine::open(
            HiveDatabase::open_in_memory().expect("db"),
            &[alias.to_string_lossy().into_owned()],
        )
        .expect("open");
        let city_id = engine.world.cities[0].id.clone();
        // Keep the raw alias in the world so a symlink change can have exactly
        // the same spelling while the bound directory identity changes.
        let raw = alias.to_string_lossy().into_owned();
        engine
            .sync_desired_projects(vec![(city_id.clone(), "A".into(), raw.clone())])
            .expect("alias");
        let task = "parent:role-researcher-cccccccc-cccc-4ccc-8ccc-cccccccccccc";
        assert_eq!(
            engine
                .dispatch_scoped_delegation("a", &city_id, task, "researcher", "Same", 1_000)
                .expect("dispatch")
                .agent_id,
            task
        );
        std::fs::remove_file(&alias).expect("unlink");
        std::os::unix::fs::symlink(&b, &alias).expect("alias b");
        assert!(engine
            .complete_scoped_delegation("a", &city_id, task, "researcher", 1_001)
            .expect("wrong physical path")
            .trip_id
            .is_empty());
        engine
            .sync_desired_projects(vec![(city_id.clone(), "A".into(), raw)])
            .expect("reconcile alias");
        assert!(!engine
            .world
            .active_dispatches
            .iter()
            .any(|dispatch| dispatch.agent_id == task));
        assert!(!engine.scoped_visual_agents.contains_key(task));
        assert!(engine.scoped_visual_seen_tasks.contains(task));
    }

    #[cfg(unix)]
    #[test]
    fn scoped_return_identity_and_module_proof_survive_until_city_reconciles() {
        let root = tempfile::tempdir().expect("root");
        let a = root.path().join("a");
        let b = root.path().join("b");
        let alias = root.path().join("alias");
        for directory in [&a, &b] {
            std::fs::create_dir_all(directory.join("src")).expect("module");
            std::fs::write(directory.join("src/lib.rs"), "pub fn example() {}\n").expect("file");
        }
        std::os::unix::fs::symlink(&a, &alias).expect("alias a");
        let raw = alias.to_string_lossy().into_owned();
        let mut engine =
            HoneycombEngine::open(HiveDatabase::open_in_memory().expect("db"), &[raw.clone()])
                .expect("open");
        let city_id = engine.world.cities[0].id.clone();
        let desired = vec![(city_id.clone(), "A".into(), raw)];
        engine
            .sync_desired_projects(desired.clone())
            .expect("alias");
        let blueprint = survey_fixture_blueprint();
        assert!(engine
            .remodel_city_from_checkout_with_blueprint(&city_id, &alias, 1_000, Some(&blueprint))
            .expect("original remodel"));
        let task = "parent:role-researcher-dddddddd-dddd-4ddd-8ddd-dddddddddddd";
        assert_eq!(
            engine
                .dispatch_scoped_delegation("a", &city_id, task, "researcher", "Same", 1_001)
                .expect("dispatch")
                .agent_id,
            task
        );
        assert!(!engine
            .dispatch_scoped_file_access(
                "a",
                &city_id,
                task,
                "researcher",
                "src/lib.rs",
                "read",
                1_002
            )
            .expect("original file")
            .trip_id
            .is_empty());
        let return_trip = engine
            .complete_scoped_delegation("a", &city_id, task, "researcher", 1_003)
            .expect("return");
        assert!(!return_trip.trip_id.is_empty());
        assert!(engine.scoped_visual_agents.contains_key(task));
        assert!(engine
            .dispatch_scoped_file_access(
                "a",
                &city_id,
                task,
                "researcher",
                "src/lib.rs",
                "read",
                1_004
            )
            .expect("late file")
            .trip_id
            .is_empty());
        std::fs::remove_file(&alias).expect("unlink");
        std::os::unix::fs::symlink(&b, &alias).expect("alias b");
        engine
            .sync_desired_projects(desired)
            .expect("reconcile same raw return path");
        assert!(!engine
            .world
            .active_dispatches
            .iter()
            .any(|d| d.id == return_trip.trip_id));
        assert!(!engine.scoped_visual_agents.contains_key(task));
        assert!(!engine.scoped_visual_returns.contains_key(task));
        assert!(!engine.last_remodel_at_ms.contains_key(&city_id));
        assert!(!engine.last_structure_hashes.contains_key(&city_id));
        assert!(!engine.last_blueprint_hashes.contains_key(&city_id));
        let next = "parent:role-researcher-eeeeeeee-eeee-4eee-8eee-eeeeeeeeeeee";
        assert_eq!(
            engine
                .dispatch_scoped_delegation("b", &city_id, next, "researcher", "Same", 1_005)
                .expect("dispatch new project")
                .agent_id,
            next
        );
        assert!(engine
            .dispatch_scoped_file_access(
                "b",
                &city_id,
                next,
                "researcher",
                "src/lib.rs",
                "read",
                1_006
            )
            .expect("stale module blocked")
            .trip_id
            .is_empty());
        assert!(engine
            .remodel_city_from_checkout_with_blueprint(&city_id, &alias, 1_007, Some(&blueprint))
            .expect("new physical remodel before old cooldown"));
        assert!(!engine
            .dispatch_scoped_file_access(
                "b",
                &city_id,
                next,
                "researcher",
                "src/lib.rs",
                "read",
                1_008
            )
            .expect("new verified module")
            .trip_id
            .is_empty());
    }

    #[test]
    fn long_custom_role_task_remains_snapshot_only_without_truncated_binding() {
        let mut engine =
            HoneycombEngine::open_logical_world(HiveDatabase::open_in_memory().expect("db"))
                .expect("open");
        engine
            .sync_logical_projects(&[("a".into(), "A".into())])
            .expect("project");
        let role = "r".repeat(48);
        let task = format!(
            "{}:role-{role}-dddddddd-dddd-4ddd-8ddd-dddddddddddd",
            "p".repeat(64)
        );
        assert_eq!(scoped_visual_task_role(&task), Some(role.as_str()));
        assert!(!evohime_hive_contract::control::scoped_visual_task_id_fits_projection(&task));
        let before = engine.world.revision;
        assert!(engine
            .dispatch_scoped_delegation("a", "city-logical-a", &task, &role, "Topic", 1_000)
            .expect("snapshot-only")
            .trip_id
            .is_empty());
        assert_eq!(engine.world.revision, before);
        assert!(!engine.scoped_visual_agents.contains_key(&task));
        assert!(engine.world.active_dispatches.is_empty());
        assert!(is_modern_visual_task_id(
            &task.chars().take(128).collect::<String>()
        ));
    }

    #[test]
    fn scoped_visual_tombstone_ceiling_fails_closed_without_eviction() {
        let mut engine =
            HoneycombEngine::open_logical_world(HiveDatabase::open_in_memory().expect("db"))
                .expect("open");
        engine
            .sync_logical_projects(&[("a".into(), "A".into())])
            .expect("project");
        let before = engine.world.revision;
        for index in 0..MAX_SCOPED_VISUAL_SEEN_TASKS {
            engine
                .scoped_visual_seen_tasks
                .insert(format!("seen-{index}"));
        }
        let task = "parent:role-researcher-44444444-4444-4444-8444-444444444444";
        assert!(engine
            .dispatch_scoped_delegation("a", "city-logical-a", task, "researcher", "Topic", 1_000)
            .expect("bounded")
            .trip_id
            .is_empty());
        assert_eq!(
            engine.scoped_visual_seen_tasks.len(),
            MAX_SCOPED_VISUAL_SEEN_TASKS
        );
        assert!(engine.scoped_visual_seen_tasks.contains("seen-0"));
        assert_eq!(engine.world.revision, before);
    }

    #[test]
    fn in_memory_world_distinguishes_roles_and_all_generated_id_types() {
        let root = tempfile::tempdir().expect("project checkout");
        std::fs::create_dir_all(root.path().join("src")).expect("module");
        std::fs::write(root.path().join("src/lib.rs"), "pub fn example() {}\n").expect("file");
        let mut engine =
            HoneycombEngine::open_logical_world(HiveDatabase::open_in_memory().expect("db"))
                .expect("open");
        engine
            .sync_logical_projects(&[
                ("a".into(), "Project A".into()),
                ("b".into(), "Project B".into()),
            ])
            .expect("projects");
        let blueprint = survey_fixture_blueprint();
        for city_id in ["city-logical-a", "city-logical-b"] {
            engine
                .remodel_city_from_checkout_with_blueprint(
                    city_id,
                    root.path(),
                    1_000,
                    Some(&blueprint),
                )
                .expect("two projects with same role");
        }
        let sectors: BTreeSet<_> = engine
            .world
            .cities
            .iter()
            .flat_map(|city| city.sectors.iter().map(|sector| sector.id.clone()))
            .collect();
        assert_eq!(sectors.len(), 2);
        let mut ids = sectors;
        for prefix in ["sector", "agent", "trip", "return", "file"] {
            for _ in 0..2 {
                let id = engine.alloc_id(prefix);
                assert!(id.starts_with(&format!("{prefix}-")));
                assert!(ids.insert(id));
            }
        }
        let loaded = engine
            .db
            .load_world_state(true, false, Vec::new())
            .expect("durable world");
        assert_eq!(
            loaded.cities[0].sectors[0].role,
            loaded.cities[1].sectors[0].role
        );
        assert_ne!(
            loaded.cities[0].sectors[0].id,
            loaded.cities[1].sectors[0].id
        );
    }

    #[test]
    fn failed_remodel_keeps_memory_revision_cooldown_and_durable_world_retryable() {
        let root = tempfile::tempdir().expect("db fixture");
        let checkout = tempfile::tempdir().expect("checkout");
        std::fs::create_dir_all(checkout.path().join("src")).expect("module");
        std::fs::write(checkout.path().join("src/lib.rs"), "pub fn example() {}\n").expect("file");
        let path = root.path().join("hive.db");
        let mut engine =
            HoneycombEngine::open_logical_world(HiveDatabase::open(&path).expect("db"))
                .expect("open");
        engine
            .sync_logical_projects(&[
                ("a".into(), "Project A".into()),
                ("b".into(), "Project B".into()),
            ])
            .expect("projects");
        let blueprint = survey_fixture_blueprint();
        engine
            .remodel_city_from_checkout_with_blueprint(
                "city-logical-a",
                checkout.path(),
                1_000,
                Some(&blueprint),
            )
            .expect("survey a");
        let before = serde_json::to_value(engine.world()).expect("world");
        let before_remodel = engine.last_remodel_at_ms.clone();
        let before_blueprint = engine.last_blueprint_hashes.clone();
        let before_structure = engine.last_structure_hashes.clone();
        let conn = rusqlite::Connection::open(&path).expect("isolated test db");
        conn.execute_batch(
            "CREATE TRIGGER reject_fixture_sector BEFORE INSERT ON hive_sectors
             WHEN NEW.city_id = 'city-logical-b'
             BEGIN SELECT RAISE(ABORT, 'fixture write failure'); END;",
        )
        .expect("install synthetic failure");
        assert!(engine
            .remodel_city_from_checkout_with_blueprint(
                "city-logical-b",
                checkout.path(),
                2_000,
                Some(&blueprint)
            )
            .is_err());
        assert_eq!(
            serde_json::to_value(engine.world()).expect("same world"),
            before
        );
        assert_eq!(engine.last_remodel_at_ms, before_remodel);
        assert_eq!(engine.last_blueprint_hashes, before_blueprint);
        assert_eq!(engine.last_structure_hashes, before_structure);
        let persisted = engine
            .db
            .load_world_state(true, false, Vec::new())
            .expect("durable world");
        assert_eq!(persisted.revision, engine.world.revision);
        assert_eq!(
            persisted.cities[0].sectors[0].id,
            engine.world.cities[0].sectors[0].id
        );
        assert!(persisted.cities[1].sectors.is_empty());
        conn.execute_batch("DROP TRIGGER reject_fixture_sector")
            .expect("remove failure");
        assert!(engine
            .remodel_city_from_checkout_with_blueprint(
                "city-logical-b",
                checkout.path(),
                2_001,
                Some(&blueprint)
            )
            .expect("retry immediately"));
        let before_clear = serde_json::to_value(engine.world()).expect("world before clear");
        let before_remodel = engine.last_remodel_at_ms.clone();
        let before_blueprint = engine.last_blueprint_hashes.clone();
        let before_structure = engine.last_structure_hashes.clone();
        conn.execute_batch(
            "CREATE TRIGGER reject_fixture_clear BEFORE DELETE ON hive_sectors
             WHEN OLD.city_id = 'city-logical-b'
             BEGIN SELECT RAISE(ABORT, 'fixture clear failure'); END;",
        )
        .expect("install synthetic clear failure");
        assert!(engine
            .remodel_city_from_checkout_with_blueprint(
                "city-logical-b",
                checkout.path(),
                2_002,
                None
            )
            .is_err());
        assert_eq!(
            serde_json::to_value(engine.world()).expect("world unchanged"),
            before_clear
        );
        assert_eq!(engine.last_remodel_at_ms, before_remodel);
        assert_eq!(engine.last_blueprint_hashes, before_blueprint);
        assert_eq!(engine.last_structure_hashes, before_structure);
        conn.execute_batch("DROP TRIGGER reject_fixture_clear")
            .expect("remove failure");
        assert!(engine
            .remodel_city_from_checkout_with_blueprint(
                "city-logical-b",
                checkout.path(),
                2_003,
                None
            )
            .expect("retry clear"));
        // Clearing must not leave the old structure hash suppressing a later
        // repair of the same blueprint.
        assert!(engine
            .remodel_city_from_checkout_with_blueprint(
                "city-logical-b",
                checkout.path(),
                2_004,
                Some(&blueprint)
            )
            .expect("rebuild identical blueprint"));
        assert_eq!(engine.world.cities[0].sectors.len(), 1);
        assert_eq!(engine.world.cities[1].sectors.len(), 1);
    }

    #[test]
    fn ai_worker_group_capacity_tracks_the_current_hive_limit() {
        let checkout = tempfile::tempdir().expect("temp checkout");
        std::fs::create_dir_all(checkout.path().join("crates/demo"))
            .expect("create module directory");
        let blueprint = crate::city_map::parse_hive_city_blueprint(
            r#"<hive_city_blueprint>{"schema_version":2,"modules":[{"path":"crates/demo","name":"Demo","kind":"workspace","sector_id":"source","language":"rust"}],"sectors":[{"id":"source","label":"Source","accent_hue":180}],"worker_groups":[{"role_id":"demo_builder","label":"Demo Builders","objective":"Build the demo module","module_paths":["crates/demo"],"capacity":8}],"edges":[]}</hive_city_blueprint>"#,
        )
        .expect("parse AI blueprint");

        let db = HiveDatabase::open_in_memory().expect("in-memory db");
        let mut engine = HoneycombEngine::open(db, &[]).expect("open");
        engine.set_worker_sector_capacity_limit(8);
        engine
            .remodel_city_from_checkout_with_blueprint(
                "city-0",
                checkout.path(),
                1_000,
                Some(&blueprint),
            )
            .expect("build city");
        assert_eq!(engine.world().cities[0].sectors[0].capacity, 8);

        engine.set_worker_sector_capacity_limit(2);
        engine
            .remodel_city_from_checkout_with_blueprint(
                "city-0",
                checkout.path(),
                REMODEL_COOLDOWN_MS + 1_000,
                Some(&blueprint),
            )
            .expect("apply new concurrency limit");
        assert_eq!(engine.world().cities[0].sectors[0].capacity, 2);
    }

    #[test]
    fn city_stays_empty_without_an_ai_blueprint() {
        let checkout = tempfile::tempdir().expect("temp checkout");
        std::fs::create_dir_all(checkout.path().join("docs")).expect("create docs folder");
        std::fs::write(checkout.path().join("docs/README.md"), "project docs\n")
            .expect("write docs file");

        let db = HiveDatabase::open_in_memory().expect("in-memory db");
        let mut engine = HoneycombEngine::open(db, &[]).expect("open");
        engine.set_active_mode(true, false, true).expect("active");
        let outbound = engine
            .dispatch_for_delegation("researcher", "Исследователь Марк", 1_000)
            .expect("delegate agent");
        assert!(engine.poll_trip_arrival(&outbound.trip_id, 60_000).arrived);
        let city_id = engine.world().primary_city_id.clone();
        engine
            .remodel_city_from_checkout(&city_id, checkout.path(), 61_000)
            .expect("remodel");
        assert!(engine.world().cities[0].modules.is_empty());

        let trip = engine
            .dispatch_file_access(
                "researcher",
                "Исследователь Марк",
                "app/src/Main.kt",
                "read",
                62_000,
            )
            .expect("unmapped file access");

        assert!(trip.arrived);
        assert!(trip.trip_id.is_empty());
        assert!(engine.world().active_dispatches.is_empty());
    }

    #[test]
    fn dynamic_role_sector_labels_preserve_the_model_role() {
        let mut used = BTreeSet::new();
        let first = pick_unique_sector_label("android_qa", &used);
        assert_eq!(first, "android qa");
        used.insert(first);

        let second = pick_unique_sector_label("android_qa", &used);
        assert_eq!(second, "android qa 2");
        used.insert(second);

        let third = pick_unique_sector_label("android_qa", &used);
        assert_eq!(third, "android qa 3");
    }
}
