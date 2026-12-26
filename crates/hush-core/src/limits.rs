use crate::{harness::HarnessKind, ids::MachineId, time::Timestamp};
use serde::{Deserialize, Serialize};
use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LimitWindow {
    pub label: String,
    pub used_percent: f32,
    pub resets_at: Option<Timestamp>,
    pub length_secs: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Pace {
    Under,
    OnPace,
    Ahead,
    Exhausted,
}

impl LimitWindow {
    pub fn left_percent(&self, now: Timestamp) -> f32 {
        if self.resets_at.is_some_and(|r| r <= now) {
            return 100.0;
        }
        (100.0 - self.used_percent).clamp(0.0, 100.0)
    }

    pub fn time_left_percent(&self, now: Timestamp) -> Option<f32> {
        let length = self.length_secs.filter(|s| *s > 0)?;
        let left = self.resets_at?.since(now).as_secs_f64();
        Some((left / length as f64 * 100.0).clamp(0.0, 100.0) as f32)
    }

    pub fn resets_in(&self, now: Timestamp) -> Option<Duration> {
        self.resets_at.map(|r| r.since(now))
    }

    pub fn pace(&self, now: Timestamp) -> Option<Pace> {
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

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AccountLimits {
    pub harness: HarnessKind,
    pub machine: MachineId,
    pub account: Option<String>,
    pub plan: Option<String>,
    pub windows: Vec<LimitWindow>,
    #[serde(default)]
    pub credits: Vec<String>,
    pub fetched_at: Timestamp,
    #[serde(default)]
    pub error: Option<String>,
}
