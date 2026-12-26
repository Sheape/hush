use crate::{
    agent::Agent, event::Event, fleet::*, harness::HarnessKind, ids::*, limits::AccountLimits,
    orchestration::Task, project::*, request::Request, sync, transcript::Item, usage::*,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct State {
    pub projects: BTreeMap<ProjectId, Project>,
    pub threads: BTreeMap<ThreadId, Thread>,
    pub agents: BTreeMap<AgentId, Agent>,
    pub requests: BTreeMap<RequestId, Request>,
    pub tasks: BTreeMap<TaskId, Task>,
    pub machines: BTreeMap<MachineId, Machine>,
    pub leases: BTreeMap<LeaseId, CoreLease>,
    pub jobs: BTreeMap<JobId, Job>,
    pub limits: Vec<AccountLimits>,
    pub usage: BTreeMap<AgentId, UsageTotal>,
    #[serde(default)]
    pub sync: Option<sync::Run>,
    #[serde(default)]
    pub transcripts: BTreeMap<ThreadId, Transcript>,
}

#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct Transcript {
    pub items: Vec<Item>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("missed an update")]
pub struct Diverged;

impl State {
    pub fn apply(&mut self, event: Event) -> Result<(), Diverged> {
        match event {
            Event::Project { project } => drop(self.projects.insert(project.id, project)),
            Event::Thread { thread } => drop(self.threads.insert(thread.id, thread)),
            Event::ThreadDeleted { thread } => {
                self.threads.remove(&thread);
                self.transcripts.remove(&thread);
                self.requests.retain(|_, r| r.thread != thread);
                self.tasks.retain(|_, t| t.thread != thread);
                let mut gone = BTreeSet::new();
                self.agents.retain(|id, agent| {
                    if agent.thread != thread {
                        return true;
                    }
                    self.usage.remove(id);
                    gone.insert(*id);
                    false
                });
                self.leases.retain(|_, lease| !gone.contains(&lease.agent));
            }
            Event::Agent { agent } => drop(self.agents.insert(agent.id, agent)),
            Event::RequestOpened { request } => drop(self.requests.insert(request.id, request)),
            Event::RequestClosed { request, .. } => drop(self.requests.remove(&request)),
            Event::Task { task } => drop(self.tasks.insert(task.id, task)),
            Event::Machine { machine } => drop(self.machines.insert(machine.id, machine)),
            Event::MachineRemoved { machine } => {
                self.machines.remove(&machine);
                self.leases.retain(|_, l| l.machine != machine);
                self.limits.retain(|l| l.machine != machine);
            }
            Event::Lease { lease } => drop(self.leases.insert(lease.id, lease)),
            Event::LeaseReleased { lease } => drop(self.leases.remove(&lease)),
            Event::Job { job } => drop(self.jobs.insert(job.id, job)),
            Event::JobRemoved { job } => drop(self.jobs.remove(&job)),
            Event::Sync { run } => self.sync = Some(run),
            Event::Limits { limits } => {
                let same = |l: &AccountLimits| {
                    (l.harness, l.machine, &l.account)
                        == (limits.harness, limits.machine, &limits.account)
                };
                match self.limits.iter_mut().find(|l| same(l)) {
                    Some(slot) => *slot = limits,
                    None => self.limits.push(limits),
                }
            }
            Event::Usage { total, record } => drop(self.usage.insert(record.agent, total)),
            Event::Item { item } => {
                if let Some(t) = self.transcripts.get_mut(&item.thread) {
                    t.upsert(item);
                }
            }
            Event::ItemDelta {
                item,
                thread,
                offset,
                text,
            } => {
                if let Some(t) = self.transcripts.get_mut(&thread) {
                    t.append(item, offset, &text)?;
                }
            }
        }
        Ok(())
    }

    pub fn thread_agents(&self, thread: ThreadId) -> impl Iterator<Item = &Agent> {
        self.agents.values().filter(move |a| a.thread == thread)
    }

    pub fn children(&self, agent: AgentId) -> impl Iterator<Item = &Agent> {
        self.agents
            .values()
            .filter(move |a| a.parent == Some(agent))
    }

    pub fn thread_usage(&self, thread: ThreadId) -> UsageTotal {
        self.sum_usage(self.thread_agents(thread))
    }

    pub fn project_usage(&self, project: ProjectId) -> UsageTotal {
        self.sum_usage(self.agents.values().filter(|a| {
            self.threads
                .get(&a.thread)
                .is_some_and(|t| t.project == project)
        }))
    }

    pub fn harness_usage(&self, harness: HarnessKind) -> UsageTotal {
        self.sum_usage(self.agents.values().filter(|a| a.spec.harness == harness))
    }

    fn sum_usage<'a>(&self, agents: impl Iterator<Item = &'a Agent>) -> UsageTotal {
        let mut sum = UsageTotal::default();
        agents
            .filter_map(|a| self.usage.get(&a.id))
            .for_each(|t| sum.merge(t));
        sum
    }

    pub fn core_holder(&self, machine: MachineId, core: u16) -> Option<&Agent> {
        let lease = self
            .leases
            .values()
            .find(|l| l.machine == machine && l.cores.contains(core))?;
        self.agents.get(&lease.agent)
    }

    pub fn fleet_capacity(&self) -> (usize, u64) {
        self.machines
            .values()
            .filter_map(|m| m.info.as_ref())
            .fold((0, 0), |(c, b), i| (c + i.cores.len(), b + i.memory_bytes))
    }
}

impl Transcript {
    pub fn upsert(&mut self, item: Item) {
        match self.items.binary_search_by_key(&item.id, |i| i.id) {
            Ok(at) => self.items[at] = item,
            Err(at) => self.items.insert(at, item),
        }
    }

    fn append(&mut self, id: ItemId, offset: u64, text: &str) -> Result<(), Diverged> {
        let at = match self.items.binary_search_by_key(&id, |i| i.id) {
            Ok(at) => at,
            Err(0) if !self.items.is_empty() => return Ok(()),
            Err(_) => return Err(Diverged),
        };
        let body = self.items[at].body.stream_text_mut().ok_or(Diverged)?;
        let have = body.len() as u64;
        if offset == have {
            body.push_str(text);
            Ok(())
        } else if offset + text.len() as u64 <= have {
            Ok(())
        } else {
            Err(Diverged)
        }
    }
}
