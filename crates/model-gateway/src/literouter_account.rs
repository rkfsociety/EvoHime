//! Read-only official LiteRouter account data and shared free-request admission.
use crate::config::LiteRouterConfig;
use chrono::DateTime;
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    sync::{Arc, OnceLock},
    time::{Duration, Instant},
};
use tokio::sync::{Mutex, OwnedMutexGuard};

const BASE: &str = "https://api.literouter.com/v1";
const CACHE_AGE: Duration = Duration::from_secs(60);
const FREE_GAP: Duration = Duration::from_millis(7500);
const MAX_BYTES: usize = 256 * 1024;

/// A server-reported credit or request window. Missing values remain unknown.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct AccountWindow {
    /// Window capacity.
    pub limit: Option<f64>,
    /// Amount consumed.
    pub used: Option<f64>,
    /// Remaining capacity.
    pub remaining: Option<f64>,
    /// Fixed reset timestamp, when provided.
    pub resets_at: Option<String>,
    /// Rolling-window recovery timestamp, when provided.
    pub frees_at: Option<String>,
}

/// Free-model windows for one credential.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct FreeWindows {
    /// Hourly account window.
    pub hourly: Option<AccountWindow>,
    /// Four-hour account window.
    pub four_hour: Option<AccountWindow>,
    /// Optional model-specific windows.
    #[serde(default)]
    pub per_model: Vec<FreeModelWindows>,
}

/// Optional free-tier windows for an individual model.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct FreeModelWindows {
    /// Provider model identifier.
    pub model: Option<String>,
    /// Alternate model identifier.
    pub id: Option<String>,
    /// Hourly window.
    pub hourly: Option<AccountWindow>,
    /// Four-hour window.
    pub four_hour: Option<AccountWindow>,
}

/// Credential-specific spending restrictions.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct AccountKey {
    /// Daily credit ceiling, if configured.
    pub daily_limit: Option<f64>,
    /// Credits consumed by this key today.
    pub daily_used: Option<f64>,
    /// Whether permanent credits may be used.
    pub use_permanent_credit: Option<bool>,
    /// Enterprise credential flag.
    pub enterprise: Option<bool>,
}

/// Official balance projection.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct AccountBalance {
    /// Current plan.
    pub plan: Option<String>,
    /// Plan expiry.
    pub plan_ends_at: Option<String>,
    /// Billing arrangement.
    pub plan_billing: Option<String>,
    /// Verification status.
    pub verified: Option<bool>,
    /// Daily premium credits.
    pub daily: Option<AccountWindow>,
    /// Permanent credits.
    pub permanent_credit: Option<f64>,
    /// Free request windows.
    pub free: Option<FreeWindows>,
    /// Key restrictions.
    pub key: Option<AccountKey>,
    /// Spendable credits, if reported.
    pub spendable: Option<f64>,
    /// Provider observation timestamp.
    pub at: Option<String>,
}

/// Usage counters returned by the official API.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct UsageCounters {
    /// Requests sent.
    pub requests: Option<u64>,
    /// Successful requests.
    pub successful: Option<u64>,
    /// Input tokens.
    pub input_tokens: Option<u64>,
    /// Output tokens.
    pub output_tokens: Option<u64>,
    /// Cached tokens.
    pub cached_tokens: Option<u64>,
    /// Reasoning tokens.
    pub reasoning_tokens: Option<u64>,
    /// Credits charged.
    pub credits: Option<f64>,
}

/// Daily usage with optional per-model breakdown.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct UsageDay {
    /// Provider-local date.
    pub date: String,
    #[serde(flatten)]
    /// Daily counters.
    pub counters: UsageCounters,
    /// Provider model breakdown.
    #[serde(default)]
    pub models: Vec<UsageModel>,
}

/// Usage counters for one model.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct UsageModel {
    /// Provider model identifier.
    pub model: String,
    /// Model counters.
    #[serde(flatten)]
    pub counters: UsageCounters,
}

/// Official usage response.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct AccountUsage {
    /// Start date.
    pub start: Option<String>,
    /// End date.
    pub end: Option<String>,
    /// Provider time zone.
    pub timezone: Option<String>,
    /// Aggregate counters.
    pub total: Option<UsageCounters>,
    /// Daily counters and model breakdown.
    #[serde(default)]
    pub daily: Vec<UsageDay>,
}

