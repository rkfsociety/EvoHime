//! Read-only account projections for providers other than LiteRouter.
//! Fixed official endpoints, bounded responses, no inference or credential export.
use serde::Serialize;
use serde_json::Value;
use std::time::Duration;

/// One confirmed DeepSeek currency balance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CurrencyBalance {
    /// Currency of the confirmed balance.
    pub currency: String,
    /// Exact provider decimal string, without conversion or estimation.
    pub total: String,
}

/// Provider-specific account data; no locally inferred request windows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ProviderAccount {
    /// DeepSeek account balance read with its API key.
    Deepseek {
        /// Provider-confirmed availability of funds.
        available: bool,
        /// Separate balances; currencies must not be summed.
        balances: Vec<CurrencyBalance>,
    },
    /// UnoRouter quota of the current inference key, not the account balance.
    Unorouter {
        /// Whether the key has no spending quota set.
        unlimited: bool,
        /// Total granted quota, if bounded.
        granted: Option<u64>,
        /// Total used quota, if bounded.
        used: Option<u64>,
        /// Remaining key quota, if bounded.
        remaining: Option<u64>,
    },
}

fn account_endpoint(provider: &str) -> Option<&'static str> {
    match provider {
        "deepseek" => Some("https://api.deepseek.com/user/balance"),
        "unorouter" => Some("https://api.unorouter.com/api/usage/token/"),
        _ => None,
    }
}

fn decimal(value: &Value) -> Option<String> {
    let value = value.as_str()?;
    let digits = value.strip_prefix('-').unwrap_or(value);
    let mut parts = digits.split('.');
    let whole = parts.next()?;
    let fraction = parts.next();
    if value.len() > 40
        || whole.is_empty()
        || !whole.bytes().all(|b| b.is_ascii_digit())
        || fraction.is_some_and(|part| part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()))
        || parts.next().is_some()
    {
        return None;
    }
    Some(value.to_owned())
}

fn parse_account(provider: &str, body: &[u8]) -> Result<ProviderAccount, &'static str> {
    let value: Value = serde_json::from_slice(body).map_err(|_| "account_invalid")?;
    match provider {
        "deepseek" => {
            let available = value["is_available"].as_bool().ok_or("account_invalid")?;
            let rows = value["balance_infos"].as_array().ok_or("account_invalid")?;
            if rows.is_empty() || rows.len() > 2 {
                return Err("account_invalid");
            }
            let mut balances: Vec<CurrencyBalance> = Vec::new();
            for row in rows {
                let currency = row["currency"].as_str().ok_or("account_invalid")?;
                if !matches!(currency, "CNY" | "USD")
                    || balances.iter().any(|entry| entry.currency == currency)
                {
                    return Err("account_invalid");
                }
                balances.push(CurrencyBalance {
                    currency: currency.to_owned(),
                    total: decimal(&row["total_balance"]).ok_or("account_invalid")?,
                });
            }
            Ok(ProviderAccount::Deepseek {
                available,
                balances,
            })
        }
        "unorouter" => {
            if value["object"].as_str() != Some("token_usage") {
                return Err("account_invalid");
            }
            let unlimited = value["unlimited_quota"]
                .as_bool()
                .ok_or("account_invalid")?;
            let (granted, used, remaining) = if unlimited {
                (None, None, None)
            } else {
                (
                    Some(
                        value["total_granted"]
                            .as_u64()
                            .filter(|n| *n <= i64::MAX as u64)
                            .ok_or("account_invalid")?,
                    ),
                    Some(
                        value["total_used"]
                            .as_u64()
                            .filter(|n| *n <= i64::MAX as u64)
                            .ok_or("account_invalid")?,
                    ),
                    Some(
                        value["total_available"]
                            .as_u64()
                            .filter(|n| *n <= i64::MAX as u64)
                            .ok_or("account_invalid")?,
                    ),
                )
            };
            Ok(ProviderAccount::Unorouter {
                unlimited,
                granted,
                used,
                remaining,
            })
        }
        _ => Err("account_unsupported"),
    }
}

/// Read the selected provider's official account or key snapshot using only
/// its existing inference key. No model request, redirects, raw JSON or logs.
pub async fn account_snapshot(provider: &str, key: &str) -> Result<ProviderAccount, &'static str> {
    let endpoint = account_endpoint(provider).ok_or("account_unsupported")?;
    if key.is_empty()
        || key.len() > 4096
        || key
            .bytes()
            .any(|b| b.is_ascii_whitespace() || b.is_ascii_control())
    {
        return Err("credential_invalid");
    }
    let client = crate::client_builder_with_identity()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(20))
        .build()
        .map_err(|_| "account_unavailable")?;
    let mut response = client
        .get(endpoint)
        .bearer_auth(key)
        .send()
        .await
        .map_err(|_| "account_unavailable")?;
    if !response.status().is_success() {
        return Err("account_unavailable");
    }
    const MAX_BYTES: usize = 64 * 1024;
    if response
        .content_length()
        .is_some_and(|size| size > MAX_BYTES as u64)
    {
        return Err("account_invalid");
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| "account_unavailable")? {
        if bytes.len().saturating_add(chunk.len()) > MAX_BYTES {
            return Err("account_invalid");
        }
        bytes.extend_from_slice(&chunk);
    }
    parse_account(provider, &bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn deepseek_reads_exact_currencies_without_raw_fields() {
        let data = br#"{"is_available":true,"balance_infos":[{"currency":"CNY","total_balance":"10.25","secret":"omit"},{"currency":"USD","total_balance":"0.00"}]}"#;
        let result = serde_json::to_value(parse_account("deepseek", data).unwrap()).unwrap();
        assert_eq!(result["balances"][0]["total"], "10.25");
        assert_eq!(result["balances"][1]["currency"], "USD");
        assert!(result["balances"][0].get("secret").is_none());
        assert!(parse_account("deepseek",br#"{"is_available":true,"balance_infos":[{"currency":"USD","total_balance":"unavailable"}]}"#).is_err());
    }
    #[test]
    fn unorouter_distinguishes_key_quota_from_unlimited_and_account_data() {
        let data=br#"{"object":"token_usage","name":"private","total_granted":500000,"total_used":231900,"total_available":268100,"unlimited_quota":false}"#;
        let result = serde_json::to_value(parse_account("unorouter", data).unwrap()).unwrap();
        assert_eq!(result["remaining"], 268100);
        assert!(result.get("name").is_none());
        let unlimited = parse_account(
            "unorouter",
            br#"{"object":"token_usage","unlimited_quota":true,"total_available":-1}"#,
        )
        .unwrap();
        assert_eq!(
            unlimited,
            ProviderAccount::Unorouter {
                unlimited: true,
                granted: None,
                used: None,
                remaining: None
            }
        );
        assert!(parse_account(
            "unorouter",
            br#"{"success":false,"message":"not authorized"}"#
        )
        .is_err());
        assert!(account_endpoint("routmy").is_none());
    }
}
