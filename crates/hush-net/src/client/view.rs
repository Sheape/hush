//! What a client knows, and how a UI reads it.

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

/// Two minutes at one a second.
const SAMPLES_KEPT: usize = 120;
/// A job log longer than this loses its beginning.
const LOG_MAX: usize = 2 << 20;

/// Everything a client knows about its daemon.
#[derive(Debug, Default)]
pub struct View {
    pub state: State,
    /// Set once connected.
    pub daemon: Option<DaemonInfo>,
    /// Watched threads whose transcript is loaded back to its first item.
    pub complete: BTreeSet<ThreadId>,
    /// Recent readings per machine, oldest first, while the fleet is watched.
    pub samples: BTreeMap<MachineId, VecDeque<MachineSample>>,
    /// Output of the jobs being followed.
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
    /// Bytes of output missing from the front of `text`.
    pub start: u64,
    pub text: String,
}

impl JobLog {
    pub fn end(&self) -> u64 {
        self.start + self.text.len() as u64
    }

    /// Returns false, changing nothing, if output before `offset` is missing.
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

    /// Replace the state but keep transcripts on screen, except of threads that are
    /// gone. Returns the old state, which can take a while to free.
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

/// A part of the [`View`] that changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Topic {
    /// The state was replaced: redraw all of it.
    Everything,
    /// The connection's [`Status`].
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
            // These take more than one kind of thing with them.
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

/// Topics that changed since the last look.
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

/// One listener's changes. They pile up as a set, not a queue, so a listener that
/// looks rarely misses nothing and costs nothing.
pub struct Updates(Arc<Subscriber>);

#[derive(Default)]
struct Subscriber {
    state: Mutex<(BTreeSet<Topic>, bool)>,
    changed: Notify,
}

impl Updates {
    /// Wait for something to change. The first call returns at once with
    /// [`Topic::Everything`]. `None` once the connection has been dropped.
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

    /// What changed since the last look, for a UI that checks once per frame.
    pub fn take(&mut self) -> Changes {
        Changes(std::mem::take(&mut lock(&self.0.state).0))
    }
}

/// Read access to the [`View`]. Hold it for as long as a frame takes, not longer.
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

    /// Change the view. Only the connection's task calls this.
    ///
    /// It tries for the lock instead of queueing for it, so a reader never waits
    /// behind a writer that waits for another reader, and a thread that reads twice
    /// at once cannot deadlock. The cost is that the network waits for the UI.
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
