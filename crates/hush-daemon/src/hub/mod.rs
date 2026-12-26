//! The single owner of state.

mod client_requests;
mod cores;
mod fleet;
mod harnesses;
mod jobs;
mod modes;
mod page_media;
mod page_tools;
mod session;
mod sync;
mod tools;
mod turns;
mod watch;
mod workspaces;

use hush_core::{
    agent::{Agent, AgentOrigin, AgentStatus},
    event::Event,
    fleet::{Machine, MachineLink, MachineStatus},
    harness::{Capabilities, HarnessKind, HarnessStatus, Permission},
    ids::*,
    state::State,
    time::Timestamp,
    transcript::{Item, ItemBody, NoticeLevel},
};
use hush_fleet::cores::{Scope, Scopes};
use hush_harness::{Command, Harness, HarnessError};
use hush_protocol::*;
use hush_store::{Recovery, Store};
use session::Live;
use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::Arc,
    time::Duration,
};
use tokio::{
    runtime::Handle,
    sync::{mpsc, oneshot},
    task::JoinHandle,
};
use turns::Turn;

/// Facts about the machine and installation the daemon runs in.
#[derive(Debug, Clone)]
pub struct Host {
    pub machine: MachineId,
    pub name: String,
    /// Worktrees, session scratch files and uploaded images live below this.
    pub data_dir: PathBuf,
    /// The `hush` program, run by harnesses as `hush mcp`.
    pub exe: PathBuf,
    pub socket: PathBuf,
    /// Where the user keeps `fleet.toml` and the skills for all machines.
    pub config_dir: PathBuf,
    pub scopes: Scopes,
    /// Builds here survive a jobserver, see [`hush_fleet::cores::make_reads_fifo`].
    pub jobserver: bool,
}

pub use hush_net::server::{Caller, ConnId};

type Answered = oneshot::Sender<Result<Response, Failure>>;

/// Everything that can happen to the hub.
pub enum Msg {
    /// Attach a client. Its snapshot and its place in the push stream are fixed in
    /// the same step, so it can neither miss an event nor see one twice.
    Connect {
        conn: ConnId,
        caller: Caller,
        resume: Option<(DaemonRun, u64)>,
        pushes: mpsc::Sender<Push>,
        reply: oneshot::Sender<Sync>,
    },
    Disconnect {
        conn: ConnId,
    },
    Call {
        conn: ConnId,
        caller: Caller,
        request: Request,
        reply: Answered,
    },
    /// Look up an agent's bridge token.
    WhoIs {
        token: String,
        reply: oneshot::Sender<Option<AgentId>>,
    },

    /// A session finished opening.
    Opened {
        agent: AgentId,
        session: u64,
        result: Result<mpsc::Sender<Command>, HarnessError>,
    },
    /// Something a harness reported.
    Harness {
        agent: AgentId,
        session: u64,
        event: hush_harness::Event,
    },
    /// Work done outside the hub that must now be recorded.
    Then(Box<dyn FnOnce(&mut Hub) + Send>),
    /// What was found on this machine.
    Harnesses(Vec<HarnessStatus>),
    Tick,
    Shutdown {
        done: oneshot::Sender<()>,
    },
}

struct Client {
    caller: Caller,
    pushes: mpsc::Sender<Push>,
    threads: HashSet<ThreadId>,
    fleet: bool,
}

pub struct Hub {
    store: Store,
    state: State,
    seq: u64,
    run: DaemonRun,
    host: Host,
    harnesses: HashMap<HarnessKind, Arc<dyn Harness>>,
    live: HashMap<AgentId, Live>,
    waits: Vec<tools::Wait>,
    tokens: HashMap<String, AgentId>,
    clients: HashMap<ConnId, Client>,
    /// How often agents set each other to work since the user last spoke in the thread.
    unprompted: HashMap<ThreadId, u32>,
    /// Agents with messages from other agents that wait until fewer of them run.
    held_back: Vec<AgentId>,
    /// Clients whose images are being written, and what they asked for since.
    saving: HashMap<ConnId, Vec<(Caller, Request, Answered)>>,
    inbox: mpsc::UnboundedSender<Msg>,
    tasks: Handle,
    /// The task of each agent's latest session. The next one waits for it.
    ending: HashMap<AgentId, JoinHandle<()>>,
    fleet: fleet::Fleet,
    jobs: jobs::Jobs,
    media: page_media::Media,
    config: sync::Config,
    next_session: u64,
    checks: harnesses::Checks,
    watches: watch::Watches,
    /// Held by every session's task, to wait for them when shutting down.
    sessions: mpsc::Sender<()>,
    all_ended: mpsc::Receiver<()>,
    /// Set when the database failed. The hub stops rather than let what clients see
    /// drift from what is stored; the service manager restarts it.
    broken: Option<String>,
}

