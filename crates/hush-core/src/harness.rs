//! The coding harnesses hush can drive and what each one is able to do.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HarnessKind {
    ClaudeCode,
    Codex,
    Antigravity,
    Freehand,
    OpenCode,
    Pi,
    DeepSeek,
}

impl HarnessKind {
    pub const ALL: [HarnessKind; 7] = [
        Self::ClaudeCode,
        Self::Codex,
        Self::Antigravity,
        Self::Freehand,
        Self::OpenCode,
        Self::Pi,
        Self::DeepSeek,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::ClaudeCode => "Claude Code",
            Self::Codex => "Codex",
            Self::Antigravity => "Antigravity",
            Self::Freehand => "Freehand",
            Self::OpenCode => "OpenCode",
            Self::Pi => "pi",
            Self::DeepSeek => "DeepSeek",
        }
    }

    /// Stable key used in config files, the database and icon names.
    pub fn slug(self) -> &'static str {
        match self {
            Self::ClaudeCode => "claude_code",
            Self::Codex => "codex",
            Self::Antigravity => "antigravity",
            Self::Freehand => "freehand",
            Self::OpenCode => "open_code",
            Self::Pi => "pi",
            Self::DeepSeek => "deep_seek",
        }
    }

    /// The vendor's executable. hush only ever starts this program; it never
    /// talks to a vendor API with credentials taken from it.
    pub fn binary(self) -> &'static str {
        match self {
            Self::ClaudeCode => "claude",
            Self::Codex => "codex",
            Self::Antigravity => "agy",
            Self::Freehand => "freehand",
            Self::OpenCode => "opencode",
            Self::Pi => "pi",
            Self::DeepSeek => "dsh",
        }
    }
}

/// What an adapter supports. The UI hides controls a harness cannot honour
/// instead of offering them and failing.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Capabilities {
    pub interrupt: bool,
    /// Accepts a message while a turn is running.
    pub steer: bool,
    /// Asks the host before running a guarded action.
    pub approvals: bool,
    pub questions: bool,
    pub native_subagents: bool,
    pub mcp: bool,
    pub resume: bool,
    pub fork: bool,
    pub images: bool,
    /// Reports dollars itself. Otherwise hush estimates from published prices.
    pub reports_cost: bool,
    pub reports_limits: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Effort {
    None,
    Minimal,
    Low,
    Medium,
    High,
    XHigh,
    Max,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelInfo {
    /// Exactly what the harness expects on its command line or protocol.
    pub id: String,
    pub label: String,
    #[serde(default)]
    pub efforts: Vec<Effort>,
    #[serde(default)]
    pub default_effort: Option<Effort>,
    #[serde(default)]
    pub context_window: Option<u64>,
    #[serde(default)]
    pub is_default: bool,
}

/// How much an agent may do without asking.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Permission {
    /// Read and plan only.
    Plan,
    /// Ask before edits and commands.
    #[default]
    Ask,
    /// Edit files freely; ask before other guarded actions.
    AcceptEdits,
    /// Never ask.
    Full,
}

/// One harness as found on one machine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HarnessStatus {
    pub kind: HarnessKind,
    pub path: Option<String>,
    pub version: Option<String>,
    pub auth: AuthState,
    #[serde(default)]
    pub capabilities: Capabilities,
    #[serde(default)]
    pub models: Vec<ModelInfo>,
    /// Why the harness is unusable, in words the user can act on.
    #[serde(default)]
    pub problem: Option<String>,
}

impl HarnessStatus {
    pub fn usable(&self) -> bool {
        self.path.is_some() && self.problem.is_none() && self.auth != AuthState::SignedOut
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum AuthState {
    /// `method` is what the harness says about itself, e.g. "ChatGPT plan".
    SignedIn {
        method: Option<String>,
    },
    SignedOut,
    /// The harness offers no way to ask.
    Unknown,
}
