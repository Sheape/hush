//! Agents: who they are, what they run on, what they are doing.

use crate::{
    harness::{Effort, HarnessKind, Permission},
    ids::*,
    time::Timestamp,
    usage::ContextUse,
};
use serde::{Deserialize, Serialize};

/// A name and a face. The avatar is generated from the seed, so only the seed is
/// stored and every client draws the same character.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Persona {
    pub name: String,
    pub avatar_seed: u64,
}

const NAMES: [&str; 64] = [
    "Ada",
    "Basil",
    "Clementine",
    "Dashiell",
    "Edie",
    "Fennel",
    "Gus",
    "Hattie",
    "Iggy",
    "Juniper",
    "Kit",
    "Lark",
    "Milo",
    "Nell",
    "Otis",
    "Pippa",
    "Quill",
    "Romy",
    "Sunny",
    "Tilda",
    "Umi",
    "Vesper",
    "Wren",
    "Xavi",
    "Yuki",
    "Ziggy",
    "Alma",
    "Bruno",
    "Cleo",
    "Dot",
    "Ezra",
    "Flora",
    "Goldie",
    "Hugo",
    "Ines",
    "Jasper",
    "Koda",
    "Luna",
    "Moss",
    "Nico",
    "Olive",
    "Percy",
    "Queenie",
    "Rufus",
    "Sage",
    "Theo",
    "Uma",
    "Viggo",
    "Willa",
    "Yara",
    "Zola",
    "Arlo",
    "Birdie",
    "Cosmo",
    "Della",
    "Ellis",
    "Fern",
    "Ghost",
    "Hazel",
    "Ivo",
    "June",
    "Kiki",
    "Linus",
    "Maple",
];

impl Persona {
    /// Pick a persona for `seed`, avoiding names already used in the thread.
    pub fn generate<'a>(seed: u64, taken: impl IntoIterator<Item = &'a str>) -> Self {
        let taken: Vec<&str> = taken.into_iter().collect();
        let start = (mix(seed) % NAMES.len() as u64) as usize;
        let free = (0..NAMES.len())
            .map(|i| NAMES[(start + i) % NAMES.len()])
            .find(|n| !taken.contains(n));
        let name = match free {
            Some(n) => n.to_string(),
            None => (2..)
                .map(|n| format!("{} {n}", NAMES[start]))
                .find(|n| !taken.contains(&n.as_str()))
                .expect("the range is unbounded"),
        };
        Self {
            name,
            avatar_seed: seed,
        }
    }
}

/// SplitMix64 finaliser: neighbouring seeds give unrelated results.
pub fn mix(seed: u64) -> u64 {
    let mut z = seed.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentOrigin {
    /// Started by the user or by the thread's orchestration mode.
    Thread,
    /// Started by another agent through hush's tools. hush owns its process.
    Delegated,
    /// A subagent running inside its parent's harness. hush can show it but not
    /// message or stop it on its own.
    Native,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentStatus {
    /// Created, no turn yet.
    #[default]
    Idle,
    Starting,
    Working,
    /// Blocked on an approval or a question.
    Waiting,
    /// Finished its last turn normally.
    Done,
    Failed,
    /// Stopped by the user or by a parent.
    Stopped,
    /// The daemon went away mid-turn. The work may be incomplete.
    Interrupted,
}

impl AgentStatus {
    pub fn is_active(self) -> bool {
        matches!(self, Self::Starting | Self::Working | Self::Waiting)
    }
}

/// What to run an agent with. Everything but the harness is optional and falls
/// back to the harness's own default.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentSpec {
    pub harness: HarnessKind,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub effort: Option<Effort>,
    #[serde(default)]
    pub permission: Permission,
}

/// A process that cannot be confused with a later one that reuses its pid.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ProcessId {
    pub pid: u32,
    /// Start time as the operating system reports it, in its own unit.
    pub started: u64,
}

/// Something said to an agent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Message {
    #[serde(default = "MessageId::new")]
    pub id: MessageId,
    /// `None` when the user wrote it.
    pub from: Option<AgentId>,
    pub text: String,
    /// The user's own words when the mode wrapped them in a prompt.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub authored: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_to: Option<ItemId>,
    /// Image files on the daemon's machine.
    #[serde(default)]
    pub images: Vec<String>,
    #[serde(default)]
    pub kind: MessageKind,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MessageKind {
    /// Said by the user or another agent.
    #[default]
    Said,
    /// The outcome of a delegated agent. Held until the receiver's turn ends, never
    /// pushed into a running one.
    Result,
    /// Handed over by the thread's mode, such as the next stage of a pipeline.
    Step,
}

impl Message {
    pub fn user(text: impl Into<String>, images: Vec<String>) -> Self {
        Self {
            id: MessageId::new(),
            from: None,
            text: text.into(),
            authored: None,
            reply_to: None,
            images,
            kind: MessageKind::Said,
        }
    }

    pub fn from_agent(from: AgentId, kind: MessageKind, text: String) -> Self {
        Self {
            id: MessageId::new(),
            from: Some(from),
            text,
            authored: None,
            reply_to: None,
            images: vec![],
            kind,
        }
    }

    pub fn first_step(request: String, images: Vec<String>, prompt: Option<String>) -> Self {
        let mut message = Self::user(request, images);
        message.kind = MessageKind::Step;
        if let Some(prompt) = prompt {
            message.authored = Some(std::mem::replace(&mut message.text, prompt));
        }
        message
    }

    pub fn user_text(&self) -> Option<&str> {
        self.from
            .is_none()
            .then_some(self.authored.as_deref().unwrap_or(&self.text))
    }

    pub fn starts_run(&self) -> bool {
        self.kind == MessageKind::Step && self.from.is_none()
    }

    /// Stop discards handoffs but leaves the user's request as an ordinary message.
    pub fn keep_after_stop(&mut self) -> bool {
        if self.starts_run() {
            self.kind = MessageKind::Said;
            if let Some(text) = self.authored.take() {
                self.text = text;
            }
        }
        self.kind != MessageKind::Step
    }
}

/// Where an agent works, as an indicator only: hush leaves git to the user.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Checkout {
    /// `None` when HEAD is detached.
    pub branch: Option<String>,
    /// A linked worktree rather than the repository's main folder.
    pub worktree: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Agent {
    pub id: AgentId,
    pub thread: ThreadId,
    pub parent: Option<AgentId>,
    pub origin: AgentOrigin,
    pub persona: Persona,
    /// Short label for its job: "Lead", "Lane 2", "Reviewer".
    pub role: String,
    /// What it was asked to do, one line.
    #[serde(default)]
    pub task: Option<String>,
    pub spec: AgentSpec,
    pub status: AgentStatus,
    /// One line on what it is doing now, for lists.
    #[serde(default)]
    pub activity: Option<String>,
    pub machine: MachineId,
    pub cwd: String,
    /// What the harness says it is running, once known. `spec.model` may be unset or
    /// an alias.
    #[serde(default)]
    pub model_in_use: Option<String>,
    /// The harness's own session id, needed to resume.
    #[serde(default)]
    pub session: Option<String>,
    /// Root of its process tree while running, for attributing CPU and memory.
    #[serde(default)]
    pub process: Option<ProcessId>,
    #[serde(default)]
    pub context: Option<ContextUse>,
    /// Why the last turn failed, for the user.
    #[serde(default)]
    pub problem: Option<String>,
    /// Messages that arrived while it was busy, delivered when its turn ends.
    #[serde(default)]
    pub queued: Vec<Message>,
    /// `None` outside a git repository.
    #[serde(default)]
    pub checkout: Option<Checkout>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}