/// Transcript items sent when a thread is opened or scrolled back.
const PAGE: usize = 200;

/// Sessions idle this long are closed to free their memory. The next prompt resumes
/// them.
const IDLE_CLOSE: Duration = Duration::from_secs(15 * 60);

impl Hub {
    pub fn new(
        mut store: Store,
        host: Host,
        harnesses: Vec<Arc<dyn Harness>>,
        inbox: mpsc::UnboundedSender<Msg>,
        tasks: Handle,
    ) -> Result<Self, hush_store::Error> {
        let Recovery {
            before: mut state,
            changes,
            seq,
        } = store.recover()?;
        let (watches, pause) = watch::Watches::restore(&state);
        let abandoned: Vec<_> = state
            .agents
            .values()
            .filter(|a| {
                a.process.is_some() || (a.status.is_active() && a.origin == AgentOrigin::Delegated)
            })
            .cloned()
            .collect();
        for change in changes {
            state.apply(change.event).expect("recovery has no deltas");
        }
        let run = DaemonRun(uuid::Uuid::new_v4().simple().to_string());
        let (sessions, all_ended) = mpsc::channel(1);
        let mut hub = Self {
            store,
            state,
            seq,
            run,
            host,
            harnesses: harnesses.into_iter().map(|h| (h.kind(), h)).collect(),
            live: HashMap::new(),
            waits: vec![],
            tokens: HashMap::new(),
            clients: HashMap::new(),
            unprompted: HashMap::new(),
            held_back: vec![],
            saving: HashMap::new(),
            inbox,
            tasks,
            ending: HashMap::new(),
            fleet: Default::default(),
            jobs: Default::default(),
            media: Default::default(),
            config: Default::default(),
            next_session: 0,
            checks: Default::default(),
            watches,
            sessions,
            all_ended,
            broken: None,
        };
        for thread in pause {
            hub.halt_watch(thread);
        }
        hub.pick_up(abandoned);
        hub.collect_page_media(true);
        hub.introduce();
        hub.state
            .projects
            .keys()
            .for_each(|id| hub.look_at_project(*id));
        Ok(hub)
    }

    /// Make sure the machine the daemon runs on is in the fleet.
    fn introduce(&mut self) {
        let known = self.state.machines.get(&self.host.machine).cloned();
        let machine = Machine {
            status: MachineStatus::Online,
            ..known.clone().unwrap_or_else(|| Machine {
                id: self.host.machine,
                name: self.host.name.clone(),
                link: MachineLink::Local,
                accepts_jobs: true,
                info: None,
                status: MachineStatus::Online,
                harnesses: vec![],
            })
        };
        if known.as_ref() != Some(&machine) {
            self.commit(vec![Event::Machine { machine }]);
        }
    }

    /// Clean up after a daemon that did not shut down properly.
    fn pick_up(&mut self, abandoned: Vec<Agent>) {
        for agent in abandoned {
            if let Some(p) = agent.process {
                self.edit_agent(agent.id, |a| a.process = None);
                let (scopes, scope) = (self.host.scopes.clone(), Scope::agent(agent.id));
                let task = self.tasks.spawn(async move {
                    hush_harness::process::end_orphan(p.pid, p.started).await;
                    if let Err(error) = scopes.kill(&scope).await {
                        tracing::warn!(%error, "could not clean up after an agent");
                    }
                });
                self.ending.insert(agent.id, task);
            }
            // Told, but not started again: nobody may be there to pay attention.
            if let (true, AgentOrigin::Delegated, Some(parent)) =
                (agent.status.is_active(), agent.origin, agent.parent)
            {
                self.queue_result(parent, agent.id, "");
            }
        }
        self.pick_up_jobs();
        self.pick_up_run();
        self.drop_claims(|lease| !lease.by_user);
    }