/// Account data exposed to clients without credentials.
#[derive(Clone, Debug, Serialize)]
pub struct AccountSnapshot {
    /// Local fetch time in Unix milliseconds.
    pub fetched_at_ms: i64,
    /// A refresh failed and the last successful balance is being shown.
    pub stale: bool,
    /// Safe error code from the most recent balance refresh.
    pub balance_error: Option<String>,
    /// Server balance.
    pub balance: AccountBalance,
    /// Usage may be unavailable independently of balance.
    pub usage: Option<AccountUsage>,
    /// Safe error code for an unavailable usage response.
    pub usage_error: Option<String>,
}

struct Entry {
    fetched: Instant,
    snapshot: AccountSnapshot,
}

fn entries() -> &'static std::sync::Mutex<HashMap<String, Entry>> {
    static ENTRIES: OnceLock<std::sync::Mutex<HashMap<String, Entry>>> = OnceLock::new();
    ENTRIES.get_or_init(Default::default)
}

fn fetch_gate() -> &'static Mutex<()> {
    static GATE: OnceLock<Mutex<()>> = OnceLock::new();
    GATE.get_or_init(Default::default)
}

fn identity(config: &LiteRouterConfig) -> Result<String, String> {
    if config.base_url.trim_end_matches('/') != BASE || config.api_key.is_empty() {
        return Err("official_profile_required".into());
    }
    Ok(crate::limit_windows::route_key(
        BASE,
        &config.api_key,
        "account",
    ))
}

async fn get<T: serde::de::DeserializeOwned>(
    client: &reqwest::Client,
    key: &str,
    path: &str,
) -> Result<T, String> {
    let response = client
        .get(format!("{BASE}/{path}"))
        .bearer_auth(key)
        .send()
        .await
        .map_err(|_| "network_error".to_owned())?;
    if !response.status().is_success() {
        return Err(format!("http_{}", response.status().as_u16()));
    }
    let mut stream = response.bytes_stream();
    let mut bytes = Vec::new();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|_| "network_error".to_owned())?;
        if bytes.len().saturating_add(chunk.len()) > MAX_BYTES {
            return Err("response_too_large".into());
        }
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&bytes).map_err(|_| "invalid_response".into())
}

/// Fetches balance and usage from the official origin, caching for at least one minute.
/// A failed refresh retains the previous balance for scheduling until its windows expire.
pub async fn account_snapshot(config: &LiteRouterConfig) -> Result<AccountSnapshot, String> {
    let id = identity(config)?;
    let _guard = fetch_gate().lock().await;
    if let Ok(map) = entries().lock() {
        if let Some(entry) = map
            .get(&id)
            .filter(|entry| entry.fetched.elapsed() < CACHE_AGE)
        {
            return Ok(entry.snapshot.clone());
        }
    }
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(15))
        .build()
        .map_err(|_| "client_error".to_owned())?;
    let balance = match get(&client, &config.api_key, "balance").await {
        Ok(balance) => balance,
        Err(error) => {
            if let Ok(mut map) = entries().lock() {
                if let Some(entry) = map.get_mut(&id) {
                    entry.fetched = Instant::now();
                    entry.snapshot.stale = true;
                    entry.snapshot.balance_error = Some(error);
                    return Ok(entry.snapshot.clone());
                }
            }
            return Err(error);
        }
    };
    let (usage, usage_error) = match get(&client, &config.api_key, "usage?group_by=model").await {
        Ok(value) => (Some(value), None),
        Err(error) => (None, Some(error)),
    };
    let snapshot = AccountSnapshot {
        fetched_at_ms: chrono::Utc::now().timestamp_millis(),
        stale: false,
        balance_error: None,
        balance,
        usage,
        usage_error,
    };
    if let Ok(mut map) = entries().lock() {
        if map.len() >= 128 && !map.contains_key(&id) {
            if let Some(oldest) = map
                .iter()
                .min_by_key(|(_, e)| e.fetched)
                .map(|(k, _)| k.clone())
            {
                map.remove(&oldest);
            }
        }
        map.insert(
            id,
            Entry {
                fetched: Instant::now(),
                snapshot: snapshot.clone(),
            },
        );
    }
    Ok(snapshot)
}

