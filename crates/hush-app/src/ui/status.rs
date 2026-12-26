//! The one place that decides how a status is worded and coloured.

use crate::{fleet::Fleet, theme::ActiveHush as _, ui::fmt};
use gpui_kit::*;
use hush_core::{
    agent::{Agent, AgentStatus},
    fleet::JobState,
    harness::Permission,
    ids::ThreadId,
    limits::Pace,
    time::Timestamp,
    transcript::ToolStatus,
};

/// What a colour stands for everywhere in hush.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Tone {
    /// Overlay grey: nothing going on.
    Quiet,
    /// Blue.
    Done,
    /// Green: something is running.
    Working,
    /// Red.
    Failed,
    /// Yellow: it waits for the user.
    Waiting,
}

impl Tone {
    pub fn color(self, cx: &App) -> Hsla {
        let hush = cx.hush();
        match self {
            Self::Quiet => hush.idle,
            Self::Done => hush.done,
            Self::Working => hush.working,
            Self::Failed => hush.failed,
            Self::Waiting => hush.waiting,
        }
    }
}

pub fn agent(status: AgentStatus) -> (Tone, &'static str) {
    match status {
        AgentStatus::Idle => (Tone::Quiet, "Idle"),
        AgentStatus::Starting => (Tone::Working, "Starting"),
        AgentStatus::Working => (Tone::Working, "Working"),
        AgentStatus::Waiting => (Tone::Waiting, "Needs you"),
        AgentStatus::Done => (Tone::Done, "Done"),
        AgentStatus::Failed => (Tone::Failed, "Failed"),
        AgentStatus::Stopped => (Tone::Quiet, "Stopped"),
        AgentStatus::Interrupted => (Tone::Failed, "Interrupted"),
    }
}

pub fn tool(status: ToolStatus) -> (Tone, &'static str) {
    match status {
        ToolStatus::Running => (Tone::Working, "Running"),
        ToolStatus::Ok => (Tone::Quiet, "Done"),
        ToolStatus::Failed => (Tone::Failed, "Failed"),
        ToolStatus::Declined => (Tone::Quiet, "Declined"),
        ToolStatus::Cancelled => (Tone::Quiet, "Cancelled"),
    }
}

pub fn job(state: &JobState) -> (Tone, SharedString) {
    match state {
        JobState::Syncing => (Tone::Working, "Copying files".into()),
        JobState::Running => (Tone::Working, "Running".into()),
        JobState::Exited { code: 0 } => (Tone::Done, "Done".into()),
        JobState::Exited { code } => (Tone::Failed, format!("Exit {code}").into()),
        JobState::Cancelled => (Tone::Quiet, "Cancelled".into()),
        JobState::Failed { .. } => (Tone::Failed, "Failed".into()),
    }
}

pub fn pace(pace: Pace) -> (Tone, &'static str) {
    match pace {
        Pace::Under => (Tone::Working, "Under pace: more left than time"),
        Pace::OnPace => (Tone::Done, "On pace to last until the reset"),
        Pace::Ahead => (
            Tone::Waiting,
            "Ahead of pace: will run out before the reset",
        ),
        Pace::Exhausted => (Tone::Failed, "Used up until the reset"),
    }
}

pub fn permission(permission: Permission) -> &'static str {
    match permission {
        Permission::Plan => "Plan only",
        Permission::Ask => "Ask first",
        Permission::AcceptEdits => "Accept edits",
        Permission::Full => "Full access",
    }
}

/// How a thread is doing, summed up over its agents.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ThreadStatus {
    pub tone: Tone,
    pub working: usize,
    /// Agents that wait for an answer.
    pub waiting: usize,
    /// When the last of its agents changed.
    pub since: Timestamp,
}

impl ThreadStatus {
    pub fn of(fleet: &Fleet, thread: ThreadId) -> Self {
        Self::sum(fleet.thread_agents(thread).map(|agent| agent.it))
    }

    /// Of the agents of one thread, for who has them at hand already.
    pub fn sum<'a>(agents: impl IntoIterator<Item = &'a Agent>) -> Self {
        let mut status = Self {
            tone: Tone::Quiet,
            working: 0,
            waiting: 0,
            since: Timestamp::default(),
        };
        for agent in agents {
            let (tone, _) = self::agent(agent.status);
            // A failed subagent is its parent's business.
            if tone != Tone::Failed || agent.parent.is_none() {
                status.tone = status.tone.max(tone);
            }
            status.working += usize::from(tone == Tone::Working);
            status.waiting += usize::from(tone == Tone::Waiting);
            status.since = status.since.max(agent.updated_at);
        }
        if status.working > 0 && status.tone == Tone::Failed {
            status.tone = Tone::Working;
        }
        status
    }

    pub fn needs_you(&self) -> bool {
        self.tone == Tone::Waiting
    }

    /// Something is going on or waits for the user.
    pub fn is_active(&self) -> bool {
        matches!(self.tone, Tone::Waiting | Tone::Working)
    }

    /// "Needs you", "2 working", "Done 5m".
    pub fn words(&self, now: Timestamp) -> String {
        let ago = || fmt::ago(now.since(self.since));
        match self.tone {
            Tone::Waiting => "Needs you".into(),
            Tone::Working => format!("{} working", self.working),
            Tone::Failed => format!("Failed {}", ago()),
            Tone::Done => format!("Done {}", ago()),
            Tone::Quiet => "Idle".into(),
        }
    }
}