    pub fn id(&self) -> DaemonRun {
        self.run.clone()
    }

    /// Handle messages until shutdown. Call from a thread of its own.
    pub fn run(mut self, mut messages: mpsc::UnboundedReceiver<Msg>) -> Result<(), String> {
        // Lets any code here start tasks and timers.
        let tasks = self.tasks.clone();
        let _entered = tasks.enter();
        while let Some(msg) = messages.blocking_recv() {
            if let Msg::Shutdown { done } = msg {
                // Closing the command channels ends every harness.
                self.live.clear();
                self.jobs = Default::default();
                drop(self.sessions);
                let ended = tokio::time::timeout(Duration::from_secs(6), self.all_ended.recv());
                let _ = self.tasks.block_on(ended);
                let _ = done.send(());
                return Ok(());
            }
            self.handle(msg);
            if let Some(why) = self.broken.take() {
                return Err(why);
            }
        }
        Ok(())
    }

    fn handle(&mut self, msg: Msg) {
        match msg {
            Msg::Connect {
                conn,
                caller,
                resume,
                pushes,
                reply,
            } => {
                let sync = self.sync_for(caller, resume);
                let client = Client {
                    caller,
                    pushes,
                    threads: HashSet::new(),
                    fleet: false,
                };
                self.clients.insert(conn, client);
                let _ = reply.send(sync);
            }
            Msg::Disconnect { conn } => self.disconnect(conn),
            Msg::Call {
                conn,
                caller,
                request,
                reply,
            } => self.call(conn, caller, request, reply),
            Msg::WhoIs { token, reply } => drop(reply.send(self.tokens.get(&token).copied())),
            Msg::Opened {
                agent,
                session,
                result,
            } => self.opened(agent, session, result),
            Msg::Harness {
                agent,
                session,
                event,
            } => {
                let streaming = matches!(event, hush_harness::Event::Delta { .. });
                self.harness_event(agent, session, event);
                if streaming {
                    return;
                }
            }
            Msg::Then(work) => work(self),
            Msg::Harnesses(found) => self.set_harnesses(found),
            Msg::Tick => self.tick(),
            Msg::Shutdown { .. } => unreachable!("handled by run"),
        }
        // Whatever happened may have made room for them. Otherwise they go on waiting.
        for id in std::mem::take(&mut self.held_back) {
            self.pump(id);
        }
    }

    fn sync_for(&mut self, caller: Caller, resume: Option<(DaemonRun, u64)>) -> Sync {
        if caller != Caller::User {
            return Sync::None;
        }
        if let Some((_, seq)) = resume.filter(|(run, _)| *run == self.run) {
            // Watches start afresh on this connection, each with its own page.
            match self.store.metadata_since(seq) {
                Ok(Some(events)) => return Sync::Missed { events },
                Ok(None) => {}
                Err(e) => self.fail(e),
            }
        }
        Sync::Snapshot {
            seq: self.seq,
            state: self.state.clone(),
        }
    }

    // Changing state -----------------------------------------------------------

    /// Store events, apply them and tell clients. The only way state changes.
    fn commit(&mut self, events: Vec<Event>) {
        let stored = match self.store.commit(events) {
            Ok(stored) => stored,
            Err(e) => return self.fail(e),
        };
        for sequenced in stored {
            if let Event::ThreadDeleted { thread } = &sequenced.event {
                self.drop_thread_media(*thread);
            }
            self.seq = sequenced.seq;
            let thread = sequenced.event.transcript_thread();
            if thread.is_none() {
                self.state
                    .apply(sequenced.event.clone())
                    .expect("metadata has no deltas");
            }
            let push = match sequenced.event {
                event @ Event::ItemDelta { .. } => Push::Delta { event },
                _ => Push::Event(sequenced),
            };
            self.push(push, thread, None);
        }
    }

    /// Send to every user connection, or only to those with `thread` open.
    fn push(&mut self, push: Push, thread: Option<ThreadId>, except: Option<ConnId>) {
        let mut recipients = self.clients.iter().filter(|(conn, client)| {
            Some(**conn) != except
                && client.caller == Caller::User
                && thread.is_none_or(|t| client.threads.contains(&t))
        });
        let Some((&last, _)) = recipients.next() else {
            return;
        };
        let mut slow = Vec::new();
        for (&conn, client) in recipients {
            if client.pushes.try_send(push.clone()).is_err() {
                slow.push(conn);
            }
        }
        for conn in slow {
            self.disconnect(conn);
        }
        self.push_to(last, push);
    }

