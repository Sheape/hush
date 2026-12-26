//! A real hub and store, a harness that follows a script, and a client that keeps a
//! replica the way the app does.

#![allow(dead_code)]

#[path = "../../../hush-fleet/tests/support/fake_ssh.rs"]
pub mod fake_ssh;

use async_trait::async_trait;
use hush_core::{
    agent::*,
    event::Event as Change,
    fleet::*,
    harness::*,
    ids::*,
    orchestration::*,
    request::{Answer, RequestBody},
    state::State,
    time::Timestamp,
    transcript::*,
    usage::Tokens,
};
use hush_daemon::hub::{Caller, Host, Hub, Msg};
use hush_fleet::cores::Scopes;
use hush_harness::{
    Command, Event, Harness, HarnessError, Launch, PlanLimits, Session, TurnOutcome,
};
use hush_protocol::{AgentTool, DaemonRun, Failure, Push, Request, Response, Sync as Synced};
use hush_store::Store;
use std::{
    collections::{BTreeMap, HashMap},
    future::Future,
    path::{Path, PathBuf},
    pin::Pin,
    sync::{Arc, Mutex, atomic::AtomicU64, atomic::Ordering},
    time::Duration,
};
use tokio::sync::{mpsc, oneshot, watch};

pub const PATIENCE: Duration = Duration::from_secs(20);

type Work = Pin<Box<dyn Future<Output = TurnOutcome> + Send>>;
pub type Script = Arc<dyn Fn(Turn) -> Work + Send + Sync>;

pub fn script<F, W>(f: F) -> Script
where
    F: Fn(Turn) -> W + Send + Sync + 'static,
    W: Future<Output = TurnOutcome> + Send + 'static,
{
    Arc::new(move |turn| Box::pin(f(turn)))
}

/// One turn, seen from the inside of the harness.
#[derive(Clone)]
pub struct Turn {
    pub prompt: String,
    pub launch: Launch,
    /// Counts the turns of all agents, from 0.
    pub number: u64,
    events: mpsc::Sender<Event>,
    inbox: mpsc::UnboundedSender<Msg>,
    answers: Arc<Mutex<HashMap<String, oneshot::Sender<Answer>>>>,
}

impl Turn {
    pub fn agent(&self) -> AgentId {
        let id = self.launch.env.iter().find(|(k, _)| k == "HUSH_AGENT_ID");
        id.unwrap().1.parse().unwrap()
    }

    pub fn key(&self, name: &str) -> String {
        format!("{}/{name}", self.number)
    }

    pub async fn emit(&self, event: Event) {
        let _ = self.events.send(event).await;
    }

    /// Report a tool call, under its name as the key.
    pub async fn call(&self, agent: Option<String>, name: &str, status: ToolStatus) {
        let body = ItemBody::Tool(ToolCall {
            call_id: name.into(),
            name: name.into(),
            class: ToolClass::Command,
            title: name.into(),
            input: serde_json::Value::Null,
            output: String::new(),
            diff: None,
            status,
            exit_code: None,
        });
        let key = self.key(name);
        self.emit(Event::Item {
            key,
            agent,
            body,
            streaming: false,
        })
        .await;
    }

    /// Stream a message in pieces, then finish it.
    pub async fn say(&self, text: &str) {
        self.say_slowly(text, Duration::ZERO).await;
    }

    pub async fn say_slowly(&self, text: &str, pause: Duration) {
        let key = self.key(&format!("say{}", ItemId::new()));
        let item = |text: &str, streaming| Event::Item {
            key: key.clone(),
            agent: None,
            body: ItemBody::Text { text: text.into() },
            streaming,
        };
        self.emit(item("", true)).await;
        for word in text.split_inclusive(' ') {
            let text = word.to_string();
            self.emit(Event::Delta {
                key: key.clone(),
                text,
            })
            .await;
            if !pause.is_zero() {
                tokio::time::sleep(pause).await;
            }
        }
        self.emit(item(text, false)).await;
    }

