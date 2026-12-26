//! Token accounting.
//!
//! Claude Code reports exact totals only per model, at the end of a turn, for all
//! agents together. While a turn runs, the main loop's requests are exact and a
//! subagent's are exact except for output, which is a placeholder. So requests are
//! reported as they happen, and the final totals then replace them: the main loop
//! keeps what it measured and the subagents share the rest. The records of a turn
//! always add up to what the harness reported.

use crate::Event;
use hush_core::usage::{ContextUse, Cost, CostBasis, Tokens};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet};

#[derive(Default)]
pub struct Ledger {
    /// Starts every key of the current period, which runs from one result to the
    /// next. It is a message id, so it is unique even across resumed processes.
    period: Option<String>,
    shares: Vec<Share>,
    /// Requests of the period and of the one before, whose frames can straddle a
    /// result.
    counted: HashSet<String>,
    counted_before: HashSet<String>,
    /// The harness's running totals per model, unknown until the first result of a
    /// resumed session.
    totals: Option<BTreeMap<String, (Tokens, f64)>>,
    windows: HashMap<String, u64>,
    latest: HashMap<Option<String>, (String, u64)>,
    pub on_plan: Option<bool>,
}

/// What one agent used of one model since the last result.
struct Share {
    key: String,
    agent: Option<String>,
    model: String,
    tokens: Tokens,
}

impl Ledger {
    pub fn new(resumed: bool) -> Self {
        Self {
            totals: (!resumed).then(BTreeMap::new),
            ..Self::default()
        }
    }

    /// Record one model request. `usage` is the API's own usage object.
    pub fn request(
        &mut self,
        agent: Option<&str>,
        message: &str,
        model: &str,
        usage: &Value,
    ) -> Vec<Event> {
        if self.counted_before.contains(message) || !self.counted.insert(message.to_string()) {
            return vec![];
        }
        let model = base(model);
        let tokens = api_tokens(usage);
        let period = self.period.get_or_insert_with(|| message.to_string());
        let at = self
            .shares
            .iter()
            .position(|s| s.agent.as_deref() == agent && s.model == model)
            .unwrap_or_else(|| {
                self.shares.push(Share {
                    key: key(period, agent, model),
                    agent: agent.map(Into::into),
                    model: model.to_string(),
                    tokens: Tokens::default(),
                });
                self.shares.len() - 1
            });
        let share = &mut self.shares[at];
        share.tokens = share.tokens + tokens;
        let event = record(share, share.tokens, None, self.on_plan);
        self.latest
            .insert(agent.map(Into::into), (model.to_string(), tokens.total()));
        let mut events = vec![event];
        events.extend(self.context(agent));
        events
    }

    fn context(&self, agent: Option<&str>) -> Option<Event> {
        let agent = agent.map(String::from);
        let (model, used) = self.latest.get(&agent)?;
        Some(Event::Context {
            context: ContextUse {
                used: *used,
                window: self.windows.get(model).copied(),
            },
            agent,
        })
    }

    /// Replace the period's records with the totals in a `result`. Subagents that
    /// `at_work` accepts carry on into the next period.
    pub fn settle(&mut self, result: &Value, at_work: impl Fn(&str) -> bool) -> Vec<Event> {
        let cumulative = model_totals(&result["modelUsage"]);
        let known = self.windows.len();
        for (model, usage) in result["modelUsage"].as_object().into_iter().flatten() {
            if let Some(window) = usage["contextWindow"].as_u64() {
                self.windows.insert(base(model).to_string(), window);
            }
        }
        let spent = match result.get("model_usage_since_last_result") {
            Some(v) if v.is_object() => Some(model_totals(v)),
            // Older versions send only running totals.
            _ => self.totals.as_ref().map(|t| since(&cumulative, t)),
        };
        if !cumulative.is_empty() {
            self.totals = Some(cumulative);
        }
        let mut events = vec![];
        // The window is first learnt here, after the requests it belongs to.
        if self.windows.len() > known {
            events.extend(self.context(None));
        }

        let period = self
            .period
            .take()
            .or_else(|| result["uuid"].as_str().map(Into::into));
        self.counted_before = std::mem::take(&mut self.counted);
        let (Some(period), Some(spent)) = (period, spent) else {
            self.shares.clear();
            return events;
        };

        let mut kept = vec![];
        for (model, (total, usd)) in spent {
            let (mut shares, others): (Vec<_>, Vec<_>) = std::mem::take(&mut self.shares)
                .into_iter()
                .partition(|s| s.model == model);
            self.shares = others;
            if !shares.iter().any(|s| s.agent.is_none()) {
                shares.push(Share {
                    key: key(&period, None, &model),
                    agent: None,
                    model: model.clone(),
                    tokens: Tokens::default(),
                });
            }
            shares.sort_by_key(|s| s.agent.is_some());
            let tokens = divide(total, &shares);
            let weights: Vec<u64> = tokens.iter().map(price_weight).collect();
            let costs = split(Cost::from_usd(usd, CostBasis::Reported).micro_usd, &weights);

            for ((share, tokens), micro_usd) in shares.into_iter().zip(tokens).zip(costs) {
                let agent_at_work = share.agent.as_deref().is_some_and(&at_work);
                if tokens.total() == 0 && share.tokens.total() > 0 && agent_at_work {
                    // Its request is not in the totals yet; the next result has it.
                    kept.push(share);
                    continue;
                }
                if tokens.total() > 0 || share.tokens.total() > 0 {
                    let cost = Cost {
                        micro_usd,
                        basis: CostBasis::Reported,
                    };
                    events.push(record(&share, tokens, Some(cost), self.on_plan));
                }
                if agent_at_work {
                    kept.push(Share {
                        key: key(&format!("{period}+"), share.agent.as_deref(), &model),
                        tokens: Tokens::default(),
                        ..share
                    });
                }
            }
        }
        self.shares
            .retain(|s| s.agent.as_deref().is_some_and(&at_work));
        self.shares.append(&mut kept);
        events
    }
}

