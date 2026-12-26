//! A daemon in miniature around the real store, and a network that can break.
#![allow(dead_code)] // Each test file uses its own part.

use hush_core::{
    event::Event,
    ids::*,
    state::{State, Transcript},
    time::Timestamp,
    transcript::{Item, ItemBody},
};
use hush_net::{
    Endpoint, Heartbeat,
    client::{Connection, Credential, Options, Status},
    server::{Answer, Caller, Config, ConnId, Daemon, Limits, Server},
};
use hush_protocol::*;
use hush_store::Store;
use serde_json::json;
use std::{
    collections::{HashMap, HashSet},
    net::SocketAddr,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::{mpsc, oneshot, watch},
};

/// Items per page. Small, so that tests have older pages.
pub const PAGE: usize = 5;
pub const AGENT_TOKEN: &str = "an agent's token";

// The daemon ----------------------------------------------------------------------

struct Client {
    caller: Caller,
    pushes: mpsc::Sender<Push>,
    threads: HashSet<ThreadId>,
    jobs: HashSet<JobId>,
    fleet: bool,
}

/// Like the daemon's hub: one thread owns the store and decides what each client is
/// sent.
pub struct Hub {
    pub store: Store,
    clients: HashMap<ConnId, Client>,
    /// Requests that are never answered.
    hung: Vec<oneshot::Sender<Answer>>,
    pub log: String,
    /// Titles set through [`Request::UpdateThread`], in order of arrival.
    pub titles: Vec<String>,
    pub agent: AgentId,
    /// Commit this many new items to a thread right after reading a page of it.
    pub after_page: usize,
}

type Job = Box<dyn FnOnce(&mut Hub) + Send>;

#[derive(Clone)]
pub struct HubHandle(mpsc::UnboundedSender<Job>);

impl HubHandle {
    pub fn start(store: Store) -> Self {
        let (jobs, mut inbox) = mpsc::unbounded_channel::<Job>();
        std::thread::spawn(move || {
            let mut hub = Hub {
                store,
                clients: HashMap::new(),
                hung: vec![],
                log: String::new(),
                titles: vec![],
                agent: AgentId::new(),
                after_page: 0,
            };
            while let Some(job) = inbox.blocking_recv() {
                job(&mut hub);
            }
        });
        Self(jobs)
    }

    pub fn post(&self, job: impl FnOnce(&mut Hub) + Send + 'static) {
        assert!(self.0.send(Box::new(job)).is_ok(), "the hub panicked");
    }

    pub async fn run<T: Send + 'static>(
        &self,
        job: impl FnOnce(&mut Hub) -> T + Send + 'static,
    ) -> T {
        let (done, result) = oneshot::channel();
        self.post(move |hub| drop(done.send(job(hub))));
        result.await.expect("the hub panicked")
    }

    pub fn commit(&self, events: Vec<Event>) {
        self.post(|hub| hub.commit(events));
    }
}

impl Hub {
    pub fn commit(&mut self, events: Vec<Event>) {
        for sequenced in self.store.commit(events).unwrap() {
            let thread = sequenced.event.transcript_thread();
            let push = match sequenced.event {
                event @ Event::ItemDelta { .. } => Push::Delta { event },
                _ => Push::Event(sequenced),
            };
            self.push(&push, |c| thread.is_none_or(|t| c.threads.contains(&t)));
        }
    }

    fn push(&mut self, push: &Push, wants: impl Fn(&Client) -> bool) {
        self.clients.retain(|_, c| {
            c.caller != Caller::User || !wants(c) || c.pushes.try_send(push.clone()).is_ok()
        });
    }

    pub fn push_sample(&mut self, push: &Push) {
        self.push(push, |c| c.fleet);
    }

    pub fn print(&mut self, job: JobId, text: &str) {
        let offset = self.log.len() as u64;
        self.log.push_str(text);
        let text = text.into();
        self.push(&Push::JobOutput { job, offset, text }, |c| {
            c.jobs.contains(&job)
        });
    }

    pub fn following(&self, job: JobId) -> bool {
        self.clients
            .values()
            .any(|client| client.jobs.contains(&job))
    }

    /// As if every client had been too slow.
    pub fn drop_clients(&mut self) {
        self.clients.clear();
    }

    pub fn clients(&self) -> usize {
        self.clients.len()
    }

    /// What a client's thread would show if it had everything.
    pub fn transcript(&self, thread: ThreadId) -> Vec<Item> {
        self.store
            .transcript(thread, None, usize::MAX >> 1)
            .unwrap()
    }

    fn page(&self, thread: ThreadId, before: Option<ItemId>) -> Answer {
        if !self
            .store
            .snapshot()
            .unwrap()
            .1
            .threads
            .contains_key(&thread)
        {
            return Err(no_such_thread());
        }
        let mut items = self.store.transcript(thread, before, PAGE + 1).unwrap();
        let complete = items.len() <= PAGE;
        if !complete {
            items.remove(0);
        }
        Ok(Response::Transcript {
            transcript: Transcript { items },
            complete,
        })
    }