    /// Call one of hush's tools the way the MCP bridge does: with the agent's token.
    pub async fn tool(&self, tool: AgentTool) -> Result<String, String> {
        let env = &self
            .launch
            .mcp
            .first()
            .expect("no hush tools were offered")
            .env;
        let token = env
            .iter()
            .find(|(k, _)| k == "HUSH_AGENT_TOKEN")
            .unwrap()
            .1
            .clone();
        let (reply, who) = oneshot::channel();
        self.inbox
            .send(Msg::WhoIs { token, reply })
            .map_err(|_| "gone")?;
        let agent = who.await.map_err(|_| "gone")?.expect("the token is known");
        assert_eq!(agent, self.agent());
        let (reply, answer) = oneshot::channel();
        let call = Msg::Call {
            conn: 0,
            caller: Caller::Agent(agent),
            request: Request::Tool(tool),
            reply,
        };
        self.inbox.send(call).map_err(|_| "gone")?;
        match answer.await.map_err(|_| "gone")? {
            Ok(Response::Tool {
                text,
                is_error: false,
            }) => Ok(text),
            Ok(Response::Tool {
                text,
                is_error: true,
            }) => Err(text),
            Ok(other) => panic!("not a tool result: {other:?}"),
            Err(failure) => Err(failure.message),
        }
    }

    /// Ask the user and wait.
    pub async fn ask(&self, body: RequestBody) -> Option<Answer> {
        self.ask_about(None, body).await
    }

    /// Ask about the tool call with this key.
    pub async fn ask_about(&self, call: Option<String>, body: RequestBody) -> Option<Answer> {
        let key = self.key(&format!("ask{}", ItemId::new()));
        let (tx, rx) = oneshot::channel();
        self.answers.lock().unwrap().insert(key.clone(), tx);
        self.emit(Event::Request {
            key: key.clone(),
            agent: None,
            call,
            body,
        })
        .await;
        let answer = rx.await.ok();
        self.emit(Event::RequestClosed { key }).await;
        answer
    }

    pub async fn spend(&self, tokens: u64) {
        self.emit(Event::Usage {
            key: self.key("usage"),
            agent: None,
            model: "fake".into(),
            tokens: Tokens {
                input: tokens,
                ..Default::default()
            },
            cost: None,
            on_plan: Some(true),
        })
        .await;
    }

    pub fn spawn(task: &str) -> AgentTool {
        AgentTool::SpawnAgent {
            task: task.into(),
            title: None,
            worker: None,
            worktree: false,
        }
    }
}

/// The machine the daemon believes to run on.
pub fn here() -> MachineId {
    "00000000-0000-8000-8000-000000000007".parse().unwrap()
}

/// As if this machine had been measured before: eight cores, two threads each.
fn measured(store: &mut Store) {
    let core = |index| Core {
        index,
        physical: index / 2 * 2,
        class: CoreClass::Uniform,
    };
    let machine = Machine {
        id: here(),
        name: "here".into(),
        link: MachineLink::Local,
        accepts_jobs: true,
        info: Some(MachineInfo {
            hostname: "here".into(),
            os: if cfg!(target_os = "macos") {
                Os::MacOs
            } else {
                Os::Linux
            },
            arch: "arm64".into(),
            cpu_model: "test".into(),
            cores: (0..8).map(core).collect(),
            memory_bytes: 1 << 34,
        }),
        status: MachineStatus::Online,
        harnesses: vec![],
    };
    if !store.snapshot().unwrap().1.machines.contains_key(&here()) {
        store.commit(vec![Change::Machine { machine }]).unwrap();
    }
}

/// Messages of [`TurnOutcome::Failed`] that end the whole session.
pub const CRASH: &str = "crash";
pub const VANISH: &str = "vanish";
/// A model whose sessions make the adapter panic.
pub const BUGGY: &str = "buggy";

fn found(kind: HarnessKind, capabilities: Capabilities) -> HarnessStatus {
    HarnessStatus {
        kind,
        path: Some("/bin/true".into()),
        version: None,
        auth: AuthState::SignedIn { method: None },
        capabilities,
        models: vec![],
        problem: None,
    }
}

pub struct Fake {
    kind: HarnessKind,
    capabilities: Capabilities,
    script: Script,
    inbox: mpsc::UnboundedSender<Msg>,
    turns: Arc<AtomicU64>,
    launches: Arc<Mutex<Vec<Launch>>>,
    starts: Arc<tokio::sync::Mutex<()>>,
    chosen: Arc<Mutex<Vec<Chosen>>>,
}

