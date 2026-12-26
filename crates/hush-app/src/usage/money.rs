use super::ledger::{Measure, Sums};
use crate::ui::fmt;
use hush_core::usage::UsageTotal;

pub fn cost(total: &UsageTotal) -> Option<String> {
    if *total == UsageTotal::default() {
        return None;
    }
    Some(fmt::cost(total).unwrap_or_else(|| "No price".into()))
}

pub fn summary(sums: &Sums, measure: Measure) -> String {
    if measure == Measure::Tokens {
        return format!("{} tokens", fmt::tokens(sums.tokens().total()));
    }
    let parts = [
        (&sums.paid, "paid"),
        (&sums.covered, "covered by plans"),
        (&sums.unclear, "paid or covered, not known"),
    ];
    let parts: Vec<String> = parts
        .into_iter()
        .filter_map(|(total, words)| Some(format!("{} {words}", cost(total)?)))
        .collect();
    if parts.is_empty() {
        "Nothing".into()
    } else {
        parts.join(", ")
    }
}

pub fn step(max: u64) -> u64 {
    let least = (max / 3).max(1);
    let power = 10_u64.pow(least.ilog10());
    [1, 2, 5, 10]
        .into_iter()
        .map(|n| n * power)
        .find(|step| *step >= least)
        .unwrap_or(least)
}

pub fn mark(value: u64, measure: Measure) -> String {
    match measure {
        Measure::Tokens => fmt::tokens(value).replace(".0", ""),
        Measure::Cost if value.is_multiple_of(1_000_000) => {
            format!("${}", fmt::count(value / 1_000_000))
        }
        Measure::Cost => fmt::usd(value),
    }
}
