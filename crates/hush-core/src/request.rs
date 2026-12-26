//! Approvals and questions: the points where an agent waits for a person.

use crate::{ids::*, time::Timestamp};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Request {
    pub id: RequestId,
    pub agent: AgentId,
    pub thread: ThreadId,
    pub at: Timestamp,
    /// The tool call this is about, which has not started while it is open. `None` if the
    /// harness does not name one.
    #[serde(default)]
    pub item: Option<ItemId>,
    pub body: RequestBody,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RequestBody {
    /// Between them, `title` and `detail` show everything that is allowed by saying yes.
    /// If it was too large to send, `detail` begins by saying how much is missing.
    Approval {
        /// The command, path or tool being asked about, on one line. A long command is
        /// shortened here and ends in `…`. For a change to files, whatever else there is
        /// to say about it follows in parentheses.
        title: String,
        /// - For a command that is not complete in the title: all of it, with its line
        ///   breaks and control characters, up to the end of the text.
        /// - For a change to files: a unified diff and nothing else, starting with its
        ///   `--- ` or `diff --git ` line. A harness that uses another patch format, or a
        ///   change that cannot be worked out, is shown as text or as arguments instead.
        /// - For any other tool: all its arguments as JSON.
        ///
        /// Except in a diff, lines may come first that say where the command runs, what
        /// else it is given, and why. Reasons the model gave are marked as such.
        #[serde(default)]
        detail: Option<String>,
        /// What will no longer be asked about after "Always allow", and for how long, such
        /// as "Commands that start with `echo`, in this session." It says so if that goes
        /// into the harness's settings for good, or if the harness does not tell exactly.
        ///
        /// `None` if the harness does not offer it, if part of the request is missing, or
        /// if this would be too long to read.
        #[serde(default)]
        always: Option<String>,
    },
    Question {
        questions: Vec<Question>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Question {
    /// Key the answer is returned under.
    pub key: String,
    pub header: Option<String>,
    pub text: String,
    pub options: Vec<Choice>,
    pub multi: bool,
    /// Free text is accepted besides the options.
    pub free_text: bool,
    /// Mask the input and never store the answer.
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
    Allow {
        always: bool,
    },
    Deny {
        reason: Option<String>,
    },
    /// Question key to chosen labels or free text.
    Answers {
        answers: Vec<(String, Vec<String>)>,
    },
    /// The question was dismissed.
    Dismiss,
}
