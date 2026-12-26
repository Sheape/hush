//! Published API prices, for harnesses that report tokens but no money.
//!
//! The result is an API-equivalent estimate. On a subscription nobody is charged it.

use crate::{
    harness::HarnessKind,
    usage::{Cost, CostBasis, Tokens},
};

/// One vendor's price list, as published at `source` on the day it was `read`.
pub struct PriceTable {
    pub harness: HarnessKind,
    pub source: &'static str,
    pub read: &'static str,
    pub long_context: Option<LongContext>,
    pub prices: &'static [Price],
}

/// US dollars per million tokens.
pub struct Price {
    pub model: &'static str,
    pub input: f64,
    pub cache_read: f64,
    pub cache_write: f64,
    pub output: f64,
}

/// A surcharge on the whole request once its input passes `over` tokens.
pub struct LongContext {
    pub over: u64,
    pub input: f64,
    pub output: f64,
}

pub const TABLES: &[PriceTable] = &[
    PriceTable {
        harness: HarnessKind::Codex,
        source: "https://developers.openai.com/api/docs/pricing",
        read: "2026-12-25",
        long_context: Some(LongContext {
            over: 272_000,
            input: 2.0,
            output: 1.5,
        }),
        // Standard tier. Harnesses do not say when a response ran on a faster one.
        prices: &[
            price("gpt-6.3-astra", 8.0, 0.4, 10.0, 40.0),
            price("gpt-6.2-astra", 8.0, 0.4, 10.0, 40.0),
            price("gpt-6-astra", 10.0, 1.0, 12.5, 50.0),
            price("gpt-6.2-sol", 2.0, 0.1, 2.5, 10.0),
            price("gpt-6.1-sol", 2.0, 0.1, 2.5, 10.0),
            price("gpt-6-sol", 2.0, 0.2, 2.5, 10.0),
            price("gpt-6.1-terra", 1.0, 0.05, 1.25, 5.0),
            price("gpt-6-luna", 0.1, 0.01, 0.125, 0.5),
            price("gpt-5.6-luna", 0.2, 0.02, 0.25, 1.2),
            price("gpt-5.6-sol", 5.0, 0.5, 6.25, 30.0),
            price("gpt-5.6-terra", 2.0, 0.2, 2.5, 12.0),
        ],
    },
    PriceTable {
        harness: HarnessKind::Antigravity,
        // Claude's prices are Anthropic's own:
        // https://platform.claude.com/docs/en/about-claude/pricing
        source: "https://aistudio.google.com/docs/pricing",
        read: "2026-12-25",
        long_context: None,
        // Standard tier. Antigravity reports no cache writes, so their price here is
        // only a stand-in: the input price. Orchestrators mix two models and stay
        // without a price.
        prices: &[
            price("gemini-4-neon", 3.0, 0.15, 3.0, 15.0),
            price("gemini-4-carbon", 4.0, 0.2, 4.0, 20.0),
            price("gemini-helium", 1.5, 0.075, 1.5, 7.5),
            price("gemini-4-hydrogen", 1.5, 0.075, 1.5, 7.5),
            price("claude-opus-5-5", 4.0, 0.2, 4.0, 20.0),
            price("claude-sonnet-5-5", 2.0, 0.1, 2.0, 10.0),
        ],
    },
    PriceTable {
        harness: HarnessKind::DeepSeek,
        source: "https://api-docs.deepseek.com/quick_start/pricing",
        read: "2026-12-25",
        long_context: None,
        // Off-peak. Everything costs twice this from 01:00 to 04:00 and 06:00 to 10:00
        // UTC, Monday to Friday except Chinese public holidays. No price is listed for
        // cache writes; they are assumed to cost the same as input.
        prices: &[
            price("deepseek-flash", 0.15, 0.003, 0.15, 0.6),
            // The older name for the same model.
            price("deepseek-v4-flash", 0.15, 0.003, 0.15, 0.6),
            price("deepseek-v4-pro", 0.66, 0.022, 0.66, 1.98),
        ],
    },
];

