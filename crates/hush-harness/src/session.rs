use hush_core::{
    agent::AgentStatus,
    harness::Effort,
    request::{Answer, RequestBody},
    transcript::ItemBody,
    usage::{ContextUse, Cost, Tokens},
};
use std::path::PathBuf;
use tokio::sync::mpsc;

#[derive(Debug)]
pub struct Session {
    pub commands: mpsc::Sender<Command>,
    pub events: mpsc::Receiver<Event>,
}

pub struct SessionIo {
    pub commands: mpsc::Receiver<Command>,
    pub events: mpsc::Sender<Event>,
}

impl Session {
    pub fn channel() -> (Session, SessionIo) {
        let (commands, commands_rx) = mpsc::channel(32);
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
    Prompt {
        text: String,
        images: Vec<PathBuf>,
    },
    Steer {
        text: String,
    },
    Interrupt,
    Answer {
        request: String,
        answer: Answer,
    },
    SetModel {
        model: Option<String>,
        effort: Option<Effort>,
    },
    Close,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ModelChoice {
    pub model: Option<String>,
    pub effort: Option<Effort>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    Ready {
        session: Option<String>,
        model: Option<String>,
    },
    Process {
        pid: u32,
    },
    TurnStarted,
    Item {
        key: String,
        agent: Option<String>,
        body: ItemBody,
        streaming: bool,
    },
    Delta {
        key: String,
        text: String,
    },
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
        call: Option<String>,
        body: RequestBody,
    },
    RequestClosed {
        key: String,
    },
    Usage {
        key: String,
        agent: Option<String>,
        model: String,
        tokens: Tokens,
        cost: Option<Cost>,
        on_plan: Option<bool>,
    },
    Context {
        agent: Option<String>,
        context: ContextUse,
    },
    Refused {
        asked: ModelChoice,
        using: ModelChoice,
    },
    Limits(crate::PlanLimits),
    TurnEnded(TurnOutcome),
    Closed {
        error: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TurnOutcome {
    Completed,
    Interrupted,
    LimitReached { message: String },
    Failed { message: String },
}