    fn connect(
        &mut self,
        conn: ConnId,
        caller: Caller,
        resume: Option<(DaemonRun, u64)>,
        pushes: mpsc::Sender<Push>,
    ) -> Sync {
        let client = Client {
            caller,
            pushes,
            threads: HashSet::new(),
            jobs: HashSet::new(),
            fleet: false,
        };
        self.clients.insert(conn, client);
        if caller != Caller::User {
            return Sync::None;
        }
        let id = self.store.id().unwrap();
        let missed = resume
            .filter(|(run, _)| run.0 == id)
            .and_then(|(_, seq)| self.store.events_since(seq).unwrap());
        match missed {
            Some(events) => Sync::Missed { events },
            None => {
                let (seq, state) = self.store.snapshot().unwrap();
                Sync::Snapshot { seq, state }
            }
        }
    }

    fn call(&mut self, conn: ConnId, request: Request, reply: oneshot::Sender<Answer>) {
        let paged = match request {
            Request::OpenThread { thread } | Request::OlderItems { thread, .. } => Some(thread),
            _ => None,
        };
        let succeeded = self.answer(conn, request, reply);
        if let Some(thread) = paged.filter(|_| succeeded) {
            for _ in 0..std::mem::take(&mut self.after_page) {
                self.commit(vec![text_event(thread, ItemId::new(), "new", false)]);
            }
        }
    }

    fn answer(&mut self, conn: ConnId, request: Request, reply: oneshot::Sender<Answer>) -> bool {
        let client = self.clients.get_mut(&conn);
        let answer = match request {
            Request::OpenThread { thread } => {
                let page = self.page(thread, None);
                if let (Some(client), Ok(_)) = (self.clients.get_mut(&conn), &page) {
                    client.threads.insert(thread);
                }
                page
            }
            Request::CloseThread { thread } => {
                if let Some(client) = client {
                    client.threads.remove(&thread);
                }
                Ok(Response::Done)
            }
            Request::OlderItems { thread, before } => self.page(thread, Some(before)),
            Request::WatchFleet { on } => {
                if let Some(client) = client {
                    client.fleet = on;
                }
                Ok(Response::Done)
            }
            Request::JobOutput { job, offset } => {
                if let Some(client) = client {
                    client.jobs.insert(job);
                }
                Ok(Response::JobOutput {
                    offset,
                    text: self.log[offset as usize..].into(),
                    done: false,
                })
            }
            Request::CloseJobOutput { job } => {
                if let Some(client) = client {
                    client.jobs.remove(&job);
                }
                Ok(Response::Done)
            }
            Request::UpdateThread { thread, title, .. } => {
                match self.store.snapshot().unwrap().1.threads.remove(&thread) {
                    Some(mut thread) => {
                        thread.title = title.unwrap();
                        self.titles.push(thread.title.clone());
                        self.commit(vec![Event::Thread { thread }]);
                        Ok(Response::Done)
                    }
                    None => Err(no_such_thread()),
                }
            }
            // Stands for anything that takes long.
            Request::RefreshLimits => {
                self.hung.push(reply);
                return true;
            }
            Request::Tool(AgentTool::ListAgents) => Ok(Response::Tool {
                text: "nobody".into(),
                is_error: false,
            }),
            _ => Ok(Response::Done),
        };
        let succeeded = answer.is_ok();
        let _ = reply.send(answer);
        succeeded
    }
}

fn no_such_thread() -> Failure {
    Failure::new(ErrorCode::NotFound, "no such thread")
}

#[async_trait::async_trait]
impl Daemon for HubHandle {
    async fn connect(
        &self,
        conn: ConnId,
        caller: Caller,
        resume: Option<(DaemonRun, u64)>,
        pushes: mpsc::Sender<Push>,
    ) -> Result<Sync, Failure> {
        Ok(self
            .run(move |hub| hub.connect(conn, caller, resume, pushes))
            .await)
    }

    fn disconnect(&self, conn: ConnId) {
        self.post(move |hub| drop(hub.clients.remove(&conn)));
    }

    fn call(&self, conn: ConnId, _: Caller, request: Request) -> oneshot::Receiver<Answer> {
        let (reply, answer) = oneshot::channel();
        self.post(move |hub| hub.call(conn, request, reply));
        answer
    }

    async fn agent(&self, token: &str) -> Option<AgentId> {
        let agent = self.run(|hub| hub.agent).await;
        (token == AGENT_TOKEN).then_some(agent)
    }
}

// The setup -----------------------------------------------------------------------

