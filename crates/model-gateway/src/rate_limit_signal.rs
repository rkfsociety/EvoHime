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

/// Opaque proof of an observed cooldown recorded for one exact provider key.
/// It is not serializable or constructible from provider-controlled metadata.
pub struct VerifiedRequestCooldown {
    key: ProviderKey,
    minimum_until_ms: i64,
    monotonic_until: Instant,
}

impl std::fmt::Debug for VerifiedRequestCooldown {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("VerifiedRequestCooldown")
    }
}

impl VerifiedRequestCooldown {
    fn remaining_in(
        &self,
        signals: &SignalRegistry,
        now: i64,
        monotonic_now: Instant,
    ) -> Option<Duration> {
        let until = signals.providers.get(&self.key)?.cooldown_until;
        if until <= now || until < self.minimum_until_ms {
            return None;
        }
        let current = Duration::from_millis(until.saturating_sub(now) as u64);
        Some(
            current.max(
                self.monotonic_until
                    .saturating_duration_since(monotonic_now),
            ),
        )
    }

    pub(crate) fn remaining(&self) -> Option<Duration> {
        let signals = registry().lock().ok()?;
        self.remaining_in(&signals, now_ms(), Instant::now())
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

/// Non-secret model-only diagnostic classification. Unknown quota deadlines
/// are a retry time, not evidence that the remote account will recover then.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RateLimitHintKind {
    /// A temporary provider request/concurrency cooldown.
    Cooldown,
    /// A provider quota with a confirmed reset timestamp.
    KnownQuota,
    /// A provider quota without a confirmed reset timestamp.
    UnknownQuota,
    /// An older aggregate observation without a classified origin.
    Unclassified,
}

/// Aggregate observation; never a per-credential admission decision.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RateLimitHint {
    /// Earliest planned recheck of the blocking window, in Unix milliseconds.
    pub until_ms: i64,
    /// Origin of the longest active window.
    pub kind: RateLimitHintKind,
}

#[derive(Default)]
struct SignalRegistry {
    // The existing Hive IPC projection has no credential identity; it remains
    // an aggregate observation, not an admission gate or a provider response.
    legacy: HashMap<String, i64>,
    legacy_details: HashMap<String, RateLimitHint>,
    providers: HashMap<ProviderKey, ProviderWindows>,
}

impl SignalRegistry {
    fn prune(&mut self, now: i64) {
        self.legacy.retain(|_, until| *until > now);
        self.legacy_details
            .retain(|model, hint| self.legacy.get(model) == Some(&hint.until_ms));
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
        self.legacy_details.clear();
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
        self.scoped_quota_recovery(None, now)
    }

