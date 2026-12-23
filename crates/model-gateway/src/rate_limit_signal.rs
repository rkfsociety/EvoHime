//! Process-local memory of provider rate-limit windows.
//!
//! Provider observations belong to the exact endpoint, credential and model
//! that produced them. Global projections are conservative scheduling hints;
//! they are never durable budgets or authorization decisions.

use crate::config::LiteRouterConfig;
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Maximum number of legacy model-only IPC hints kept in memory.
const MAX_SIGNALS: usize = 64;

#[derive(Clone, PartialEq, Eq, Hash)]
struct ProviderKey {
    scope: String,
    model: String,
}

impl ProviderKey {
    fn new(config: &LiteRouterConfig, model: &str) -> Option<Self> {
        let model = model.trim();
        if model.is_empty() {
            return None;
        }
        Some(Self {
            // Same process-local identity as the physical request gate.
            // Neither the key nor its digest leaves this registry.
            scope: crate::limit_windows::route_key(&config.base_url, &config.api_key, ""),
            model: model.to_owned(),
        })
    }
}

struct ProviderWindows {
    cooldown_until: i64,
    known_quota_until: i64,
    unknown_quota_until: i64,
    last_observed: Instant,
}

impl ProviderWindows {
    fn new(observed: Instant) -> Self {
        Self {
            cooldown_until: 0,
            known_quota_until: 0,
            unknown_quota_until: 0,
            last_observed: observed,
        }
    }

    fn deadline(&self) -> i64 {
        self.cooldown_until
            .max(self.known_quota_until)
            .max(self.unknown_quota_until)
    }
}

#[derive(Clone, Copy)]
enum WindowKind {
    Cooldown,
    KnownQuota,
    UnknownQuota,
}

#[derive(Default)]
struct SignalRegistry {
    // The existing Hive IPC projection has no credential identity; it remains
    // an aggregate observation, not an admission gate or a provider response.
    legacy: HashMap<String, i64>,
    providers: HashMap<ProviderKey, ProviderWindows>,
}

impl SignalRegistry {
    fn prune(&mut self, now: i64) {
        self.legacy.retain(|_, until| *until > now);
        // Keep all active provider windows. Evicting a live window to make
        // space for a different model would falsely advertise recovery.
        self.providers.retain(|_, windows| windows.deadline() > now);
    }

    fn replace_legacy(&mut self, hints: impl IntoIterator<Item = (String, i64)>, now: i64) {
        self.prune(now);
        // Keep the same bounded longest-deadline IPC projection, but replace
        // it in one lock without touching locally observed provider windows.
        let mut hints = hints
            .into_iter()
            .filter_map(|(model, until)| {
                let model = model.trim();
                (!model.is_empty() && until > now).then(|| (model.to_owned(), until))
            })
            .collect::<Vec<_>>();
        hints.sort_unstable_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        self.legacy.clear();
        for (model, until) in hints {
            if self.legacy.len() >= MAX_SIGNALS {
                break;
            }
            self.legacy.entry(model).or_insert(until);
        }
    }

    fn record_provider(
        &mut self,
        key: ProviderKey,
        kind: WindowKind,
        until: i64,
        now: i64,
        observed: Instant,
    ) {
        self.prune(now);
        if until <= now {
            return;
        }
        let windows = self
            .providers
            .entry(key)
            .or_insert_with(|| ProviderWindows::new(observed));
        let target = match kind {
            WindowKind::Cooldown => &mut windows.cooldown_until,
            WindowKind::KnownQuota => &mut windows.known_quota_until,
            WindowKind::UnknownQuota => &mut windows.unknown_quota_until,
        };
        *target = (*target).max(until);
        windows.last_observed = windows.last_observed.max(observed);
    }

    fn clear_provider_success(&mut self, key: &ProviderKey, started: Instant) {
        // A request already in flight cannot invalidate a newer 429 from a
        // concurrent request, even when both share the same model and key.
        if self
            .providers
            .get(key)
            .is_some_and(|windows| windows.last_observed < started)
        {
            self.providers.remove(key);
        }
    }

    fn quota_recovery(&self, now: i64) -> QuotaRecovery {
        let mut until = None;
        for windows in self.providers.values() {
            if windows.unknown_quota_until > now {
                return QuotaRecovery::Unknown;
            }
            if windows.known_quota_until > now {
                until = Some(until.map_or(windows.known_quota_until, |current: i64| {
                    current.max(windows.known_quota_until)
                }));
            }
        }
        until.map_or(QuotaRecovery::Clear, QuotaRecovery::WaitUntil)
    }

