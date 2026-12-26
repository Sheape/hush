use super::{DaemonId, Reading};
use hush_core::{
    agent::Agent,
    fleet::{CoreLease, Job, Machine, MachineLink, MachineSample, MachineStatus},
    harness::HarnessKind,
    ids::*,
    limits::AccountLimits,
    orchestration::Task,
    project::{Project, Thread},
    request::Request,
    state::{State, Transcript},
    sync,
    usage::UsageTotal,
};
use hush_net::client::{JobLog, View};
use std::{
    cmp::Reverse,
    collections::{BTreeMap, VecDeque},
    ops::Deref,
};

pub struct Fleet<'a> {
    parts: Vec<Part<'a>>,
}

struct Part<'a> {
    daemon: DaemonId,
    online: bool,
    view: Reading<'a>,
}

#[derive(Debug)]
pub struct Of<'a, T> {
    pub daemon: DaemonId,
    pub online: bool,
    pub it: &'a T,
}

impl<T> Clone for Of<'_, T> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<T> Copy for Of<'_, T> {}

impl<T> Deref for Of<'_, T> {
    type Target = T;
    fn deref(&self) -> &T {
        self.it
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct Capacity {
    pub cores: usize,
    pub memory_bytes: u64,
}

type Table<K, T> = fn(&State) -> &BTreeMap<K, T>;

impl<'a> Fleet<'a> {
    pub(super) fn new(parts: impl Iterator<Item = (DaemonId, bool, Reading<'a>)>) -> Self {
        let mut parts: Vec<Part> = parts
            .map(|(daemon, online, view)| Part {
                daemon,
                online,
                view,
            })
            .collect();
        parts.sort_by_key(|part| !part.online);
        Self { parts }
    }

    pub fn of(views: impl IntoIterator<Item = (u32, bool, &'a View)>) -> Self {
        let parts = views.into_iter();
        Self::new(parts.map(|(id, online, view)| (DaemonId(id), online, Reading::Demo(view))))
    }

    pub fn projects(&self) -> impl Iterator<Item = Of<'_, Project>> {
        self.all(|s| &s.projects)
    }
    pub fn project(&self, id: ProjectId) -> Option<Of<'_, Project>> {
        self.one(|s| &s.projects, id)
    }
    pub fn threads(&self) -> impl Iterator<Item = Of<'_, Thread>> {
        self.all(|s| &s.threads)
    }
    pub fn thread(&self, id: ThreadId) -> Option<Of<'_, Thread>> {
        self.one(|s| &s.threads, id)
    }
    pub fn agents(&self) -> impl Iterator<Item = Of<'_, Agent>> {
        self.all(|s| &s.agents)
    }
    pub fn agent(&self, id: AgentId) -> Option<Of<'_, Agent>> {
        self.one(|s| &s.agents, id)
    }
    pub fn thread_agents(&self, thread: ThreadId) -> impl Iterator<Item = Of<'_, Agent>> {
        self.agents().filter(move |a| a.thread == thread)
    }
    pub fn requests(&self) -> impl Iterator<Item = Of<'_, Request>> {
        self.all(|s| &s.requests)
    }
    pub fn thread_requests(&self, thread: ThreadId) -> impl Iterator<Item = Of<'_, Request>> {
        self.requests().filter(move |r| r.thread == thread)
    }
    pub fn thread_tasks(&self, thread: ThreadId) -> impl Iterator<Item = Of<'_, Task>> {
        self.all(|s| &s.tasks).filter(move |t| t.thread == thread)
    }

    pub fn transcript(&self, thread: ThreadId) -> Option<&Transcript> {
        self.home(thread)?.view.state.transcripts.get(&thread)
    }
    pub fn transcript_is_complete(&self, thread: ThreadId) -> bool {
        self.home(thread)
            .is_some_and(|part| part.view.complete.contains(&thread))
    }

    pub fn machines(&self) -> Vec<Of<'_, Machine>> {
        let mut best: BTreeMap<MachineId, (Of<'_, Machine>, u8)> = BTreeMap::new();
        for part in &self.parts {
            for (id, machine) in &part.view.state.machines {
                let known = best.get(id).map(|(_, rank)| *rank);
                let rank = rank(part.online, machine);
                if known.is_none_or(|known| rank > known) {
                    best.insert(*id, (part.of(machine), rank));
                }
            }
        }
        let mut machines: Vec<_> = best.into_values().map(|(machine, _)| machine).collect();
        machines.sort_by(|a, b| (&a.name, a.id).cmp(&(&b.name, b.id)));
        machines
    }
    pub fn machine(&self, id: MachineId) -> Option<Of<'_, Machine>> {
        let mut found: Option<(Of<'_, Machine>, u8)> = None;
        for part in &self.parts {
            if let Some(machine) = part.view.state.machines.get(&id) {
                let rank = rank(part.online, machine);
                if found.as_ref().is_none_or(|(_, known)| rank > *known) {
                    found = Some((part.of(machine), rank));
                }
            }
        }
        found.map(|(machine, _)| machine)
    }
    pub(super) fn view(&self, daemon: DaemonId) -> Option<&View> {
        let part = self.parts.iter().find(|p| p.daemon == daemon)?;
        Some(&part.view)
    }
    pub fn known_to(&self, daemon: DaemonId) -> impl Iterator<Item = &Machine> {
        self.view(daemon)
            .into_iter()
            .flat_map(|view| view.state.machines.values())
    }
    pub fn machine_of(&self, daemon: DaemonId) -> Option<Of<'_, Machine>> {
        self.machine(self.view(daemon)?.daemon.as_ref()?.machine)
    }
    pub fn runs(&self) -> impl Iterator<Item = Of<'_, sync::Run>> {
        let parts = self.parts.iter();
        parts.filter_map(|part| Some(part.of(part.view.state.sync.as_ref()?)))
    }
    pub fn samples(&self, machine: MachineId) -> Option<&VecDeque<MachineSample>> {
        self.parts
            .iter()
            .filter_map(|part| part.view.samples.get(&machine))
            .max_by_key(|samples| samples.back().map(|s| s.at))
    }
    pub fn leases(&self) -> impl Iterator<Item = Of<'_, CoreLease>> {
        self.all(|s| &s.leases)
    }
    pub fn jobs(&self) -> impl Iterator<Item = Of<'_, Job>> {
        self.all(|s| &s.jobs)
    }
    pub fn job_log(&self, job: JobId) -> Option<&JobLog> {
        self.parts.iter().find_map(|part| part.view.logs.get(&job))
    }

    pub fn capacity(&self) -> Capacity {
        let mut sum = Capacity::default();
        let online = |m: &Of<Machine>| m.online && m.status == MachineStatus::Online;
        for machine in self.machines().into_iter().filter(online) {
            if let Some(info) = &machine.info {
                sum.cores += info.cores.len();
                sum.memory_bytes += info.memory_bytes;
            }
        }
        sum
    }

    pub fn limits(&self) -> Vec<Of<'_, AccountLimits>> {
        let accounts = self.all_limits().into_iter();
        accounts.map(|readings| readings[0]).collect()
    }
    pub fn all_limits(&self) -> Vec<Vec<Of<'_, AccountLimits>>> {
        let mut accounts: BTreeMap<_, Vec<Of<'_, AccountLimits>>> = BTreeMap::new();
        for part in &self.parts {
            for limits in &part.view.state.limits {
                let readings = accounts.entry(account(limits)).or_default();
                readings.push(part.of(limits));
            }
        }
        for readings in accounts.values_mut() {
            readings.sort_by_key(|limits| Reverse(freshness(limits)));
        }
        accounts.into_values().collect()
    }

    pub fn agent_usage(&self, agent: AgentId) -> UsageTotal {
        let usage = self.one(|s| &s.usage, agent);
        usage.map(|total| *total).unwrap_or_default()
    }
    pub fn thread_usage(&self, thread: ThreadId) -> UsageTotal {
        self.home(thread)
            .map(|part| part.view.state.thread_usage(thread))
            .unwrap_or_default()
    }

    fn home(&self, thread: ThreadId) -> Option<&Part<'a>> {
        let known = |part: &&Part| part.view.state.threads.contains_key(&thread);
        self.parts.iter().find(known)
    }

    fn all<K: Ord + 'static, T: 'static>(
        &self,
        table: Table<K, T>,
    ) -> impl Iterator<Item = Of<'_, T>> {
        self.parts.iter().enumerate().flat_map(move |(at, part)| {
            let earlier = &self.parts[..at];
            table(&part.view.state)
                .iter()
                .filter(move |(id, _)| {
                    !earlier
                        .iter()
                        .any(|e| table(&e.view.state).contains_key(id))
                })
                .map(|(_, it)| part.of(it))
        })
    }

    fn one<'s, K: Ord + 's, T>(&'s self, table: Table<K, T>, id: K) -> Option<Of<'s, T>> {
        self.parts
            .iter()
            .find_map(|part| Some(part.of(table(&part.view.state).get(&id)?)))
    }
}

impl Part<'_> {
    fn of<'s, T>(&'s self, it: &'s T) -> Of<'s, T> {
        Of {
            daemon: self.daemon,
            online: self.online,
            it,
        }
    }
}

fn rank(online: bool, machine: &Machine) -> u8 {
    u8::from(online) * 2 + u8::from(machine.link == MachineLink::Local)
}

fn account(limits: &AccountLimits) -> (HarnessKind, Option<&str>, Option<MachineId>) {
    let machine = limits.account.is_none().then_some(limits.machine);
    (limits.harness, limits.account.as_deref(), machine)
}

fn freshness(limits: &AccountLimits) -> impl Ord + use<> {
    (!limits.windows.is_empty(), limits.fetched_at)
}
