use hush_core::{harness::HarnessKind, ids::*, time::Timestamp, usage::UsageTotal};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Query {
    pub from: Timestamp,
    pub to: Timestamp,
    pub by: Vec<Group>,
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

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Row {
    pub day: Option<String>,
    pub harness: Option<HarnessKind>,
    pub model: Option<String>,
    pub project: Option<ProjectId>,
    pub machine: Option<MachineId>,
    pub thread: Option<ThreadId>,
    pub agent: Option<AgentId>,
    pub on_plan: Option<bool>,
    pub total: UsageTotal,
}
