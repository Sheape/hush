use crate::lock;
use hush_core::{event::Event, fleet::MachineSample, ids::*, state::State};
use hush_protocol::DaemonRun;
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    ops::Deref,
    sync::{Arc, Mutex, PoisonError, RwLock, RwLockReadGuard, TryLockError, Weak},
    time::Duration,
};
use tokio::sync::{Notify, watch};

use super::Status;

const SAMPLES_KEPT: usize = 120;
const LOG_MAX: usize = 2 << 20;

#[derive(Debug, Default)]
pub struct View {
    pub state: State,
    pub daemon: Option<DaemonInfo>,
    pub complete: BTreeSet<ThreadId>,
    pub samples: BTreeMap<MachineId, VecDeque<MachineSample>>,
    pub logs: BTreeMap<JobId, JobLog>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DaemonInfo {
    pub run: DaemonRun,
    pub machine: MachineId,
    pub version: String,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct JobLog {
    pub start: u64,
    pub text: String,
}

impl JobLog {
    pub fn end(&self) -> u64 {
        self.start + self.text.len() as u64
    }

    pub(super) fn add(&mut self, offset: u64, text: &str) -> bool {
        let Some(known) = self.end().checked_sub(offset) else {
            return false;
        };
        let known = usize::try_from(known).unwrap_or(usize::MAX);
        if known < text.len() {
            let Some(new) = text.get(known..) else {
                return false;
            };
            self.text.push_str(new);
        }
        if self.text.len() > LOG_MAX {
            let mut cut = self.text.len() - LOG_MAX / 2;
            while !self.text.is_char_boundary(cut) {
                cut += 1;
            }
            self.text.drain(..cut);
            self.start += cut as u64;
        }
        true
    }
}

impl View {
    pub(super) fn add_sample(&mut self, sample: MachineSample) {
        let samples = self.samples.entry(sample.machine).or_default();
        if samples.len() == SAMPLES_KEPT {
            samples.pop_front();
        }
        samples.push_back(sample);
    }

    #[must_use = "drop it after releasing the lock"]
    pub(super) fn reset(&mut self, state: State) -> State {
        let mut old = std::mem::replace(&mut self.state, state);
        let state = &mut self.state;
        state.transcripts = std::mem::take(&mut old.transcripts);
        state
            .transcripts
            .retain(|id, _| state.threads.contains_key(id));
        self.complete.retain(|id| state.threads.contains_key(id));
        self.samples.retain(|id, _| state.machines.contains_key(id));
        old
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Topic {
    Everything,
    Status,
    Projects,
    Threads,
    Agents,
    Requests,
    Tasks,
    Usage,
    Limits,
    Machines,
    Leases,
    Jobs,
    Sync,
    Samples,
    Transcript(ThreadId),
    Page(ThreadId),
    Log(JobId),
}

impl Topic {
    pub fn of(event: &Event) -> Self {
        match event {
            Event::Project { .. } => Self::Projects,
            Event::Thread { .. } => Self::Threads,
            Event::ThreadDeleted { .. } | Event::MachineRemoved { .. } => Self::Everything,
            Event::Agent { .. } => Self::Agents,
            Event::Item { item } => Self::Transcript(item.thread),
            Event::ItemDelta { thread, .. } => Self::Transcript(*thread),
            Event::RequestOpened { .. } | Event::RequestClosed { .. } => Self::Requests,
            Event::Task { .. } => Self::Tasks,
            Event::Usage { .. } => Self::Usage,
            Event::Limits { .. } => Self::Limits,
            Event::Machine { .. } => Self::Machines,
            Event::Lease { .. } | Event::LeaseReleased { .. } => Self::Leases,
            Event::Job { .. } | Event::JobRemoved { .. } => Self::Jobs,
            Event::Sync { .. } => Self::Sync,
        }
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Changes(BTreeSet<Topic>);

impl Changes {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    pub fn touches(&self, topic: Topic) -> bool {
        self.0.contains(&topic) || (topic != Topic::Status && self.0.contains(&Topic::Everything))
    }
    pub fn iter(&self) -> impl Iterator<Item = Topic> + '_ {
        self.0.iter().copied()
    }
}

impl FromIterator<Topic> for Changes {
    fn from_iter<I: IntoIterator<Item = Topic>>(topics: I) -> Self {
        Self(topics.into_iter().collect())
    }
}

pub struct Updates(Arc<Subscriber>);

#[derive(Default)]
struct Subscriber {
    state: Mutex<(BTreeSet<Topic>, bool)>,
    changed: Notify,
}

impl Updates {
    pub async fn next(&mut self) -> Option<Changes> {
        loop {
            {
                let (topics, ended) = &mut *lock(&self.0.state);
                if !topics.is_empty() {
                    return Some(Changes(std::mem::take(topics)));
                }
                if *ended {
                    return None;
                }
            }
            self.0.changed.notified().await;
        }
    }

    pub fn take(&mut self) -> Changes {
        Changes(std::mem::take(&mut lock(&self.0.state).0))
    }
}

pub struct ViewRef<'a>(RwLockReadGuard<'a, View>);

impl Deref for ViewRef<'_> {
    type Target = View;
    fn deref(&self) -> &View {
        &self.0
    }
}

pub(super) struct Shared {
    view: RwLock<View>,
    pub status: watch::Sender<Status>,
    subscribers: Mutex<Vec<Weak<Subscriber>>>,
}

impl Shared {
    pub fn new() -> Self {
        Self {
            view: RwLock::default(),
            status: watch::Sender::new(Status::Connecting),
            subscribers: Mutex::default(),
        }
    }

    pub fn read(&self) -> ViewRef<'_> {
        ViewRef(self.view.read().unwrap_or_else(PoisonError::into_inner))
    }

    pub async fn update<R>(&self, change: impl FnOnce(&mut View) -> R) -> R {
        loop {
            match self.view.try_write() {
                Ok(mut view) => return change(&mut view),
                Err(TryLockError::Poisoned(view)) => return change(&mut view.into_inner()),
                Err(TryLockError::WouldBlock) => {}
            }
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    }

    pub fn subscribe(&self) -> Updates {
        let subscriber = Arc::new(Subscriber::default());
        lock(&subscriber.state).0.insert(Topic::Everything);
        lock(&self.subscribers).push(Arc::downgrade(&subscriber));
        Updates(subscriber)
    }

    pub fn notify(&self, topics: &BTreeSet<Topic>) {
        if topics.is_empty() {
            return;
        }
        self.each_subscriber(|s| lock(&s.state).0.extend(topics));
    }

    pub fn set_status(&self, status: Status) {
        let changed = self.status.send_if_modified(|current| {
            let changed = *current != status;
            *current = status;
            changed
        });
        if changed {
            self.notify(&BTreeSet::from([Topic::Status]));
        }
    }

    pub fn end(&self) {
        self.each_subscriber(|s| lock(&s.state).1 = true);
    }

    fn each_subscriber(&self, act: impl Fn(&Subscriber)) {
        lock(&self.subscribers).retain(|s| {
            let Some(s) = s.upgrade() else { return false };
            act(&s);
            s.changed.notify_one();
            true
        });
    }
}
