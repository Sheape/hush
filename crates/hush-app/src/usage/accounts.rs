//! Plan limits as they are shown: one entry per account, and what a window means in
//! words.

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

/// An account, however many machines are signed in to it. All windows come from one
/// reading, because percentages of different moments do not belong together.
pub struct Account<'a> {
    pub reading: Of<'a, AccountLimits>,
    pub plan: Option<&'a str>,
    pub credits: &'a [String],
    pub machines: Vec<MachineId>,
}

impl<'a> Account<'a> {
    /// `readings` are the account's, the best first, as in [`Fleet::all_limits`]. What
    /// the best one lacks comes from the newest that has it.
    pub fn new(readings: &[Of<'a, AccountLimits>]) -> Self {
        let mut newest: Vec<&'a AccountLimits> = readings.iter().map(|r| r.it).collect();
        newest.sort_by_key(|r| std::cmp::Reverse(r.fetched_at)); // stable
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

/// Older than two of the daemon's own rounds: something keeps it from asking.
pub fn is_old(reading: &AccountLimits, now: Timestamp) -> bool {
    now.since(reading.fetched_at) > Duration::from_secs(25 * 60)
}

/// The window has begun anew since it was read, so nothing is known about it.
pub fn is_unconfirmed(window: &LimitWindow, now: Timestamp) -> bool {
    window.resets_at.is_some_and(|at| at <= now)
}

/// The pace in words, with a guess when it will be too fast.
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

/// How long what is left lasts if spending goes on as it has on average.
fn runs_out_in(window: &LimitWindow, now: Timestamp) -> Option<Duration> {
    let length = window.length_secs? as f32;
    let elapsed = length * (100. - window.time_left_percent(now)?) / 100.;
    let left = window.left_percent(now);
    let seconds = elapsed * left / (100. - left);
    seconds
        .is_finite()
        .then(|| Duration::from_secs_f32(seconds.min(length)))
}

/// A harness without limits to show, and what to do about it.
#[derive(Debug, PartialEq, Eq)]
pub struct Missing {
    pub harness: HarnessKind,
    pub words: String,
    pub machines: Vec<MachineId>,
    /// The user has to do something.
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
    missing.sort_by_key(|m| (!m.trouble, m.harness)); // stable
    missing
}