const fn price(
    model: &'static str,
    input: f64,
    cache_read: f64,
    cache_write: f64,
    output: f64,
) -> Price {
    Price {
        model,
        input,
        cache_read,
        cache_write,
        output,
    }
}

/// What one model response would cost at API prices. `None` for a model without a
/// known price, which must be shown as unknown and not as free.
pub fn estimate(harness: HarnessKind, model: &str, tokens: &Tokens) -> Option<Cost> {
    let (table, price) = TABLES
        .iter()
        .filter(|t| t.harness == harness)
        .find_map(|t| Some((t, t.prices.iter().find(|p| p.model == model)?)))?;
    let sent = tokens.input + tokens.cache_read + tokens.cache_write;
    let (more_input, more_output) = match &table.long_context {
        Some(long) if sent > long.over => (long.input, long.output),
        _ => (1.0, 1.0),
    };
    let input = tokens.input as f64 * price.input
        + tokens.cache_read as f64 * price.cache_read
        + tokens.cache_write as f64 * price.cache_write;
    let output = tokens.output as f64 * price.output;
    Some(Cost::from_usd(
        (input * more_input + output * more_output) / 1e6,
        CostBasis::Estimated,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    const MILLION: u64 = 1_000_000;

    fn micro_usd(harness: HarnessKind, model: &str, tokens: Tokens) -> Option<u64> {
        let cost = estimate(harness, model, &tokens)?;
        assert_eq!(cost.basis, CostBasis::Estimated);
        Some(cost.micro_usd)
    }

    #[test]
    fn each_bucket_has_its_own_rate() {
        let tokens = Tokens {
            input: 1000,
            cache_read: 100_000,
            cache_write: 2000,
            output: 500,
            // Part of the output, so not charged again.
            reasoning: 400,
        };
        // 1000*2 + 100000*0.1 + 2000*2.5 + 500*10
        let cost = micro_usd(HarnessKind::Codex, "gpt-6.2-sol", tokens);
        assert_eq!(cost, Some(22_000));
        // 1000*0.15 + 100000*0.003 + 2000*0.15 + 500*0.6
        let cost = micro_usd(HarnessKind::DeepSeek, "deepseek-flash", tokens);
        assert_eq!(cost, Some(1050));
    }

    #[test]
    fn a_long_request_costs_more_as_a_whole() {
        let at = |cache_read| Tokens {
            cache_read,
            output: 1000,
            ..Tokens::default()
        };
        let cost = |tokens| micro_usd(HarnessKind::Codex, "gpt-6.3-astra", tokens);
        assert_eq!(cost(at(272_000)), Some(108_800 + 40_000));
        assert_eq!(cost(at(300_000)), Some(240_000 + 60_000));
        // DeepSeek publishes no such surcharge.
        let pro = micro_usd(HarnessKind::DeepSeek, "deepseek-v4-pro", at(MILLION));
        assert_eq!(pro, Some(22_000 + 1980));
    }

    #[test]
    fn unknown_is_not_free() {
        let tokens = Tokens {
            input: MILLION,
            ..Tokens::default()
        };
        assert_eq!(micro_usd(HarnessKind::Codex, "gpt-reserve", tokens), None);
        assert_eq!(
            micro_usd(HarnessKind::Codex, "deepseek-flash", tokens),
            None
        );
        assert_eq!(micro_usd(HarnessKind::Pi, "gpt-6-luna", tokens), None);
    }

    #[test]
    fn tables_are_sound() {
        for table in TABLES {
            assert!(table.source.starts_with("https://"));
            for (at, p) in table.prices.iter().enumerate() {
                let earlier = &table.prices[..at];
                assert!(earlier.iter().all(|o| o.model != p.model), "{}", p.model);
                assert!(0.0 < p.cache_read && p.cache_read < p.input, "{}", p.model);
                assert!(
                    p.input <= p.cache_write && p.input < p.output,
                    "{}",
                    p.model
                );
            }
        }
    }
}
