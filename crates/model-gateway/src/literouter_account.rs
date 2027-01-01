//! Read-only official LiteRouter account data and shared free-request admission.
use crate::config::LiteRouterConfig;
use chrono::{DateTime, Datelike, Utc};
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
// Explicit refresh may revalidate early, but repeated clicks still coalesce.
const MANUAL_REFRESH_CACHE_AGE: Duration = Duration::from_secs(15);
const FREE_GAP: Duration = Duration::from_millis(7500);
const MAX_BYTES: usize = 512 * 1024;
const USAGE_DAYS: i64 = 30;
const PROVIDER_UTC_OFFSET_SECONDS: i32 = 7 * 3_600;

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
    /// Per-request credit ceiling, when reported by the provider.
    #[serde(default, alias = "per_request_limit", alias = "max_cost_per_request")]
    pub per_request_limit: Option<f64>,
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
    /// Provider-reported total charge, when present.
    pub total: Option<f64>,
}

/// Daily usage with optional per-model breakdown.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct UsageDay {
    /// Provider-local date.
    #[serde(default)]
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
    #[serde(default, alias = "id")]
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
    /// First requested usage date in the provider's timezone.
    pub usage_start: Option<String>,
    /// Last requested usage date in the provider's timezone.
    pub usage_end: Option<String>,
    /// Safe error code for an unavailable usage response.
    pub usage_error: Option<String>,
}

/// Server-reported quota state for one model and credential.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct QuotaState {
    /// Whether a known window has no capacity left.
    pub exhausted: bool,
    /// Latest known recovery timestamp in Unix milliseconds.
    pub recovery_at_ms: Option<i64>,
    /// Whether the checked model belongs to the free tier.
    pub free_tier: bool,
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

fn usage_date_range(now: DateTime<Utc>) -> (String, String) {
    let today =
        (now + chrono::Duration::seconds(i64::from(PROVIDER_UTC_OFFSET_SECONDS))).date_naive();
    let start = today - chrono::Duration::days(USAGE_DAYS.saturating_sub(1));
    let format = |date: chrono::NaiveDate| {
        format!("{:04}-{:02}-{:02}", date.year(), date.month(), date.day())
    };
    (format(start), format(today))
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
    account_snapshot_with_cache_age(config, CACHE_AGE).await
}

/// Revalidates the official read-only balance on an explicit refresh while
/// coalescing repeated requests within a short, per-credential interval.
/// The provider may still return its own minute-cached balance.
pub async fn refresh_account_snapshot(
    config: &LiteRouterConfig,
) -> Result<AccountSnapshot, String> {
    account_snapshot_with_cache_age(config, MANUAL_REFRESH_CACHE_AGE).await
}