/// The model and effort of a [`Command::SetModel`].
pub type Chosen = (Option<String>, Option<Effort>);

#[async_trait]
impl Harness for Fake {
    fn kind(&self) -> HarnessKind {
        self.kind
    }
    fn capabilities(&self) -> Capabilities {
        self.capabilities
    }
    async fn probe(&self, _: &Path) -> HarnessStatus {
        found(self.kind, self.capabilities)
    }
    async fn limits(&self, _: &Path) -> Result<Option<PlanLimits>, HarnessError> {
        assert!(!self.capabilities.reports_limits, "a bug in reading limits");
        Ok(None)
    }
    async fn open(&self, launch: Launch) -> Result<Session, HarnessError> {
        self.launches.lock().unwrap().push(launch.clone());
        drop(self.starts.lock().await);
        assert_ne!(
            launch.spec.model.as_deref(),
            Some(BUGGY),
            "a bug in starting"
        );
        let mut launch = launch;
        let chosen = self.chosen.clone();
        let choose = move |launch: &mut Launch, model: Option<String>, effort| {
            chosen.lock().unwrap().push((model.clone(), effort));
            (launch.spec.model, launch.spec.effort) = (model, effort);
        };
        let (session, mut io) = Session::channel();
        let (script, turns, inbox) = (self.script.clone(), self.turns.clone(), self.inbox.clone());
        let id = launch
            .resume
            .clone()
            .unwrap_or_else(|| ItemId::new().to_string());
        tokio::spawn(async move {
            let events = io.events.clone();
            let ready = Event::Ready {
                session: Some(id),
                model: Some("fake".into()),
            };
            let _ = events.send(ready).await;
            let answers: Arc<Mutex<HashMap<String, oneshot::Sender<Answer>>>> = Arc::default();
            while let Some(command) = io.commands.recv().await {
                let prompt = match command {
                    Command::Prompt { text, .. } => text,
                    Command::Close => break,
                    Command::SetModel { model, effort } => {
                        choose(&mut launch, model, effort);
                        continue;
                    }
                    _ => continue,
                };
                let _ = events.send(Event::TurnStarted).await;
                let mut work = script(Turn {
                    prompt,
                    launch: launch.clone(),
                    number: turns.fetch_add(1, Ordering::SeqCst),
                    events: events.clone(),
                    inbox: inbox.clone(),
                    answers: answers.clone(),
                });
                let outcome = loop {
                    tokio::select! {
                        outcome = &mut work => break outcome,
                        command = io.commands.recv() => match command {
                            None => return, // Like a killed process: no farewell.
                            Some(Command::Interrupt) => break TurnOutcome::Interrupted,
                            Some(Command::Answer { request, answer }) => {
                                if let Some(tx) = answers.lock().unwrap().remove(&request) {
                                    let _ = tx.send(answer);
                                }
                            }
                            Some(Command::SetModel { model, effort }) => {
                                choose(&mut launch, model, effort);
                            }
                            Some(_) => {}
                        }
                    }
                };
                drop(work);
                // Ways a harness can go down in the middle of a turn.
                let outcome = match outcome {
                    TurnOutcome::Failed { message } if message == VANISH => return,
                    TurnOutcome::Failed { message } if message == CRASH => {
                        let _ = events
                            .send(Event::TurnEnded(TurnOutcome::Failed { message }))
                            .await;
                        break;
                    }
                    outcome => outcome,
                };
                answers.lock().unwrap().clear();
                if events.send(Event::TurnEnded(outcome)).await.is_err() {
                    return;
                }
            }
            let _ = events.send(Event::Closed { error: None }).await;
        });
        Ok(session)
    }
}

/// What the replica task saw.
#[derive(Default)]
pub struct Seen {
    pub state: State,
    pub seq: u64,
    /// The last marker that came through, see [`World::check_replica`].
    pub mark: u64,
    /// Highest number of delegated agents active at once, per thread.
    pub most_running: BTreeMap<ThreadId, usize>,
    pub lagged: bool,
    /// Samples of machines, latest last.
    pub samples: Vec<MachineSample>,
    /// Output of jobs, as it was pushed.
    pub output: Vec<(JobId, u64, String)>,
    pub page_changes: Vec<ThreadId>,
}

