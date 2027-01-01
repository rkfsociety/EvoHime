//! Shared request accounting and provider-reported rate-limit windows.

use crate::config::{LimitResetSchedule, ModelRateLimitConfig};
use serde::Serialize;
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::{
    atomic::{AtomicU64, Ordering},
    Arc, Mutex, OnceLock,
};
use std::time::{Duration, Instant};
use tokio::sync::Notify;

/// A request-count window explicitly identified by the provider.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReportedRequestWindow {
    /// Requests per minute.
    Rpm,
    /// Requests per hour.
    Rph,
    /// Requests per four hours.
    Rp4h,
    /// Requests per day.
    Rpd,
}

impl ReportedRequestWindow {
    /// Stable storage identifier; never a token or credit window.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Rpm => "rpm",
            Self::Rph => "rph",
            Self::Rp4h => "rp4h",
            Self::Rpd => "rpd",
        }
    }
}

/// Numeric per-model cap from a fresh provider observation, not an admission decision.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReportedRequestLimit {
    /// Exact provider-identified request window.
    pub window: ReportedRequestWindow,
    /// Positive integer request limit.
    pub limit: u64,
    /// Local time at which the provider response was fetched.
    pub observed_at_ms: i64,
}

/// One configured or provider-reported rate-limit window.
#[derive(Clone, Serialize)]
pub struct LimitWindow {
    /// Window name, such as rpm or tpm.
    pub kind: String,
    /// Known limit in this window.
    pub limit: u64,
    /// Remaining capacity, when known.
    pub remaining: u64,
    /// Earliest known recovery time in Unix milliseconds.
    pub reset_at_ms: Option<i64>,
    /// Whether the value comes from the provider or local accounting.
    pub source: String,
}

/// A model's current request and token windows.
#[derive(Clone, Serialize)]
pub struct ModelWindows {
    /// Model identifier.
    pub model: String,
    /// Window observations.
    pub windows: Vec<LimitWindow>,
}

#[derive(Default)]
struct State {
    events: VecDeque<(i64, u64, u64)>,
    configured: Vec<(String, u64, i64, bool)>,
    reported: Vec<LimitWindow>,
    model: String,
    schedule: LimitResetSchedule,
    last_request_start_ms: Option<i64>,
    start_interval_ms: i64,
}

fn states() -> &'static Mutex<HashMap<String, State>> {
    static STATES: OnceLock<Mutex<HashMap<String, State>>> = OnceLock::new();
    STATES.get_or_init(|| Mutex::new(HashMap::new()))
}

fn now_ms() -> i64 {
    crate::providers::current_unix_ms()
}

fn windows(config: ModelRateLimitConfig) -> Vec<(String, u64, i64, bool)> {
    if !config.enabled {
        return Vec::new();
    }
    let mut result = Vec::new();
    for (kind, cap, ms) in [
        ("rpm", u64::from(config.rpm), 60_000),
        ("rph", u64::from(config.rph), 3_600_000),
        ("rp4h", u64::from(config.rp4h), 14_400_000),
        ("rpd", u64::from(config.rpd), 86_400_000),
    ] {
        if cap > 0 {
            result.push((kind.into(), cap, ms, false));
        }
    }
    if config.tpm > 0 {
        result.push(("tpm".into(), config.tpm, 60_000, true));
    }
    if let Some(cap) = config.daily_token_quota.filter(|cap| *cap > 0) {
        result.push(("tpd".into(), cap, 86_400_000, true));
    }
    result
}

fn in_window(state: &State, now: i64, ms: i64, at: i64) -> bool {
    at > now.saturating_sub(ms)
        && (!state.schedule.enabled || at >= state.schedule.window_start_ms(now))
}

fn event_expiry(state: &State, now: i64, ms: i64, at: i64) -> i64 {
    let expiry = at.saturating_add(ms);
    if state.schedule.enabled {
        expiry.min(state.schedule.next_reset_ms(now))
    } else {
        expiry
    }
}

fn window_used(state: &State, now: i64, ms: i64, tokens: bool) -> u128 {
    state
        .events
        .iter()
        .filter(|(at, _, _)| in_window(state, now, ms, *at))
        .map(|(_, count, _)| if tokens { u128::from(*count) } else { 1 })
        .sum()
}

