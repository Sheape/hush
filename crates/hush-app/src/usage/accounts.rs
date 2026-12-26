use crate::{
    fleet::{Fleet, Of},
    ui::{fmt, status},
};
use hush_core::{
    harness::{AuthState, HarnessKind},
    ids::MachineId,
    limits::{AccountLimits, LimitWindow, Pace},
    time::Timestamp,
};
use std::time::Duration;

pub struct Account<'a> {
    pub reading: Of<'a, AccountLimits>,
    pub plan: Option<&'a str>,
    pub credits: &'a [String],
    pub machines: Vec<MachineId>,
}

impl<'a> Account<'a> {
    pub fn new(readings: &[Of<'a, AccountLimits>]) -> Self {
        let mut newest: Vec<&'a AccountLimits> = readings.iter().map(|r| r.it).collect();
        newest.sort_by_key(|r| std::cmp::Reverse(r.fetched_at));
        newest.insert(0, readings[0].it);
        let mut machines: Vec<MachineId> = readings.iter().map(|r| r.machine).collect();
        machines.sort();
        machines.dedup();
        Self {
            reading: readings[0],
            plan: newest.iter().find_map(|r| r.plan.as_deref()),
            credits: newest
                .iter()
                .map(|r| r.credits.as_slice())
                .find(|credits| !credits.is_empty())
                .unwrap_or_default(),
            machines,
        }
    }
}

pub fn is_old(reading: &AccountLimits, now: Timestamp) -> bool {
    now.since(reading.fetched_at) > Duration::from_secs(25 * 60)
}

pub fn is_unconfirmed(window: &LimitWindow, now: Timestamp) -> bool {
    window.resets_at.is_some_and(|at| at <= now)
}

pub fn pace(window: &LimitWindow, now: Timestamp) -> Option<(Pace, String)> {
    let pace = window.pace(now)?;
    let words = match runs_out_in(window, now) {
        Some(left) if pace == Pace::Ahead => {
            format!("Ahead of pace: runs out in about {}", fmt::countdown(left))
        }
        _ => status::pace(pace).1.into(),
    };
    Some((pace, words))
}

fn runs_out_in(window: &LimitWindow, now: Timestamp) -> Option<Duration> {
    let length = window.length_secs? as f32;
    let elapsed = length * (100. - window.time_left_percent(now)?) / 100.;
    let left = window.left_percent(now);
    let seconds = elapsed * left / (100. - left);
    seconds
        .is_finite()
        .then(|| Duration::from_secs_f32(seconds.min(length)))
}

#[derive(Debug, PartialEq, Eq)]
pub struct Missing {
    pub harness: HarnessKind,
    pub words: String,
    pub machines: Vec<MachineId>,
    pub trouble: bool,
}

pub fn missing(fleet: &Fleet) -> Vec<Missing> {
    let readings = fleet.all_limits();
    let is_read = |harness, machine| {
        let mut readings = readings.iter().flatten();
        readings.any(|r| (r.harness, r.machine) == (harness, machine))
    };
    let mut missing: Vec<Missing> = Vec::new();
    for machine in fleet.machines() {
        for status in machine.harnesses.iter().filter(|h| h.path.is_some()) {
            let harness = status.kind;
            let sign_in = || format!("Signed out. Run `{}` there and sign in.", harness.binary());
            let (words, trouble) = if let Some(problem) = &status.problem {
                (problem.clone(), true)
            } else if status.auth == AuthState::SignedOut {
                (sign_in(), true)
            } else if is_read(harness, machine.id) {
                continue;
            } else if status.capabilities.reports_limits {
                ("No reading yet. Refresh to ask for one.".into(), false)
            } else {
                ("Does not report plan limits.".into(), false)
            };
            let same = |m: &&mut Missing| m.harness == harness && m.words == words;
            match missing.iter_mut().find(same) {
                Some(known) => known.machines.push(machine.id),
                None => missing.push(Missing {
                    harness,
                    words,
                    machines: vec![machine.id],
                    trouble,
                }),
            }
        }
    }
    missing.sort_by_key(|m| (!m.trouble, m.harness));
    missing
}