pub struct World {
    pub dir: Arc<tempfile::TempDir>,
    pub inbox: mpsc::UnboundedSender<Msg>,
    pub seen: Arc<Mutex<Seen>>,
    pub launches: Arc<Mutex<Vec<Launch>>>,
    /// While a test holds this, sessions keep starting.
    pub starts: Arc<tokio::sync::Mutex<()>>,
    /// Every [`Command::SetModel`] that reached a session.
    pub chosen: Arc<Mutex<Vec<Chosen>>>,
    changed: watch::Receiver<u64>,
    pushes: mpsc::Sender<Push>,
    hub: Option<std::thread::JoinHandle<Result<(), String>>>,
    next_conn: AtomicU64,
}

pub const CONN: u64 = 1;

impl World {
    pub async fn new(script: Script) -> Self {
        Self::with(Arc::new(tempfile::tempdir().unwrap()), full(), script).await
    }

    /// Start a daemon on a data folder, which may hold an earlier daemon's data.
    pub async fn with(
        dir: Arc<tempfile::TempDir>,
        capabilities: Capabilities,
        script: Script,
    ) -> Self {
        fake_ssh::seal();
        let mut store = Store::open(dir.path().join("hush.db")).unwrap();
        measured(&mut store);
        let (inbox, messages) = mpsc::unbounded_channel();
        let launches: Arc<Mutex<Vec<Launch>>> = Arc::default();
        let turns = Arc::new(AtomicU64::new(0));
        let (starts, chosen) = (Arc::default(), Arc::default());
        let kinds = [HarnessKind::ClaudeCode, HarnessKind::Codex];
        let harnesses = kinds.map(|kind| {
            Arc::new(Fake {
                kind,
                capabilities,
                script: script.clone(),
                inbox: inbox.clone(),
                turns: turns.clone(),
                launches: launches.clone(),
                starts: Arc::clone(&starts),
                chosen: Arc::clone(&chosen),
            }) as Arc<dyn Harness>
        });
        let host = Host {
            machine: here(),
            name: "here".into(),
            data_dir: dir.path().join("data"),
            exe: "/bin/hush".into(),
            socket: dir.path().join("socket"),
            config_dir: dir.path().join("config"),
            scopes: Scopes::detect().await,
            jobserver: true,
        };
        let tasks = tokio::runtime::Handle::current();
        let hub = Hub::new(store, host, harnesses.to_vec(), inbox.clone(), tasks).unwrap();
        let hub = std::thread::spawn(move || hub.run(messages));
        let found = kinds.map(|kind| found(kind, capabilities));
        let _ = inbox.send(Msg::Harnesses(found.to_vec()));

        let (pushes, mut incoming) = mpsc::channel(100_000);
        let sync = connect(&inbox, CONN, None, pushes.clone()).await;
        let Synced::Snapshot { seq, state } = sync else {
            panic!("expected a snapshot")
        };
        let seen = Arc::new(Mutex::new(Seen {
            state,
            seq,
            ..Default::default()
        }));
        let (tick, changed) = watch::channel(0);
        tokio::spawn({
            let seen = seen.clone();
            async move {
                while let Some(push) = incoming.recv().await {
                    seen.lock().unwrap().take(push);
                    tick.send_modify(|n| *n += 1);
                }
            }
        });
        World {
            dir,
            inbox,
            seen,
            launches,
            starts,
            chosen,
            changed,
            pushes,
            hub: Some(hub),
            next_conn: 100.into(),
        }
    }

    pub async fn call(&self, request: Request) -> Result<Response, Failure> {
        tokio::time::timeout(PATIENCE, self.ask(request))
            .await
            .expect("no answer")
            .expect("dropped")
    }

    /// A tool call from outside a turn, like one that was still on its way when it ended.
    pub async fn late_call(&self, agent: AgentId, tool: AgentTool) -> Result<String, String> {
        let (reply, answer) = oneshot::channel();
        let call = Msg::Call {
            conn: 0,
            caller: Caller::Agent(agent),
            request: Request::Tool(tool),
            reply,
        };
        self.inbox.send(call).expect("the hub is running");
        let answer = tokio::time::timeout(PATIENCE, answer).await;
        match answer.expect("no answer").expect("dropped") {
            Ok(Response::Tool { text, is_error }) if is_error => Err(text),
            Ok(Response::Tool { text, .. }) => Ok(text),
            other => panic!("{other:?}"),
        }
    }