fn window_available_at(
    state: &State,
    now: i64,
    cap: u64,
    ms: i64,
    tokens: bool,
    needed: u64,
) -> Option<i64> {
    if needed == 0 {
        return None;
    }
    // Account for the full deficit even if a configured cap was lowered
    // below existing usage. Saturating remaining capacity alone loses this
    // information and can wake the queue repeatedly before a slot is free.
    let deficit = window_used(state, now, ms, tokens)
        .saturating_add(u128::from(needed))
        .saturating_sub(u128::from(cap));
    if deficit == 0 {
        return None;
    }
    let mut released = 0u128;
    for (at, count, _) in state
        .events
        .iter()
        .filter(|(at, _, _)| in_window(state, now, ms, *at))
    {
        released += if tokens { u128::from(*count) } else { 1 };
        if released >= deficit {
            return Some(event_expiry(state, now, ms, *at));
        }
    }
    None
}

fn capacity(state: &State, now: i64, cap: u64, ms: i64, tokens: bool) -> (u64, Option<i64>) {
    let used = window_used(state, now, ms, tokens);
    let remaining = u128::from(cap).saturating_sub(used) as u64;
    let reset = if remaining == 0 {
        window_available_at(state, now, cap, ms, tokens, 1)
    } else {
        state
            .events
            .iter()
            .find(|(at, count, _)| in_window(state, now, ms, *at) && (!tokens || *count > 0))
            .map(|(at, _, _)| event_expiry(state, now, ms, *at))
    };
    (remaining, reset)
}

// Keep known provider windows even on routes without local caps. A full
// bounded registry must never turn a configured/reported limit off.
const MAX_ROUTE_STATES: usize = 512;
fn route_state_is_active(state: &State, now: i64) -> bool {
    state
        .events
        .back()
        .is_some_and(|(at, _, _)| now.saturating_sub(*at) < 86_400_000)
        || state
            .last_request_start_ms
            .is_some_and(|last| last.saturating_add(state.start_interval_ms) > now)
        || state
            .reported
            .iter()
            .any(|window| window.reset_at_ms.is_some_and(|reset| reset > now))
}

fn make_route_room(
    states: &mut HashMap<String, State>,
    routes: &[RouteAdmission<'_>],
    now: i64,
) -> bool {
    let fits = |states: &HashMap<String, State>| {
        states.len()
            + routes
                .iter()
                .filter(|route| !states.contains_key(&route.key))
                .count()
            <= MAX_ROUTE_STATES
    };
    if !fits(states) {
        states.retain(|key, state| {
            routes.iter().any(|route| &route.key == key) || route_state_is_active(state, now)
        });
    }
    fits(states)
}

pub(crate) fn route_key(base_url: &str, api_key: &str, model: &str) -> String {
    use std::hash::{Hash, Hasher};
    let mut hash = std::collections::hash_map::DefaultHasher::new();
    (base_url, api_key, model).hash(&mut hash);
    format!("{:016x}", hash.finish())
}

pub(crate) fn estimate_tokens(
    messages: &[crate::providers::ChatMessage],
    max_output: Option<u32>,
) -> u64 {
    let chars = messages.iter().fold(0u64, |sum, message| {
        sum.saturating_add(message.content.chars().count() as u64)
    });
    chars.saturating_add(3) / 4 + u64::from(max_output.unwrap_or(0))
}

#[derive(Clone)]
pub(crate) struct Reservation {
    model_key: String,
    keys: Vec<String>,
    id: u64,
}

impl Reservation {
    pub(crate) fn record_usage(&self, tokens: u64) {
        let Ok(mut states) = states().lock() else {
            return;
        };
        for key in &self.keys {
            if let Some(state) = states.get_mut(key) {
                if let Some(event) = state.events.iter_mut().find(|(_, _, id)| *id == self.id) {
                    event.1 = tokens;
                }
            }
        }
    }

    pub(crate) fn model_key(&self) -> &str {
        &self.model_key
    }
}

pub(crate) fn response_reservation(response: &reqwest::Response) -> Option<Reservation> {
    response.extensions().get::<Reservation>().cloned()
}

struct RouteAdmission<'a> {
    key: String,
    model: &'a str,
    config: ModelRateLimitConfig,
}

