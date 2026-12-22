//! Process-local memory of the last provider rate-limit window.
//!
//! The gateway records the cooldown it learned from a provider reply so a
//! background loop does not have to repeat the failed request to discover the
//! same limit. The signal is intentionally process-local and bounded: it is a
//! scheduling hint, never a durable budget or an authorization decision.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

/// Maximum number of model signals kept in memory.
const MAX_SIGNALS: usize = 64;

fn registry() -> &'static Mutex<HashMap<String, i64>> {
    static REGISTRY: OnceLock<Mutex<HashMap<String, i64>>> = OnceLock::new();
    REGISTRY.get_or_init(|| Mutex::new(HashMap::new()))
}

fn request_cooldowns() -> &'static Mutex<HashMap<String, i64>> {
    static COOLDOWNS: OnceLock<Mutex<HashMap<String, i64>>> = OnceLock::new();
    COOLDOWNS.get_or_init(|| Mutex::new(HashMap::new()))
}

#[derive(Clone, Copy)]
struct QuotaWindow {
    until_ms: i64,
    known_recovery: bool,
}

fn quota_windows() -> &'static Mutex<HashMap<String, QuotaWindow>> {
    static QUOTAS: OnceLock<Mutex<HashMap<String, QuotaWindow>>> = OnceLock::new();
    QUOTAS.get_or_init(|| Mutex::new(HashMap::new()))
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

/// Records that `model` should not be called again before `until_ms`.
///
/// The entry is dropped as soon as the window is behind the local clock.
pub fn record_rate_limit(model: &str, until_ms: i64) {
    record_rate_limit_only(model, until_ms);
}

fn record_rate_limit_only(model: &str, until_ms: i64) {
    let model = model.trim();
    if model.is_empty() {
        return;
    }
    let now = now_ms();
    if until_ms <= now {
        clear_rate_limit(model);
        return;
    }
    let Ok(mut signals) = registry().lock() else {
        return;
    };
    signals.retain(|_, until| *until > now);
    if signals.len() >= MAX_SIGNALS && !signals.contains_key(model) {
        if let Some(oldest) = signals
            .iter()
            .min_by_key(|(_, until)| **until)
            .map(|(key, _)| key.clone())
        {
            signals.remove(&oldest);
        }
    }
    signals.insert(model.to_owned(), until_ms);
}

/// Records an exhausted quota window, which is not a transient request cooldown.
pub(crate) fn record_quota_window_for(model: &str, duration: std::time::Duration) {
    let model = model.trim();
    if model.is_empty() || duration.is_zero() {
        return;
    }
    let now = now_ms();
    let delta = i64::try_from(duration.as_millis()).unwrap_or(i64::MAX);
    let until = now.saturating_add(delta);
    if let Ok(mut quotas) = quota_windows().lock() {
        quotas.retain(|_, window| window.until_ms > now);
        quotas
            .entry(model.to_owned())
            .and_modify(|current| {
                current.until_ms = current.until_ms.max(until);
                current.known_recovery = false;
            })
            .or_insert(QuotaWindow {
                until_ms: until,
                known_recovery: false,
            });
    }
    record_rate_limit_only(model, until);
}

/// Records an exhausted quota with a server-confirmed recovery timestamp.
pub(crate) fn record_known_quota_window_for(model: &str, until_ms: i64) {
    let model = model.trim();
    let now = now_ms();
    if model.is_empty() || until_ms <= now {
        return;
    }
    if let Ok(mut quotas) = quota_windows().lock() {
        quotas.retain(|_, window| window.until_ms > now);
        quotas
            .entry(model.to_owned())
            .and_modify(|current| {
                current.until_ms = current.until_ms.max(until_ms);
                current.known_recovery = true;
            })
            .or_insert(QuotaWindow {
                until_ms,
                known_recovery: true,
            });
    }
    record_rate_limit_only(model, until_ms);
}

/// Records a temporary provider cooldown and makes it visible to queued requests.
pub(crate) fn record_request_cooldown_for(model: &str, duration: std::time::Duration) {
    let model = model.trim();
    if model.is_empty() || duration.is_zero() {
        return;
    }
    let now = now_ms();
    let delta = i64::try_from(duration.as_millis()).unwrap_or(i64::MAX);
    let until = now.saturating_add(delta);
    if let Ok(mut cooldowns) = request_cooldowns().lock() {
        cooldowns.retain(|_, deadline| *deadline > now);
        cooldowns
            .entry(model.to_owned())
            .and_modify(|current| *current = (*current).max(until))
            .or_insert(until);
    }
    record_rate_limit_only(model, until);
}

/// Forgets a recorded window after a successful request.
pub fn clear_rate_limit(model: &str) {
    let Ok(mut signals) = registry().lock() else {
        return;
    };
    signals.remove(model.trim());
    if let Ok(mut cooldowns) = request_cooldowns().lock() {
        cooldowns.remove(model.trim());
    }
    if let Ok(mut quotas) = quota_windows().lock() {
        quotas.remove(model.trim());
    }
}

/// Returns the remaining rate-limit window for `model`, if one is still active.
pub fn rate_limited_until(model: &str) -> Option<i64> {
    let now = now_ms();
    let Ok(mut signals) = registry().lock() else {
        return None;
    };
    signals.retain(|_, until| *until > now);
    signals.get(model.trim()).copied()
}

/// Returns the blocking cooldown deadline for a model, if one is active.
pub fn request_cooldown_until(model: &str) -> Option<i64> {
    let now = now_ms();
    let Ok(mut cooldowns) = request_cooldowns().lock() else {
        return None;
    };
    cooldowns.retain(|_, until| *until > now);
    cooldowns.get(model.trim()).copied()
}

