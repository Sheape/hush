//! Subscription usage limits: the rolling windows a plan is metered by.

use crate::{harness::HarnessKind, ids::MachineId, time::Timestamp};
use serde::{Deserialize, Serialize};
use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LimitWindow {
    /// "Session", "Weekly", or a model group the vendor meters separately.
    pub label: String,
    /// 0 to 100.
    pub used_percent: f32,
    pub resets_at: Option<Timestamp>,
    pub length_secs: Option<u64>,
}

/// Spending compared with time elapsed in the window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Pace {
    /// Headroom to spare.
    Under,
    OnPace,
    /// Will run out before the reset at this rate.
    Ahead,
    Exhausted,
}

impl LimitWindow {
    /// A window whose reset has passed is full again, whatever was last reported.
    pub fn left_percent(&self, now: Timestamp) -> f32 {
        if self.resets_at.is_some_and(|r| r <= now) {
            return 100.0;
        }
        (100.0 - self.used_percent).clamp(0.0, 100.0)
    }

    /// Share of the window still to come, 0 to 100. Drawn as a marker on the meter.
    pub fn time_left_percent(&self, now: Timestamp) -> Option<f32> {
        let length = self.length_secs.filter(|s| *s > 0)?;
        let left = self.resets_at?.since(now).as_secs_f64();
        Some((left / length as f64 * 100.0).clamp(0.0, 100.0) as f32)
    }

    pub fn resets_in(&self, now: Timestamp) -> Option<Duration> {
        self.resets_at.map(|r| r.since(now))
    }

    pub fn pace(&self, now: Timestamp) -> Option<Pace> {
        /// Points of difference that still count as on pace.
        const TOLERANCE: f32 = 3.0;
        let left = self.left_percent(now);
        if left <= 0.0 {
            return Some(Pace::Exhausted);
        }
        let diff = left - self.time_left_percent(now)?;
        Some(if diff.abs() <= TOLERANCE {
            Pace::OnPace
        } else if diff > 0.0 {
            Pace::Under
        } else {
            Pace::Ahead
        })
    }
}

/// One account's limits as one machine's harness reported them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AccountLimits {
    pub harness: HarnessKind,
    pub machine: MachineId,
    /// Opaque key that is equal when two machines share an account, so the UI can
    /// show the account once. Never an email address or token.
    pub account: Option<String>,
    pub plan: Option<String>,
    pub windows: Vec<LimitWindow>,
    /// Vendor credits, such as banked resets, as display text.
    #[serde(default)]
    pub credits: Vec<String>,
    pub fetched_at: Timestamp,
    #[serde(default)]
    pub error: Option<String>,
}