pub(crate) async fn acquire_route(
    base_url: &str,
    api_key: &str,
    model: &str,
    configs: &HashMap<String, ModelRateLimitConfig>,
    estimated_tokens: u64,
) -> Reservation {
    static NEXT_ID: AtomicU64 = AtomicU64::new(1);
    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    let model_key = route_key(base_url, api_key, model);
    let mut routes = Vec::new();
    let model_config = configs.get(model).filter(|config| config.enabled).copied();
    if model_config.is_none() {
        if let Some(config) = configs.get("*").filter(|config| config.enabled) {
            routes.push(RouteAdmission {
                key: route_key(base_url, api_key, "*"),
                model: "*",
                config: *config,
            });
        }
    }
    routes.push(RouteAdmission {
        key: model_key.clone(),
        model,
        config: model_config.unwrap_or_default(),
    });
    loop {
        let delay = {
            let mut states = lock_or_recover(states());
            reserve_routes(&mut states, &routes, now_ms(), estimated_tokens, id)
        };
        match delay {
            Some(delay) => tokio::time::sleep(delay).await,
            None => break,
        }
    }
    Reservation {
        model_key,
        keys: routes.into_iter().map(|route| route.key).collect(),
        id,
    }
}

// Evaluate every applicable window under one lock before spending any of
// them. In particular a wildcard cap is not charged while the model-specific
// provider window still requires waiting. Cancellation during that wait
// does not leave a phantom request in the wildcard window.
fn reserve_routes(
    states: &mut HashMap<String, State>,
    routes: &[RouteAdmission<'_>],
    now: i64,
    estimated_tokens: u64,
    id: u64,
) -> Option<Duration> {
    if !make_route_room(states, routes, now) {
        // Release the mutex before waiting; never bypass a full registry.
        return Some(Duration::from_secs(60));
    }
    let mut wait_until = now;
    for route in routes {
        let state = states.entry(route.key.clone()).or_default();
        state.model = route.model.to_owned();
        state.configured = windows(route.config);
        state.schedule = route.config.reset_schedule();
        while state
            .events
            .front()
            .is_some_and(|(at, _, _)| now.saturating_sub(*at) >= 86_400_000)
        {
            state.events.pop_front();
        }
        // Space starts, not response completions. The shared endpoint,
        // credential and model ledger enforces this across concurrent callers
        // and gateway rebuilds. Zero RPM adds no interval.
        let rpm = u64::from(route.config.rpm);
        let auto_interval_ms = if rpm > 0 {
            60_000_u64.div_ceil(rpm) as i64
        } else {
            0
        };
        let custom_interval_ms = route
            .config
            .min_request_interval_ms
            .min(crate::config::RequestPacingConfig::MAX_INTERVAL_MS)
            as i64;
        state.start_interval_ms = if route.config.enabled {
            auto_interval_ms.max(custom_interval_ms)
        } else {
            0
        };
        if let Some(last_start) = state.last_request_start_ms {
            wait_until = wait_until.max(last_start.saturating_add(state.start_interval_ms));
        }
        for reported in &mut state.reported {
            if let Some(reset) = reported.reset_at_ms {
                if reset <= now {
                    reported.remaining = reported.limit;
                    reported.reset_at_ms = None;
                } else {
                    let needed = if reported.kind == "tokens" {
                        estimated_tokens.min(reported.limit)
                    } else {
                        1
                    };
                    if reported.remaining < needed {
                        wait_until = wait_until.max(reset);
                    }
                }
            }
        }
        for (_, cap, ms, tokens) in &state.configured {
            // A single oversized request must be allowed through an empty window.
            let needed = if *tokens {
                estimated_tokens.min(*cap)
            } else {
                1
            };
            if let Some(expiry) = window_available_at(state, now, *cap, *ms, *tokens, needed) {
                wait_until = wait_until.max(expiry);
            }
        }
    }
    if wait_until > now {
        return Some(Duration::from_millis(wait_until.saturating_sub(now) as u64));
    }
    for route in routes {
        let state = states.entry(route.key.clone()).or_default();
        state.last_request_start_ms = Some(now);
        if !state.configured.is_empty() {
            state.events.push_back((now, estimated_tokens, id));
        }
        for reported in &mut state.reported {
            let used = if reported.kind == "tokens" {
                estimated_tokens
            } else {
                1
            };
            reported.remaining = reported.remaining.saturating_sub(used);
        }
    }
    None
}

/// Largest effective concurrency cap accepted for one credential queue.
const MAX_CONCURRENCY_LIMIT: u32 = 256;
const MAX_CONCURRENCY_QUEUES: usize = 256;

/// One physical queue per endpoint/credential, irrespective of the selected
/// model or a changed local limit. Active leases keep their own cap until
/// they finish; new requests also honor the provider's learned cap.
#[derive(Debug, Default)]
struct ConcurrencyState {
    active: BTreeMap<u32, u32>,
    learned_limit: Option<u32>,
    next_start: Option<Instant>,
}

#[derive(Debug, PartialEq, Eq)]
enum ConcurrencyAdmission {
    Reserved,
    WaitForRelease,
    WaitUntil(Instant),
}

impl ConcurrencyState {
    fn reserve(&mut self, requested_limit: u32, now: Instant) -> ConcurrencyAdmission {
        if let Some(deadline) = self.next_start.filter(|deadline| *deadline > now) {
            return ConcurrencyAdmission::WaitUntil(deadline);
        }
        let limit = requested_limit
            .min(self.learned_limit.unwrap_or(MAX_CONCURRENCY_LIMIT))
            .min(
                self.active
                    .keys()
                    .next()
                    .copied()
                    .unwrap_or(MAX_CONCURRENCY_LIMIT),
            );
        let in_flight = self.active.values().copied().sum::<u32>();
        if in_flight >= limit {
            return ConcurrencyAdmission::WaitForRelease;
        }
        *self.active.entry(requested_limit).or_default() += 1;
        ConcurrencyAdmission::Reserved
    }

    fn release(&mut self, requested_limit: u32) {
        if let Some(count) = self.active.get_mut(&requested_limit) {
            *count = count.saturating_sub(1);
            if *count == 0 {
                self.active.remove(&requested_limit);
            }
        }
    }

    fn observe_error(&mut self, now: Instant, delay: Duration) {
        self.learned_limit = Some(1);
        if !delay.is_zero() {
            let deadline = now
                .checked_add(delay)
                .unwrap_or_else(|| now + Duration::from_secs(86_400));
            self.next_start = Some(
                self.next_start
                    .map_or(deadline, |current| current.max(deadline)),
            );
        }
    }
}

#[derive(Debug, Default)]
struct ConcurrencyQueue {
    state: Mutex<ConcurrencyState>,
    // Exactly one waiter evaluates admission, preserving FIFO across different
    // requested caps. Notifications from lease drop cannot be lost: notify_one
    // retains a permit even if the head has not started waiting yet.
    head: tokio::sync::Mutex<()>,
    changed: Notify,
}

fn concurrency_queues() -> &'static Mutex<HashMap<String, Arc<ConcurrencyQueue>>> {
    static QUEUES: OnceLock<Mutex<HashMap<String, Arc<ConcurrencyQueue>>>> = OnceLock::new();
    QUEUES.get_or_init(|| Mutex::new(HashMap::new()))
}