/// Returns the longest active transient cooldown among all models.
pub fn request_cooldown_wait_duration() -> std::time::Duration {
    let now = now_ms();
    let Ok(mut cooldowns) = request_cooldowns().lock() else {
        return std::time::Duration::ZERO;
    };
    cooldowns.retain(|_, until| *until > now);
    cooldowns
        .values()
        .copied()
        .max()
        .map(|until| std::time::Duration::from_millis(until.saturating_sub(now) as u64))
        .unwrap_or_default()
}

/// Waits until an active transient cooldown for `model` expires.
pub async fn wait_for_request_cooldown(model: &str) {
    loop {
        let Some(until) = request_cooldown_until(model) else {
            return;
        };
        let now = now_ms();
        let delay = std::time::Duration::from_millis(until.saturating_sub(now).max(1) as u64);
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

fn quota_recovery_from(quotas: &HashMap<String, QuotaWindow>, now: i64) -> QuotaRecovery {
    let mut until = None;
    for window in quotas.values().filter(|window| window.until_ms > now) {
        if !window.known_recovery {
            return QuotaRecovery::Unknown;
        }
        until = Some(until.map_or(window.until_ms, |current: i64| current.max(window.until_ms)));
    }
    until.map_or(QuotaRecovery::Clear, QuotaRecovery::WaitUntil)
}

/// Checks whether active quota windows allow waiting for a known recovery.
pub fn quota_recovery() -> QuotaRecovery {
    let now = now_ms();
    let Ok(mut quotas) = quota_windows().lock() else {
        return QuotaRecovery::Clear;
    };
    quotas.retain(|_, window| window.until_ms > now);
    quota_recovery_from(&quotas, now)
}

/// Returns the longest active quota window so a retry loop can stop before calling the provider.
pub fn quota_window_wait_duration() -> std::time::Duration {
    let now = now_ms();
    let Ok(mut quotas) = quota_windows().lock() else {
        return std::time::Duration::ZERO;
    };
    quotas.retain(|_, window| window.until_ms > now);
    quotas
        .values()
        .map(|window| window.until_ms)
        .max()
        .map(|until| std::time::Duration::from_millis(until.saturating_sub(now) as u64))
        .unwrap_or_default()
}

/// Returns a snapshot of all currently active model cooldown deadlines in Unix milliseconds.
pub fn active_rate_limits() -> HashMap<String, i64> {
    let now = now_ms();
    let Ok(mut signals) = registry().lock() else {
        return HashMap::new();
    };
    signals.retain(|_, until| *until > now);
    signals.clone()
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| i64::try_from(duration.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or_default()
}

/// Records a cooldown relative to the current local clock.
#[cfg(test)]
fn record_rate_limit_for(model: &str, duration: std::time::Duration) {
    let delta = i64::try_from(duration.as_millis()).unwrap_or(i64::MAX);
    record_rate_limit(model, now_ms().saturating_add(delta));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_clears_and_expires_windows() {
        let model = "rate-limit-test-model";
        clear_rate_limit(model);
        assert_eq!(rate_limited_until(model), None);

        record_rate_limit_for(model, std::time::Duration::from_secs(60));
        assert!(rate_limited_until(model).is_some());

        clear_rate_limit(model);
        assert_eq!(rate_limited_until(model), None);

        record_rate_limit_for(model, std::time::Duration::ZERO);
        assert_eq!(rate_limited_until(model), None);
    }

    #[test]
    fn blank_models_and_past_windows_are_ignored() {
        record_rate_limit("", 1);
        assert_eq!(rate_limited_until(""), None);
        record_rate_limit("past-window-model", 1);
        assert_eq!(rate_limited_until("past-window-model"), None);
    }

    #[test]
    fn quota_windows_are_not_transient_request_cooldowns() {
        let model = "rate-limit-quota-test-model";
        clear_rate_limit(model);
        record_quota_window_for(model, std::time::Duration::from_secs(60));
        assert!(rate_limited_until(model).is_some());
        assert_eq!(request_cooldown_until(model), None);
        assert_eq!(quota_recovery(), QuotaRecovery::Unknown);
        record_quota_window_for(model, std::time::Duration::from_secs(60));
        assert!(quota_window_wait_duration() > std::time::Duration::ZERO);
        clear_rate_limit(model);
    }

    #[test]
    fn known_quota_windows_report_wait_until_and_unknown_wins() {
        let mut quotas = HashMap::new();
        assert_eq!(quota_recovery_from(&quotas, 100), QuotaRecovery::Clear);
        quotas.insert(
            "first".into(),
            QuotaWindow {
                until_ms: 250,
                known_recovery: true,
            },
        );
        quotas.insert(
            "expired".into(),
            QuotaWindow {
                until_ms: 50,
                known_recovery: false,
            },
        );
        assert_eq!(
            quota_recovery_from(&quotas, 100),
            QuotaRecovery::WaitUntil(250)
        );
        quotas.insert(
            "second".into(),
            QuotaWindow {
                until_ms: 300,
                known_recovery: false,
            },
        );
        assert_eq!(quota_recovery_from(&quotas, 100), QuotaRecovery::Unknown);
    }

    #[test]
    fn known_quota_recording_marks_the_window_for_retries() {
        let model = "rate-limit-known-record-test";
        clear_rate_limit(model);
        let until = now_ms().saturating_add(60_000);
        record_known_quota_window_for(model, until);
        let Ok(quotas) = quota_windows().lock() else {
            return;
        };
        let window = quotas.get(model).copied();
        assert_eq!(window.map(|value| value.until_ms), Some(until));
        assert_eq!(window.map(|value| value.known_recovery), Some(true));
        drop(quotas);
        clear_rate_limit(model);
    }
}
