use crate::{agent::AgentSpec, ids::*, time::Timestamp};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum Orchestration {
    Solo {
        agent: AgentSpec,
    },
    Orchestrator {
        lead: AgentSpec,
        workers: Vec<AgentSpec>,
        limits: SpawnLimits,
    },
    Lanes {
        lanes: Vec<AgentSpec>,
    },
    Team {
        members: Vec<Member>,
        limits: SpawnLimits,
    },
    Pipeline {
        stages: Vec<Stage>,
    },
    ReviewLoop {
        author: AgentSpec,
        reviewer: AgentSpec,
        max_rounds: u8,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Member {
    pub role: String,
    pub brief: String,
    pub agent: AgentSpec,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stage {
    pub name: String,
    pub instructions: String,
    pub agent: AgentSpec,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpawnLimits {
    pub max_running: u16,
    pub max_total: u16,
    pub max_depth: u8,
}

impl Default for SpawnLimits {
    fn default() -> Self {
        Self {
            max_running: 6,
            max_total: 40,
            max_depth: 1,
        }
    }
}

impl Orchestration {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Solo { .. } => "Solo",
            Self::Orchestrator { .. } => "Orchestrator",
            Self::Lanes { .. } => "Parallel lanes",
            Self::Team { .. } => "Agent team",
            Self::Pipeline { .. } => "Pipeline",
            Self::ReviewLoop { .. } => "Review loop",
        }
    }

    pub fn initial_agents(&self) -> Vec<(String, &AgentSpec)> {
        match self {
            Self::Solo { agent } => vec![("Lead".into(), agent)],
            Self::Orchestrator { lead, .. } => vec![("Lead".into(), lead)],
            Self::Lanes { lanes } => lanes
                .iter()
                .enumerate()
                .map(|(i, a)| (format!("Lane {}", i + 1), a))
                .collect(),
            Self::Team { members, .. } => {
                members.iter().map(|m| (m.role.clone(), &m.agent)).collect()
            }
            Self::Pipeline { stages } => {
                stages.iter().map(|s| (s.name.clone(), &s.agent)).collect()
            }
            Self::ReviewLoop {
                author, reviewer, ..
            } => {
                vec![("Author".into(), author), ("Reviewer".into(), reviewer)]
            }
        }
    }

    pub fn validate(&self) -> Result<(), InvalidMode> {
        let bad = |why: &str| Err(InvalidMode(why.into()));
        match self {
            Self::Solo { .. } => Ok(()),
            Self::Orchestrator {
                workers, limits, ..
            } => {
                if workers.is_empty() {
                    return bad("an orchestrator needs at least one kind of worker");
                }
                limits.validate()
            }
            Self::Lanes { lanes } if lanes.len() < 2 => bad("parallel lanes need at least two"),
            Self::Lanes { .. } => Ok(()),
            Self::Team { members, limits } => {
                if members.len() < 2 {
                    return bad("a team needs at least two members");
                }
                let mut roles: Vec<_> = members.iter().map(|m| m.role.trim()).collect();
                roles.sort_unstable();
                if roles.windows(2).any(|w| w[0] == w[1]) || roles[0].is_empty() {
                    return bad("team roles must be distinct and not empty");
                }
                limits.validate()
            }
            Self::Pipeline { stages } if stages.is_empty() => bad("a pipeline needs a stage"),
            Self::Pipeline { .. } => Ok(()),
            Self::ReviewLoop { max_rounds: 0, .. } => bad("a review loop needs a round"),
            Self::ReviewLoop { .. } => Ok(()),
        }
    }
}

impl SpawnLimits {
    fn validate(&self) -> Result<(), InvalidMode> {
        if self.max_running == 0 || self.max_total == 0 || self.max_depth == 0 {
            return Err(InvalidMode("spawn limits must be at least 1".into()));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct InvalidMode(pub String);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Task {
    pub id: TaskId,
    pub thread: ThreadId,
    pub title: String,
    #[serde(default)]
    pub detail: String,
    pub state: TaskState,
    pub owner: Option<AgentId>,
    #[serde(default)]
    pub blocked_by: Vec<TaskId>,
    pub updated_at: Timestamp,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskState {
    Open,
    Claimed,
    Done,
    Dropped,
}
