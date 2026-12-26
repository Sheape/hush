//! What an agent said and did, normalised across harnesses.

use crate::{ids::*, time::Timestamp};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Item {
    pub id: ItemId,
    pub agent: AgentId,
    pub thread: ThreadId,
    pub turn: Option<TurnId>,
    pub at: Timestamp,
    /// When a tool call that had to wait for the user was allowed, the last time if it asked
    /// more than once. `None` if it did not wait, or the harness did not say what it asked for.
    #[serde(default)]
    pub started_at: Option<Timestamp>,
    /// When a tool call was over, so it took from `started_at`, or else `at`, until then.
    /// `None` for other items, for a call that was denied, and when nobody saw it: hush
    /// restarted, or the harness only reported the outcome.
    #[serde(default)]
    pub ended_at: Option<Timestamp>,
    /// Still being written.
    #[serde(default)]
    pub streaming: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reactions: Vec<Reaction>,
    /// The top-level message this turn replies to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_to: Option<ItemId>,
    pub body: ItemBody,
}

impl Item {
    pub fn finished_message(&self) -> Option<&str> {
        match &self.body {
            ItemBody::Prompt { text, .. } | ItemBody::Text { text } if !self.streaming => {
                Some(text)
            }
            _ => None,
        }
    }

    pub fn set_reaction(&mut self, reaction: Reaction, active: bool) -> bool {
        match (self.reactions.binary_search(&reaction), active) {
            (Ok(at), false) => {
                self.reactions.remove(at);
            }
            (Err(at), true) => self.reactions.insert(at, reaction),
            _ => return false,
        };
        true
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reaction {
    Like,
    Love,
    Laugh,
    Surprised,
    Thanks,
    Watching,
}

impl Reaction {
    pub const ALL: [Self; 6] = [
        Self::Like,
        Self::Love,
        Self::Laugh,
        Self::Surprised,
        Self::Thanks,
        Self::Watching,
    ];

    pub fn emoji(self) -> &'static str {
        match self {
            Self::Like => "👍",
            Self::Love => "❤️",
            Self::Laugh => "😂",
            Self::Surprised => "😮",
            Self::Thanks => "🙏",
            Self::Watching => "👀",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Like => "Like",
            Self::Love => "Love",
            Self::Laugh => "Laugh",
            Self::Surprised => "Surprised",
            Self::Thanks => "Thanks",
            Self::Watching => "Watching",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ItemBody {
    /// A prompt. `from` is set when another agent, not the user, sent it.
    Prompt {
        text: String,
        from: Option<AgentId>,
        #[serde(default)]
        images: Vec<String>,
    },
    Text {
        text: String,
    },
    Reasoning {
        text: String,
    },
    Tool(ToolCall),
    Plan {
        steps: Vec<PlanStep>,
    },
    /// A native or delegated agent was started here.
    AgentStarted {
        agent: AgentId,
    },
    /// Something the user should know that is not the model talking.
    Notice {
        level: NoticeLevel,
        text: String,
    },
}

impl ItemBody {
    /// The text a streaming delta appends to, if this kind streams.
    pub fn stream_text_mut(&mut self) -> Option<&mut String> {
        match self {
            Self::Text { text } | Self::Reasoning { text } => Some(text),
            Self::Tool(call) => Some(&mut call.output),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NoticeLevel {
    Info,
    Warning,
    Error,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolCall {
    /// The harness's id for the call.
    pub call_id: String,
    /// The harness's name for the tool.
    pub name: String,
    pub class: ToolClass,
    /// One line for the collapsed row: the command, path or query.
    pub title: String,
    #[serde(default)]
    pub input: serde_json::Value,
    #[serde(default)]
    pub output: String,
    /// Unified diff, for edits whose harness reports one.
    #[serde(default)]
    pub diff: Option<String>,
    pub status: ToolStatus,
    #[serde(default)]
    pub exit_code: Option<i32>,
}

/// Decides the icon and how the row renders. Unknown tools are `Other`, never an
/// error: harnesses add tools without telling anyone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolClass {
    Command,
    Read,
    Edit,
    Search,
    Web,
    Mcp,
    Agent,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolStatus {
    Running,
    Ok,
    Failed,
    Declined,
    /// The turn ended before the call did.
    Cancelled,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanStep {
    pub text: String,
    pub state: StepState,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepState {
    Pending,
    Active,
    Done,
}