/// A daemon with one project and one thread, on a socket and a loopback port.
pub struct Fixture {
    pub dir: tempfile::TempDir,
    pub hub: HubHandle,
    pub server: Server,
    pub config: Config,
    pub tcp: SocketAddr,
    pub thread: ThreadId,
}

pub fn quick() -> Limits {
    Limits {
        heartbeat: Heartbeat {
            ping: Duration::from_millis(100),
            dead: Duration::from_millis(1500),
        },
        ..Limits::default()
    }
}

impl Fixture {
    pub async fn new() -> Self {
        Self::with(quick()).await
    }

    pub async fn with(limits: Limits) -> Self {
        // Directly below /tmp: a socket path has room for about 100 characters.
        let dir = tempfile::Builder::new()
            .prefix("hush-net")
            .tempdir_in("/tmp")
            .unwrap();
        // Waiting for the disk is the store's business, and slow.
        let mut store = Store::in_memory().unwrap();
        let thread = ThreadId::new();
        store
            .commit(vec![thread_event(thread, "A thread")])
            .unwrap();
        let config = Config {
            run: DaemonRun(store.id().unwrap()),
            machine: MachineId::new(),
            version: "0.0.1".into(),
            devices: dir.path().join("devices.json"),
            advertise: None,
            limits,
        };
        let hub = HubHandle::start(store);
        let server = Server::new(config.clone(), Arc::new(hub.clone())).unwrap();
        server
            .listen_unix(dir.path().join("run/hush.sock"))
            .await
            .unwrap();
        let tcp = server
            .listen_tcp("127.0.0.1:0".parse().unwrap())
            .await
            .unwrap();
        Self {
            dir,
            hub,
            server,
            config,
            tcp,
            thread,
        }
    }

    pub fn socket(&self) -> PathBuf {
        self.dir.path().join("run/hush.sock")
    }

    pub fn unix(&self) -> Endpoint {
        Endpoint::Unix(self.socket())
    }

    pub fn code(&self) -> String {
        match self.server.create_pairing_code().unwrap() {
            Response::PairingCode { code, .. } => code,
            other => panic!("{other:?}"),
        }
    }

    pub async fn device(&self) -> Credential {
        let paired = hush_net::client::pair(&tcp(self.tcp), &self.code(), "a test").await;
        Credential::Device(paired.unwrap().token)
    }

    /// Connect over the Unix socket.
    pub async fn connect(&self) -> Connection {
        let connection = Connection::open(options(self.unix(), Credential::Local));
        online(&connection).await;
        connection
    }

    /// Whether the client shows exactly what the store holds, as far as it has
    /// loaded the transcripts of `watched`.
    pub async fn in_sync(
        &self,
        connection: &Connection,
        watched: &[ThreadId],
    ) -> Result<(), String> {
        let threads = watched.to_vec();
        let (mut expected, transcripts) = self
            .hub
            .run(move |hub| {
                let transcripts: Vec<_> = threads.iter().map(|t| hub.transcript(*t)).collect();
                (hub.store.snapshot().unwrap().1, transcripts)
            })
            .await;
        let view = connection.view();
        for (thread, all) in watched.iter().zip(transcripts) {
            if !expected.threads.contains_key(thread) {
                continue;
            }
            let shown = view
                .state
                .transcripts
                .get(thread)
                .ok_or("a watched transcript is missing")?;
            let missing = all
                .len()
                .checked_sub(shown.items.len())
                .ok_or("too many items")?;
            if shown.items != all[missing..] {
                return Err(format!("{shown:#?}\nis not the end of\n{all:#?}"));
            }
            if missing > 0 && view.complete.contains(thread) {
                return Err("wrongly marked as complete".into());
            }
            if missing > 0 && shown.items.len() < PAGE {
                return Err("less than a page is loaded".into());
            }
            expected.transcripts.insert(*thread, shown.clone());
        }
        same_state(&view.state, &expected)
    }
}

fn same_state(shown: &State, expected: &State) -> Result<(), String> {
    if shown == expected {
        Ok(())
    } else {
        Err(format!("shown {shown:#?}\nexpected {expected:#?}"))
    }
}

pub fn tcp(addr: SocketAddr) -> Endpoint {
    addr.to_string().parse().unwrap()
}

pub fn options(endpoint: Endpoint, credential: Credential) -> Options {
    Options {
        heartbeat: quick().heartbeat,
        retry: (Duration::from_millis(5), Duration::from_millis(50)),
        ..Options::new(endpoint, credential, "a test")
    }
}

pub async fn status(connection: &Connection, wanted: impl Fn(&Status) -> bool) -> Status {
    let mut statuses = connection.watch_status();
    let reached = tokio::time::timeout(Duration::from_secs(20), statuses.wait_for(wanted)).await;
    match reached {
        Ok(status) => status.unwrap().clone(),
        Err(_) => panic!("the status stayed {:?}", connection.status()),
    }
}