fn concurrency_scope(base_url: &str, api_key: &str) -> String {
    route_key(base_url, api_key, "concurrency")
}

fn lock_or_recover<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    match mutex.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

fn get_concurrency_queue(
    queues: &mut HashMap<String, Arc<ConcurrencyQueue>>,
    scope: &str,
    now: Instant,
) -> Option<Arc<ConcurrencyQueue>> {
    if let Some(queue) = queues.get(scope) {
        return Some(Arc::clone(queue));
    }
    if queues.len() >= MAX_CONCURRENCY_QUEUES {
        // A queue referenced by any lease or waiter, or holding a live
        // provider pause, cannot be discarded to make room for a new key.
        queues.retain(|_, queue| {
            Arc::strong_count(queue) > 1
                || lock_or_recover(&queue.state)
                    .next_start
                    .is_some_and(|deadline| deadline > now)
        });
    }
    if queues.len() >= MAX_CONCURRENCY_QUEUES {
        return None;
    }
    let queue = Arc::new(ConcurrencyQueue::default());
    queues.insert(scope.to_owned(), Arc::clone(&queue));
    Some(queue)
}

/// Holds one physical provider slot until the response is consumed or dropped.
#[derive(Debug)]
pub(crate) struct ConcurrencyLease {
    queue: Arc<ConcurrencyQueue>,
    requested_limit: u32,
}

impl Drop for ConcurrencyLease {
    fn drop(&mut self) {
        lock_or_recover(&self.queue.state).release(self.requested_limit);
        self.queue.changed.notify_one();
    }
}

async fn admit_concurrency(
    queue: &Arc<ConcurrencyQueue>,
    requested_limit: u32,
) -> ConcurrencyLease {
    let requested_limit = requested_limit.clamp(1, MAX_CONCURRENCY_LIMIT);
    let _head = queue.head.lock().await;
    loop {
        let admission = {
            let mut state = lock_or_recover(&queue.state);
            state.reserve(requested_limit, Instant::now())
        };
        match admission {
            ConcurrencyAdmission::Reserved => {
                return ConcurrencyLease {
                    queue: Arc::clone(queue),
                    requested_limit,
                };
            }
            ConcurrencyAdmission::WaitForRelease => queue.changed.notified().await,
            ConcurrencyAdmission::WaitUntil(deadline) => {
                tokio::select! {
                    _ = tokio::time::sleep_until(tokio::time::Instant::from_std(deadline)) => {}
                    _ = queue.changed.notified() => {}
                }
            }
        }
    }
}

