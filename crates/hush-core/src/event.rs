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

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Sequenced {
    pub seq: u64,
    pub event: Event,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    Project {
        project: Project,
    },
    Thread {
        thread: Thread,
    },
    ThreadDeleted {
        thread: ThreadId,
    },
    Agent {
        agent: Agent,
    },
    Item {
        item: Item,
    },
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
    pub fn transcript_thread(&self) -> Option<ThreadId> {
        match self {
            Self::Item { item } => Some(item.thread),
            Self::ItemDelta { thread, .. } => Some(*thread),
            _ => None,
        }
    }
}