    fn scoped_quota_recovery(&self, key: Option<&ProviderKey>, now: i64) -> QuotaRecovery {
        let mut until = None;
        for (candidate, windows) in &self.providers {
            if key.is_some_and(|key| {
                candidate.scope != key.scope
                    || (candidate.model != key.model && candidate.model != "*")
            }) {
                continue;
            }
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

    fn active_details(&self, now: i64) -> HashMap<String, RateLimitHint> {
        let mut result = HashMap::new();
        let rank = |kind: RateLimitHintKind| match kind {
            RateLimitHintKind::Unclassified => 0,
            RateLimitHintKind::Cooldown => 1,
            RateLimitHintKind::KnownQuota => 2,
            RateLimitHintKind::UnknownQuota => 3,
        };
        let mut merge = |model: &str, until_ms: i64, kind: RateLimitHintKind| {
            if until_ms <= now {
                return;
            }
            let candidate = RateLimitHint { until_ms, kind };
            result
                .entry(model.to_owned())
                .and_modify(|previous: &mut RateLimitHint| {
                    if (candidate.until_ms, rank(candidate.kind))
                        > (previous.until_ms, rank(previous.kind))
                    {
                        *previous = candidate;
                    }
                })
                .or_insert(candidate);
        };
        for (model, until) in &self.legacy {
            let kind = self
                .legacy_details
                .get(model)
                .filter(|hint| hint.until_ms == *until)
                .map_or(RateLimitHintKind::Unclassified, |hint| hint.kind);
            merge(model, *until, kind);
        }
        for (key, windows) in &self.providers {
            merge(
                &key.model,
                windows.cooldown_until,
                RateLimitHintKind::Cooldown,
            );
            merge(
                &key.model,
                windows.known_quota_until,
                RateLimitHintKind::KnownQuota,
            );
            merge(
                &key.model,
                windows.unknown_quota_until,
                RateLimitHintKind::UnknownQuota,
            );
        }
        result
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
    signals.legacy_details.remove(model);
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
            signals.legacy_details.remove(&oldest);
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

/// Replace IPC deadlines and validated classification in one lock; older Core
/// without typed hints stays unclassified and cannot invent source/reset data.
pub fn replace_rate_limit_observations(
    hints: impl IntoIterator<Item = (String, i64)>,
    details: HashMap<String, RateLimitHint>,
) {
    if let Ok(mut signals) = registry().lock() {
        let now = now_ms();
        signals.replace_legacy(hints, now);
        let validated = details
            .into_iter()
            .filter(|(model, hint)| signals.legacy.get(model) == Some(&hint.until_ms))
            .collect();
        signals.legacy_details = validated;
    }
}

/// Read the aggregate observation including source, with no credential data.
pub fn rate_limit_hint(model: &str) -> Option<RateLimitHint> {
    let now = now_ms();
    let mut signals = registry().lock().ok()?;
    signals.prune(now);
    signals.active_details(now).remove(model.trim())
}

/// Export backward-compatible timestamps and new classification atomically.
pub fn active_rate_limit_observations() -> (HashMap<String, i64>, HashMap<String, RateLimitHint>) {
    let now = now_ms();
    let Ok(mut signals) = registry().lock() else {
        return (HashMap::new(), HashMap::new());
    };
    signals.prune(now);
    (signals.active_projection(now), signals.active_details(now))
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

/// Record a positive exact-provider cooldown and obtain its independent
/// monotonic floor while the registry lock still proves the same key.
pub(crate) fn record_verified_request_cooldown_for(
    config: &LiteRouterConfig,
    model: &str,
    duration: Duration,
) -> Option<VerifiedRequestCooldown> {
    let key = ProviderKey::new(config, model)?;
    let delta = i64::try_from(duration.as_millis()).ok()?;
    if delta <= 0 {
        return None;
    }
    let mut signals = registry().lock().ok()?;
    let now = now_ms();
    let observed = Instant::now();
    let requested = now.checked_add(delta)?;
    signals.record_provider(key.clone(), WindowKind::Cooldown, requested, now, observed);
    let minimum_until_ms = signals.providers.get(&key)?.cooldown_until;
    if minimum_until_ms < requested {
        return None;
    }
    let floor = Duration::from_millis(minimum_until_ms.saturating_sub(now) as u64);
    Some(VerifiedRequestCooldown {
        key,
        minimum_until_ms,
        monotonic_until: observed.checked_add(floor)?,
    })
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
    signals.legacy_details.remove(model);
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

/// Exact route cooldown used for physical request admission.
pub(crate) fn request_cooldown_until_for(config: &LiteRouterConfig, model: &str) -> Option<i64> {
    let key = ProviderKey::new(config, model)?;
    let now = now_ms();
    let mut signals = registry().lock().ok()?;
    signals.prune(now);
    signals
        .providers
        .iter()
        .filter_map(|(candidate, windows)| {
            (candidate.scope == key.scope
                && (candidate.model == key.model || candidate.model == "*")
                && windows.cooldown_until > now)
                .then_some(windows.cooldown_until)
        })
        .max()
}

/// Exact route quota recovery; unrelated credentials and models cannot
/// delay this request. Wildcard account-level observations still apply.
pub(crate) fn quota_recovery_for(config: &LiteRouterConfig, model: &str) -> QuotaRecovery {
    let Some(key) = ProviderKey::new(config, model) else {
        return quota_recovery();
    };
    let now = now_ms();
    let Ok(mut signals) = registry().lock() else {
        return QuotaRecovery::Clear;
    };
    signals.prune(now);
    signals.scoped_quota_recovery(Some(&key), now)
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

    #[test]
    fn scoped_quota_does_not_inherit_other_provider_or_model_windows() {
        let now = 100;
        let observed = Instant::now();
        let mut registry = SignalRegistry::default();
        let selected = key("provider-a", "model-a");
        registry.record_provider(
            key("provider-b", "model-a"),
            WindowKind::UnknownQuota,
            500,
            now,
            observed,
        );
        registry.record_provider(
            key("provider-a", "model-b"),
            WindowKind::KnownQuota,
            700,
            now,
            observed,
        );
        assert_eq!(
            registry.scoped_quota_recovery(Some(&selected), now),
            QuotaRecovery::Clear
        );
        registry.record_provider(selected.clone(), WindowKind::KnownQuota, 300, now, observed);
        assert_eq!(
            registry.scoped_quota_recovery(Some(&selected), now),
            QuotaRecovery::WaitUntil(300)
        );
        registry.record_provider(
            key("provider-a", "*"),
            WindowKind::UnknownQuota,
            800,
            now,
            observed,
        );
        assert_eq!(
            registry.scoped_quota_recovery(Some(&selected), now),
            QuotaRecovery::Unknown
        );
    }

    #[test]
    fn exact_cooldown_witness_rejects_other_keys_and_preserves_floor() {
        let now = Instant::now();
        let wanted = ProviderKey {
            scope: "scope-a".into(),
            model: "same-model".into(),
        };
        let other = ProviderKey {
            scope: "scope-b".into(),
            model: "same-model".into(),
        };
        let witness = VerifiedRequestCooldown {
            key: wanted.clone(),
            minimum_until_ms: 500,
            monotonic_until: now + Duration::from_millis(400),
        };
        let mut registry = SignalRegistry::default();
        registry.record_provider(other, WindowKind::Cooldown, 900, 100, now);
        assert!(witness.remaining_in(&registry, 100, now).is_none());
        registry.record_provider(wanted.clone(), WindowKind::Cooldown, 300, 100, now);
        assert!(witness.remaining_in(&registry, 100, now).is_none());
        registry.record_provider(wanted.clone(), WindowKind::Cooldown, 500, 100, now);
        // A wall-clock jump must not shorten the independent monotonic floor.
        assert_eq!(
            witness.remaining_in(&registry, 400, now),
            Some(Duration::from_millis(400))
        );
        registry.record_provider(wanted.clone(), WindowKind::Cooldown, 800, 100, now);
        assert_eq!(
            witness.remaining_in(&registry, 400, now + Duration::from_millis(350)),
            Some(Duration::from_millis(400))
        );
        registry.clear_provider_success(&wanted, now + Duration::from_millis(1));
        assert!(witness.remaining_in(&registry, 100, now).is_none());
    }

    #[test]
    fn typed_aggregate_preserves_unknown_quota_and_legacy_compatibility() {
        let now = 100;
        let mut registry = SignalRegistry::default();
        let observed = Instant::now();
        registry.record_provider(key("one", "a"), WindowKind::Cooldown, 300, now, observed);
        registry.record_provider(
            key("one", "a"),
            WindowKind::UnknownQuota,
            500,
            now,
            observed,
        );
        registry.record_provider(key("two", "b"), WindowKind::KnownQuota, 600, now, observed);
        let details = registry.active_details(now);
        assert_eq!(
            details["a"],
            RateLimitHint {
                until_ms: 500,
                kind: RateLimitHintKind::UnknownQuota
            }
        );
        assert_eq!(
            details["b"],
            RateLimitHint {
                until_ms: 600,
                kind: RateLimitHintKind::KnownQuota
            }
        );
        registry.replace_legacy([("c".into(), 700)], now);
        assert_eq!(
            registry.active_details(now)["c"].kind,
            RateLimitHintKind::Unclassified
        );
        assert_eq!(registry.active_projection(now)["a"], 500);
        registry.prune(501);
        assert!(!registry.active_details(501).contains_key("a"));
    }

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