async fn account_snapshot_with_cache_age(
    config: &LiteRouterConfig,
    cache_age: Duration,
) -> Result<AccountSnapshot, String> {
    let id = identity(config)?;
    let _guard = fetch_gate().lock().await;
    if let Ok(map) = entries().lock() {
        if let Some(entry) = map
            .get(&id)
            .filter(|entry| entry.fetched.elapsed() < cache_age)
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
    let (usage_start, usage_end) = usage_date_range(Utc::now());
    let usage_path = format!("usage?group_by=model&start={usage_start}&end={usage_end}");
    let usage_result: Result<AccountUsage, String> =
        get(&client, &config.api_key, &usage_path).await;
    let (usage, usage_error) = match usage_result {
        Ok(mut value) => {
            if value.start.is_none() {
                value.start = Some(usage_start.clone());
            }
            if value.end.is_none() {
                value.end = Some(usage_end.clone());
            }
            (Some(value), None)
        }
        Err(error) => (None, Some(error)),
    };
    let snapshot = AccountSnapshot {
        fetched_at_ms: chrono::Utc::now().timestamp_millis(),
        stale: false,
        balance_error: None,
        balance,
        usage,
        usage_start: Some(usage_start),
        usage_end: Some(usage_end),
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

/// Return the most recently observed account snapshot for this credential.
///
/// Does not acquire the fetch gate, perform HTTP requests or update the cache.
pub fn cached_account_snapshot(config: &LiteRouterConfig) -> Result<AccountSnapshot, String> {
    let id = identity(config)?;
    let map = entries()
        .lock()
        .map_err(|_| "account_cache_unavailable".to_owned())?;
    let entry = map
        .get(&id)
        .ok_or_else(|| "account_cache_empty".to_owned())?;
    let mut snapshot = entry.snapshot.clone();
    if entry.fetched.elapsed() >= CACHE_AGE {
        snapshot.stale = true;
    }
    Ok(snapshot)
}

/// Read only already observed, fresh official per-model free request windows.
/// Account-wide caps remain physical shared gates and are never copied to a
/// model or to a Chat/Hive local cap.
pub(crate) fn cached_model_request_limits(
    config: &LiteRouterConfig,
    model: &str,
) -> Vec<crate::limit_windows::ReportedRequestLimit> {
    let Ok(id) = identity(config) else {
        return Vec::new();
    };
    let Ok(map) = entries().lock() else {
        return Vec::new();
    };
    let Some(entry) = map
        .get(&id)
        .filter(|entry| entry.fetched.elapsed() < CACHE_AGE)
    else {
        return Vec::new();
    };
    model_request_limits(&entry.snapshot, model)
}

fn model_request_limits(
    snapshot: &AccountSnapshot,
    model: &str,
) -> Vec<crate::limit_windows::ReportedRequestLimit> {
    use crate::limit_windows::{ReportedRequestLimit, ReportedRequestWindow};
    if snapshot.stale
        || snapshot.balance_error.is_some()
        || snapshot.fetched_at_ms < 0
        || !crate::config::is_free_tier_model(model)
    {
        return Vec::new();
    }
    let Some(free) = snapshot.balance.free.as_ref() else {
        return Vec::new();
    };
    let mut result = Vec::new();
    for window in [ReportedRequestWindow::Rph, ReportedRequestWindow::Rp4h] {
        let limits: Vec<_> = free
            .per_model
            .iter()
            .filter(|entry| entry.model.as_deref().or(entry.id.as_deref()) == Some(model))
            .filter_map(|entry| match window {
                ReportedRequestWindow::Rph => entry.hourly.as_ref(),
                ReportedRequestWindow::Rp4h => entry.four_hour.as_ref(),
                _ => None,
            })
            .filter_map(|window| window.limit)
            .collect();
        let Some(first) = limits.first().copied() else {
            continue;
        };
        // Fractional credits, invalid values and conflicting duplicate rows
        // are not evidence of an exact request-count cap.
        if !(first.is_finite()
            && first > 0.0
            && first.fract() == 0.0
            && first <= f64::from(u32::MAX))
            || limits.iter().any(|limit| *limit != first)
        {
            continue;
        }
        result.push(ReportedRequestLimit {
            window,
            limit: first as u64,
            observed_at_ms: snapshot.fetched_at_ms,
        });
    }
    result
}

fn window_exhausted(window: &AccountWindow) -> bool {
    window.remaining.is_some_and(|remaining| remaining <= 0.0)
        || matches!(
            (window.used, window.limit),
            (Some(used), Some(limit)) if limit > 0.0 && used >= limit
        )
}

fn recovery_from_window(window: &AccountWindow, now_ms: i64) -> Option<i64> {
    let future = |value: &str| {
        DateTime::parse_from_rfc3339(value)
            .ok()
            .map(|time| time.timestamp_millis())
            .filter(|time| *time > now_ms)
    };
    // A missing, malformed or elapsed fixed-reset timestamp must not hide a
    // valid rolling recovery timestamp advertised by the same window.
    window
        .resets_at
        .as_deref()
        .and_then(future)
        .or_else(|| window.frees_at.as_deref().and_then(future))
}

fn exhausted_until(window: &AccountWindow, now_ms: i64) -> Option<i64> {
    if !window_exhausted(window) {
        return None;
    }
    recovery_from_window(window, now_ms)
}

fn relevant_free_windows<'a>(balance: &'a AccountBalance, model: &str) -> Vec<&'a AccountWindow> {
    let Some(free) = balance.free.as_ref() else {
        return Vec::new();
    };
    let mut windows: Vec<_> = [free.hourly.as_ref(), free.four_hour.as_ref()]
        .into_iter()
        .flatten()
        .collect();
    for entry in &free.per_model {
        let id = entry.model.as_deref().or(entry.id.as_deref());
        if id == Some(model) {
            windows.extend(
                [entry.hourly.as_ref(), entry.four_hour.as_ref()]
                    .into_iter()
                    .flatten(),
            );
        }
    }
    windows
}

fn free_deadline(balance: &AccountBalance, model: &str, now_ms: i64) -> Option<i64> {
    // Pre-dispatch still waits for every known blocking window. Unknown
    // recovery is not a fabricated deadline and is handled by the provider
    // response path rather than permitting an early retry after a 429.
    relevant_free_windows(balance, model)
        .into_iter()
        .filter_map(|window| exhausted_until(window, now_ms))
        .max()
}

fn credit_deadline(balance: &AccountBalance, now_ms: i64) -> Option<i64> {
    let daily = balance.daily.as_ref()?;
    let key_exhausted = balance.key.as_ref().is_some_and(|key| {
        matches!((key.daily_limit, key.daily_used), (Some(limit), Some(used)) if limit > 0.0 && used >= limit)
    });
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

/// Computes the known quota exhaustion and recovery moment for one model.
///
/// Missing timestamps stay unknown: the result can be exhausted without a
/// recovery deadline, and callers must keep their normal error handling then.
pub fn quota_state(balance: &AccountBalance, model: &str, now_ms: i64) -> QuotaState {
    let free_tier = model.trim().is_empty() || crate::config::is_free_tier_model(model);
    if free_tier {
        let mut exhausted = false;
        let mut unknown_recovery = false;
        let mut latest = None;
        for window in relevant_free_windows(balance, model) {
            if window_exhausted(window) {
                exhausted = true;
                match recovery_from_window(window, now_ms) {
                    Some(deadline) => {
                        latest =
                            Some(latest.map_or(deadline, |previous: i64| previous.max(deadline)))
                    }
                    None => unknown_recovery = true,
                }
            }
        }
        // A known account window cannot prove that a different exhausted
        // per-model window (or the other account window) has recovered.
        return QuotaState {
            exhausted,
            recovery_at_ms: if unknown_recovery { None } else { latest },
            free_tier,
        };
    }
    let daily_exhausted = balance.daily.as_ref().is_some_and(window_exhausted);
    let key_exhausted = balance.key.as_ref().is_some_and(|key| {
        matches!((key.daily_limit, key.daily_used), (Some(limit), Some(used)) if limit > 0.0 && used >= limit)
    });
    let permanent_available = balance
        .key
        .as_ref()
        .and_then(|key| key.use_permanent_credit)
        == Some(true)
        && balance.permanent_credit.is_some_and(|credit| credit > 0.0);
    let exhausted = key_exhausted || (daily_exhausted && !permanent_available);
    let recovery_at_ms = if exhausted {
        balance
            .daily
            .as_ref()
            .and_then(|daily| recovery_from_window(daily, now_ms))
    } else {
        None
    };
    QuotaState {
        exhausted,
        recovery_at_ms,
        free_tier,
    }
}

/// Returns the known account recovery deadline after an exhausted response.
pub(crate) async fn known_recovery_deadline(config: &LiteRouterConfig, model: &str) -> Option<i64> {
    if identity(config).is_err() {
        return None;
    }
    let snapshot = account_snapshot(config).await.ok()?;
    fresh_snapshot_recovery(&snapshot, model, chrono::Utc::now().timestamp_millis())
}

fn fresh_snapshot_recovery(snapshot: &AccountSnapshot, model: &str, now_ms: i64) -> Option<i64> {
    // Cached stale balances still act as conservative pre-dispatch waits,
    // but cannot establish a server-confirmed recovery after a fresh 429.
    if snapshot.stale || snapshot.balance_error.is_some() {
        return None;
    }
    let state = quota_state(&snapshot.balance, model, now_ms);
    if state.exhausted {
        state.recovery_at_ms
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

type FreeGate = Arc<Mutex<Option<Instant>>>;
type FreeGates = std::sync::Mutex<HashMap<String, FreeGate>>;

fn gates() -> &'static FreeGates {
    static GATES: OnceLock<FreeGates> = OnceLock::new();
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
                    free_deadline(&entry.snapshot.balance, model, now_ms)
                        .map(|t| Duration::from_millis(t.saturating_sub(now_ms) as u64))
                        .unwrap_or_default()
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
        let key: AccountKey =
            serde_json::from_str(r#"{"per_request_limit":2.5}"#).expect("fixture");
        assert_eq!(key.per_request_limit, Some(2.5));
        let usage: UsageCounters =
            serde_json::from_str(r#"{"requests":2,"credits":3.5,"total":4.0,"future":1}"#)
                .expect("fixture");
        assert_eq!(usage.requests, Some(2));
        assert_eq!(usage.credits, Some(3.5));
        assert_eq!(usage.total, Some(4.0));
    }

    #[test]
    fn usage_range_uses_provider_timezone_and_last_thirty_days() {
        let now = DateTime::parse_from_rfc3339("2026-12-22T18:30:00Z")
            .expect("timestamp")
            .with_timezone(&Utc);
        assert_eq!(
            usage_date_range(now),
            ("2026-11-24".to_owned(), "2026-12-23".to_owned())
        );
    }

    #[test]
    fn quota_state_detects_exhaustion_without_remaining_or_reset() {
        let balance: AccountBalance = serde_json::from_str(
            r#"{
                "daily":{"limit":10,"used":10},
                "free":{"hourly":{"limit":5,"used":5},"four_hour":{"remaining":1}},
                "key":{"daily_limit":4,"daily_used":4,"use_permanent_credit":true},
                "permanent_credit":100
            }"#,
        )
        .expect("fixture");
        let paid = quota_state(&balance, "paid-model", 0);
        assert!(paid.exhausted);
        assert!(!paid.free_tier);
        assert_eq!(paid.recovery_at_ms, None);
        let free = quota_state(&balance, "model:free", 0);
        assert!(free.exhausted);
        assert!(free.free_tier);
        assert_eq!(free.recovery_at_ms, None);
        let available: AccountBalance =
            serde_json::from_str(r#"{"daily":{"remaining":1},"permanent_credit":0}"#)
                .expect("fixture");
        assert!(!quota_state(&available, "paid", 0).exhausted);
    }

    #[test]
    fn quota_state_requires_all_exhausted_free_windows_to_have_recovery() {
        let balance: AccountBalance = serde_json::from_str(
            r#"{"free":{
                "hourly":{"remaining":0,"frees_at":"2026-12-23T01:00:00Z"},
                "four_hour":{"remaining":0,"frees_at":"2026-12-23T03:00:00Z"},
                "per_model":[{"model":"a:free","hourly":{"remaining":0}}]
            }}"#,
        )
        .expect("fixture");
        let latest = DateTime::parse_from_rfc3339("2026-12-23T03:00:00Z")
            .expect("timestamp")
            .timestamp_millis();
        let state = quota_state(&balance, "a:free", 0);
        assert!(state.exhausted);
        assert_eq!(state.recovery_at_ms, None);
        // The known account windows still govern admission and another
        // model is not blocked by the unknown per-model window of a:free.
        assert_eq!(free_deadline(&balance, "a:free", 0), Some(latest));
        assert_eq!(
            quota_state(&balance, "b:free", 0).recovery_at_ms,
            Some(latest)
        );
    }

    #[test]
    fn elapsed_or_invalid_fixed_reset_does_not_hide_rolling_recovery() {
        let now = DateTime::parse_from_rfc3339("2026-12-23T01:00:00Z")
            .expect("now")
            .timestamp_millis();
        let latest = DateTime::parse_from_rfc3339("2026-12-23T03:00:00Z")
            .expect("future")
            .timestamp_millis();
        for reset in ["not-a-timestamp", "2026-12-23T00:00:00Z"] {
            let window = AccountWindow {
                remaining: Some(0.0),
                resets_at: Some(reset.into()),
                frees_at: Some("2026-12-23T03:00:00Z".into()),
                ..Default::default()
            };
            assert_eq!(exhausted_until(&window, now), Some(latest));
        }
    }

    #[test]
    fn stale_snapshot_does_not_prove_recovery() {
        let balance: AccountBalance = serde_json::from_str(
            r#"{"free":{"hourly":{"remaining":0,"frees_at":"2026-12-23T01:00:00Z"}}}"#,
        )
        .expect("fixture");
        let known = free_deadline(&balance, "test:free", 0);
        assert!(known.is_some());
        let mut snapshot = AccountSnapshot {
            fetched_at_ms: 0,
            stale: false,
            balance_error: None,
            balance,
            usage: None,
            usage_start: None,
            usage_end: None,
            usage_error: None,
        };
        assert_eq!(fresh_snapshot_recovery(&snapshot, "test:free", 0), known);
        snapshot.stale = true;
        snapshot.balance_error = Some("network_error".into());
        assert_eq!(fresh_snapshot_recovery(&snapshot, "test:free", 0), None);
        assert_eq!(free_deadline(&snapshot.balance, "test:free", 0), known);
    }

    #[test]
    fn cached_projection_uses_only_exact_per_model_request_caps() {
        let balance: AccountBalance = serde_json::from_str(
            r#"{"free":{
              "hourly":{"limit":200},"four_hour":{"limit":600},
              "per_model":[
                {"model":"a:free","hourly":{"limit":30},"four_hour":{"limit":80}},
                {"id":"b:free","hourly":{"limit":10.5},"four_hour":{"limit":40}},
                {"model":"b:free","four_hour":{"limit":50}}
              ]
            }}"#,
        )
        .expect("fixture");
        let mut snapshot = AccountSnapshot {
            fetched_at_ms: 123,
            stale: false,
            balance_error: None,
            balance,
            usage: None,
            usage_start: None,
            usage_end: None,
            usage_error: None,
        };
        use crate::limit_windows::{ReportedRequestLimit, ReportedRequestWindow};
        assert_eq!(
            model_request_limits(&snapshot, "a:free"),
            vec![
                ReportedRequestLimit {
                    window: ReportedRequestWindow::Rph,
                    limit: 30,
                    observed_at_ms: 123
                },
                ReportedRequestLimit {
                    window: ReportedRequestWindow::Rp4h,
                    limit: 80,
                    observed_at_ms: 123
                }
            ]
        );
        assert!(model_request_limits(&snapshot, "b:free").is_empty());
        assert!(model_request_limits(&snapshot, "c:free").is_empty());
        assert!(model_request_limits(&snapshot, "paid").is_empty());
        snapshot.stale = true;
        assert!(model_request_limits(&snapshot, "a:free").is_empty());
    }

    #[test]
    fn cached_caps_are_isolated_by_credential_and_never_fetch_on_miss() {
        let config = LiteRouterConfig {
            base_url: BASE.into(),
            api_key: "fixture-limit-evidence-only".into(),
            model: "test:free".into(),
        };
        let other = LiteRouterConfig {
            api_key: "fixture-other-evidence-only".into(),
            ..config.clone()
        };
        let balance: AccountBalance = serde_json::from_str(
            r#"{"free":{"per_model":[{"model":"test:free","hourly":{"limit":42}}]}}"#,
        )
        .expect("fixture");
        let id = identity(&config).expect("official fixture");
        let snapshot = AccountSnapshot {
            fetched_at_ms: 123,
            stale: false,
            balance_error: None,
            balance,
            usage: None,
            usage_start: None,
            usage_end: None,
            usage_error: None,
        };
        entries().lock().expect("cache").insert(
            id.clone(),
            Entry {
                fetched: Instant::now(),
                snapshot,
            },
        );
        assert_eq!(
            cached_model_request_limits(&config, "test:free")[0].limit,
            42
        );
        assert!(cached_model_request_limits(&other, "test:free").is_empty());
        assert!(cached_model_request_limits(&config, "other:free").is_empty());
        assert_eq!(
            cached_account_snapshot(&config)
                .expect("cache")
                .fetched_at_ms,
            123
        );
        assert!(cached_account_snapshot(&other).is_err());
        assert!(!cached_account_snapshot(&config).expect("cache").stale);
        entries()
            .lock()
            .expect("cache")
            .get_mut(&id)
            .expect("entry")
            .fetched = Instant::now() - CACHE_AGE;
        assert!(cached_account_snapshot(&config).expect("stale cache").stale);
        entries().lock().expect("cache").remove(&id);
        assert!(cached_model_request_limits(&config, "test:free").is_empty());
    }
}
