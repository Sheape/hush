use crate::{ids::*, time::Timestamp};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Request {
    pub id: RequestId,
    pub agent: AgentId,
    pub thread: ThreadId,
    pub at: Timestamp,
    #[serde(default)]
    pub item: Option<ItemId>,
    pub body: RequestBody,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RequestBody {
    Approval {
        title: String,
        #[serde(default)]
        detail: Option<String>,
        #[serde(default)]
        always: Option<String>,
    },
    Question {
        questions: Vec<Question>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Question {
    pub key: String,
    pub header: Option<String>,
    pub text: String,
    pub options: Vec<Choice>,
    pub multi: bool,
    pub free_text: bool,
    #[serde(default)]
    pub secret: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Choice {
    pub label: String,
    #[serde(default)]
    pub detail: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Answer {
    Allow { always: bool },
    Deny { reason: Option<String> },
    Answers { answers: Vec<(String, Vec<String>)> },
    Dismiss,
}