    /// A trusted project in a fresh folder.
    pub async fn project(&self) -> ProjectId {
        let path = self.dir.path().join(format!("project-{}", ItemId::new()));
        std::fs::create_dir(&path).unwrap();
        self.project_at(&path).await
    }

    pub async fn project_at(&self, path: &Path) -> ProjectId {
        let path = path.display().to_string();
        match self
            .call(Request::AddProject {
                path,
                name: None,
                trusted: true,
            })
            .await
        {
            Ok(Response::Project { project }) => project,
            other => panic!("{other:?}"),
        }
    }

    pub async fn thread(&self, orchestration: Orchestration, prompt: &str) -> ThreadId {
        let project = self.project().await;
        self.thread_in(project, orchestration, prompt).await
    }

    pub async fn thread_in(
        &self,
        project: ProjectId,
        orchestration: Orchestration,
        prompt: &str,
    ) -> ThreadId {
        let request = Request::CreateThread {
            project,
            title: None,
            orchestration,
            prompt: prompt.into(),
            images: vec![],
            worktree: false,
        };
        match self.call(request).await {
            Ok(Response::Thread { thread }) => thread,
            other => panic!("{other:?}"),
        }
    }

    /// Ask without waiting for the answer, so that the next request follows at once.
    pub fn ask(&self, request: Request) -> oneshot::Receiver<Result<Response, Failure>> {
        self.ask_on(CONN, request)
    }

    pub fn ask_on(
        &self,
        conn: u64,
        request: Request,
    ) -> oneshot::Receiver<Result<Response, Failure>> {
        let (reply, answer) = oneshot::channel();
        let caller = Caller::User;
        let call = Msg::Call {
            conn,
            caller,
            request,
            reply,
        };
        self.inbox.send(call).expect("the hub is running");
        answer
    }

    pub async fn send(&self, agent: AgentId, text: &str) {
        let text = text.into();
        self.call(Request::Send {
            agent,
            text,
            images: vec![],
        })
        .await
        .unwrap();
    }

    /// Wait until the replica satisfies `test`.
    pub async fn until<T>(&self, what: &str, mut test: impl FnMut(&State) -> Option<T>) -> T {
        let mut changed = self.changed.clone();
        let wait = async {
            loop {
                changed.mark_unchanged();
                if let Some(found) = test(&self.seen.lock().unwrap().state) {
                    return found;
                }
                if changed.changed().await.is_err() {
                    std::future::pending::<()>().await;
                }
            }
        };
        match tokio::time::timeout(PATIENCE, wait).await {
            Ok(found) => found,
            Err(_) => {
                let state = &self.seen.lock().unwrap().state;
                let agents: Vec<_> = state
                    .agents
                    .values()
                    .map(|a| {
                        (
                            &a.persona.name,
                            &a.role,
                            a.status,
                            a.queued.len(),
                            &a.problem,
                        )
                    })
                    .collect();
                let runs: Vec<_> = state.threads.values().map(|t| &t.run).collect();
                panic!(
                    "gave up waiting for {what}: {agents:#?} {runs:?} {:?}",
                    state.requests
                )
            }
        }
    }

    /// Wait until every agent has worked and finished, and nothing is left to deliver.
    pub async fn settled(&self) {
        self.at_rest(|s| {
            let busy = |a: &Agent| !a.queued.is_empty() && a.status != AgentStatus::Stopped;
            let begun = s.agents.values().all(|a| a.status != AgentStatus::Idle);
            begun && !s.agents.values().any(busy)
        })
        .await
    }

    /// Wait until no agent or mode is running, `test` holds, and nothing follows.
    pub async fn at_rest(&self, test: impl Fn(&State) -> bool) {
        let rests = |s: &State| {
            let active = s.agents.values().any(|a| a.status.is_active());
            let running = s.threads.values().any(|t| t.run.is_some());
            !active && !running && test(s)
        };
        loop {
            self.until("everything to finish", |s| rests(s).then_some(()))
                .await;
            let before = self.seen.lock().unwrap().seq;
            // The hub may be between two events: it is done only if none followed.
            self.check_replica().await;
            if self.seen.lock().unwrap().seq == before {
                return;
            }
        }
    }

