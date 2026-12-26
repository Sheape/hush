use crate::{
    harness::{Effort, HarnessKind, Permission},
    ids::*,
    time::Timestamp,
    usage::ContextUse,
};
use serde::{Deserialize, Serialize};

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

pub fn mix(seed: u64) -> u64 {
    let mut z = seed.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentOrigin {
    Thread,
    Delegated,
    Native,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentStatus {
    #[default]
    Idle,
    Starting,
    Working,
    Waiting,
    Done,
    Failed,
    Stopped,
    Interrupted,
}

impl AgentStatus {
    pub fn is_active(self) -> bool {
        matches!(self, Self::Starting | Self::Working | Self::Waiting)
    }
}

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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ProcessId {
    pub pid: u32,
    pub started: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Message {
    #[serde(default = "MessageId::new")]
    pub id: MessageId,
    pub from: Option<AgentId>,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub authored: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_to: Option<ItemId>,
    #[serde(default)]
    pub images: Vec<String>,
    #[serde(default)]
    pub kind: MessageKind,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MessageKind {
    #[default]
    Said,
    Result,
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Checkout {
    pub branch: Option<String>,
    pub worktree: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Agent {
    pub id: AgentId,
    pub thread: ThreadId,
    pub parent: Option<AgentId>,
    pub origin: AgentOrigin,
    pub persona: Persona,
    pub role: String,
    #[serde(default)]
    pub task: Option<String>,
    pub spec: AgentSpec,
    pub status: AgentStatus,
    #[serde(default)]
    pub activity: Option<String>,
    pub machine: MachineId,
    pub cwd: String,
    #[serde(default)]
    pub model_in_use: Option<String>,
    #[serde(default)]
    pub session: Option<String>,
    #[serde(default)]
    pub process: Option<ProcessId>,
    #[serde(default)]
    pub context: Option<ContextUse>,
    #[serde(default)]
    pub problem: Option<String>,
    #[serde(default)]
    pub queued: Vec<Message>,
    #[serde(default)]
    pub checkout: Option<Checkout>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}