fn key(period: &str, agent: Option<&str>, model: &str) -> String {
    match agent {
        Some(agent) => format!("{period}/{agent}/{model}"),
        None => format!("{period}/{model}"),
    }
}

fn record(share: &Share, tokens: Tokens, cost: Option<Cost>, on_plan: Option<bool>) -> Event {
    Event::Usage {
        key: share.key.clone(),
        agent: share.agent.clone(),
        model: share.model.clone(),
        tokens,
        cost,
        on_plan,
    }
}

/// `shares[0]` is the main loop. With no subagent it takes everything, because an
/// interrupted request is measured short.
fn divide(total: Tokens, shares: &[Share]) -> Vec<Tokens> {
    if shares.len() == 1 {
        return vec![total];
    }
    let fields = |t: &Tokens| [t.input, t.cache_read, t.cache_write, t.output, t.reasoning];
    let measured: Vec<_> = shares.iter().map(|s| fields(&s.tokens)).collect();
    let mut out = vec![[0; 5]; shares.len()];
    for (field, total) in fields(&total).into_iter().enumerate() {
        out[0][field] = measured[0][field].min(total);
        let mut weights: Vec<u64> = measured[1..].iter().map(|m| m[field]).collect();
        if weights.iter().all(|w| *w == 0) {
            weights = shares[1..].iter().map(|s| s.tokens.total()).collect();
        }
        let parts = split(total - out[0][field], &weights);
        for (out, part) in out[1..].iter_mut().zip(parts) {
            out[field] = part;
        }
    }
    let tokens = |[input, cache_read, cache_write, output, reasoning]: [u64; 5]| Tokens {
        input,
        cache_read,
        cache_write,
        output,
        reasoning,
    };
    out.into_iter().map(tokens).collect()
}

/// Divide `total` in proportion to `weights`, with nothing lost to rounding.
fn split(total: u64, weights: &[u64]) -> Vec<u64> {
    let sum: u128 = weights.iter().map(|w| u128::from(*w)).sum();
    let mut left = total;
    let mut out: Vec<u64> = weights
        .iter()
        .map(|w| {
            let part = (u128::from(total) * u128::from(*w)).checked_div(sum);
            let part = part.unwrap_or(0) as u64;
            left -= part;
            part
        })
        .collect();
    let heaviest = (0..out.len()).max_by_key(|i| weights[*i]);
    if let Some(i) = heaviest {
        out[i] += left;
    }
    out
}

/// The ratios between Anthropic's list prices for the token kinds. They only decide how
/// agents share a cost the harness reported as one sum.
fn price_weight(t: &Tokens) -> u64 {
    t.input * 20 + t.cache_read * 2 + t.cache_write * 25 + t.output * 100
}

/// `claude-x[1m]` and `claude-x` are one model with two context sizes.
fn base(model: &str) -> &str {
    model.split('[').next().unwrap_or(model)
}

fn api_tokens(usage: &Value) -> Tokens {
    let n = |v: &Value| v.as_u64().unwrap_or(0);
    Tokens {
        input: n(&usage["input_tokens"]),
        cache_read: n(&usage["cache_read_input_tokens"]),
        cache_write: n(&usage["cache_creation_input_tokens"]),
        output: n(&usage["output_tokens"]),
        reasoning: n(&usage["output_tokens_details"]["thinking_tokens"]),
    }
}

fn model_totals(usage: &Value) -> BTreeMap<String, (Tokens, f64)> {
    let mut out: BTreeMap<String, (Tokens, f64)> = BTreeMap::new();
    for (model, usage) in usage.as_object().into_iter().flatten() {
        let n = |name: &str| usage[name].as_u64().unwrap_or(0);
        let tokens = Tokens {
            input: n("inputTokens"),
            cache_read: n("cacheReadInputTokens"),
            cache_write: n("cacheCreationInputTokens"),
            output: n("outputTokens"),
            reasoning: n("thinkingTokens"),
        };
        let slot = out.entry(base(model).to_string()).or_default();
        slot.0 = slot.0 + tokens;
        slot.1 += usage["costUSD"].as_f64().unwrap_or(0.0);
    }
    out
}

fn since(
    now: &BTreeMap<String, (Tokens, f64)>,
    before: &BTreeMap<String, (Tokens, f64)>,
) -> BTreeMap<String, (Tokens, f64)> {
    let difference = |(model, (now, usd)): (&String, &(Tokens, f64))| {
        let spent = match before.get(model) {
            // `/clear` starts the totals again.
            Some((old, _)) if old.total() > now.total() => (*now, *usd),
            Some((old, old_usd)) => {
                let tokens = Tokens {
                    input: now.input.saturating_sub(old.input),
                    cache_read: now.cache_read.saturating_sub(old.cache_read),
                    cache_write: now.cache_write.saturating_sub(old.cache_write),
                    output: now.output.saturating_sub(old.output),
                    reasoning: now.reasoning.saturating_sub(old.reasoning),
                };
                (tokens, usd - old_usd)
            }
            None => (*now, *usd),
        };
        (spent.0.total() > 0).then(|| (model.clone(), spent))
    };
    now.iter().filter_map(difference).collect()
}
