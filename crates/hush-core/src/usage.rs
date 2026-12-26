//! Token and cost accounting.
//!
//! Adapters turn whatever their harness reports (cumulative counters, per-message
//! numbers, both) into [`UsageRecord`]s that are each counted exactly once: a
//! record is keyed, and recording the same key again *replaces* it. Totals are
//! always a sum over records, never a running counter that can drift.

use crate::{harness::HarnessKind, ids::*, time::Timestamp};
use serde::{Deserialize, Serialize};
use std::{iter::Sum, ops::Add};

/// The buckets never overlap: `input` excludes cached tokens, and `reasoning` is
/// the part of `output` spent thinking (already inside `output`).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Tokens {
    pub input: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    pub output: u64,
    pub reasoning: u64,
}

impl Tokens {
    pub fn total(&self) -> u64 {
        self.input + self.cache_read + self.cache_write + self.output
    }
}

impl Add for Tokens {
    type Output = Tokens;
    fn add(self, o: Tokens) -> Tokens {
        Tokens {
            input: self.input + o.input,
            cache_read: self.cache_read + o.cache_read,
            cache_write: self.cache_write + o.cache_write,
            output: self.output + o.output,
            reasoning: self.reasoning + o.reasoning,
        }
    }
}

impl Sum for Tokens {
    fn sum<I: Iterator<Item = Tokens>>(iter: I) -> Tokens {
        iter.fold(Tokens::default(), Add::add)
    }
}

/// Where a dollar figure came from. The UI must not present the two alike.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CostBasis {
    /// The harness reported it.
    Reported,
    /// hush multiplied tokens by published API prices.
    Estimated,
}

/// API-equivalent cost. On a subscription this is not money charged; see
/// [`UsageRecord::on_plan`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cost {
    /// Millionths of a US dollar, so sums are exact.
    pub micro_usd: u64,
    pub basis: CostBasis,
}

impl Cost {
    pub fn from_usd(usd: f64, basis: CostBasis) -> Self {
        Self {
            micro_usd: (usd.max(0.0) * 1e6).round() as u64,
            basis,
        }
    }
    pub fn usd(&self) -> f64 {
        self.micro_usd as f64 / 1e6
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageRecord {
    /// Unique within the agent: a message id, or `turn/model`.
    pub key: String,
    pub agent: AgentId,
    pub thread: ThreadId,
    pub project: ProjectId,
    pub machine: MachineId,
    pub turn: Option<TurnId>,
    pub harness: HarnessKind,
    pub model: String,
    pub tokens: Tokens,
    pub cost: Option<Cost>,
    /// Covered by a subscription rather than billed per token, when known.
    pub on_plan: Option<bool>,
    pub at: Timestamp,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageTotal {
    pub tokens: Tokens,
    pub micro_usd: u64,
    /// At least one record was priced by hush rather than the harness.
    pub estimated: bool,
    /// At least one record had no price at all, so the dollars are a floor.
    pub unpriced: bool,
}

impl UsageTotal {
    pub fn usd(&self) -> f64 {
        self.micro_usd as f64 / 1e6
    }
    pub fn add(&mut self, r: &UsageRecord) {
        self.tokens = self.tokens + r.tokens;
        match r.cost {
            Some(c) => {
                self.micro_usd += c.micro_usd;
                self.estimated |= c.basis == CostBasis::Estimated;
            }
            None => self.unpriced |= r.tokens.total() > 0,
        }
    }
    pub fn merge(&mut self, o: &UsageTotal) {
        self.tokens = self.tokens + o.tokens;
        self.micro_usd += o.micro_usd;
        self.estimated |= o.estimated;
        self.unpriced |= o.unpriced;
    }
}

impl<'a> FromIterator<&'a UsageRecord> for UsageTotal {
    fn from_iter<I: IntoIterator<Item = &'a UsageRecord>>(iter: I) -> Self {
        let mut t = UsageTotal::default();
        iter.into_iter().for_each(|r| t.add(r));
        t
    }
}

/// How full an agent's context window is right now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextUse {
    pub used: u64,
    pub window: Option<u64>,
}