    /// Send to one client, dropping it as [`Self::push`] does.
    fn push_to(&mut self, conn: ConnId, push: Push) {
        if let Some(client) = self.clients.get(&conn)
            && client.pushes.try_send(push).is_err()
        {
            self.disconnect(conn);
        }
    }

    fn disconnect(&mut self, conn: ConnId) {
        self.clients.remove(&conn);
        self.jobs.disconnect(conn);
        self.disconnect_uploads(conn);
    }

    fn fail(&mut self, error: impl std::fmt::Display) {
        tracing::error!(%error, "the database failed");
        self.broken.get_or_insert_with(|| error.to_string());
    }

    /// Change an agent, storing it only if something differs.
    fn edit_agent(&mut self, id: AgentId, change: impl FnOnce(&mut Agent)) {
        let Some(before) = self.state.agents.get(&id) else {
            return;
        };
        let mut agent = before.clone();
        change(&mut agent);
        if agent != *before {
            // Its program ending on its own later, or being cleaned up, is no news to anyone.
            let process = std::mem::replace(&mut agent.process, before.process);
            if agent != *before {
                agent.updated_at = Timestamp::now();
            }
            agent.process = process;
            self.commit(vec![Event::Agent { agent }]);
        }
    }

    fn edit_thread(&mut self, id: ThreadId, change: impl FnOnce(&mut hush_core::project::Thread)) {
        let Some(before) = self.state.threads.get(&id) else {
            return;
        };
        let mut thread = before.clone();
        change(&mut thread);
        if thread != *before {
            self.watches.update(before, Some(&thread));
            thread.updated_at = Timestamp::now();
            self.commit(vec![Event::Thread { thread }]);
        }
    }

    /// Add a finished item to an agent's transcript, in its current turn.
    fn add_item(&mut self, agent: AgentId, body: ItemBody) {
        let turn = self.live.get(&agent).and_then(|l| l.turn);
        self.add_item_to(agent, turn, body);
    }

    fn add_item_to(&mut self, agent: AgentId, turn: Option<Turn>, body: ItemBody) {
        let Some(thread) = self.state.agents.get(&agent).map(|a| a.thread) else {
            return;
        };
        let item = Item {
            id: ItemId::new(),
            agent,
            thread,
            turn: turn.map(|t| t.id),
            reply_to: turn.and_then(|t| t.reply_to),
            reactions: Vec::new(),
            at: Timestamp::now(),
            started_at: None,
            ended_at: None,
            streaming: false,
            body,
        };
        self.commit(vec![Event::Item { item }]);
    }

    fn notice(&mut self, agent: AgentId, level: NoticeLevel, text: impl Into<String>) {
        self.add_item(
            agent,
            ItemBody::Notice {
                level,
                text: text.into(),
            },
        );
    }

    // Reading state ------------------------------------------------------------

    fn agent(&self, id: AgentId) -> Result<&Agent, Failure> {
        self.state
            .agents
            .get(&id)
            .ok_or_else(|| Failure::new(ErrorCode::NotFound, "That agent no longer exists."))
    }

    /// A private folder for an agent's session files.
    fn scratch_dir(&self, id: AgentId) -> PathBuf {
        self.host.data_dir.join("agents").join(id.to_string())
    }

    fn is_active(&self, id: AgentId) -> bool {
        self.state
            .agents
            .get(&id)
            .is_some_and(|a| a.status.is_active())
    }

    /// The harness as found on this machine, or why it cannot be used.
    fn usable_harness(&self, kind: HarnessKind) -> Result<&HarnessStatus, Failure> {
        let found = self
            .state
            .machines
            .get(&self.host.machine)
            .and_then(|m| m.harnesses.iter().find(|h| h.kind == kind));
        let label = kind.label();
        match found {
            Some(h) if h.usable() => Ok(h),
            Some(h) => {
                let why = match (&h.problem, &h.path) {
                    (Some(problem), _) if problem.contains(label) => problem.clone(),
                    (Some(problem), _) => format!("{label} cannot be used: {problem}"),
                    (None, None) => format!(
                        "{label} is not installed on this machine. To install it, run `{}` in a \
                         terminal there.",
                        harness_install_hint(kind)
                    ),
                    (None, Some(_)) => format!(
                        "{label} is signed out. Run `{}` in a terminal on this machine.",
                        harness_login_hint(kind)
                    ),
                };
                Err(Failure::new(ErrorCode::Failed, why))
            }
            None => Err(Failure::new(
                ErrorCode::Failed,
                format!("{label} has not been found on this machine yet."),
            )),
        }
    }