    fn active_projection(&self, now: i64) -> HashMap<String, i64> {
        let mut signals = self.legacy.clone();
        signals.retain(|_, until| *until > now);
        for (key, windows) in &self.providers {
            let until = windows.deadline();
            if until > now {
                signals
                    .entry(key.model.clone())
                    .and_modify(|previous| *previous = (*previous).max(until))
                    .or_insert(until);
            }
        }
        signals
    }
}

fn registry() -> &'static Mutex<SignalRegistry> {
    static REGISTRY: OnceLock<Mutex<SignalRegistry>> = OnceLock::new();
    REGISTRY.get_or_init(|| Mutex::new(SignalRegistry::default()))
}

/// Outcome of checking active provider quota windows for a retry loop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuotaRecovery {
    /// No provider quota window is currently active.
    Clear,
    /// Every active quota window has a known recovery time.
    WaitUntil(i64),
    /// At least one active quota window has no known recovery time.
    Unknown,
}

/// Records the model-only deadline from the existing IPC observation path.
///
/// This projection can be updated by its owner, but cannot clear a provider
/// observation. Expired hints are removed without affecting physical windows.
pub fn record_rate_limit(model: &str, until_ms: i64) {
    let model = model.trim();
    if model.is_empty() {
        return;
    }
    let now = now_ms();
    let Ok(mut signals) = registry().lock() else {
        return;
    };
    signals.prune(now);
    if until_ms <= now {
        signals.legacy.remove(model);
        return;
    }
    if signals.legacy.len() >= MAX_SIGNALS && !signals.legacy.contains_key(model) {
        if let Some(oldest) = signals
            .legacy
            .iter()
            .min_by_key(|(_, until)| **until)
            .map(|(key, _)| key.clone())
        {
            signals.legacy.remove(&oldest);
        }
    }
    signals.legacy.insert(model.to_owned(), until_ms);
}

/// Atomically replaces only the model-only observations received from Core IPC.
/// Locally observed provider windows are not cleared by an absent IPC hint.
pub fn replace_rate_limit_hints(hints: impl IntoIterator<Item = (String, i64)>) {
    if let Ok(mut signals) = registry().lock() {
        signals.replace_legacy(hints, now_ms());
    }
}

fn record_provider_window(config: &LiteRouterConfig, model: &str, kind: WindowKind, until: i64) {
    let Some(key) = ProviderKey::new(config, model) else {
        return;
    };
    let observed = Instant::now();
    if let Ok(mut signals) = registry().lock() {
        signals.record_provider(key, kind, until, now_ms(), observed);
    }
}

fn relative_deadline(duration: Duration) -> i64 {
    let delta = i64::try_from(duration.as_millis()).unwrap_or(i64::MAX);
    now_ms().saturating_add(delta)
}

/// Records an exhausted quota without a confirmed recovery time.
pub(crate) fn record_quota_window_for(config: &LiteRouterConfig, model: &str, duration: Duration) {
    record_provider_window(
        config,
        model,
        WindowKind::UnknownQuota,
        relative_deadline(duration),
    );
}

/// Records an exhausted quota with a server-confirmed recovery timestamp.
pub(crate) fn record_known_quota_window_for(config: &LiteRouterConfig, model: &str, until_ms: i64) {
    record_provider_window(config, model, WindowKind::KnownQuota, until_ms);
}

/// Records a temporary provider cooldown and makes it visible to queued requests.
pub(crate) fn record_request_cooldown_for(
    config: &LiteRouterConfig,
    model: &str,
    duration: Duration,
) {
    record_provider_window(
        config,
        model,
        WindowKind::Cooldown,
        relative_deadline(duration),
    );
}

/// Clears only older observations from the exact successful provider request.
pub(crate) fn clear_provider_rate_limit(config: &LiteRouterConfig, model: &str, started: Instant) {
    let Some(key) = ProviderKey::new(config, model) else {
        return;
    };
    if let Ok(mut signals) = registry().lock() {
        signals.prune(now_ms());
        signals.clear_provider_success(&key, started);
    }
}

/// Explicitly forgets all recorded windows for a model.
/// Provider success and IPC synchronization use their narrower helpers.
pub fn clear_rate_limit(model: &str) {
    let Ok(mut signals) = registry().lock() else {
        return;
    };
    let model = model.trim();
    signals.legacy.remove(model);
    signals.providers.retain(|key, _| key.model != model);
}

