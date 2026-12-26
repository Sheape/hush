//! A recurring check in a solo thread. The transcript keeps the full replies.

use crate::time::Timestamp;
use serde::{Deserialize, Serialize};
use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Watch {
    pub spec: WatchSpec,
    pub paused: bool,
    pub next: Timestamp,
    pub history: Vec<Reading>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WatchSpec {
    pub name: String,
    pub instruction: String,
    pub every_minutes: u32,
    pub kind: WatchKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WatchKind {
    Change,
    Report,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reading {
    pub at: Timestamp,
    pub outcome: Outcome,
    pub summary: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Quiet,
    Changed,
    Report,
    Blocked,
}

impl WatchSpec {
    pub fn validate(&self) -> Result<(), &'static str> {
        if !(1..=80).contains(&self.name.trim().chars().count())
            || self.name.trim().chars().any(char::is_control)
        {
            return Err("Give the watch a name of 1 to 80 characters.");
        }
        if !(1..=4000).contains(&self.instruction.trim().chars().count()) {
            return Err("Describe what to check in 1 to 4000 characters.");
        }
        if self.every_minutes < 15 {
            return Err("Leave at least 15 minutes between checks.");
        }
        Ok(())
    }

    pub fn next_after(&self, now: Timestamp) -> Timestamp {
        now.plus(Duration::from_secs(u64::from(self.every_minutes) * 60))
    }
}

impl Watch {
    pub fn configure(
        mut spec: WatchSpec,
        previous: Option<Box<Self>>,
        now: Timestamp,
    ) -> Box<Self> {
        spec.name = spec.name.trim().into();
        spec.instruction = spec.instruction.trim().into();
        Box::new(Self {
            next: spec.next_after(now),
            spec,
            paused: previous.as_ref().is_some_and(|w| w.paused),
            history: previous.map(|w| w.history).unwrap_or_default(),
        })
    }

    pub fn set_paused(&mut self, paused: bool, now: Timestamp) {
        if self.paused && !paused {
            self.next = self.spec.next_after(now);
        }
        self.paused = paused;
    }

    pub fn record(&mut self, reading: Reading) {
        self.paused |= reading.outcome == Outcome::Blocked;
        self.next = self.spec.next_after(reading.at);
        self.history.insert(0, reading);
        self.history.truncate(10);
    }
}
