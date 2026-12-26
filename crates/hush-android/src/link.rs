use hush_app::{
    composer::everything_allowed,
    fleet::{Keeper, Paired},
};
use hush_core::{
    ids::{MachineId, RequestId, ThreadId},
    request::{Answer, Request, RequestBody},
};
use hush_net::{
    Heartbeat,
    client::{Connection, Credential, Options, Status, Topic, View},
};
use hush_protocol::{ErrorCode, Failure};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};
use tokio::{
    runtime::Runtime,
    sync::watch,
    task::JoinHandle,
    time::{sleep, timeout},
};

const PING: Duration = Duration::from_secs(60);
const LOOK: Duration = Duration::from_secs(10);
const PACE: Duration = Duration::from_millis(200);

const PATIENCE: Duration = Duration::from_secs(15);

pub trait Device: fmt::Debug + Send + Sync {
    fn name(&self) -> String;

    fn token(&self, machine: MachineId) -> Result<String, String>;
    fn keep(&self, machine: MachineId, token: &str) -> Result<(), String>;
    fn forget(&self, machine: MachineId) -> Result<(), String>;

    fn show(&self, notice: &Notice);
    fn shown(&self, machine: MachineId) -> Vec<RequestId>;
    fn withdraw(&self, machine: MachineId, request: RequestId);
    fn failed(&self, machine: MachineId, request: RequestId, why: &str);
    fn say(&self, words: Option<&str>);
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    pub machine: MachineId,
    pub request: RequestId,
    pub thread: ThreadId,
    pub title: String,
    pub place: String,
    pub text: String,
    pub answerable: bool,
}

impl Notice {
    fn new(request: &Request, machine: MachineId, view: &View) -> Self {
        let state = &view.state;
        let agent = state.agents.get(&request.agent);
        let name = agent.map_or("An agent", |a| &a.persona.name);
        let thread = state.threads.get(&request.thread);
        let project = thread.and_then(|t| state.projects.get(&t.project));
        let home = state.machines.get(&machine);
        let place = [project.map(|p| &p.name), home.map(|m| &m.name)];
        let place: Vec<&str> = place.into_iter().flatten().map(String::as_str).collect();
        let (title, text, answerable) = match &request.body {
            RequestBody::Approval { title, detail, .. } => {
                let (text, complete) = everything_allowed(title, detail.as_deref());
                (format!("{name} needs your OK"), text, complete)
            }
            RequestBody::Question { questions } => {
                let texts: Vec<&str> = questions.iter().map(|q| q.text.as_str()).collect();
                (format!("{name} has a question"), texts.join("\n"), false)
            }
        };
        Self {
            machine,
            request: request.id,
            thread: request.thread,
            title,
            place: place.join(" on "),
            text,
            answerable,
        }
    }
}

struct Line {
    endpoint: hush_net::Endpoint,
    credential: Credential,
    connection: Connection,
    follower: JoinHandle<()>,
}

type Reach = BTreeMap<MachineId, (String, Option<&'static str>)>;

pub struct Link {
    device: Arc<dyn Device>,
    runtime: Runtime,
    lines: Mutex<BTreeMap<MachineId, Line>>,
    reach: Arc<Mutex<Reach>>,
    in_front: watch::Sender<bool>,
}

impl fmt::Debug for Link {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Link")
    }
}

impl Link {
    pub fn start(device: Arc<dyn Device>, paired: Vec<Paired>) -> Arc<Self> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("hush-link")
            .enable_all()
            .build()
            .expect("threads can be started");
        let link = Arc::new(Self {
            device,
            runtime,
            lines: Mutex::default(),
            reach: Arc::default(),
            in_front: watch::Sender::new(false),
        });
        link.tell(|reach| {
            let lost = |p: &Paired| (p.machine, (host(&p.address), Some("is out of reach")));
            reach.extend(paired.iter().map(lost));
        });
        for Paired { machine, address } in paired {
            let this = link.clone();
            link.runtime.spawn_blocking(move || {
                if let (Ok(token), Ok(endpoint)) = (this.token(machine), address.parse()) {
                    let credential = Credential::Device(token);
                    this.open(machine, Options::new(endpoint, credential, this.device()));
                } else {
                    let again = (host(&address), Some("has to be paired again"));
                    this.tell(|reach| _ = reach.insert(machine, again));
                }
            });
        }
        link
    }

    fn tell(&self, change: impl FnOnce(&mut Reach)) {
        let mut reach = lock(&self.reach);
        change(&mut reach);
        self.device.say(words(&reach).as_deref());
    }

    pub fn in_front(&self, yes: bool) {
        self.in_front.send_if_modified(|was| {
            let changed = *was != yes;
            *was = yes;
            changed
        });
        self.wake();
    }

    pub fn wake(&self) {
        for line in lock(&self.lines).values() {
            line.connection.wake();
        }
    }

    pub fn answer(self: &Arc<Self>, machine: MachineId, request: RequestId, allow: bool) {
        let answer = match allow {
            true => Answer::Allow { always: false },
            false => Answer::Deny { reason: None },
        };
        let this = self.clone();
        self.runtime.spawn(async move {
            let message = hush_protocol::Request::Answer { request, answer };
            let sent = timeout(PATIENCE, this.insist(machine, message)).await;
            match sent {
                Ok(Ok(())) => this.device.withdraw(machine, request),
                Ok(Err(failure))
                    if matches!(failure.code, ErrorCode::NotFound | ErrorCode::Conflict) =>
                {
                    this.device.withdraw(machine, request)
                }
                Ok(Err(failure)) => this.device.failed(machine, request, &failure.message),
                Err(_) => {
                    let why = "Its machine is out of reach.";
                    this.device.failed(machine, request, why)
                }
            }
        });
    }

    async fn insist(
        &self,
        machine: MachineId,
        request: hush_protocol::Request,
    ) -> Result<(), Failure> {
        let mut woken = false;
        loop {
            let line = lock(&self.lines)
                .get(&machine)
                .map(|l| l.connection.clone());
            if let Some(connection) = line {
                if !std::mem::replace(&mut woken, true) {
                    connection.wake();
                }
                match connection.call(request.clone()).await {
                    Ok(_) => return Ok(()),
                    Err(Failure {
                        code: ErrorCode::Offline | ErrorCode::OutcomeUnknown,
                        ..
                    }) => {}
                    Err(failure) => return Err(failure),
                }
            }
            sleep(Duration::from_millis(250)).await;
        }
    }
}