    fn capabilities(&self, kind: HarnessKind) -> Capabilities {
        self.harnesses
            .get(&kind)
            .map(|h| h.capabilities())
            .unwrap_or_default()
    }

    /// Whether this machine can run an agent as asked.
    fn check_spec(&self, spec: &hush_core::agent::AgentSpec) -> Result<(), Failure> {
        self.usable_harness(spec.harness)?;
        let asks = matches!(spec.permission, Permission::Ask | Permission::AcceptEdits);
        if asks && !self.capabilities(spec.harness).approvals {
            let label = spec.harness.label();
            return Err(Failure::new(
                ErrorCode::Invalid,
                format!("{label} cannot ask before it acts. Choose full access to use it."),
            ));
        }
        Ok(())
    }

    fn set_harnesses(&mut self, mut found: Vec<HarnessStatus>) {
        let Some(machine) = self.state.machines.get(&self.host.machine) else {
            return;
        };
        // One that is being updated can look broken for a moment.
        for status in &mut found {
            let known = machine.harnesses.iter().find(|h| h.kind == status.kind);
            if let Some(known) = known.filter(|h| self.config.updating.contains(&h.kind)) {
                *status = known.clone();
            }
        }
        if machine.harnesses != found {
            let mut machine = machine.clone();
            machine.harnesses = found;
            self.commit(vec![Event::Machine { machine }]);
        }
    }

    // Outside work ---------------------------------------------------------------

    /// Run `work` off the hub's thread, then `then` back on it with the result. `then` runs
    /// in any case: if `work` panics it gets a failure to show, so nothing waits forever.
    fn spawn<T: Send + 'static>(
        &self,
        work: impl Future<Output = T> + Send + 'static,
        then: impl FnOnce(&mut Hub, Result<T, Failure>) + Send + 'static,
    ) {
        self.follow_up(self.tasks.spawn(work), then);
    }

    /// Like [`Self::spawn`], for work that waits for files.
    fn spawn_blocking<T: Send + 'static>(
        &self,
        work: impl FnOnce() -> T + Send + 'static,
        then: impl FnOnce(&mut Hub, Result<T, Failure>) + Send + 'static,
    ) {
        self.follow_up(self.tasks.spawn_blocking(work), then);
    }

    fn follow_up<T: Send + 'static>(
        &self,
        work: JoinHandle<T>,
        then: impl FnOnce(&mut Hub, Result<T, Failure>) + Send + 'static,
    ) {
        let inbox = self.inbox.clone();
        self.tasks.spawn(async move {
            let result = caught(work).await;
            let _ = inbox.send(Msg::Then(Box::new(move |hub| then(hub, result))));
        });
    }

    fn tick(&mut self) {
        self.expire_page_media();
        self.settle_waits();
        self.check_harnesses();
        self.check_samplers();
        let now = Timestamp::now();
        self.due_watch(now);
        let idle: Vec<AgentId> = self
            .live
            .iter()
            .filter(|(id, l)| {
                l.turn.is_none()
                    && l.commands.is_some()
                    && now.since(l.last_active) > IDLE_CLOSE
                    && !self.state.children(**id).any(|c| c.status.is_active())
            })
            .map(|(id, _)| *id)
            .collect();
        idle.into_iter().for_each(|id| self.close_session(id));
    }

    /// Mark an agent as not running anything any more.
    fn set_status(&mut self, id: AgentId, status: AgentStatus) {
        self.edit_agent(id, |a| {
            a.status = status;
            if !status.is_active() {
                a.activity = None;
            }
        });
    }
}

/// What a task returned, or a failure for the user if it panicked.
async fn caught<T>(task: JoinHandle<T>) -> Result<T, Failure> {
    let bug = "This failed because of a bug in hush. Its log says more.";
    task.await.map_err(|_| Failure::new(ErrorCode::Failed, bug))
}
