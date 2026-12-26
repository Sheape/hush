//! Changes the daemon broadcasts to every client.

use crate::{
    agent::Agent,
    fleet::*,
    ids::*,
    limits::AccountLimits,
    orchestration::Task,
    project::*,
    request::Request,
    sync,
    transcript::Item,
    usage::{UsageRecord, UsageTotal},
};
use serde::{Deserialize, Serialize};

/// An event and its place in the daemon's history. `seq` rises by one per event.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Sequenced {
    pub seq: u64,
    pub event: Event,
}

/// Each variant carries the entity's whole new value, except [`Event::ItemDelta`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    Project {
        project: Project,
    },
    Thread {
        thread: Thread,
    },
    /// The thread and everything in it. What it spent stays in the usage history.
    ThreadDeleted {
        thread: ThreadId,
    },
    Agent {
        agent: Agent,
    },
    Item {
        item: Item,
    },
    /// Text appended to a streaming item. `offset` is the byte length before the
    /// append, so a replayed delta is recognised and skipped.
    ItemDelta {
        item: ItemId,
        thread: ThreadId,
        offset: u64,
        text: String,
    },
    RequestOpened {
        request: Request,
    },
    RequestClosed {
        request: RequestId,
        thread: ThreadId,
    },
    Task {
        task: Task,
    },
    /// `total` is the agent's sum including `record`, so clients never add up
    /// records themselves and a replaced record cannot be counted twice.
    Usage {
        record: UsageRecord,
        total: UsageTotal,
    },
    Limits {
        limits: AccountLimits,
    },
    Machine {
        machine: Machine,
    },
    MachineRemoved {
        machine: MachineId,
    },
    Lease {
        lease: CoreLease,
    },
    LeaseReleased {
        lease: LeaseId,
    },
    Job {
        job: Job,
    },
    JobRemoved {
        job: JobId,
    },
    Sync {
        run: sync::Run,
    },
}

impl Event {
    /// The thread this belongs to. Clients subscribe to transcripts per thread and
    /// receive everything else for all threads.
    pub fn transcript_thread(&self) -> Option<ThreadId> {
        match self {
            Self::Item { item } => Some(item.thread),
            Self::ItemDelta { thread, .. } => Some(*thread),
            _ => None,
        }
    }
}