/// Waits in the shared FIFO queue for one in-flight request slot. The physical
/// endpoint/credential key does not include model or cap. Cancellation while
/// waiting cannot spend a slot; dropping the response returns exactly one.
pub(crate) async fn acquire_concurrency(
    base_url: &str,
    api_key: &str,
    requested_limit: u32,
) -> ConcurrencyLease {
    let scope = concurrency_scope(base_url, api_key);
    let queue = loop {
        let next = {
            let mut queues = lock_or_recover(concurrency_queues());
            get_concurrency_queue(&mut queues, &scope, Instant::now())
        };
        if let Some(queue) = next {
            break queue;
        }
        // Registry saturation never creates an unregistered parallel queue.
        tokio::time::sleep(Duration::from_secs(1)).await;
    };
    admit_concurrency(&queue, requested_limit).await
}

/// Records a concurrency rejection and schedules an adaptive provider pause.
pub(crate) fn record_concurrency_error(base_url: &str, api_key: &str, delay: Duration) {
    let scope = concurrency_scope(base_url, api_key);
    let now = Instant::now();
    let queue = {
        let mut queues = lock_or_recover(concurrency_queues());
        get_concurrency_queue(&mut queues, &scope, now)
    };
    if let Some(queue) = queue {
        lock_or_recover(&queue.state).observe_error(now, delay);
        queue.changed.notify_one();
    }
}

/// Clears only an expired adaptive pause after a successful provider request.
pub(crate) fn record_concurrency_success(base_url: &str, api_key: &str) {
    let scope = concurrency_scope(base_url, api_key);
    let queue = lock_or_recover(concurrency_queues()).get(&scope).cloned();
    if let Some(queue) = queue {
        let mut state = lock_or_recover(&queue.state);
        if state
            .next_start
            .is_some_and(|deadline| deadline <= Instant::now())
        {
            state.next_start = None;
        }
    }
}

fn reset_duration(value: &str) -> Option<i64> {
    let value = value.trim();
    if let Ok(seconds) = value.parse::<f64>() {
        return (seconds.is_finite() && seconds >= 0.0).then_some((seconds * 1000.0) as i64);
    }
    if let Some(ms) = value.strip_suffix("ms") {
        return ms
            .parse::<f64>()
            .ok()
            .filter(|n| n.is_finite() && *n >= 0.0)
            .map(|n| n as i64);
    }
    let mut digits = String::new();
    let mut millis = 0i64;
    for ch in value.chars() {
        if ch.is_ascii_digit() || ch == '.' {
            digits.push(ch);
        } else {
            let number: f64 = digits.parse().ok()?;
            let unit = match ch {
                'h' => 3_600_000,
                'm' => 60_000,
                's' => 1_000,
                _ => return None,
            };
            millis = millis.saturating_add((number * unit as f64) as i64);
            digits.clear();
        }
    }
    digits.is_empty().then_some(millis)
}

pub(crate) fn reported_recovery(headers: &reqwest::header::HeaderMap) -> Option<Duration> {
    let mut delay = None;
    for unit in ["requests", "tokens"] {
        let remaining = headers
            .get(format!("x-ratelimit-remaining-{unit}").as_str())
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.parse::<u64>().ok());
        if remaining == Some(0) {
            if let Some(ms) = headers
                .get(format!("x-ratelimit-reset-{unit}").as_str())
                .and_then(|v| v.to_str().ok())
                .and_then(reset_duration)
                .filter(|ms| *ms > 0)
            {
                let duration = Duration::from_millis(ms as u64);
                delay = Some(delay.map_or(duration, |previous: Duration| previous.max(duration)));
            }
        }
    }
    delay
}

