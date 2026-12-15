//! Shared verified DeepSeek tariff, independent of platform and usage store.

/// DeepSeek tariff for one model, in nano-USD per token.
struct DeepSeekTariff {
    cache_hit_peak: u64,
    cache_hit_off_peak: u64,
    cache_miss_peak: u64,
    cache_miss_off_peak: u64,
    output_peak: u64,
    output_off_peak: u64,
}

/// Resolves the published tariff of a DeepSeek model.
///
/// Prices come from <https://api-docs.deepseek.com/quick_start/pricing/> and are
/// converted from USD per million tokens to nano-USD per token. The retired
/// `deepseek-v4-flash` spellings are still accepted by the provider and billed
/// at the Flash rate. Any other identifier returns `None` instead of applying a
/// possibly incorrect rate.
fn deepseek_tariff(model: &str) -> Option<DeepSeekTariff> {
    match model.trim().to_ascii_lowercase().as_str() {
        "deepseek-flash" | "deepseek-v4-flash" | "deepseek-v4-flash-vision-exp" => {
            Some(DeepSeekTariff {
                cache_hit_peak: 6,
                cache_hit_off_peak: 3,
                cache_miss_peak: 300,
                cache_miss_off_peak: 150,
                output_peak: 1_200,
                output_off_peak: 600,
            })
        }
        "deepseek-v4-pro" => Some(DeepSeekTariff {
            cache_hit_peak: 44,
            cache_hit_off_peak: 22,
            cache_miss_peak: 1_320,
            cache_miss_off_peak: 660,
            output_peak: 3_960,
            output_off_peak: 1_980,
        }),
        _ => None,
    }
}

/// Estimates a single DeepSeek request in nano-USD at the selected tariff period.
pub fn deepseek_cost_nano_usd(
    model: &str,
    input: u64,
    output: u64,
    cached: u64,
    peak: bool,
) -> Option<u64> {
    let tariff = deepseek_tariff(model)?;
    let cached = cached.min(input);
    let (hit, miss, out) = if peak {
        (
            tariff.cache_hit_peak,
            tariff.cache_miss_peak,
            tariff.output_peak,
        )
    } else {
        (
            tariff.cache_hit_off_peak,
            tariff.cache_miss_off_peak,
            tariff.output_off_peak,
        )
    };
    Some(
        cached
            .saturating_mul(hit)
            .saturating_add(input.saturating_sub(cached).saturating_mul(miss))
            .saturating_add(output.saturating_mul(out)),
    )
}

/// Estimates the bounds when the billing period or cache usage is unknown.
pub fn deepseek_cost_bounds_nano_usd(
    model: &str,
    input: u64,
    output: u64,
    cached: Option<u64>,
) -> Option<(u64, u64)> {
    let min = deepseek_cost_nano_usd(model, input, output, cached.unwrap_or(input), false)?;
    let max = deepseek_cost_nano_usd(model, input, output, cached.unwrap_or(0), true)?;
    Some((min, max))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_price_preserves_flash_and_pro_rates() {
        assert_eq!(
            deepseek_cost_bounds_nano_usd("deepseek-flash", 1000, 200, Some(800)),
            Some((152_400, 304_800))
        );
        assert_eq!(
            deepseek_cost_bounds_nano_usd("deepseek-v4-pro", 1000, 200, Some(800)),
            Some((545_600, 1_091_200))
        );
        assert_eq!(
            deepseek_cost_bounds_nano_usd("deepseek-flash", 1000, 0, None),
            Some((3_000, 300_000))
        );
        assert_eq!(deepseek_cost_nano_usd("unknown", 1, 1, 0, false), None);
    }
}
