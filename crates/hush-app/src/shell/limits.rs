//! The title bar's glance at plan limits: for each provider, the one window that will
//! stop the user first.

use crate::{fleet::Fleet, ui::fmt};
use hush_core::{harness::HarnessKind, limits::LimitWindow, time::Timestamp};
use std::time::Duration;

pub struct Glance {
    pub harness: HarnessKind,
    pub left_percent: f32,
    /// When it is used up at the current rate, if that is before it resets.
    pub runs_out: Option<Duration>,
    /// "Weekly: 12% left, runs out in about 5h".
    pub words: String,
}

impl Glance {
    fn of(harness: HarnessKind, window: &LimitWindow, now: Timestamp) -> Self {
        let left_percent = window.left_percent(now);
        let runs_out = runs_out_in(window, now);
        let left = fmt::percent(left_percent);
        let label = &window.label;
        let reset = window.resets_in(now).map(fmt::countdown);
        let words = match (runs_out, reset) {
            _ if window.resets_at.is_some_and(|at| at <= now) => format!("{label}: has reset"),
            (Some(Duration::ZERO), Some(reset)) => format!("{label}: used up, resets in {reset}"),
            (Some(Duration::ZERO), None) => format!("{label}: used up"),
            (Some(soon), _) => {
                let soon = fmt::countdown(soon);
                format!("{label}: {left} left, runs out in about {soon}")
            }
            (None, Some(reset)) => format!("{label}: {left} left, resets in {reset}"),
            (None, None) => format!("{label}: {left} left"),
        };
        Self {
            harness,
            left_percent,
            runs_out,
            words,
        }
    }

    /// Smaller is more pressing.
    fn rank(&self) -> (u64, u32) {
        let soon = self.runs_out.map_or(u64::MAX, |left| left.as_secs());
        (soon, (self.left_percent * 100.) as u32)
    }
}

/// One per provider, the most pressing first.
pub fn glance(fleet: &Fleet, now: Timestamp) -> Vec<Glance> {
    let mut all: Vec<Glance> = Vec::new();
    for account in fleet.limits() {
        let windows = account.windows.iter();
        all.extend(windows.map(|window| Glance::of(account.harness, window, now)));
    }
    all.sort_by_key(|glance| (glance.rank(), glance.harness));
    let mut seen = Vec::new();
    all.retain(|glance| {
        let first = !seen.contains(&glance.harness);
        seen.push(glance.harness);
        first
    });
    all
}

/// How long the rest lasts if spending goes on as it has on average, unless it lasts
/// until the reset.
fn runs_out_in(window: &LimitWindow, now: Timestamp) -> Option<Duration> {
    let left = window.left_percent(now);
    if left <= 0. {
        return Some(Duration::ZERO);
    }
    if window.pace(now)? != hush_core::limits::Pace::Ahead {
        return None;
    }
    let elapsed = window.length_secs? as f32 * (100. - window.time_left_percent(now)?) / 100.;
    let seconds = elapsed * left / (100. - left);
    seconds
        .is_finite()
        .then(|| Duration::from_secs_f32(seconds))
}
