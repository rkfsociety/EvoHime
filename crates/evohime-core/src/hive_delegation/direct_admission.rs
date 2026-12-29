//! Process-local admission for the direct Queen delegation path.
//!
//! The settings remain authoritative. This reservation counts Core child
//! futures (not confirmed provider/OS activity); cumulative claims belong
//! to one accepted Queen run, not a durable workflow across restarts.

use evohime_hive_contract::settings::{
    HiveExecutionBackend, HiveSettings, MAX_SUBAGENT_HARD_LIMIT,
};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, OnceLock};

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum ProjectKey {
    Registered(String),
    // A legacy unregistered task retains singleton execution only; it cannot
    // manufacture multiple project keys to bypass the slot guard.
    Unregistered,
}

#[derive(Debug, Clone)]
pub(crate) struct DirectLimits {
    pub(crate) project: ProjectKey,
    project_limit: usize,
    backend_limit: usize,
    run_limit: usize,
}

impl DirectLimits {
    pub(crate) fn from_settings(
        settings: &HiveSettings,
        backend: HiveExecutionBackend,
        project: ProjectKey,
    ) -> Self {
        let project_id = match &project {
            ProjectKey::Registered(id) => Some(id.as_str()),
            ProjectKey::Unregistered => None,
        };
        let configured = settings.project_parallel_ceiling(project_id);
        let project_limit = if project == ProjectKey::Unregistered {
            1
        } else if configured == 0 {
            MAX_SUBAGENT_HARD_LIMIT as usize
        } else {
            configured as usize
        };
        let backend_limit =
            settings.effective_project_parallel_limit_for_backend(backend, project_id) as usize;
        Self {
            project,
            project_limit,
            backend_limit,
            run_limit: settings.effective_worker_ceiling() as usize,
        }
    }
}

#[derive(Debug, Default)]
struct SlotState {
    total: usize,
    projects: BTreeMap<ProjectKey, usize>,
}

#[derive(Debug, Default)]
struct DirectSlots {
    state: Mutex<SlotState>,
}

fn global_slots() -> Arc<DirectSlots> {
    static GLOBAL: OnceLock<Arc<DirectSlots>> = OnceLock::new();
    GLOBAL
        .get_or_init(|| Arc::new(DirectSlots::default()))
        .clone()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Capacity {
    pub(crate) available: usize,
    pub(crate) project_active: usize,
    pub(crate) global_active: usize,
    pub(crate) project_limit: usize,
    pub(crate) run_remaining: usize,
    /// Serialized backend policy ceiling, not actual provider quota.
    pub(crate) backend_limit: usize,
    /// Stable schema ceiling, excluding temporary occupancy and spent claims.
    pub(crate) static_batch_limit: usize,
    pub(crate) global_limit: usize,
}

fn capacity(state: &SlotState, claimed: usize, limits: &DirectLimits) -> Capacity {
    let global_limit = MAX_SUBAGENT_HARD_LIMIT as usize;
    let project_active = state.projects.get(&limits.project).copied().unwrap_or(0);
    let run_remaining = limits.run_limit.saturating_sub(claimed);
    Capacity {
        available: limits
            .project_limit
            .saturating_sub(project_active)
            .min(global_limit.saturating_sub(state.total))
            .min(limits.backend_limit)
            .min(run_remaining),
        project_active,
        global_active: state.total,
        project_limit: limits.project_limit,
        run_remaining,
        backend_limit: limits.backend_limit.min(global_limit),
        static_batch_limit: limits
            .project_limit
            .min(limits.backend_limit)
            .min(limits.run_limit)
            .min(global_limit),
        global_limit,
    }
}

/// One accepted Queen run. Every actual child consumes a lifetime claim;
/// unused reservations refund that claim. All runs share project slots.
#[derive(Debug)]
pub(crate) struct DirectRunAdmission {
    slots: Arc<DirectSlots>,
    claimed: Mutex<usize>,
}

impl Default for DirectRunAdmission {
    fn default() -> Self {
        Self::new(global_slots())
    }
}

impl DirectRunAdmission {
    fn new(slots: Arc<DirectSlots>) -> Self {
        Self {
            slots,
            claimed: Mutex::new(0),
        }
    }

    pub(crate) fn available(&self, limits: &DirectLimits) -> Option<Capacity> {
        // Always acquire global state before the local run counter.
        let state = self.slots.state.lock().ok()?;
        let claimed = self.claimed.lock().ok()?;
        Some(capacity(&state, *claimed, limits))
    }

    /// The complete set is reserved atomically, before polling any child.
    /// No slot is acquired if the requested set does not fit.
    pub(crate) fn reserve(
        self: &Arc<Self>,
        limits: &DirectLimits,
        count: usize,
    ) -> Result<Vec<DirectPermit>, &'static str> {
        let mut state = self
            .slots
            .state
            .lock()
            .map_err(|_| "hive_direct_admission_unavailable")?;
        let mut claimed = self
            .claimed
            .lock()
            .map_err(|_| "hive_direct_admission_unavailable")?;
        if count == 0 || count > capacity(&state, *claimed, limits).available {
            return Err("hive_direct_capacity_unavailable");
        }
        state.total += count;
        *state.projects.entry(limits.project.clone()).or_default() += count;
        *claimed += count;
        Ok((0..count)
            .map(|_| DirectPermit {
                run: self.clone(),
                project: limits.project.clone(),
                started: false,
                retained_unknown: false,
            })
            .collect())
    }
}