pub async fn online(connection: &Connection) {
    status(connection, |s| matches!(s, Status::Online { .. })).await;
}

/// Check again and again until it holds, for up to 20 seconds.
pub async fn eventually<E: std::fmt::Display>(mut check: impl AsyncFnMut() -> Result<(), E>) {
    let started = Instant::now();
    while let Err(e) = check().await {
        assert!(started.elapsed() < Duration::from_secs(20), "{e}");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

// Events --------------------------------------------------------------------------

// From JSON, so that new fields, which must have defaults, need no change here.
pub fn thread_event(thread: ThreadId, title: &str) -> Event {
    let agent = AgentId::from(thread.as_uuid());
    let value = json!({
        "type": "thread",
        "thread": {
            "id": thread,
            "project": ProjectId::from(thread.as_uuid()),
            "title": title,
            "orchestration": { "mode": "solo", "agent": { "harness": "claude_code" } },
            "lead": agent,
            "created_at": 1,
            "updated_at": 1,
        },
    });
    serde_json::from_value(value).unwrap()
}

pub fn text_event(thread: ThreadId, id: ItemId, text: &str, streaming: bool) -> Event {
    Event::Item {
        item: Item {
            id,
            agent: AgentId::from(thread.as_uuid()),
            thread,
            turn: None,
            at: Timestamp(1),
            started_at: None,
            ended_at: None,
            reactions: Vec::new(),
            reply_to: None,
            streaming,
            body: ItemBody::Text { text: text.into() },
        },
    }
}

// The network ---------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Net {
    Up,
    /// Nothing arrives, but nobody is told, as when a laptop leaves the network.
    Silent,
    /// Connections break and new ones are refused.
    Down,
}

/// Stands between a client and the daemon's TCP port.
pub struct Proxy {
    pub addr: SocketAddr,
    net: watch::Sender<Net>,
    cut: watch::Sender<(u64, usize)>,
    reads: Arc<AtomicUsize>,
}

impl Proxy {
    pub async fn new(target: SocketAddr) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let net = watch::Sender::new(Net::Up);
        let cut = watch::Sender::new((0, usize::MAX));
        let (states, cuts) = (net.clone(), cut.clone());
        let reads = Arc::new(AtomicUsize::new(0));
        let counter = reads.clone();
        tokio::spawn(async move {
            while let Ok((client, _)) = listener.accept().await {
                if *states.borrow() == Net::Down {
                    continue;
                }
                let (net, cut) = (states.subscribe(), cuts.subscribe());
                let reads = counter.clone();
                tokio::spawn(async move {
                    let Ok(server) = TcpStream::connect(target).await else {
                        return;
                    };
                    let (from_client, to_client) = client.into_split();
                    let (from_server, to_server) = server.into_split();
                    // The first to finish drops, and so closes, everything.
                    tokio::select! {
                        () = carry(from_client, to_server, net.clone(), cut.clone(), &reads) => {}
                        () = carry(from_server, to_client, net, cut, &reads) => {}
                    }
                });
            }
        });
        Self {
            addr,
            net,
            cut,
            reads,
        }
    }

    /// How many times something has passed through, in either direction.
    pub fn reads(&self) -> usize {
        self.reads.load(Ordering::Relaxed)
    }

    pub fn set(&self, net: Net) {
        self.net.send_replace(net);
    }

    /// Break current connections once `bytes` more have passed in one direction,
    /// wherever in a frame that is.
    pub fn cut_after(&self, bytes: usize) {
        self.cut
            .send_modify(|(n, left)| (*n, *left) = (*n + 1, bytes));
    }
}

async fn carry(
    mut from: tokio::net::tcp::OwnedReadHalf,
    mut to: tokio::net::tcp::OwnedWriteHalf,
    mut net: watch::Receiver<Net>,
    mut cut: watch::Receiver<(u64, usize)>,
    reads: &AtomicUsize,
) {
    let mut left = usize::MAX;
    cut.mark_unchanged();
    let mut buffer = [0; 4096];
    loop {
        if *net.borrow_and_update() == Net::Down || left == 0 {
            return;
        }
        let silent = *net.borrow() == Net::Silent;
        let max = left.min(buffer.len());
        tokio::select! {
            _ = net.changed() => {}
            _ = cut.changed() => left = cut.borrow_and_update().1,
            read = from.read(&mut buffer[..max]), if !silent => match read {
                Ok(n) if n > 0 => {
                    reads.fetch_add(1, Ordering::Relaxed);
                    if to.write_all(&buffer[..n]).await.is_err() {
                        return;
                    }
                    left = left.saturating_sub(if left == usize::MAX { 0 } else { n });
                }
                _ => return,
            },
        }
    }
}
