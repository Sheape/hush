//! The two channels between the daemon and a running harness.

use hush_core::{
    agent::AgentStatus,
    harness::Effort,
    request::{Answer, RequestBody},
    transcript::ItemBody,
    usage::{ContextUse, Cost, Tokens},
};
use std::path::PathBuf;
use tokio::sync::mpsc;

/// A running session. Dropping `commands` closes it.
#[derive(Debug)]
pub struct Session {
    pub commands: mpsc::Sender<Command>,
    pub events: mpsc::Receiver<Event>,
}

/// The adapter's ends of a [`Session`].
pub struct SessionIo {
    pub commands: mpsc::Receiver<Command>,
    pub events: mpsc::Sender<Event>,
}

impl Session {
    pub fn channel() -> (Session, SessionIo) {
        let (commands, commands_rx) = mpsc::channel(32);
        // Deep enough for bursts of deltas. When it fills, the adapter stops reading
        // and the harness blocks on its pipe, so memory stays bounded.
        let (events, events_rx) = mpsc::channel(1024);
        (
            Session {
                commands,
                events: events_rx,
            },
            SessionIo {
                commands: commands_rx,
                events,
            },
        )
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Command {
    /// Start a turn. Sent only while no turn is running.
    Prompt {
        text: String,
        images: Vec<PathBuf>,
    },
    /// Add to the running turn. Sent only to harnesses with `steer`.
    Steer {
        text: String,
    },
    /// Stop the running turn and keep the session. Always followed by `TurnEnded`.
    Interrupt,
    Answer {
        request: String,
        answer: Answer,
    },
    /// For the next turn.
    SetModel {
        model: Option<String>,
        effort: Option<Effort>,
    },
    /// End the process tree gracefully.
    Close,
}

/// What a session runs on. `None` is the harness's own default.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ModelChoice {
    pub model: Option<String>,
    pub effort: Option<Effort>,
}

/// What a harness reported, in its own keys.
///
/// `agent` is `None` for the session's own agent, or the key of a native subagent
/// announced earlier by [`Event::Subagent`].
///
/// What the adapter guarantees (checked by `testing::check_contract`):
/// - `Ready` or `Process` comes first and `Closed` last, once.
/// - Turns do not nest: each `TurnStarted` is followed by one `TurnEnded`. A
///   `Prompt` always leads to a turn. A harness may also start one itself, for
///   example when background work finishes.
/// - When a turn ends, its items have stopped streaming, no tool call is `Running`
///   and no request is open, unless they belong to a subagent still at work.
/// - A subagent is announced before anything refers to it, and none is left active
///   when the session closes.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// The harness accepted the session. May repeat if the id changes.
    Ready {
        session: Option<String>,
        model: Option<String>,
    },
    /// Root of the process tree. Repeats for harnesses that run one process per turn.
    Process {
        pid: u32,
    },
    TurnStarted,
    /// Create an item or replace its body.
    Item {
        key: String,
        agent: Option<String>,
        body: ItemBody,
        streaming: bool,
    },
    /// Append to the item's streaming text (see `ItemBody::stream_text_mut`).
    Delta {
        key: String,
        text: String,
    },
    /// Create or update a native subagent.
    Subagent {
        key: String,
        parent: Option<String>,
        name: Option<String>,
        task: Option<String>,
        model: Option<String>,
        status: AgentStatus,
    },
    Request {
        key: String,
        agent: Option<String>,
        /// The key of the `Item` with the tool call this is about, which was reported before.
        /// Only if the harness itself says which one: `None` rather than a guess.
        call: Option<String>,
        body: RequestBody,
    },
    /// Answered, or no longer answerable.
    RequestClosed {
        key: String,
    },
    Usage {
        key: String,
        agent: Option<String>,
        model: String,
        tokens: Tokens,
        /// Only what the harness itself reported.
        cost: Option<Cost>,
        on_plan: Option<bool>,
    },
    Context {
        agent: Option<String>,
        context: ContextUse,
    },
    /// The harness did not take a [`Command::SetModel`], or not all of it. Comes beside a
    /// notice that tells the user, once per command, when every part of it is answered.
    Refused {
        /// All of what the command said, also what was accepted.
        asked: ModelChoice,
        /// What the session goes on with: as the harness reported it, or as it is known
        /// to have been started. When that is not known, send only the notice.
        using: ModelChoice,
    },
    /// Limits the harness volunteered during a turn.
    Limits(crate::PlanLimits),
    TurnEnded(TurnOutcome),
    /// The process is gone.
    Closed {
        error: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TurnOutcome {
    Completed,
    Interrupted,
    /// A plan or rate limit stopped it.
    LimitReached {
        message: String,
    },
    Failed {
        message: String,
    },
}
