use crate::{ids::*, time::Timestamp};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Item {
    pub id: ItemId,
    pub agent: AgentId,
    pub thread: ThreadId,
    pub turn: Option<TurnId>,
    pub at: Timestamp,
    #[serde(default)]
    pub started_at: Option<Timestamp>,
    #[serde(default)]
    pub ended_at: Option<Timestamp>,
    #[serde(default)]
    pub streaming: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reactions: Vec<Reaction>,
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
    AgentStarted {
        agent: AgentId,
    },
    Notice {
        level: NoticeLevel,
        text: String,
    },
}

impl ItemBody {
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
    pub call_id: String,
    pub name: String,
    pub class: ToolClass,
    pub title: String,
    #[serde(default)]
    pub input: serde_json::Value,
    #[serde(default)]
    pub output: String,
    #[serde(default)]
    pub diff: Option<String>,
    pub status: ToolStatus,
    #[serde(default)]
    pub exit_code: Option<i32>,
}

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
