//! How applying a configuration goes. Plans themselves are made anew each time and are not
//! part of the state.

use crate::{harness::HarnessKind, ids::MachineId, time::Timestamp};
use serde::{Deserialize, Serialize};

/// Applying needs the id of the plan the user saw, so nothing else is ever applied. No two
/// plans share one, whichever daemon made them.
pub type PlanId = String;

/// Names a change within its machine's plan, and stays the same from plan to plan.
pub type ChangeId = String;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Subject {
    Harness,
    Skill,
    McpServer,
    Instructions,
    Tool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Install,
    Update,
    Create,
    Change,
    Remove,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Conflict {
    /// Edited since hush wrote it.
    Edited,
    /// Removed since hush wrote it.
    Removed,
    /// The user's own, never written by hush.
    Existing,
}

/// The latest time a plan was carried out, kept until the next one begins.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Run {
    pub plan: PlanId,
    pub started_at: Timestamp,
    /// Set once nothing more happens, however it went.
    pub ended_at: Option<Timestamp>,
    /// The daemon stopped in the middle. What it was doing may or may not be done.
    #[serde(default)]
    pub interrupted: bool,
    /// Every change of the plan, in its order. Machines are worked on side by side, the
    /// changes of one machine one after the other.
    pub steps: Vec<Step>,
}

/// A change of the plan, without the diff.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Step {
    pub machine: MachineId,
    pub change: ChangeId,
    pub harness: Option<HarnessKind>,
    pub subject: Subject,
    pub action: Action,
    pub name: String,
    pub target: String,
    pub state: StepState,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum StepState {
    Waiting,
    Running,
    Done,
    /// Reasons are sentences for the user.
    Failed {
        reason: String,
    },
    /// Not tried.
    Skipped {
        reason: String,
    },
}

impl StepState {
    pub fn is_over(&self) -> bool {
        !matches!(self, Self::Waiting | Self::Running)
    }
}
