use orchestre_protocol::{Price, Usage};

const SOURCE: &str = "https://platform.claude.com/docs/en/about-claude/pricing";
const DATE: &str = "2026-12-30";

pub fn builtin(model: &str) -> Option<Price> {
    Some(match model {
        "claude-sonnet-5-6" => price(2.0, 10.0, 2.50, 4.0, 0.10, None),
        "claude-opus-5-6" => price(4.0, 20.0, 5.0, 8.0, 0.20, None),
        "claude-fable-5-2" => price(8.0, 40.0, 10.0, 16.0, 0.20, None),
        "claude-haiku-5-5" => {
            let mut p = price(0.10, 0.50, 0.125, 0.20, 0.01, None);
            p.above_tokens = Some(100_000);
            p.long_context = Some(Box::new(price(0.50, 2.50, 0.625, 1.0, 0.05, None)));
            p
        }
        _ => return None,
    })
}

fn price(
    input: f64,
    output: f64,
    cache_write_5m: f64,
    cache_write_1h: f64,
    cache_read: f64,
    long_context: Option<Box<Price>>,
) -> Price {
    Price {
        input,
        output,
        cache_write_5m,
        cache_write_1h,
        cache_read,
        long_context,
        above_tokens: None,
        source: SOURCE.into(),
        date: DATE.into(),
    }
}

pub fn cost(price: &Price, usage: &Usage) -> f64 {
    let rates = match (price.above_tokens, price.long_context.as_ref()) {
        (Some(limit), Some(long)) if usage.input_total() > limit => long.as_ref(),
        _ => price,
    };
    let per = |tokens: u64, rate: f64| tokens as f64 * rate / 1_000_000.0;
    per(usage.input, rates.input)
        + per(usage.cache_write_5m, rates.cache_write_5m)
        + per(usage.cache_write_1h, rates.cache_write_1h)
        + per(usage.cache_read, rates.cache_read)
        + per(usage.output, rates.output)
}

/// Reserve = estimated input at the 5-minute write price + max_tokens at the output price.
pub fn reserve(price: &Price, estimated_input: u64, max_tokens: u64) -> f64 {
    estimated_input as f64 * price.cache_write_5m / 1_000_000.0
        + max_tokens as f64 * price.output / 1_000_000.0
}

pub fn estimate_tokens(bytes: usize) -> u64 {
    (bytes as u64).div_ceil(3)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn worked_example_is_0_013() {
        let usage = Usage {
            input: 1_000,
            cache_write_5m: 2_000,
            cache_read: 10_000,
            output: 500,
            ..Usage::default()
        };
        let usd = cost(&builtin("claude-sonnet-5-6").unwrap(), &usage);
        assert!((usd - 0.013).abs() < 1e-12, "{usd}");
    }

    #[test]
    fn haiku_tier_switches_above_100k() {
        let price = builtin("claude-haiku-5-5").unwrap();
        let low = Usage {
            input: 50_000,
            output: 1_000,
            ..Usage::default()
        };
        let high = Usage {
            input: 150_000,
            output: 1_000,
            ..Usage::default()
        };
        let low_usd = cost(&price, &low);
        let high_usd = cost(&price, &high);
        assert!((low_usd - 0.0055).abs() < 1e-12, "{low_usd}");
        assert!((high_usd - 0.0775).abs() < 1e-12, "{high_usd}");
    }

    #[test]
    fn unknown_model_has_no_price() {
        assert!(builtin("no-such-model").is_none());
    }
}
