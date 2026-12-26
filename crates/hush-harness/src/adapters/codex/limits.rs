//! ChatGPT plan limits, from a full read and from the thinner live updates.

use crate::PlanLimits;
use hush_core::{limits::LimitWindow, time::Timestamp};
use serde_json::Value;

/// The allowance every model draws on. Others are metered separately.
const MAIN: &str = "codex";

#[derive(Debug, Default)]
pub struct Limits {
    account: Option<String>,
    /// The main one first.
    buckets: Vec<Bucket>,
    /// Earned resets not used yet.
    resets: u64,
}

#[derive(Debug, Default)]
struct Bucket {
    id: String,
    name: Option<String>,
    plan: Option<String>,
    windows: Vec<Window>,
    credits: Option<String>,
    spending: Option<String>,
}

#[derive(Debug)]
struct Window {
    minutes: Option<u64>,
    used: f64,
    resets_at: Option<i64>,
}

impl Limits {
    /// The answer to `account/rateLimits/read`, which is complete.
    pub fn read(answer: &Value) -> Self {
        let mut limits = Self {
            account: answer["accountId"].as_str().map(account_key),
            resets: answer["rateLimitResetCredits"]["availableCount"]
                .as_u64()
                .unwrap_or(0),
            ..Self::default()
        };
        match answer["rateLimitsByLimitId"].as_object() {
            Some(all) => all.values().for_each(|s| limits.update(s)),
            None => limits.update(&answer["rateLimits"]),
        }
        limits.buckets.sort_by_key(|b| b.id != MAIN);
        limits
    }

    /// One `account/rateLimits/updated` snapshot. What it leaves out or sends as null
    /// was not sent, so the earlier value stands.
    pub fn update(&mut self, snapshot: &Value) {
        if !snapshot.is_object() {
            return;
        }
        let id = snapshot["limitId"].as_str().unwrap_or(MAIN);
        let at = self.buckets.iter().position(|b| b.id == id);
        let at = at.unwrap_or_else(|| {
            self.buckets.push(Bucket {
                id: id.into(),
                ..Bucket::default()
            });
            self.buckets.len() - 1
        });
        let bucket = &mut self.buckets[at];
        let keep = |slot: &mut Option<String>, new: Option<String>| {
            if new.is_some() {
                *slot = new;
            }
        };
        keep(
            &mut bucket.name,
            snapshot["limitName"].as_str().map(Into::into),
        );
        keep(&mut bucket.plan, snapshot["planType"].as_str().map(plan));
        // An empty text means "none", as opposed to "not sent".
        keep(&mut bucket.credits, credits(&snapshot["credits"]));
        keep(&mut bucket.spending, spending(&snapshot["individualLimit"]));
        for key in ["primary", "secondary"] {
            bucket.window(&snapshot[key]);
        }
    }

    pub fn plan_limits(&self) -> PlanLimits {
        let main = self.buckets.iter().find(|b| b.id == MAIN);
        let texts = main.map(|b| [&b.credits, &b.spending]);
        let mut credits: Vec<String> = texts.into_iter().flatten().flatten().cloned().collect();
        credits.retain(|text| !text.is_empty());
        match self.resets {
            0 => {}
            1 => credits.push("1 limit reset available".into()),
            n => credits.push(format!("{n} limit resets available")),
        }
        PlanLimits {
            account: self.account.clone(),
            plan: main.and_then(|b| b.plan.clone()),
            windows: self.buckets.iter().flat_map(Bucket::windows).collect(),
            credits,
        }
    }
}

impl Bucket {
    /// Windows are told apart by their length. `primary` and `secondary` are only
    /// positions: on some plans the weekly window comes first.
    fn window(&mut self, sent: &Value) {
        let Some(used) = sent["usedPercent"].as_f64() else {
            return;
        };
        let minutes = sent["windowDurationMins"].as_u64();
        let resets_at = sent["resetsAt"].as_i64();
        match self.windows.iter_mut().find(|w| w.minutes == minutes) {
            Some(known) => {
                known.used = used;
                known.resets_at = resets_at.or(known.resets_at);
            }
            None => {
                self.windows.push(Window {
                    minutes,
                    used,
                    resets_at,
                });
                self.windows.sort_by_key(|w| w.minutes.unwrap_or(u64::MAX));
            }
        }
    }

    fn windows(&self) -> impl Iterator<Item = LimitWindow> {
        self.windows.iter().map(|w| {
            let length = length(w.minutes);
            LimitWindow {
                label: match self.id.as_str() {
                    MAIN => length,
                    id => format!(
                        "{} {}",
                        self.name.as_deref().unwrap_or(id),
                        length.to_lowercase()
                    ),
                },
                used_percent: w.used.clamp(0.0, 100.0) as f32,
                resets_at: w.resets_at.map(Timestamp::from_secs),
                length_secs: w.minutes.map(|m| m * 60),
            }
        })
    }
}

