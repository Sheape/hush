//! Usage history for charts.

use hush_core::{harness::HarnessKind, ids::*, time::Timestamp, usage::UsageTotal};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Query {
    pub from: Timestamp,
    pub to: Timestamp,
    pub by: Vec<Group>,
    /// For day boundaries: the viewer's offset from UTC.
    #[serde(default)]
    pub utc_offset_secs: i32,
    #[serde(default)]
    pub project: Option<ProjectId>,
    #[serde(default)]
    pub thread: Option<ThreadId>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Group {
    Day,
    Harness,
    Model,
    Project,
    Machine,
    Thread,
    Agent,
    OnPlan,
}

/// One combination of the requested groups; the others are `None`.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Row {
    /// `YYYY-MM-DD` in the viewer's time zone.
    pub day: Option<String>,
    pub harness: Option<HarnessKind>,
    pub model: Option<String>,
    pub project: Option<ProjectId>,
    pub machine: Option<MachineId>,
    pub thread: Option<ThreadId>,
    pub agent: Option<AgentId>,
    /// Whether a subscription covers it. `None` also when grouped by it but the
    /// harness did not say.
    pub on_plan: Option<bool>,
    pub total: UsageTotal,
}