fn exhausted_until(window: &AccountWindow, now_ms: i64) -> Option<i64> {
    if !window.remaining.is_some_and(|remaining| remaining <= 0.0) {
        return None;
    }
    window
        .resets_at
        .as_deref()
        .or(window.frees_at.as_deref())
        .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        .map(|t| t.timestamp_millis())
        .filter(|t| *t > now_ms)
}

fn free_deadline(balance: &AccountBalance, model: &str, now_ms: i64) -> Option<i64> {
    let free = balance.free.as_ref()?;
    let mut deadlines: Vec<_> = [free.hourly.as_ref(), free.four_hour.as_ref()]
        .into_iter()
        .flatten()
        .filter_map(|window| exhausted_until(window, now_ms))
        .collect();
    for entry in &free.per_model {
        let id = entry.model.as_deref().or(entry.id.as_deref());
        if id != Some(model) {
            continue;
        }
        for window in [entry.hourly.as_ref(), entry.four_hour.as_ref()]
            .into_iter()
            .flatten()
        {
            deadlines.extend(exhausted_until(window, now_ms));
        }
    }
    deadlines.into_iter().max()
}

fn credit_deadline(balance: &AccountBalance, now_ms: i64) -> Option<i64> {
    let daily = balance.daily.as_ref()?;
    let key_exhausted = balance.key.as_ref().is_some_and(|key|
        matches!((key.daily_limit, key.daily_used), (Some(limit), Some(used)) if used >= limit));
    let permanent_available = balance
        .key
        .as_ref()
        .and_then(|key| key.use_permanent_credit)
        == Some(true)
        && balance.permanent_credit.is_some_and(|credit| credit > 0.0);
    if key_exhausted {
        daily
            .resets_at
            .as_deref()
            .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
            .map(|t| t.timestamp_millis())
            .filter(|t| *t > now_ms)
    } else if !permanent_available {
        exhausted_until(daily, now_ms)
    } else {
        None
    }
}

/// Waits for a known premium credit reset before dispatching a paid request.
pub(crate) async fn wait_for_credits(config: &LiteRouterConfig, model: &str) {
    if crate::config::is_free_tier_model(model) || identity(config).is_err() {
        return;
    }
    if let Ok(snapshot) = account_snapshot(config).await {
        let now = chrono::Utc::now().timestamp_millis();
        if let Some(deadline) = credit_deadline(&snapshot.balance, now) {
            tokio::time::sleep(Duration::from_millis(deadline.saturating_sub(now) as u64)).await;
        }
    }
}

pub(crate) async fn wait_for_windows(config: &LiteRouterConfig, model: &str) {
    if model.trim().is_empty() || identity(config).is_err() {
        return;
    }
    if let Ok(snapshot) = account_snapshot(config).await {
        let now = chrono::Utc::now().timestamp_millis();
        let deadline = if crate::config::is_free_tier_model(model) {
            free_deadline(&snapshot.balance, model, now)
        } else {
            credit_deadline(&snapshot.balance, now)
        };
        if let Some(deadline) = deadline {
            tokio::time::sleep(Duration::from_millis(deadline.saturating_sub(now) as u64)).await;
        }
    }
}

fn gates() -> &'static std::sync::Mutex<HashMap<String, Arc<Mutex<Option<Instant>>>>> {
    static GATES: OnceLock<std::sync::Mutex<HashMap<String, Arc<Mutex<Option<Instant>>>>>> =
        OnceLock::new();
    GATES.get_or_init(Default::default)
}

/// Holds the free-request slot until the response is consumed or cancelled.
pub(crate) struct FreeSlot {
    guard: OwnedMutexGuard<Option<Instant>>,
}

impl Drop for FreeSlot {
    fn drop(&mut self) {
        *self.guard = Some(Instant::now() + FREE_GAP);
    }
}

