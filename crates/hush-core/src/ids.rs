//! Typed identifiers. UUIDv7, so ids created later sort later.

use serde::{Deserialize, Serialize};
use std::{fmt, str::FromStr};
use uuid::Uuid;

macro_rules! ids {
    ($($(#[$doc:meta])* $name:ident),+ $(,)?) => {$(
        $(#[$doc])*
        #[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(Uuid);

        impl $name {
            #[allow(clippy::new_without_default)]
            pub fn new() -> Self { Self(Uuid::now_v7()) }
            pub fn as_uuid(&self) -> Uuid { self.0 }
        }
        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { self.0.fmt(f) }
        }
        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, "{}({})", stringify!($name), self.0)
            }
        }
        impl FromStr for $name {
            type Err = uuid::Error;
            fn from_str(s: &str) -> Result<Self, Self::Err> { Uuid::parse_str(s).map(Self) }
        }
        impl From<Uuid> for $name { fn from(id: Uuid) -> Self { Self(id) } }
    )+};
}

ids! {
    ProjectId,
    ThreadId,
    AttachmentId,
    /// One agent (lead, lane, teammate or subagent) inside a thread.
    AgentId,
    /// One user-or-agent prompt and everything the harness did with it.
    TurnId,
    /// One entry in an agent's transcript.
    ItemId,
    /// Something said to an agent, for as long as it waits in the agent's queue.
    MessageId,
    /// An approval or question waiting for an answer.
    RequestId,
    MachineId,
    LeaseId,
    /// A command dispatched to a fleet machine.
    JobId,
    /// A card on an agent team's shared board.
    TaskId,
}
