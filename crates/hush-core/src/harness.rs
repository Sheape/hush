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

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Capabilities {
    pub interrupt: bool,
    pub steer: bool,
    pub approvals: bool,
    pub questions: bool,
    pub native_subagents: bool,
    pub mcp: bool,
    pub resume: bool,
    pub fork: bool,
    pub images: bool,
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

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Permission {
    Plan,
    #[default]
    Ask,
    AcceptEdits,
    Full,
}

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
    SignedIn { method: Option<String> },
    SignedOut,
    Unknown,
}
