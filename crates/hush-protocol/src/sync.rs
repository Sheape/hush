//! Configuration sync: one manifest, a plan per machine, then a report.

pub use hush_core::sync::*;
use hush_core::{harness::HarnessKind, ids::MachineId};
use serde::{Deserialize, Serialize};

/// Everything one daemon's configuration consists of. Clients carry it to other daemons,
/// which plan with it and keep nothing. At most 8 MB of contents.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Configuration {
    /// The text of the manifest.
    pub manifest: String,
    /// The text of the file that the manifest names for instructions.
    #[serde(default)]
    pub instructions: Option<String>,
    /// Those the manifest includes.
    #[serde(default)]
    pub skills: Vec<Skill>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Skill {
    pub name: String,
    #[serde(default)]
    pub files: Vec<SkillFile>,
    /// Why it cannot be handed out. Machines keep the version they have.
    #[serde(default)]
    pub problem: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillFile {
    /// Below the skill's folder, with `/` between folders.
    pub path: String,
    pub base64: String,
    #[serde(default)]
    pub executable: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Plan {
    pub id: PlanId,
    pub machines: Vec<MachinePlan>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MachinePlan {
    pub machine: MachineId,
    pub changes: Vec<Change>,
    /// The machine could not be examined.
    #[serde(default)]
    pub error: Option<String>,
    /// What hush leaves alone and why, and what the user has to do, in full sentences.
    #[serde(default)]
    pub notes: Vec<String>,
    /// What the manifest wants here and that is so already.
    #[serde(default)]
    pub settled: Vec<Settled>,
}

/// Named as a [`Change`] to the same thing would be.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Settled {
    pub harness: Option<HarnessKind>,
    pub subject: Subject,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Change {
    pub id: ChangeId,
    pub harness: Option<HarnessKind>,
    pub subject: Subject,
    pub action: Action,
    /// Skill, server or tool name.
    pub name: String,
    /// The file or command involved, for the user to judge.
    pub target: String,
    /// Before and after, with secrets already masked.
    #[serde(default)]
    pub diff: Option<String>,
    /// Someone edited or removed this on the machine since the last sync.
    #[serde(default)]
    pub drifted: bool,
    /// The machine's side stays as it is unless the user picks this change.
    #[serde(default)]
    pub conflict: Option<Conflict>,
    /// A consequence the user may not expect.
    #[serde(default)]
    pub note: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pick {
    pub machine: MachineId,
    pub change: ChangeId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Outcome {
    pub machine: MachineId,
    pub change: Change,
    pub error: Option<String>,
}