/// Returns the longest remaining rate-limit window for this model.
pub fn rate_limited_until(model: &str) -> Option<i64> {
    let now = now_ms();
    let Ok(mut signals) = registry().lock() else {
        return None;
    };
    signals.prune(now);
    let model = model.trim();
    signals
        .legacy
        .get(model)
        .copied()
        .into_iter()
        .chain(
            signals
                .providers
                .iter()
                .filter_map(|(key, windows)| (key.model == model).then_some(windows.deadline())),
        )
        .max()
}

/// Returns the blocking cooldown deadline for a model, if one is active.
pub fn request_cooldown_until(model: &str) -> Option<i64> {
    let now = now_ms();
    let Ok(mut signals) = registry().lock() else {
        return None;
    };
    signals.prune(now);
    signals
        .providers
        .iter()
        .filter_map(|(key, windows)| {
            (key.model == model.trim() && windows.cooldown_until > now)
                .then_some(windows.cooldown_until)
        })
        .max()
}

/// Returns the longest active transient cooldown among all models.
pub fn request_cooldown_wait_duration() -> Duration {
    let now = now_ms();
    let Ok(mut signals) = registry().lock() else {
        return Duration::ZERO;
    };
    signals.prune(now);
    signals
        .providers
        .values()
        .map(|windows| windows.cooldown_until)
        .filter(|until| *until > now)
        .max()
        .map(|until| Duration::from_millis(until.saturating_sub(now) as u64))
        .unwrap_or_default()
}

/// Waits until an active transient cooldown for `model` expires.
pub async fn wait_for_request_cooldown(model: &str) {
    loop {
        let Some(until) = request_cooldown_until(model) else {
            return;
        };
        let now = now_ms();
        let delay = Duration::from_millis(until.saturating_sub(now).max(1) as u64);
        tokio::time::sleep(delay).await;
    }
}

/// Waits until every currently active transient model cooldown has expired.
pub async fn wait_for_any_request_cooldown() {
    loop {
        let delay = request_cooldown_wait_duration();
        if delay.is_zero() {
            return;
        }
        tokio::time::sleep(delay).await;
    }
}

/// Checks whether active quota windows allow waiting for a known recovery.
pub fn quota_recovery() -> QuotaRecovery {
    let now = now_ms();
    let Ok(mut signals) = registry().lock() else {
        return QuotaRecovery::Clear;
    };
    signals.prune(now);
    signals.quota_recovery(now)
}

/// Returns the longest active quota window so a retry loop can stop before calling the provider.
pub fn quota_window_wait_duration() -> Duration {
    let now = now_ms();
    let Ok(mut signals) = registry().lock() else {
        return Duration::ZERO;
    };
    signals.prune(now);
    signals
        .providers
        .values()
        .map(|windows| windows.unknown_quota_until.max(windows.known_quota_until))
        .filter(|until| *until > now)
        .max()
        .map(|until| Duration::from_millis(until.saturating_sub(now) as u64))
        .unwrap_or_default()
}

