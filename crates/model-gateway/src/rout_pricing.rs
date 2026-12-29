//! Account-scoped, metadata-only pricing evidence from the fixed Rout.my catalog.
//! No inference, fallback selection, raw catalog, or credential leaves this module.

use crate::{
    client_builder_with_identity, providers::ProviderError, read_bounded_response,
    ModelRouteConfig, ProviderProfileId, MAX_MODEL_CATALOG_BYTES, MAX_MODEL_CATALOG_ENTRIES,
    MAX_MODEL_ID_CHARS,
};
use serde::{Deserialize, Deserializer};
use serde_json::value::RawValue;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

const ROUT_MODELS_URL: &str = "https://api.rout.my/v1/models";
const ROUT_CHAT_ENDPOINT: &str = "v1/chat/completions";

/// Strictly verified zero-quota catalog observation for one exact model route.
/// This is pricing evidence only, not a guarantee of inference availability.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoutPricingObservation {
    /// Exact fully qualified model ID (including any explicit route suffix).
    pub model_id: String,
    /// Account catalog explicitly reports this model available.
    pub available: bool,
    /// SHA-256 of the normalized, redacted model pricing projection.
    pub normalized_digest: String,
}

fn invalid_configuration() -> ProviderError {
    ProviderError::Config("rout_pricing_invalid_configuration".into())
}

fn invalid_response() -> ProviderError {
    ProviderError::Config("rout_pricing_invalid_response".into())
}