/// Reserved direct-child slot. Drop releases active capacity even on early
/// refusal or cancellation; accepted/spawned children retain their run claim.
#[derive(Debug)]
pub(crate) struct DirectPermit {
    run: Arc<DirectRunAdmission>,
    project: ProjectKey,
    started: bool,
    retained_unknown: bool,
}

impl DirectPermit {
    pub(crate) fn matches_project(&self, limits: &DirectLimits) -> bool {
        self.project == limits.project
    }

    pub(crate) fn mark_started(&mut self) {
        self.started = true;
    }

    /// The child did not cooperatively drain. Preserve its active claim
    /// rather than advertise this slot as available.
    pub(crate) fn retain_unknown(&mut self) {
        self.retained_unknown = true;
    }

    /// The actual child has returned or cooperatively drained.
    pub(crate) fn release_confirmed(&mut self) {
        self.retained_unknown = false;
    }
}

impl Drop for DirectPermit {
    fn drop(&mut self) {
        if self.retained_unknown {
            return;
        }
        let Ok(mut state) = self.run.slots.state.lock() else {
            return;
        };
        if state.total == 0 {
            return;
        }
        let remove = match state.projects.get_mut(&self.project) {
            Some(active) if *active > 0 => {
                *active -= 1;
                *active == 0
            }
            _ => return,
        };
        state.total -= 1;
        if remove {
            state.projects.remove(&self.project);
        }
        if !self.started {
            if let Ok(mut claimed) = self.run.claimed.lock() {
                *claimed = claimed.saturating_sub(1);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn limits(project: &str, max_parallel: u32, max_worker: u32, total: u32) -> DirectLimits {
        DirectLimits::from_settings(
            &HiveSettings {
                max_parallel_subagents: max_parallel,
                max_subagents_per_worker: max_worker,
                max_total_subagents_per_workflow: total,
                ..HiveSettings::default()
            },
            HiveExecutionBackend::CodexCli,
            ProjectKey::Registered(project.into()),
        )
    }

    #[test]
    fn same_project_parents_share_active_slots_without_limiting_other_projects() {
        let slots = Arc::new(DirectSlots::default());
        let a = Arc::new(DirectRunAdmission::new(slots.clone()));
        let b = Arc::new(DirectRunAdmission::new(slots.clone()));
        let c = Arc::new(DirectRunAdmission::new(slots));
        let p = limits("project-a", 3, 16, 64);
        let q = limits("project-b", 3, 16, 64);
        let first = a.reserve(&p, 2).unwrap();
        assert_eq!(b.available(&p).unwrap().available, 1);
        assert_eq!(b.available(&p).unwrap().static_batch_limit, 3);
        assert!(b.reserve(&p, 2).is_err());
        assert_eq!(b.available(&p).unwrap().project_active, 2);
        // All project slots can temporarily be busy when the immutable
        // Codex schema is first advertised; the live capacity remains zero,
        // but the static schema must still allow a later independent wave.
        let last = b.reserve(&p, 1).unwrap();
        assert_eq!(b.available(&p).unwrap().available, 0);
        assert_eq!(b.available(&p).unwrap().static_batch_limit, 3);
        drop(last);
        let other = c.reserve(&q, 3).unwrap();
        assert_eq!(c.available(&q).unwrap().project_active, 3);
        assert_eq!(b.available(&p).unwrap().global_active, 5);
        drop(first);
        assert_eq!(b.available(&p).unwrap().available, 3);
        drop(other);
        assert_eq!(b.available(&p).unwrap().global_active, 0);
    }

    #[test]
    fn unstarted_cancellation_refunds_and_started_child_consumes_run_ceiling() {
        let run = Arc::new(DirectRunAdmission::new(Arc::new(DirectSlots::default())));
        let policy = limits("p", 28, 16, 64);
        let mut permits = run.reserve(&policy, 16).unwrap();
        assert!(run.reserve(&policy, 1).is_err());
        for permit in permits.iter_mut().take(5) {
            permit.mark_started();
        }
        drop(permits);
        let capacity = run.available(&policy).unwrap();
        assert_eq!(capacity.global_active, 0);
        assert_eq!(capacity.run_remaining, 11);
        assert_eq!(capacity.static_batch_limit, 16);
        assert_eq!(capacity.available, 11);
        assert!(run.reserve(&policy, 12).is_err());
    }

    #[test]
    fn unresolved_drain_retains_active_slot_after_permit_drop() {
        let run = Arc::new(DirectRunAdmission::new(Arc::new(DirectSlots::default())));
        let policy = limits("unknown", 1, 16, 64);
        let mut permit = run.reserve(&policy, 1).unwrap().pop().unwrap();
        permit.mark_started();
        permit.retain_unknown();
        drop(permit);
        assert_eq!(run.available(&policy).unwrap().project_active, 1);
        assert!(run.reserve(&policy, 1).is_err());
        let other_policy = limits("confirmed", 1, 16, 64);
        let mut confirmed = run.reserve(&other_policy, 1).unwrap().pop().unwrap();
        confirmed.mark_started();
        confirmed.retain_unknown();
        confirmed.release_confirmed();
        drop(confirmed);
        assert_eq!(run.available(&other_policy).unwrap().project_active, 0);
    }

    #[test]
    fn global_hard_ceiling_is_separate_from_project_setting() {
        let slots = Arc::new(DirectSlots::default());
        let a = Arc::new(DirectRunAdmission::new(slots.clone()));
        let b = Arc::new(DirectRunAdmission::new(slots));
        let p = limits("p", 256, 256, 256);
        let q = limits("q", 28, 16, 64);
        let mut permits = a.reserve(&p, 256).unwrap();
        assert_eq!(b.available(&q).unwrap().project_limit, 28);
        assert_eq!(b.available(&q).unwrap().available, 0);
        assert!(b.reserve(&q, 1).is_err());
        drop(permits.pop());
        assert_eq!(b.available(&q).unwrap().available, 1);
    }

    #[test]
    fn workflow_ceiling_and_backend_parallel_policy_remain_authoritative() {
        let run = Arc::new(DirectRunAdmission::new(Arc::new(DirectSlots::default())));
        assert_eq!(run.available(&limits("p", 28, 0, 4)).unwrap().available, 4);
        let settings = HiveSettings {
            max_parallel_subagents: 28,
            max_subagents_per_worker: 16,
            hive_provider_limits: evohime_model_gateway::ProviderLimits {
                rpm: 9,
                ..Default::default()
            },
            ..HiveSettings::default()
        };
        let gate = DirectLimits::from_settings(
            &settings,
            HiveExecutionBackend::ModelGateway,
            ProjectKey::Registered("p".into()),
        );
        let codex = DirectLimits::from_settings(
            &settings,
            HiveExecutionBackend::CodexCli,
            ProjectKey::Registered("p".into()),
        );
        assert_eq!(run.available(&gate).unwrap().available, 9);
        assert_eq!(run.available(&gate).unwrap().static_batch_limit, 9);
        assert_eq!(run.available(&codex).unwrap().static_batch_limit, 16);
        assert_eq!(run.available(&codex).unwrap().available, 16);
        let unregistered = DirectLimits::from_settings(
            &settings,
            HiveExecutionBackend::CodexCli,
            ProjectKey::Unregistered,
        );
        assert_eq!(run.available(&unregistered).unwrap().available, 1);
    }

    #[test]
    fn project_override_controls_both_configured_and_backend_batch_ceiling() {
        let run = Arc::new(DirectRunAdmission::new(Arc::new(DirectSlots::default())));
        let mut settings = HiveSettings {
            max_parallel_subagents: 4,
            max_subagents_per_worker: 16,
            hive_provider_limits: evohime_model_gateway::ProviderLimits {
                rpm: 9,
                ..Default::default()
            },
            ..HiveSettings::default()
        };
        let directory = tempfile::tempdir().unwrap();
        let id = settings
            .register_project(
                &directory.path().to_string_lossy(),
                Some("project"),
                Default::default(),
            )
            .unwrap()
            .project_id
            .clone();
        let key = ProjectKey::Registered(id.clone());
        assert_eq!(
            run.available(&DirectLimits::from_settings(
                &settings,
                HiveExecutionBackend::CodexCli,
                key.clone()
            ))
            .unwrap()
            .available,
            4
        );
        settings
            .set_project_max_parallel_subagents(&id, Some(28))
            .unwrap();
        assert_eq!(
            run.available(&DirectLimits::from_settings(
                &settings,
                HiveExecutionBackend::CodexCli,
                key.clone()
            ))
            .unwrap()
            .available,
            16
        );
        assert_eq!(
            run.available(&DirectLimits::from_settings(
                &settings,
                HiveExecutionBackend::ModelGateway,
                key.clone()
            ))
            .unwrap()
            .available,
            9
        );
        settings.max_parallel_subagents = 28;
        settings
            .set_project_max_parallel_subagents(&id, Some(8))
            .unwrap();
        let policy =
            DirectLimits::from_settings(&settings, HiveExecutionBackend::CodexCli, key.clone());
        let permits = run.reserve(&policy, 8).unwrap();
        settings
            .set_project_max_parallel_subagents(&id, Some(4))
            .unwrap();
        let lowered =
            DirectLimits::from_settings(&settings, HiveExecutionBackend::CodexCli, key.clone());
        assert_eq!(run.available(&lowered).unwrap().available, 0);
        drop(permits);
        assert_eq!(run.available(&lowered).unwrap().available, 4);
        settings.max_parallel_subagents = 4;
        settings
            .set_project_max_parallel_subagents(&id, Some(0))
            .unwrap();
        assert_eq!(
            run.available(&DirectLimits::from_settings(
                &settings,
                HiveExecutionBackend::CodexCli,
                key.clone()
            ))
            .unwrap()
            .available,
            16
        );
        settings
            .set_project_max_parallel_subagents(&id, None)
            .unwrap();
        assert_eq!(
            run.available(&DirectLimits::from_settings(
                &settings,
                HiveExecutionBackend::CodexCli,
                key
            ))
            .unwrap()
            .available,
            4
        );
    }
}
