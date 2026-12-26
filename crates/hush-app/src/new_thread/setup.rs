//! Who works on a new thread, and how they divide it: what the user has chosen, before
//! it becomes an [`Orchestration`].

use crate::ui::agent_spec::{blocked, default_spec, refusal};
use hush_core::{
    agent::AgentSpec,
    harness::{HarnessKind, HarnessStatus},
    orchestration::{Member, Orchestration, SpawnLimits, Stage},
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(
    Debug, Default, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    #[default]
    Solo,
    Orchestrator,
    Lanes,
    Team,
    Pipeline,
    Review,
}

impl Mode {
    pub const ALL: [Mode; 6] = [
        Self::Solo,
        Self::Orchestrator,
        Self::Lanes,
        Self::Team,
        Self::Pipeline,
        Self::Review,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Self::Solo => "Solo",
            Self::Orchestrator => "Orchestrator",
            Self::Lanes => "Parallel lanes",
            Self::Team => "Agent team",
            Self::Pipeline => "Pipeline",
            Self::Review => "Review loop",
        }
    }

    pub fn when(self) -> &'static str {
        match self {
            Self::Solo => "One agent does it all, for most tasks.",
            Self::Orchestrator => "A lead splits big work and hands it out.",
            Self::Lanes => "Several try the same. Keep the best.",
            Self::Team => "Peers share a task board and talk.",
            Self::Pipeline => "Fixed steps, each going on from the last.",
            Self::Review => "One writes, one reviews, until it is right.",
        }
    }

    /// What one more agent is called, where the user may add some.
    pub fn adds(self) -> Option<&'static str> {
        match self {
            Self::Solo | Self::Review => None,
            Self::Orchestrator => Some("worker"),
            Self::Lanes => Some("lane"),
            Self::Team => Some("member"),
            Self::Pipeline => Some("stage"),
        }
    }

    /// As few as make sense.
    pub fn fewest(self) -> usize {
        match self {
            Self::Solo | Self::Pipeline => 1,
            Self::Orchestrator | Self::Lanes | Self::Team | Self::Review => 2,
        }
    }

    /// Agents have a name and a brief of the user's own.
    pub fn briefed(self) -> bool {
        matches!(self, Self::Team | Self::Pipeline)
    }

    /// What the agent at `at` is called unless the user names it.
    pub fn label(self, at: usize) -> String {
        match (self, at) {
            (Self::Solo, _) => "Agent".into(),
            (Self::Orchestrator, 0) => "Lead".into(),
            (Self::Orchestrator, _) => format!("Worker {at}"),
            (Self::Lanes, _) => format!("Lane {}", at + 1),
            (Self::Team, _) => format!("Member {}", at + 1),
            (Self::Pipeline, _) => format!("Stage {}", at + 1),
            (Self::Review, 0) => "Author".into(),
            (Self::Review, _) => "Reviewer".into(),
        }
    }
}

/// One agent to be, or for a worker one kind of agent the lead may start.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Slot {
    /// A role or the name of a stage.
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub brief: String,
    pub spec: AgentSpec,
}

/// Remembered per project. Every mode keeps its own agents, so that looking at another
/// one loses nothing.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Setup {
    pub mode: Mode,
    pub worktree: bool,
    pub rounds: u8,
    slots: BTreeMap<Mode, Vec<Slot>>,
}

pub const ROUNDS: std::ops::RangeInclusive<u8> = 1..=9;

impl Setup {
    /// Something sensible for the harnesses a machine has. Where two agents look at the
    /// same work, a second harness sees what the first one misses.
    pub fn suggest(known: &[HarnessStatus]) -> Self {
        let mut usable = HarnessKind::ALL
            .into_iter()
            .filter(|kind| blocked(*kind, known).is_none());
        let first = usable.next().unwrap_or(HarnessKind::ClaudeCode);
        let second = usable.next().unwrap_or(first);
        let slot = |kind, name: &str, brief: &str| Slot {
            name: name.into(),
            brief: brief.into(),
            spec: default_spec(kind, known),
        };
        let slots = Mode::ALL.map(|mode| {
            let slots = match mode {
                Mode::Solo => vec![slot(first, "", "")],
                Mode::Orchestrator | Mode::Lanes | Mode::Review => {
                    vec![slot(first, "", ""), slot(second, "", "")]
                }
                Mode::Team => vec![
                    slot(first, "Builder", "Writes the code and its tests."),
                    slot(second, "Critic", "Looks for what is wrong and says so."),
                ],
                Mode::Pipeline => vec![
                    slot(
                        first,
                        "Plan",
                        "Write down how to do it. Change nothing yet.",
                    ),
                    slot(first, "Build", "Follow the plan."),
                    slot(second, "Check", "Run the tests and fix what fails."),
                ],
            };
            (mode, slots)
        });
        Self {
            mode: Mode::Solo,
            worktree: false,
            rounds: 3,
            slots: slots.into(),
        }
    }