/// Serializes free requests across Core and Hive adapters for the same credential.
pub(crate) async fn acquire_free(config: &LiteRouterConfig, model: &str) -> Option<FreeSlot> {
    if !crate::config::is_free_tier_model(model) {
        return None;
    }
    let id = identity(config).ok()?;
    let gate = {
        let mut map = gates().lock().ok()?;
        map.entry(id.clone())
            .or_insert_with(|| Arc::new(Mutex::new(None)))
            .clone()
    };
    let guard = gate.lock_owned().await;
    let _ = account_snapshot(config).await;
    loop {
        let now_ms = chrono::Utc::now().timestamp_millis();
        let interval = guard
            .map(|t| t.saturating_duration_since(Instant::now()))
            .unwrap_or_default();
        let quota = entries()
            .lock()
            .ok()
            .and_then(|map| {
                map.get(&id).map(|entry| {
                    let quota = free_deadline(&entry.snapshot.balance, model, now_ms)
                        .map(|t| Duration::from_millis(t.saturating_sub(now_ms) as u64))
                        .unwrap_or_default();
                    quota
                })
            })
            .unwrap_or_default();
        let wait = interval.max(quota);
        if wait.is_zero() {
            break;
        }
        tokio::time::sleep(wait).await;
        // Refresh expired provider windows before dispatch when possible.
        let _ = account_snapshot(config).await;
    }
    Some(FreeSlot { guard })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_use_latest_known_recovery_and_ignore_unknown() {
        let balance: AccountBalance = serde_json::from_str(r#"{"free":{"hourly":{"remaining":0,"frees_at":"2026-12-23T01:00:00Z"},"four_hour":{"remaining":0,"frees_at":"2026-12-23T03:00:00Z"},"per_model":[]}}"#).expect("fixture");
        let latest = DateTime::parse_from_rfc3339("2026-12-23T03:00:00Z")
            .expect("timestamp")
            .timestamp_millis();
        assert_eq!(free_deadline(&balance, "test", 0), Some(latest));
        assert_eq!(free_deadline(&balance, "test", latest), None);
        let unknown = AccountWindow {
            remaining: Some(0.0),
            ..Default::default()
        };
        assert_eq!(exhausted_until(&unknown, 0), None);
    }

    #[test]
    fn rejects_custom_origins_and_missing_credentials() {
        let config = LiteRouterConfig {
            base_url: "https://example.org/v1".into(),
            api_key: "test".into(),
            model: String::new(),
        };
        assert!(identity(&config).is_err());
    }

    #[test]
    fn premium_wait_respects_key_and_permanent_credit() {
        let mut balance: AccountBalance = serde_json::from_str(
            r#"{
            "daily":{"remaining":0,"resets_at":"2026-12-23T00:00:00+07:00"},
            "permanent_credit":10,"key":{"daily_limit":5,"daily_used":5,"use_permanent_credit":true}
        }"#,
        )
        .expect("fixture");
        assert!(credit_deadline(&balance, 0).is_some());
        if let Some(key) = balance.key.as_mut() {
            key.daily_used = Some(4.0);
        }
        assert_eq!(credit_deadline(&balance, 0), None);
        if let Some(daily) = balance.daily.as_mut() {
            daily.remaining = Some(100.0);
        }
        if let Some(key) = balance.key.as_mut() {
            key.daily_used = Some(5.0);
        }
        assert!(credit_deadline(&balance, 0).is_some());
    }

    #[test]
    fn model_windows_do_not_block_other_models() {
        let balance: AccountBalance = serde_json::from_str(r#"{
            "free":{"per_model":[{"model":"a:free","hourly":{"remaining":0,"frees_at":"2026-12-23T00:00:00Z"}}]}
        }"#).expect("fixture");
        assert!(free_deadline(&balance, "a:free", 0).is_some());
        assert_eq!(free_deadline(&balance, "b:free", 0), None);
    }

    #[test]
    fn unknown_fields_and_nulls_are_preserved_as_unknown() {
        let balance: AccountBalance =
            serde_json::from_str(r#"{"plan":null,"daily":null,"future_field":42}"#)
                .expect("fixture");
        assert!(balance.plan.is_none());
        assert!(balance.daily.is_none());
        assert!(credit_deadline(&balance, 0).is_none());
    }
}
