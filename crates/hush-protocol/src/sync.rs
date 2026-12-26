//! Configuration sync: one manifest, a plan per machine, then a report.

pub use hush_core::sync::*;
use hush_core::{harness::HarnessKind, ids::MachineId};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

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

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Pick {
    pub machine: MachineId,
    pub change: ChangeId,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Picks(BTreeMap<MachineId, BTreeSet<ChangeId>>);

impl From<Vec<Pick>> for Picks {
    fn from(picked: Vec<Pick>) -> Self {
        let mut picks = Self::default();
        for pick in picked {
            picks.0.entry(pick.machine).or_default().insert(pick.change);
        }
        picks
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Reviewed {
    pub picked: Vec<Pick>,
    pub counts: Vec<(MachineId, usize)>,
    pub kept: usize,
}

impl Picks {
    pub fn contains(&self, machine: MachineId, id: &str) -> bool {
        self.0.get(&machine).is_some_and(|ids| ids.contains(id))
    }

    pub fn set(&mut self, plan: &MachinePlan, id: &str, wanted: bool) {
        let mut changes = plan.changes.iter();
        if wanted && changes.any(|c| c.id == id && c.conflict.is_some()) {
            let ids = self.0.entry(plan.machine).or_default();
            ids.insert(id.to_owned());
        } else if let Some(ids) = self.0.get_mut(&plan.machine) {
            ids.remove(id);
            if ids.is_empty() {
                self.0.remove(&plan.machine);
            }
        }
    }

    pub fn on<'a>(&'a self, plan: &'a MachinePlan) -> Selection<'a> {
        static NONE: BTreeSet<ChangeId> = BTreeSet::new();
        plan.selection(self.0.get(&plan.machine).unwrap_or(&NONE))
    }

    pub fn review(&self, plan: &Plan) -> Reviewed {
        let mut review = Reviewed::default();
        for part in &plan.machines {
            let selection = self.on(part);
            let (included, kept) = selection.counts();
            review.kept += kept;
            if included > 0 {
                review.counts.push((part.machine, included));
            }
            let conflicts = part.changes.iter().filter(|c| c.conflict.is_some());
            let picked = conflicts.filter(|c| selection.includes(c));
            review.picked.extend(picked.map(|change| Pick {
                machine: part.machine,
                change: change.id.clone(),
            }));
        }
        review.picked.sort_unstable();
        review
    }

    /// A pick survives a refresh only for the exact change the user saw.
    pub fn refresh<'a>(
        &mut self,
        before: impl Iterator<Item = &'a MachinePlan> + Clone,
        after: impl Iterator<Item = &'a MachinePlan> + Clone,
    ) {
        self.0.retain(|machine, ids| {
            let Some(old) = before.clone().find(|p| p.machine == *machine) else {
                return false;
            };
            let Some(new) = after.clone().find(|p| p.machine == *machine) else {
                return false;
            };
            ids.retain(|id| {
                old.changes
                    .iter()
                    .find(|c| c.id == *id)
                    .is_some_and(|c| new.changes.contains(c))
            });
            !ids.is_empty()
        });
    }
}

#[derive(Clone, Copy)]
pub struct Selection<'a> {
    pub plan: &'a MachinePlan,
    pub picked: &'a BTreeSet<ChangeId>,
}

impl MachinePlan {
    pub fn selection<'a>(&'a self, picked: &'a BTreeSet<ChangeId>) -> Selection<'a> {
        Selection { plan: self, picked }
    }
}

impl Selection<'_> {
    pub fn includes(&self, change: &Change) -> bool {
        change.conflict.is_none() || self.picked.contains(&change.id)
    }

    pub fn counts(&self) -> (usize, usize) {
        let changes = &self.plan.changes;
        let included = changes.iter().filter(|c| self.includes(c)).count();
        (included, changes.len() - included)
    }

    pub fn step(&self, change: &Change) -> Step {
        Step {
            machine: self.plan.machine,
            change: change.id.clone(),
            harness: change.harness,
            subject: change.subject,
            action: change.action,
            name: change.name.clone(),
            target: change.target.clone(),
            state: if self.includes(change) {
                StepState::Waiting
            } else {
                StepState::Skipped {
                    reason: "You left this as it is.".into(),
                }
            },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Outcome {
    pub machine: MachineId,
    pub change: Change,
    pub error: Option<String>,
}