    pub fn state(&self) -> State {
        self.seen.lock().unwrap().state.clone()
    }

    pub async fn transcript(&self, thread: ThreadId) -> Vec<Item> {
        match self.call(Request::OpenThread { thread }).await {
            Ok(Response::Transcript { transcript, .. }) => transcript.items,
            other => panic!("{other:?}"),
        }
    }

    /// The prompts one agent was given, oldest first.
    pub async fn prompts(&self, agent: AgentId) -> Vec<String> {
        let thread = self.state().agents[&agent].thread;
        let items = self.transcript(thread).await;
        items
            .into_iter()
            .filter(|i| i.agent == agent)
            .filter_map(|i| match i.body {
                ItemBody::Prompt { text, .. } => Some(text),
                _ => None,
            })
            .collect()
    }

    /// Connect another client and return what it is sent first.
    pub async fn fresh(&self, resume: Option<(DaemonRun, u64)>) -> (Synced, mpsc::Receiver<Push>) {
        let conn = self.next_conn.fetch_add(1, Ordering::SeqCst);
        let (pushes, incoming) = mpsc::channel(100_000);
        (connect(&self.inbox, conn, resume, pushes).await, incoming)
    }

    pub async fn observer(&self) -> (u64, mpsc::Receiver<Push>) {
        let conn = self.next_conn.fetch_add(1, Ordering::SeqCst);
        let (pushes, incoming) = mpsc::channel(128);
        connect(&self.inbox, conn, None, pushes).await;
        (conn, incoming)
    }