    /// A remembered setup may come from another version of hush. Fill what it lacks.
    pub fn repaired(mut self, known: &[HarnessStatus]) -> Self {
        let suggested = Self::suggest(known);
        for (mode, slots) in suggested.slots {
            let mine = self.slots.entry(mode).or_default();
            if mine.len() < mode.fewest() || mode.adds().is_none() && mine.len() > slots.len() {
                *mine = slots;
            }
        }
        self.rounds = self.rounds.clamp(*ROUNDS.start(), *ROUNDS.end());
        self
    }

    pub fn slots(&self) -> &[Slot] {
        self.slots.get(&self.mode).map_or(&[], |slots| slots)
    }

    pub fn slot(&mut self, at: usize) -> Option<&mut Slot> {
        self.slots.get_mut(&self.mode)?.get_mut(at)
    }

    /// One more agent, like the last one.
    pub fn add(&mut self) {
        if let Some(slots) = self.slots.get_mut(&self.mode)
            && self.mode.adds().is_some()
            && let Some(last) = slots.last()
        {
            let spec = last.spec.clone();
            slots.push(Slot {
                name: String::new(),
                brief: String::new(),
                spec,
            });
        }
    }

    pub fn can_remove(&self, at: usize) -> bool {
        let lead = self.mode == Mode::Orchestrator && at == 0;
        self.mode.adds().is_some() && !lead && self.slots().len() > self.mode.fewest()
    }

    pub fn remove(&mut self, at: usize) {
        if self.can_remove(at)
            && let Some(slots) = self.slots.get_mut(&self.mode)
            && at < slots.len()
        {
            slots.remove(at);
        }
    }

    /// Lanes would overwrite each other's work, so they always have a worktree each. The
    /// user's choice is kept for when the folder becomes a repository.
    pub fn in_worktree(&self, is_git: bool) -> bool {
        is_git && (self.worktree || self.mode == Mode::Lanes)
    }

    pub fn build(&self) -> Orchestration {
        let slots = self.slots();
        let specs = |slots: &[Slot]| slots.iter().map(|s| s.spec.clone()).collect::<Vec<_>>();
        let spec = |at: usize| slots[at].spec.clone();
        let name = |at: usize| match slots[at].name.trim() {
            "" => self.mode.label(at),
            name => name.to_string(),
        };
        let brief = |at: usize| slots[at].brief.trim().to_string();
        match self.mode {
            Mode::Solo => Orchestration::Solo { agent: spec(0) },
            Mode::Orchestrator => Orchestration::Orchestrator {
                lead: spec(0),
                workers: specs(&slots[1..]),
                limits: SpawnLimits::default(),
            },
            Mode::Lanes => Orchestration::Lanes {
                lanes: specs(slots),
            },
            Mode::Team => Orchestration::Team {
                members: (0..slots.len())
                    .map(|at| Member {
                        role: name(at),
                        brief: brief(at),
                        agent: spec(at),
                    })
                    .collect(),
                limits: SpawnLimits::default(),
            },
            Mode::Pipeline => Orchestration::Pipeline {
                stages: (0..slots.len())
                    .map(|at| Stage {
                        name: name(at),
                        instructions: brief(at),
                        agent: spec(at),
                    })
                    .collect(),
            },
            Mode::Review => Orchestration::ReviewLoop {
                author: spec(0),
                reviewer: spec(1),
                max_rounds: self.rounds,
            },
        }
    }

    /// Why this cannot start on a machine with these harnesses, and what to do about it.
    pub fn problem(&self, known: &[HarnessStatus], is_git: bool) -> Option<String> {
        if self.mode == Mode::Lanes && !is_git {
            let why = "Parallel lanes need a git repository. Run git init in the folder and commit \
                       your files, or choose another way to work.";
            return Some(why.into());
        }
        if let Some(why) = self.slots().iter().find_map(|s| refusal(&s.spec, known)) {
            return Some(why);
        }
        let why = self.build().validate().err()?.0;
        let mut letters = why.chars();
        let first = letters.next()?.to_uppercase();
        Some(format!("{first}{}.", letters.as_str()))
    }

    /// Every harness this would use, each once.
    pub fn harnesses(&self) -> Vec<HarnessKind> {
        let mut kinds: Vec<_> = self.slots().iter().map(|s| s.spec.harness).collect();
        kinds.sort_unstable();
        kinds.dedup();
        kinds
    }
}
