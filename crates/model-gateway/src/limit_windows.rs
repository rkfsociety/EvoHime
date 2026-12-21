//! Shared request accounting and provider-reported rate-limit windows.

use crate::config::{LimitResetSchedule, ModelRateLimitConfig};
use serde::Serialize;
use std::collections::{HashMap, VecDeque};
use std::sync::{
    atomic::{AtomicU64, Ordering},
    Mutex, OnceLock,
};
use std::time::Duration;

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

fn capacity(state: &State, now: i64, cap: u64, ms: i64, tokens: bool) -> (u64, Option<i64>) {
    let start = if state.schedule.enabled {
        now.saturating_sub(ms)
            .max(state.schedule.window_start_ms(now))
    } else {
        now.saturating_sub(ms)
    };
    let events: Vec<_> = state
        .events
        .iter()
        .filter(|(at, _, _)| *at > start)
        .collect();
    let used = events.iter().fold(0u64, |sum, (_, count, _)| {
        sum.saturating_add(if tokens { *count } else { 1 })
    });
    let reset = events.first().map(|(at, _, _)| {
        let expiry = at.saturating_add(ms);
        if state.schedule.enabled {
            expiry.min(state.schedule.next_reset_ms(now))
        } else {
            expiry
        }
    });
    (cap.saturating_sub(used), reset)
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

pub(crate) async fn acquire_route(
    base_url: &str,
    api_key: &str,
    model: &str,
    configs: &HashMap<String, ModelRateLimitConfig>,
    estimated_tokens: u64,
) -> Reservation {
    static NEXT_ID: AtomicU64 = AtomicU64::new(1);
    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    let mut keys = Vec::new();
    let model_key = route_key(base_url, api_key, model);
    if let Some(config) = configs.get(model).filter(|config| config.enabled) {
        acquire(&model_key, model, *config, estimated_tokens, id).await;
    } else if let Some(config) = configs.get("*").filter(|config| config.enabled) {
        let shared_key = route_key(base_url, api_key, "*");
        acquire(&shared_key, "*", *config, estimated_tokens, id).await;
        keys.push(shared_key);
        acquire(
            &model_key,
            model,
            ModelRateLimitConfig::default(),
            estimated_tokens,
            id,
        )
        .await;
    } else {
        acquire(
            &model_key,
            model,
            ModelRateLimitConfig::default(),
            estimated_tokens,
            id,
        )
        .await;
    }
    keys.push(model_key.clone());
    Reservation {
        model_key,
        keys,
        id,
    }
}

/// Reserves one request and an estimated token count across all callers of a route.
/// The caller waits and retries when a configured window is full.
async fn acquire(
    route: &str,
    model: &str,
    config: ModelRateLimitConfig,
    estimated_tokens: u64,
    id: u64,
) {
    loop {
        let delay = {
            let Ok(mut states) = states().lock() else {
                return;
            };
            let now = now_ms();
            if states.len() >= 512 && !states.contains_key(route) {
                states.retain(|_, state| {
                    state
                        .events
                        .back()
                        .is_some_and(|(at, _, _)| now.saturating_sub(*at) < 86_400_000)
                });
            }
            if states.len() >= 512 && !states.contains_key(route) {
                return;
            }
            let state = states.entry(route.to_owned()).or_default();
            state.model = model.to_owned();
            state.configured = windows(config);
            state.schedule = config.reset_schedule();
            while state
                .events
                .front()
                .is_some_and(|(at, _, _)| now.saturating_sub(*at) >= 86_400_000)
            {
                state.events.pop_front();
            }
            let mut wait_until = now;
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
                let (remaining, _) = capacity(state, now, *cap, *ms, *tokens);
                // A single oversized request must be allowed through an empty window.
                let needed = if *tokens {
                    estimated_tokens.min(*cap)
                } else {
                    1
                };
                if remaining < needed {
                    let mut released = 0u64;
                    for (at, count, _) in state.events.iter().filter(|(at, _, _)| {
                        now.saturating_sub(*at) < *ms
                            && (!state.schedule.enabled
                                || *at >= state.schedule.window_start_ms(now))
                    }) {
                        released = released.saturating_add(if *tokens { *count } else { 1 });
                        if remaining.saturating_add(released) >= needed {
                            let expiry = at.saturating_add(*ms);
                            let expiry = if state.schedule.enabled {
                                expiry.min(state.schedule.next_reset_ms(now))
                            } else {
                                expiry
                            };
                            wait_until = wait_until.max(expiry);
                            break;
                        }
                    }
                }
            }
            if wait_until <= now {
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
                None
            } else {
                Some(Duration::from_millis(wait_until.saturating_sub(now) as u64))
            }
        };
        match delay {
            Some(delay) => tokio::time::sleep(delay).await,
            None => return,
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
}