fn length(minutes: Option<u64>) -> String {
    let count = |n: u64, unit: &str| format!("{n} {unit}{}", if n == 1 { "" } else { "s" });
    match minutes {
        None | Some(0) => "Limit".into(),
        Some(300) => "Session".into(),
        Some(10_080) => "Weekly".into(),
        Some(m) if m % 1440 == 0 => count(m / 1440, "day"),
        Some(m) if m % 60 == 0 => count(m / 60, "hour"),
        Some(m) => count(m, "minute"),
    }
}

pub fn plan(id: &str) -> String {
    let name = match id {
        "free" => "Free",
        "go" => "Go",
        "plus" => "Plus",
        "pro" => "Pro",
        "prolite" => "Pro Lite",
        "promax" => "Pro Max",
        "team" => "Team",
        "edu" => "Edu",
        "edu_plus" => "Edu Plus",
        "edu_pro" => "Edu Pro",
        _ if id.contains("business") => "Business",
        _ if id.contains("enterprise") => "Enterprise",
        _ => id,
    };
    name.into()
}

fn credits(sent: &Value) -> Option<String> {
    let has = sent["hasCredits"].as_bool()?;
    Some(if sent["unlimited"] == true {
        "Unlimited credits".into()
    } else if !has {
        String::new()
    } else {
        match sent["balance"].as_str() {
            Some(balance) => format!("{balance} credits left"),
            None => "Credits available".into(),
        }
    })
}

fn spending(sent: &Value) -> Option<String> {
    let (used, limit) = (sent["used"].as_str()?, sent["limit"].as_str()?);
    let amount = |n: &str| match sent["unit"].as_str() {
        Some("usd") => format!("${n}"),
        _ => format!("{n} credits"),
    };
    Some(match limit {
        "unlimited" => String::new(),
        _ => format!("{} of {} spending limit used", amount(used), amount(limit)),
    })
}

/// FNV-1a, because the key must be the same on every machine and hush version, which
/// the standard library's hasher does not promise.
fn account_key(id: &str) -> String {
    let hash = format!("codex\n{id}")
        .bytes()
        .fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
            (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
        });
    format!("{hash:016x}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn labels(limits: &Limits) -> Vec<(String, f32)> {
        let windows = limits.plan_limits().windows;
        windows
            .into_iter()
            .map(|w| (w.label, w.used_percent))
            .collect()
    }

    #[test]
    fn lengths_name_the_windows() {
        let all = [300, 10_080, 1440, 43_200, 120, 90].map(|m| length(Some(m)));
        let expected = [
            "Session",
            "Weekly",
            "1 day",
            "30 days",
            "2 hours",
            "90 minutes",
        ];
        assert_eq!(all, expected);
        assert_eq!(length(None), "Limit");
    }

    #[test]
    fn updates_merge_by_window_length_and_keep_what_was_not_sent() {
        let mut limits = Limits::read(&json!({
            "accountId": "acct",
            "rateLimitsByLimitId": {
                "a-model": {
                    "limitId": "a-model", "limitName": "GPT-X",
                    "primary": {"usedPercent": 5, "windowDurationMins": 10080, "resetsAt": 7},
                },
                "codex": {
                    "limitId": "codex",
                    "primary": {"usedPercent": 10, "windowDurationMins": 300, "resetsAt": 100},
                    "secondary": {"usedPercent": 20, "windowDurationMins": 10080, "resetsAt": 200},
                    "credits": {"hasCredits": true, "unlimited": false, "balance": "12.5"},
                    "planType": "plus",
                },
            },
            "rateLimitResetCredits": {"availableCount": 2, "credits": null},
        }));
        // The weekly window in first place, and nearly everything else missing.
        limits.update(&json!({
            "limitId": null, "secondary": null, "credits": null,
            "primary": {"usedPercent": 130, "windowDurationMins": 10080, "resetsAt": null},
        }));
        let expected = [("Session", 10.0), ("Weekly", 100.0), ("GPT-X weekly", 5.0)];
        assert_eq!(labels(&limits), expected.map(|(l, u)| (l.to_string(), u)));

        let plan = limits.plan_limits();
        assert_eq!(plan.windows[1].resets_at, Some(Timestamp(200_000)));
        assert_eq!(plan.windows[0].length_secs, Some(18_000));
        assert_eq!(plan.plan.as_deref(), Some("Plus"));
        assert_eq!(
            plan.credits,
            ["12.5 credits left", "2 limit resets available"]
        );
        assert_eq!(plan.account.as_ref().map(String::len), Some(16));
        assert!(!format!("{limits:?}").contains("acct"));

        // Spent credits are sent, so they do replace the earlier value.
        limits.update(&json!({"credits": {"hasCredits": false, "balance": "0"}}));
        assert_eq!(limits.plan_limits().credits, ["2 limit resets available"]);
    }

    #[test]
    fn spending_limits_read_naturally() {
        let usd = json!({"unit": "usd", "used": "12", "limit": "50", "remainingPercent": 76});
        let text = spending(&usd).unwrap();
        assert_eq!(text, "$12 of $50 spending limit used");
        let none = json!({"used": "12", "limit": "unlimited", "remainingPercent": 100});
        assert_eq!(spending(&none).as_deref(), Some(""));
    }
}