impl Keeper for Link {
    fn device(&self) -> String {
        format!("hush for Android on {}", self.device.name())
    }

    fn token(&self, machine: MachineId) -> Result<String, String> {
        self.device.token(machine)
    }

    fn keep(&self, machine: MachineId, token: &str) -> Result<(), String> {
        self.device.keep(machine, token)
    }

    fn forget(&self, machine: MachineId) -> Result<(), String> {
        if let Some(line) = lock(&self.lines).remove(&machine) {
            line.follower.abort();
        }
        for request in self.device.shown(machine) {
            self.device.withdraw(machine, request);
        }
        self.tell(|reach| _ = reach.remove(&machine));
        self.device.forget(machine)
    }

    fn open(&self, machine: MachineId, mut options: Options) -> Connection {
        let mut lines = lock(&self.lines);
        if let Some(line) = lines.get(&machine)
            && line.endpoint == options.endpoint
            && line.credential == options.credential
        {
            return line.connection.clone();
        }
        options.heartbeat = Heartbeat::every(PING);
        let _inside = self.runtime.enter();
        let connection = Connection::open(options.clone());
        let follower = Follower {
            machine,
            address: host(&options.endpoint.to_string()),
            connection: connection.clone(),
            device: self.device.clone(),
            reach: self.reach.clone(),
            known: BTreeSet::new(),
        };
        let line = Line {
            endpoint: options.endpoint,
            credential: options.credential,
            connection: connection.clone(),
            follower: tokio::spawn(follower.run(self.in_front.subscribe())),
        };
        if let Some(old) = lines.insert(machine, line) {
            old.follower.abort();
        }
        connection
    }
}

struct Follower {
    machine: MachineId,
    address: String,
    connection: Connection,
    device: Arc<dyn Device>,
    reach: Arc<Mutex<Reach>>,
    known: BTreeSet<RequestId>,
}

impl Follower {
    async fn run(mut self, mut in_front: watch::Receiver<bool>) {
        self.known = self.device.shown(self.machine).into_iter().collect();
        self.say();
        let mut updates = self.connection.updates();
        let mut front = false;
        loop {
            let was = std::mem::replace(&mut front, *in_front.borrow_and_update());
            if front && !was {
                for request in self.device.shown(self.machine) {
                    self.device.withdraw(self.machine, request);
                }
            }
            tokio::select! {
                changes = updates.next() => {
                    let Some(changes) = changes else { return };
                    if changes.touches(Topic::Status) || changes.touches(Topic::Machines) {
                        self.say();
                    }
                    if changes.touches(Topic::Requests) {
                        self.look(front);
                    }
                    sleep(PACE).await;
                }
                changed = in_front.changed() => {
                    if changed.is_err() {
                        return;
                    }
                }
                () = sleep(LOOK), if front => self.connection.wake(),
            }
        }
    }

    fn look(&mut self, front: bool) {
        let (new, gone) = {
            let view = self.connection.view();
            if view.daemon.is_none() {
                return;
            }
            let waiting = &view.state.requests;
            let new = waiting.values().filter(|r| !self.known.contains(&r.id));
            let new: Vec<Notice> = new.map(|r| Notice::new(r, self.machine, &view)).collect();
            let gone = self.known.iter().filter(|id| !waiting.contains_key(id));
            (new, gone.copied().collect::<Vec<_>>())
        };
        for request in gone {
            self.known.remove(&request);
            self.device.withdraw(self.machine, request);
        }
        for notice in new {
            self.known.insert(notice.request);
            if !front {
                self.device.show(&notice);
            }
        }
    }

    fn say(&self) {
        let name = {
            let view = self.connection.view();
            let machine = view.state.machines.get(&self.machine);
            machine.map_or_else(|| self.address.clone(), |m| m.name.clone())
        };
        let trouble = match self.connection.status() {
            Status::Online { .. } => None,
            Status::Connecting | Status::Offline { .. } => Some("is out of reach"),
            Status::Unauthorized { .. } => Some("has to be paired again"),
        };
        let mut reach = lock(&self.reach);
        reach.insert(self.machine, (name, trouble));
        self.device.say(words(&reach).as_deref());
    }
}

fn host(address: &str) -> String {
    match address.parse() {
        Ok(hush_net::Endpoint::Tcp { host, .. }) => host,
        _ => address.to_owned(),
    }
}

fn words(reach: &Reach) -> Option<String> {
    let lost = reach
        .values()
        .filter_map(|(name, trouble)| Some(format!("{name} {}", (*trouble)?)));
    let lost: Vec<String> = lost.collect();
    let names: Vec<&str> = reach.values().map(|(name, _)| name.as_str()).collect();
    match (&names[..], lost.is_empty()) {
        ([], _) => None,
        (names, true) => Some(format!("Connected to {}", listed(names))),
        (_, false) => Some(lost.join(", ")),
    }
}

fn listed(names: &[&str]) -> String {
    match names {
        [rest @ .., last] if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
        names => names.join(""),
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