    /// The replica must equal what a client connecting now receives.
    pub async fn check_replica(&self) {
        loop {
            let (sync, _pushes) = self.fresh(None).await;
            let Synced::Snapshot { seq, state } = sync else {
                panic!("expected a snapshot")
            };
            // The hub had queued every push up to the snapshot before it answered, so
            // this one comes after them. (Waiting for `seq` itself would not do:
            // transcript items are only sent to clients with the thread open.)
            let mark = self.next_conn.fetch_add(1, Ordering::SeqCst);
            let push = Push::JobOutput {
                job: JobId::new(),
                offset: mark,
                text: String::new(),
            };
            self.pushes.send(push).await.unwrap();
            while self.seen.lock().unwrap().mark < mark {
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
            let seen = self.seen.lock().unwrap();
            assert!(!seen.lagged, "a transcript delta did not fit");
            // Comparable only if nothing has happened since the snapshot.
            if seen.seq <= seq {
                let mut replica = seen.state.clone();
                replica.transcripts.clear();
                assert!(
                    replica == state,
                    "replica: {replica:#?}\nstored: {state:#?}"
                );
                return;
            }
        }
    }

    /// Stop the way a daemon killed by the system does: without a word.
    pub async fn stop(mut self) -> Arc<tempfile::TempDir> {
        let (done, stopped) = oneshot::channel();
        let _ = self.inbox.send(Msg::Shutdown { done });
        let _ = stopped.await;
        let hub = self.hub.take().unwrap();
        tokio::task::spawn_blocking(move || hub.join().unwrap().unwrap())
            .await
            .unwrap();
        self.dir.clone()
    }
}

impl Seen {
    fn take(&mut self, push: Push) {
        let event = match push {
            Push::Event(Sequenced { seq, event }) => {
                assert!(seq > self.seq, "events must arrive in order");
                self.seq = seq;
                event
            }
            Push::Delta { event } => event,
            Push::PageChanged { thread } => return self.page_changes.push(thread),
            Push::JobOutput { offset, text, .. } if text.is_empty() => return self.mark = offset,
            Push::JobOutput { job, offset, text } => {
                return self.output.push((job, offset, text));
            }
            Push::Sample { sample } => return self.samples.push(sample),
        };
        let agent = matches!(event, Change::Agent { .. });
        let lease = matches!(event, Change::Lease { .. });
        self.lagged |= self.state.apply(event).is_err();
        if lease {
            let leases: Vec<_> = self.state.leases.values().collect();
            for (i, a) in leases.iter().enumerate() {
                for b in &leases[..i] {
                    let apart =
                        a.machine != b.machine || a.agent != b.agent && !a.cores.overlaps(&b.cores);
                    assert!(apart, "claims collide: {a:?} {b:?}");
                }
            }
        }
        if agent {
            let mut running: BTreeMap<ThreadId, usize> = BTreeMap::new();
            for a in self.state.agents.values() {
                if a.origin == AgentOrigin::Delegated && a.status.is_active() {
                    *running.entry(a.thread).or_default() += 1;
                }
            }
            for (thread, n) in running {
                let most = self.most_running.entry(thread).or_default();
                *most = n.max(*most);
            }
        }
    }
}

use hush_core::event::Sequenced;

async fn connect(
    inbox: &mpsc::UnboundedSender<Msg>,
    conn: u64,
    resume: Option<(DaemonRun, u64)>,
    pushes: mpsc::Sender<Push>,
) -> Synced {
    let (reply, sync) = oneshot::channel();
    let caller = Caller::User;
    let msg = Msg::Connect {
        conn,
        caller,
        resume,
        pushes,
        reply,
    };
    inbox.send(msg).expect("the hub is running");
    sync.await.unwrap()
}

pub fn full() -> Capabilities {
    Capabilities {
        interrupt: true,
        steer: false,
        approvals: true,
        questions: true,
        native_subagents: true,
        mcp: true,
        resume: true,
        fork: false,
        images: true,
        reports_cost: false,
        reports_limits: false,
    }
}

pub fn spec(harness: HarnessKind) -> AgentSpec {
    AgentSpec {
        harness,
        model: None,
        effort: None,
        permission: Permission::Full,
    }
}

pub fn claude() -> AgentSpec {
    spec(HarnessKind::ClaudeCode)
}

pub fn codex() -> AgentSpec {
    spec(HarnessKind::Codex)
}

pub fn orchestrator(limits: SpawnLimits) -> Orchestration {
    Orchestration::Orchestrator {
        lead: claude(),
        workers: vec![codex()],
        limits,
    }
}

/// A git repository with one commit.
pub fn repository(dir: &Path) -> PathBuf {
    fake_ssh::assert_fixture(dir);
    let repo = dir.join("repo");
    std::fs::create_dir(&repo).unwrap();
    std::fs::write(repo.join("file.txt"), "hello\n").unwrap();
    for args in [
        &["init", "-q", "-b", "main"][..],
        &["add", "."],
        &[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.com",
            "commit",
            "-q",
            "-m",
            "first",
        ],
    ] {
        let status = fake_ssh::command("git")
            .args(args)
            .current_dir(&repo)
            .status();
        assert!(status.unwrap().success());
    }
    repo
}

/// Makes `git worktree add` wait, as it does in a large repository.
pub struct SlowCheckout(PathBuf);

impl SlowCheckout {
    pub fn new(repo: &Path) -> Self {
        let dir = repo.join(".git/hooks");
        let hook = dir.join("post-checkout");
        let wait = "#!/bin/sh\nhere=$(dirname \"$0\")\ntouch \"$here/begun\"\n\
                    until [ -e \"$here/go\" ]; do sleep 0.05; done\n";
        fake_ssh::script_file(&hook, wait);
        // The user's own configuration may name another folder for hooks.
        let config = ["config", "core.hooksPath"].map(std::ffi::OsStr::new);
        let git = fake_ssh::command("git")
            .args(config)
            .arg(&dir)
            .current_dir(repo)
            .status();
        assert!(git.unwrap().success());
        Self(dir)
    }

    pub fn hook(&self) -> PathBuf {
        self.0.join("post-checkout")
    }

    pub async fn begun(&self) {
        for _ in 0..400 {
            if self.0.join("begun").exists() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("git never got to the checkout");
    }

    /// Let it go on, and give git time to finish.
    pub async fn finish(&self) {
        std::fs::write(self.0.join("go"), "").unwrap();
        tokio::time::sleep(Duration::from_millis(1500)).await;
    }
}

pub fn now() -> Timestamp {
    Timestamp::now()
}