/// Records standard rate-limit response headers without retaining credentials.
pub fn observe_headers(route: &str, headers: &reqwest::header::HeaderMap) {
    let Ok(mut states) = states().lock() else {
        return;
    };
    let Some(state) = states.get_mut(route) else {
        return;
    };
    let now = now_ms();
    for (kind, unit) in [("requests", "requests"), ("tokens", "tokens")] {
        let read = |prefix: &str| {
            headers
                .get(format!("x-ratelimit-{prefix}-{unit}").as_str())
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.parse::<u64>().ok())
        };
        if let (Some(limit), Some(remaining)) = (read("limit"), read("remaining")) {
            state.reported.retain(|w| w.kind != kind);
            state.reported.push(LimitWindow {
                kind: kind.into(),
                limit,
                remaining,
                reset_at_ms: headers
                    .get(format!("x-ratelimit-reset-{unit}").as_str())
                    .and_then(|v| v.to_str().ok())
                    .and_then(reset_duration)
                    .map(|delay| now.saturating_add(delay)),
                source: "provider".into(),
            });
        }
    }
}

/// Returns local estimates and the most recent provider observations.
pub fn snapshot() -> Vec<ModelWindows> {
    let Ok(states) = states().lock() else {
        return Vec::new();
    };
    let now = now_ms();
    let mut result = Vec::new();
    for state in states.values() {
        let mut rows = Vec::new();
        for (kind, cap, ms, tokens) in &state.configured {
            let (remaining, reset) = capacity(state, now, *cap, *ms, *tokens);
            rows.push(LimitWindow {
                kind: kind.clone(),
                limit: *cap,
                remaining,
                reset_at_ms: reset,
                source: "local_estimate".into(),
            });
        }
        rows.extend(state.reported.iter().cloned().map(|mut window| {
            if window.reset_at_ms.is_some_and(|reset| reset <= now) {
                window.remaining = window.limit;
                window.reset_at_ms = None;
            }
            window
        }));
        if !rows.is_empty() {
            result.push(ModelWindows {
                model: state.model.clone(),
                windows: rows,
            });
        }
    }
    result.sort_by(|a, b| a.model.cmp(&b.model));
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parses_provider_reset_durations() {
        assert_eq!(reset_duration("1m2.5s"), Some(62_500));
        assert_eq!(reset_duration("250ms"), Some(250));
        assert_eq!(reset_duration("2"), Some(2_000));
        assert_eq!(reset_duration("invalid"), None);
    }

    #[test]
    fn concurrency_mixed_caps_and_learned_limit_share_one_active_count() {
        let now = Instant::now();
        let mut state = ConcurrencyState::default();
        assert_eq!(state.reserve(3, now), ConcurrencyAdmission::Reserved);
        assert_eq!(state.reserve(1, now), ConcurrencyAdmission::WaitForRelease);
        assert_eq!(state.reserve(3, now), ConcurrencyAdmission::Reserved);
        state.observe_error(now, Duration::from_secs(2));
        assert_eq!(
            state.reserve(3, now),
            ConcurrencyAdmission::WaitUntil(now + Duration::from_secs(2))
        );
        let recovered = now + Duration::from_secs(2);
        state.release(3);
        assert_eq!(
            state.reserve(3, recovered),
            ConcurrencyAdmission::WaitForRelease
        );
        state.release(3);
        assert_eq!(state.reserve(3, recovered), ConcurrencyAdmission::Reserved);
        assert_eq!(
            state.reserve(2, recovered),
            ConcurrencyAdmission::WaitForRelease
        );
        state.release(3);
        assert!(state.active.is_empty());
    }

    #[tokio::test]
    async fn mixed_cap_wait_cancellation_and_drop_do_not_lose_slots() {
        let queue = Arc::new(ConcurrencyQueue::default());
        let first = admit_concurrency(&queue, 1).await;
        assert!(
            tokio::time::timeout(Duration::from_millis(10), admit_concurrency(&queue, 4))
                .await
                .is_err()
        );
        assert_eq!(
            lock_or_recover(&queue.state).active.values().sum::<u32>(),
            1
        );
        let waiting_queue = Arc::clone(&queue);
        let mut waiting = tokio::spawn(async move { admit_concurrency(&waiting_queue, 4).await });
        assert!(
            tokio::time::timeout(Duration::from_millis(10), &mut waiting)
                .await
                .is_err()
        );
        drop(first);
        let second = tokio::time::timeout(Duration::from_secs(1), waiting)
            .await
            .expect("slot released")
            .expect("waiter did not panic");
        let third = tokio::time::timeout(Duration::from_secs(1), admit_concurrency(&queue, 4))
            .await
            .expect("same shared queue supports the remaining cap");
        drop(second);
        drop(third);
        assert!(lock_or_recover(&queue.state).active.is_empty());
    }

    #[test]
    fn concurrency_registry_never_creates_untracked_queue_under_pressure() {
        let now = Instant::now();
        let mut queues = HashMap::new();
        let handles = (0..MAX_CONCURRENCY_QUEUES)
            .map(|index| get_concurrency_queue(&mut queues, &index.to_string(), now).expect("room"))
            .collect::<Vec<_>>();
        assert!(get_concurrency_queue(&mut queues, "overflow", now).is_none());
        let existing = get_concurrency_queue(&mut queues, "0", now).expect("existing");
        assert!(Arc::ptr_eq(&existing, &handles[0]));
        lock_or_recover(&existing.state).observe_error(now, Duration::from_secs(2));
        drop(existing);
        drop(handles);
        assert!(get_concurrency_queue(&mut queues, "overflow", now).is_some());
        assert!(queues.contains_key("0"));
        assert_eq!(queues.len(), 2);
    }

    #[test]
    fn rolling_tokens_and_requests_have_distinct_capacity() {
        let state = State {
            events: VecDeque::from([(1_000, 30, 1), (2_000, 40, 2)]),
            ..Default::default()
        };
        assert_eq!(
            capacity(&state, 3_000, 100, 60_000, true),
            (30, Some(61_000))
        );
        assert_eq!(capacity(&state, 3_000, 5, 60_000, false), (3, Some(61_000)));
        assert_eq!(capacity(&state, 62_000, 100, 60_000, true), (100, None));
    }

    #[test]
    fn first_request_at_fixed_reset_is_counted_but_old_request_is_not() {
        let reset = 86_400_000;
        let state = State {
            events: VecDeque::from([(reset - 1, 10, 1), (reset, 20, 2)]),
            schedule: LimitResetSchedule {
                enabled: true,
                ..Default::default()
            },
            ..Default::default()
        };
        assert_eq!(
            capacity(&state, reset, 1, 60_000, false),
            (0, Some(reset + 60_000))
        );
        assert_eq!(
            window_available_at(&state, reset, 1, 60_000, false, 1),
            Some(reset + 60_000)
        );
        assert_eq!(
            capacity(&state, reset, 20, 60_000, true),
            (0, Some(reset + 60_000))
        );
        assert_eq!(
            capacity(&state, reset + 60_000, 1, 60_000, false),
            (1, None)
        );
    }

    #[test]
    fn lowered_cap_waits_until_actual_capacity_is_available() {
        let state = State {
            events: VecDeque::from([(1000, 40, 1), (2000, 40, 2), (3000, 40, 3)]),
            ..Default::default()
        };
        assert_eq!(
            window_available_at(&state, 4000, 2, 60_000, false, 1),
            Some(62_000)
        );
        assert_eq!(capacity(&state, 4000, 2, 60_000, false), (0, Some(62_000)));
        assert_eq!(
            window_available_at(&state, 4000, 70, 60_000, true, 30),
            Some(62_000)
        );
        assert_eq!(
            window_available_at(&state, 62_000, 70, 60_000, true, 30),
            None
        );
    }

    #[test]
    fn registry_preserves_known_provider_windows_without_local_caps() {
        let now = 100_000;
        let mut states = HashMap::new();
        for i in 0..MAX_ROUTE_STATES {
            states.insert(
                i.to_string(),
                State {
                    reported: vec![LimitWindow {
                        kind: "requests".into(),
                        limit: 1,
                        remaining: 0,
                        reset_at_ms: Some(now + 1000),
                        source: "provider".into(),
                    }],
                    ..Default::default()
                },
            );
        }
        let new = [RouteAdmission {
            key: "new".into(),
            model: "new",
            config: ModelRateLimitConfig::default(),
        }];
        let existing = [RouteAdmission {
            key: "0".into(),
            model: "0",
            config: ModelRateLimitConfig::default(),
        }];
        assert!(!make_route_room(&mut states, &new, now));
        assert_eq!(states.len(), MAX_ROUTE_STATES);
        assert!(make_route_room(&mut states, &existing, now));
        assert!(make_route_room(&mut states, &new, now + 1000));
        assert!(states.is_empty());
    }

    #[test]
    fn registry_requires_room_for_all_routes_before_reservation() {
        let now = 100_000;
        let mut states = (0..MAX_ROUTE_STATES - 1)
            .map(|i| {
                (
                    i.to_string(),
                    State {
                        events: VecDeque::from([(now, 1, i as u64)]),
                        ..Default::default()
                    },
                )
            })
            .collect::<HashMap<_, _>>();
        let routes = [
            RouteAdmission {
                key: "shared".into(),
                model: "*",
                config: ModelRateLimitConfig::default(),
            },
            RouteAdmission {
                key: "model".into(),
                model: "test",
                config: ModelRateLimitConfig::default(),
            },
        ];
        assert_eq!(
            reserve_routes(&mut states, &routes, now, 10, 1000),
            Some(Duration::from_secs(60))
        );
        assert_eq!(states.len(), MAX_ROUTE_STATES - 1);
        assert!(!states.contains_key("shared"));
        assert!(!states.contains_key("model"));
    }

    #[test]
    fn wildcard_and_provider_window_are_reserved_at_the_same_instant() {
        let now = 100_000;
        let mut states = HashMap::from([(
            "model".into(),
            State {
                reported: vec![LimitWindow {
                    kind: "requests".into(),
                    limit: 1,
                    remaining: 0,
                    reset_at_ms: Some(now + 90_000),
                    source: "provider".into(),
                }],
                ..Default::default()
            },
        )]);
        let routes = [
            RouteAdmission {
                key: "shared".into(),
                model: "*",
                config: ModelRateLimitConfig {
                    enabled: true,
                    rpm: 1,
                    ..Default::default()
                },
            },
            RouteAdmission {
                key: "model".into(),
                model: "test",
                config: ModelRateLimitConfig::default(),
            },
        ];
        assert_eq!(
            reserve_routes(&mut states, &routes, now, 10, 1),
            Some(Duration::from_secs(90))
        );
        // A cancelled or repeatedly polled admission leaves the common cap untouched.
        assert!(states["shared"].events.is_empty());
        assert_eq!(
            reserve_routes(&mut states, &routes, now + 60_000, 10, 1),
            Some(Duration::from_secs(30))
        );
        assert!(states["shared"].events.is_empty());
        let dispatch = now + 90_000;
        assert_eq!(reserve_routes(&mut states, &routes, dispatch, 10, 1), None);
        assert_eq!(states["shared"].events, VecDeque::from([(dispatch, 10, 1)]));
        // A second model on the same wildcard must not use a slot that was
        // consumed before the provider wait expired.
        let other = [
            RouteAdmission {
                key: "shared".into(),
                model: "*",
                config: routes[0].config,
            },
            RouteAdmission {
                key: "other".into(),
                model: "other",
                config: ModelRateLimitConfig::default(),
            },
        ];
        assert_eq!(
            reserve_routes(&mut states, &other, dispatch, 10, 2),
            Some(Duration::from_secs(60))
        );
        assert_eq!(states["shared"].events.len(), 1);
    }

    #[test]
    fn rpm_spacing_uses_start_times_and_current_route_configuration() {
        let now = 100_000;
        let mut states = HashMap::new();
        let mut routes = [RouteAdmission {
            key: "provider-a".into(),
            model: "*",
            config: ModelRateLimitConfig {
                enabled: true,
                rpm: 8,
                ..Default::default()
            },
        }];
        assert_eq!(reserve_routes(&mut states, &routes, now, 10, 1), None);
        assert_eq!(
            reserve_routes(&mut states, &routes, now + 100, 10, 2),
            Some(Duration::from_millis(7_400))
        );
        routes[0].config.rpm = 124;
        assert_eq!(
            reserve_routes(&mut states, &routes, now + 100, 10, 2),
            Some(Duration::from_millis(384))
        );
        // The earlier response need not have finished to admit this start.
        assert_eq!(reserve_routes(&mut states, &routes, now + 484, 10, 2), None);
        assert_eq!(
            reserve_routes(&mut states, &routes, now + 484, 10, 3),
            Some(Duration::from_millis(484))
        );
        routes[0].key = "provider-b".into();
        assert_eq!(reserve_routes(&mut states, &routes, now + 484, 10, 3), None);
        routes[0].config.rpm = 0;
        assert_eq!(reserve_routes(&mut states, &routes, now + 484, 10, 4), None);
        routes[0].config.min_request_interval_ms = 1_250;
        assert_eq!(
            reserve_routes(&mut states, &routes, now + 484, 10, 5),
            Some(Duration::from_millis(1_250))
        );
        assert_eq!(
            reserve_routes(&mut states, &routes, now + 1_734, 10, 5),
            None
        );
        routes[0].config.min_request_interval_ms = 0;
        assert_eq!(
            reserve_routes(&mut states, &routes, now + 1_734, 10, 6),
            None
        );
    }
}