/// Returns a snapshot of all currently active model cooldown deadlines in Unix milliseconds.
pub fn active_rate_limits() -> HashMap<String, i64> {
    let now = now_ms();
    let Ok(mut signals) = registry().lock() else {
        return HashMap::new();
    };
    signals.prune(now);
    signals.active_projection(now)
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| i64::try_from(duration.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(key: &str) -> LiteRouterConfig {
        LiteRouterConfig {
            api_key: key.to_owned(),
            base_url: "https://example.invalid/v1".to_owned(),
            model: "model".to_owned(),
        }
    }

    fn key(credential: &str, model: &str) -> ProviderKey {
        ProviderKey::new(&config(credential), model).expect("nonempty model")
    }

    #[test]
    fn legacy_snapshot_tracks_updates_and_expiration() {
        let model = "rate-limit-test-model";
        clear_rate_limit(model);
        assert_eq!(rate_limited_until(model), None);
        let now = now_ms();
        record_rate_limit(model, now + 60_000);
        assert_eq!(rate_limited_until(model), Some(now + 60_000));
        record_rate_limit(model, now + 30_000);
        assert_eq!(rate_limited_until(model), Some(now + 30_000));
        record_rate_limit(model, now);
        assert_eq!(rate_limited_until(model), None);
        record_rate_limit("", 1);
        assert_eq!(rate_limited_until(""), None);
    }

    #[test]
    fn shorter_cooldown_and_expired_hint_do_not_erase_longer_provider_window() {
        let mut registry = SignalRegistry::default();
        let observed = Instant::now();
        let key = key("one", "model");
        registry.record_provider(key.clone(), WindowKind::Cooldown, 300, 100, observed);
        registry.record_provider(key.clone(), WindowKind::Cooldown, 250, 100, observed);
        registry.record_provider(key, WindowKind::Cooldown, 90, 100, observed);
        assert_eq!(registry.active_projection(100).get("model"), Some(&300));
        assert!(registry.active_projection(300).is_empty());
    }

    #[test]
    fn unknown_quota_remains_unknown_until_its_own_window_expires() {
        let mut registry = SignalRegistry::default();
        let observed = Instant::now();
        let key = key("one", "model");
        registry.record_provider(key.clone(), WindowKind::UnknownQuota, 250, 100, observed);
        registry.record_provider(key.clone(), WindowKind::KnownQuota, 300, 100, observed);
        registry.record_provider(key, WindowKind::Cooldown, 200, 100, observed);
        assert_eq!(registry.quota_recovery(100), QuotaRecovery::Unknown);
        assert_eq!(registry.quota_recovery(250), QuotaRecovery::WaitUntil(300));
        assert_eq!(registry.quota_recovery(300), QuotaRecovery::Clear);
    }

    #[test]
    fn success_only_clears_older_observations_of_exact_provider_model() {
        let mut registry = SignalRegistry::default();
        let observed = Instant::now();
        let later = observed + Duration::from_millis(1);
        let one = key("one", "model");
        let two = key("two", "model");
        let other_model = key("one", "other");
        let mut other_endpoint = config("one");
        other_endpoint.base_url = "https://other.invalid/v1".into();
        let other_endpoint = ProviderKey::new(&other_endpoint, "model").expect("model");
        registry.record_provider(one.clone(), WindowKind::KnownQuota, 250, 100, observed);
        registry.record_provider(two, WindowKind::UnknownQuota, 400, 100, observed);
        registry.record_provider(other_model, WindowKind::Cooldown, 350, 100, observed);
        registry.record_provider(other_endpoint, WindowKind::Cooldown, 375, 100, observed);
        registry.clear_provider_success(&one, observed);
        assert_eq!(registry.providers.len(), 4);
        registry.clear_provider_success(&one, later);
        assert_eq!(registry.providers.len(), 3);
        assert_eq!(registry.quota_recovery(100), QuotaRecovery::Unknown);
        assert_eq!(registry.active_projection(100).get("model"), Some(&400));
        assert_eq!(registry.active_projection(100).get("other"), Some(&350));
    }

    #[test]
    fn live_provider_windows_are_not_evicted_to_make_room_for_new_models() {
        let mut registry = SignalRegistry::default();
        let observed = Instant::now();
        for index in 0..=MAX_SIGNALS {
            registry.record_provider(
                key("one", &format!("model-{index}")),
                WindowKind::Cooldown,
                200,
                100,
                observed,
            );
        }
        assert_eq!(registry.active_projection(100).len(), MAX_SIGNALS + 1);
        registry.prune(200);
        assert!(registry.providers.is_empty());
    }

    #[test]
    fn ipc_snapshot_replacement_does_not_clear_live_provider_evidence() {
        let mut registry = SignalRegistry::default();
        let observed = Instant::now();
        registry.record_provider(
            key("one", "model"),
            WindowKind::Cooldown,
            300,
            100,
            observed,
        );
        registry.replace_legacy([("model".into(), 400), ("legacy".into(), 200)], 100);
        assert_eq!(registry.active_projection(100).get("model"), Some(&400));
        registry.replace_legacy([], 100);
        assert_eq!(registry.active_projection(100).get("model"), Some(&300));
        assert_eq!(registry.active_projection(100).get("legacy"), None);
    }

    #[test]
    fn quota_and_cooldown_are_separate_and_legacy_hint_does_not_clear_them() {
        let model = "rate-limit-quota-test-model";
        clear_rate_limit(model);
        let config = config("quota-key");
        let until = now_ms() + 60_000;
        record_known_quota_window_for(&config, model, until);
        assert_eq!(rate_limited_until(model), Some(until));
        assert_eq!(request_cooldown_until(model), None);
        record_rate_limit(model, now_ms());
        assert_eq!(rate_limited_until(model), Some(until));
        clear_rate_limit(model);
        assert_eq!(rate_limited_until(model), None);
    }
}