fn not_verified() -> ProviderError {
    ProviderError::Config("rout_pricing_not_verified".into())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Catalog {
    object: String,
    data: Vec<ModelEntry>,
}

#[derive(Deserialize)]
struct ModelEntry {
    id: String,
    object: String,
    created: u64,
    owned_by: String,
    token_multiplier: Box<RawValue>,
    is_available: bool,
    endpoints: Vec<String>,
    route: Option<RouteEntry>,
    #[serde(default, deserialize_with = "present")]
    celebration_free_until: bool,
    #[serde(default, deserialize_with = "present")]
    celebration_free_service_tier: bool,
    #[serde(default, deserialize_with = "present")]
    celebration_unlocked_until: bool,
}

#[derive(Deserialize)]
struct RouteEntry {
    base_model: String,
    slug: String,
    multiplier: Box<RawValue>,
    is_default: bool,
    #[serde(default, deserialize_with = "present")]
    regular_multiplier: bool,
    #[serde(default, deserialize_with = "present")]
    promo_until: bool,
}

fn present<'de, D: Deserializer<'de>>(deserializer: D) -> Result<bool, D::Error> {
    serde::de::IgnoredAny::deserialize(deserializer).map(|_| true)
}

impl ModelEntry {
    fn has_promotion(&self) -> bool {
        self.celebration_free_until
            || self.celebration_free_service_tier
            || self.celebration_unlocked_until
            || self
                .route
                .as_ref()
                .is_some_and(|route| route.regular_multiplier || route.promo_until)
    }
}

fn valid_part(part: &str) -> bool {
    !part.is_empty()
        && part
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
}

/// Exact documented full IDs only; no short aliases, service-tier or dynamic route syntax.
fn split_model_id(id: &str) -> Option<(&str, Option<&str>)> {
    if id.len() > MAX_MODEL_ID_CHARS {
        return None;
    }
    let (base, route) = match id.split_once('@') {
        Some((base, slug))
            if valid_part(slug)
                && !matches!(
                    slug.to_ascii_lowercase().as_str(),
                    "cheapest" | "stable" | "fastest"
                ) =>
        {
            (base, Some(slug))
        }
        Some(_) => return None,
        None => (id, None),
    };
    let (maker, name) = base.split_once('/')?;
    (valid_part(maker) && valid_part(name)).then_some((base, route))
}

/// Returns whether a model ID is in the exact pricing-proof namespace.
pub(crate) fn is_exact_pricing_model_id(model: &str) -> bool {
    split_model_id(model).is_some()
}

/// Raw JSON number avoids f64 underflow: a positive tiny decimal must never
/// round to zero. JSON syntax has already been checked by the deserializer.
fn multiplier_is_zero(raw: &RawValue) -> Result<bool, ProviderError> {
    let value = raw.get();
    if value.is_empty() || value.len() > 64 || !value.as_bytes()[0].is_ascii_digit() {
        return Err(invalid_response());
    }
    let mantissa = value
        .split(['e', 'E'])
        .next()
        .ok_or_else(invalid_response)?;
    if !mantissa
        .bytes()
        .all(|byte| byte.is_ascii_digit() || byte == b'.')
    {
        return Err(invalid_response());
    }
    Ok(mantissa
        .bytes()
        .filter(|byte| *byte != b'.')
        .all(|byte| byte == b'0'))
}

fn normalize_catalog(body: &[u8], model: &str) -> Result<RoutPricingObservation, ProviderError> {
    let (requested_base, requested_slug) =
        split_model_id(model).ok_or_else(invalid_configuration)?;
    if body.len() > MAX_MODEL_CATALOG_BYTES {
        return Err(invalid_response());
    }
    let Catalog { object, data } = serde_json::from_slice(body).map_err(|_| invalid_response())?;
    if object != "list" || data.is_empty() || data.len() > MAX_MODEL_CATALOG_ENTRIES {
        return Err(invalid_response());
    }

    // Validate the entire unpaginated catalog before relying on an unavailable
    // entry. An invalid/disabled or absent key returns the all-true public catalog.
    let mut entries = BTreeMap::new();
    let mut folded_ids = BTreeSet::new();
    let mut unavailable = false;
    for entry in &data {
        let (base, slug) = split_model_id(&entry.id).ok_or_else(invalid_response)?;
        let (maker, _) = base.split_once('/').ok_or_else(invalid_response)?;
        if entry.object != "model"
            || entry.created == 0
            || entry.owned_by != maker
            || entry.endpoints.is_empty()
            || entry.endpoints.len() > 16
            || entry.endpoints.iter().any(|endpoint| {
                endpoint.is_empty()
                    || endpoint.len() > 128
                    || endpoint.chars().any(char::is_control)
            })
            || !folded_ids.insert(entry.id.to_ascii_lowercase())
            || entries.insert(entry.id.as_str(), entry).is_some()
        {
            return Err(invalid_response());
        }
        multiplier_is_zero(&entry.token_multiplier)?;
        match (&entry.route, slug) {
            (None, None) => {}
            (Some(route), Some(slug)) if route.base_model == base && route.slug == slug => {
                multiplier_is_zero(&route.multiplier)?;
            }
            _ => return Err(invalid_response()),
        }
        unavailable |= !entry.is_available;
    }
    if !unavailable {
        return Err(not_verified());
    }
    for entry in &data {
        if let Some(route) = &entry.route {
            if entries
                .get(route.base_model.as_str())
                .is_none_or(|base| base.route.is_some())
            {
                return Err(invalid_response());
            }
        }
    }

    let target = entries.get(model).ok_or_else(not_verified)?;
    let base = entries.get(requested_base).ok_or_else(not_verified)?;
    if !target.is_available
        || !multiplier_is_zero(&target.token_multiplier)?
        || !target
            .endpoints
            .iter()
            .any(|endpoint| endpoint == ROUT_CHAT_ENDPOINT)
        || target.has_promotion()
        || base.has_promotion()
    {
        return Err(not_verified());
    }
    // A plain model can be served by its key/account route order. If any
    // alternate is listed, require the caller to choose an explicit exact route.
    if requested_slug.is_none()
        && data.iter().any(|entry| {
            entry
                .route
                .as_ref()
                .is_some_and(|route| route.base_model == requested_base)
        })
    {
        return Err(not_verified());
    }
    let normalized = serde_json::to_vec(&(
        "rout-pricing-v1",
        target.id.as_str(),
        requested_base,
        requested_slug,
        target.route.as_ref().map(|route| route.is_default),
        "0",
        true,
        "account_available_false_present",
    ))
    .map_err(|_| invalid_response())?;
    Ok(RoutPricingObservation {
        model_id: target.id.clone(),
        available: true,
        normalized_digest: hex::encode(Sha256::digest(normalized)),
    })
}

fn pricing_request(
    client: &reqwest::Client,
    route: &ModelRouteConfig,
    model: &str,
) -> Result<reqwest::Request, ProviderError> {
    route
        .validate_provider_profile()
        .map_err(|_| invalid_configuration())?;
    let key = route.literouter.api_key.as_str();
    if route.provider_profile_id != Some(ProviderProfileId::Rout)
        || route.literouter.base_url.trim_end_matches('/') != "https://api.rout.my/v1"
        || key.is_empty()
        || key.len() > 4096
        || key.starts_with("sk-rs-")
        || key.bytes().any(|byte| !byte.is_ascii_graphic())
        || split_model_id(model).is_none()
    {
        return Err(invalid_configuration());
    }
    client
        .get(ROUT_MODELS_URL)
        .bearer_auth(key)
        .build()
        .map_err(|_| invalid_configuration())
}

/// Fetches a bounded account-authenticated official Rout.my model catalog.
/// A zero multiplier is accepted only on an available exact model/route and
/// a complete catalog that cannot be mistaken for the public all-true view.
/// Never performs inference and never follows redirects.
pub async fn fetch_rout_pricing_observation(
    route: &ModelRouteConfig,
    model: &str,
) -> Result<RoutPricingObservation, ProviderError> {
    let client = client_builder_with_identity()
        .https_only(true)
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(12))
        .build()
        .map_err(|_| invalid_configuration())?;
    let request = pricing_request(&client, route, model)?;
    let response = client
        .execute(request)
        .await
        .map_err(|_| ProviderError::Config("rout_pricing_transport".into()))?;
    // 206 Partial Content and other success-looking statuses are not complete catalogs.
    if response.status() != reqwest::StatusCode::OK {
        return Err(not_verified());
    }
    let body = read_bounded_response(response, "rout pricing")
        .await
        .map_err(|_| invalid_response())?;
    normalize_catalog(&body, model)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    fn model(id: &str, price: Value, available: bool) -> Value {
        let (base, slug) = split_model_id(id).unwrap();
        let mut row = json!({
            "id":id,"object":"model","created":1700000000,
            "owned_by":base.split_once('/').unwrap().0,"token_multiplier":price,
            "is_available":available,"endpoints":["v1/chat/completions"]
        });
        if let Some(slug) = slug {
            row["route"] = json!({"base_model":base,"slug":slug,"multiplier":1,"is_default":false});
        }
        row
    }

    fn catalog(rows: Vec<Value>) -> Vec<u8> {
        serde_json::to_vec(&json!({"object":"list","data":rows})).unwrap()
    }

    #[test]
    fn exact_zero_requires_discriminator_and_no_ambiguous_routes() {
        let target = "qwen/qwen4-35b";
        let zero = model(target, json!(0), true);
        let unavailable = model("example/paid", json!(1), false);
        assert!(normalize_catalog(&catalog(vec![zero.clone()]), target).is_err());
        let observed =
            normalize_catalog(&catalog(vec![zero.clone(), unavailable.clone()]), target).unwrap();
        assert_eq!(observed.model_id, target);
        assert!(observed.available);
        assert_eq!(observed.normalized_digest.len(), 64);
        let variant = model("qwen/qwen4-35b@reserve", json!(0.0), true);
        let body = catalog(vec![zero.clone(), unavailable.clone(), variant]);
        assert!(normalize_catalog(&body, target).is_err());
        assert!(normalize_catalog(&body, "qwen/qwen4-35b@reserve").is_ok());
        for alias in [
            "qwen4-35b",
            "qwen/qwen4-35b@cheapest",
            "qwen/qwen4-35b@stable",
            "qwen/qwen4-35b@fastest",
            "qwen/qwen4-35b@reserve,default",
            "qwen/qwen4-35b@reserve:flex",
        ] {
            assert!(normalize_catalog(&body, alias).is_err());
        }
        assert!(
            normalize_catalog(&catalog(vec![zero.clone(), zero, unavailable]), target).is_err()
        );
    }

    #[test]
    fn rejects_underflow_strings_unavailable_promotions_and_paginated_catalogs() {
        let target = "qwen/qwen4-35b";
        let unavailable = model("example/paid", json!(1), false);
        for price in [json!("0"), json!(0.00001), json!(-1), Value::Null] {
            assert!(normalize_catalog(
                &catalog(vec![model(target, price, true), unavailable.clone()]),
                target
            )
            .is_err());
        }
        let tiny = String::from_utf8(catalog(vec![
            model(target, json!(0), true),
            unavailable.clone(),
        ]))
        .unwrap()
        .replace("\"token_multiplier\":0", "\"token_multiplier\":1e-999");
        assert!(normalize_catalog(tiny.as_bytes(), target).is_err());
        assert!(normalize_catalog(
            &catalog(vec![model(target, json!(0), false), unavailable.clone()]),
            target
        )
        .is_err());
        let mut promo = model(target, json!(0), true);
        promo["celebration_free_until"] = Value::Null;
        assert!(normalize_catalog(&catalog(vec![promo, unavailable.clone()]), target).is_err());
        let mut route = model("qwen/qwen4-35b@reserve", json!(0), true);
        route["route"]["promo_until"] = json!("tomorrow");
        assert!(normalize_catalog(
            &catalog(vec![
                model(target, json!(0), true),
                route,
                unavailable.clone()
            ]),
            "qwen/qwen4-35b@reserve"
        )
        .is_err());
        let mut complete =
            json!({"object":"list","data":[model(target,json!(0),true),unavailable]});
        complete["has_more"] = json!(true);
        assert!(normalize_catalog(&serde_json::to_vec(&complete).unwrap(), target).is_err());
    }

    #[test]
    fn request_is_fixed_get_and_rejects_non_rout_or_nonexact_targets() {
        let client = reqwest::Client::builder()
            .https_only(true)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap();
        let route = ModelRouteConfig::openai_compatible(
            "sk_fixture",
            "https://api.rout.my/v1",
            "qwen/qwen4-35b",
        )
        .with_provider_profile(ProviderProfileId::Rout, None);
        let request = pricing_request(&client, &route, "qwen/qwen4-35b").unwrap();
        assert_eq!(request.method(), reqwest::Method::GET);
        assert_eq!(request.url().as_str(), ROUT_MODELS_URL);
        assert_eq!(
            request.headers()[reqwest::header::AUTHORIZATION],
            "Bearer sk_fixture"
        );
        assert!(request.body().is_none());
        let mut wrong = route.clone();
        wrong.literouter.base_url = "https://example.invalid/v1".into();
        assert!(pricing_request(&client, &wrong, "qwen/qwen4-35b").is_err());
        wrong = route.clone();
        wrong.provider_profile_id = None;
        assert!(pricing_request(&client, &wrong, "qwen/qwen4-35b").is_err());
        wrong = route.clone();
        wrong.literouter.api_key = "sk-rs-fixture".into();
        assert!(pricing_request(&client, &wrong, "qwen/qwen4-35b").is_err());
        assert!(pricing_request(&client, &route, "qwen/qwen4-35b@stable").is_err());
    }
}
