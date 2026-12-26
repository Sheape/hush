//! The daemons this app is connected to, and everything views do with them.
//!
//! - Read: `cx.fleet()` borrows the merged state of all daemons for a frame.
//! - Repaint: [`repaint_on`] in a view's constructor names the [`Topic`]s it shows.
//!   The model never calls `notify`, so nothing repaints that did not ask.
//! - Change: `cx.send(daemon, request)`, or `cx.call(..)` for the answer.
//! - Extra data: `cx.watch_thread(..)`, `cx.watch_fleet()` and `cx.follow_job(..)`
//!   keep transcripts, samples and job output coming while their guard lives.

mod local;
mod read;
mod secrets;

pub use hush_net::client::{Changes, Status, Topic};
pub use read::{Capacity, Fleet, Of};
pub use secrets::{Keeper, Secrets};

use crate::{
    prefs::{self, Prefs},
    toast,
};
use futures_util::FutureExt as _;
use gpui_kit::*;
use hush_core::ids::{JobId, MachineId, ThreadId};
use hush_net::{
    Endpoint,
    client::{self, Connection, Credential, Options, View, ViewRef, Watch},
};
use hush_protocol::{ErrorCode, Failure, Request, Response};
use serde::{Deserialize, Serialize};
use std::{
    cell::RefCell,
    ops::Deref,
    path::PathBuf,
    rc::{Rc, Weak},
    sync::Arc,
    time::Duration,
};
use tokio::runtime::Runtime;

/// Updates reach views at most this often per daemon, however fast agents stream.
const PACE: Duration = Duration::from_millis(16);
/// How long a daemon gets to hear that this device leaves it.
const UNPAIR: Duration = Duration::from_secs(5);
/// Said before [`Daemons::forget`] when the daemon will not hear of it.
pub(crate) const NOT_TOLD: &str =
    " It cannot be reached now, so also remove this device there with `hush devices`.";

/// One daemon, for as long as the app runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct DaemonId(pub(crate) u32);

impl DaemonId {
    /// The daemon on this machine.
    pub const LOCAL: Self = Self(0);

    /// Any daemon, for tests of what is worked out from several.
    pub const fn nth(at: u32) -> Self {
        Self(at)
    }
}

/// Something changed in one daemon's state. Emitted by [`Daemons`].
#[derive(Debug, Clone)]
pub struct Changed {
    pub daemon: DaemonId,
    pub changes: Changes,
}

/// Every daemon the app knows. One per app, reached through [`FleetExt`].
pub struct Daemons {
    runtime: Option<Runtime>,
    secrets: Secrets,
    socket: PathBuf,
    list: Vec<Daemon>,
    next_id: u32,
    wishes: Vec<Weak<Wish>>,
}

impl EventEmitter<Changed> for Daemons {}

struct GlobalDaemons(Entity<Daemons>);
impl Global for GlobalDaemons {}

pub struct Daemon {
    pub id: DaemonId,
    /// `None` for the one on this machine.
    pub paired: Option<Paired>,
    link: Link,
    /// What stands in the way before a connection is even tried.
    local: LocalStart,
    _tasks: Vec<Task<()>>,
}

#[derive(Debug, Default)]
enum LocalStart {
    #[default]
    Settled,
    Starting,
    Failed(String),
}

enum Link {
    /// Its token is being fetched.
    Opening,
    /// There is no token for it.
    Locked(String),
    Live(Connection),
    Demo(Box<View>),
}

/// A daemon on another machine, as remembered under the preference `daemons`. Its
/// token is in [`Secrets`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Paired {
    pub machine: MachineId,
    pub address: String,
}

/// The daemons paired so far.
pub fn paired(prefs: &Prefs) -> Vec<Paired> {
    prefs.get("daemons")
}

impl Daemon {
    pub fn status(&self) -> Status {
        match (&self.local, &self.link) {
            (LocalStart::Starting, _) | (_, Link::Opening) => Status::Connecting,
            (LocalStart::Failed(reason), _) => Status::Offline {
                reason: reason.clone(),
            },
            (_, Link::Locked(message)) => Status::Unauthorized {
                message: message.clone(),
            },
            (_, Link::Live(connection)) => connection.status(),
            (_, Link::Demo(_)) => Status::Online { exposed: false },
        }
    }

    pub fn is_online(&self) -> bool {
        matches!(self.status(), Status::Online { .. })
    }

    fn view(&self) -> Option<Reading<'_>> {
        match &self.link {
            Link::Live(connection) => Some(Reading::Live(connection.view())),
            Link::Demo(view) => Some(Reading::Demo(view)),
            Link::Opening | Link::Locked(_) => None,
        }
    }
}

enum Reading<'a> {
    Live(ViewRef<'a>),
    Demo(&'a View),
}

impl Deref for Reading<'_> {
    type Target = View;
    fn deref(&self) -> &View {
        match self {
            Self::Live(view) => view,
            Self::Demo(view) => view,
        }
    }
}

/// Connect to the daemon on this machine, starting it if needed, and to every paired
/// one.
pub fn connect(socket: PathBuf, secrets: Secrets, cx: &mut App) {
    start(Some(socket), secrets, cx);
}

/// Connect to every paired daemon, on a device that runs none itself.
pub fn connect_paired(keeper: Arc<dyn Keeper>, cx: &mut App) {
    start(None, Secrets::Kept(keeper), cx);
}

fn start(socket: Option<PathBuf>, secrets: Secrets, cx: &mut App) {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .thread_name("hush-net")
        .enable_all()
        .build()
        .expect("threads can be started");
    let paired = paired(cx.global());
    let daemons = cx.new(|cx| {
        let mut daemons = Daemons {
            runtime: Some(runtime),
            secrets,
            socket: socket.clone().unwrap_or_default(),
            list: Vec::new(),
            next_id: DaemonId::LOCAL.0,
            wishes: Vec::new(),
        };
        if let Some(socket) = socket {
            let connection = daemons.open(None, Endpoint::Unix(socket), Credential::Local);
            daemons.add(None, Link::Live(connection), cx);
            daemons.start_local(cx);
        } else {
            daemons.next_id += 1;
        }
        for paired in paired {
            daemons.unlock(paired, cx);
        }
        daemons
    });
    cx.set_global(GlobalDaemons(daemons));
}

/// Show these states instead of connecting anywhere. The first is the local daemon.
pub(crate) fn pretend(views: Vec<View>, cx: &mut App) -> Entity<Daemons> {
    let daemons = cx.new(|cx| {
        let mut daemons = Daemons {
            runtime: None,
            secrets: Secrets::File(PathBuf::new()),
            socket: PathBuf::new(),
            list: Vec::new(),
            next_id: 0,
            wishes: Vec::new(),
        };
        for view in views {
            let paired = (daemons.next_id > 0).then(|| Paired {
                machine: view.daemon.as_ref().expect("a demo daemon").machine,
                address: "ws://demo:7717".into(),
            });
            daemons.add(paired, Link::Demo(Box::new(view)), cx);
        }
        daemons
    });
    cx.set_global(GlobalDaemons(daemons.clone()));
    daemons
}

impl Daemons {
    /// The local daemon first, then the paired ones.
    pub fn list(&self) -> &[Daemon] {
        &self.list
    }

    pub fn get(&self, id: DaemonId) -> Option<&Daemon> {
        self.list.iter().find(|d| d.id == id)
    }

    pub fn read(&self) -> Fleet<'_> {
        Fleet::new(
            self.list
                .iter()
                .filter_map(|d| Some((d.id, d.is_online(), d.view()?))),
        )
    }

    /// Start the daemon on this machine unless it already answers.
    pub fn start_local(&mut self, cx: &mut Context<Self>) {
        let Some(runtime) = &self.runtime else { return };
        if self.get(DaemonId::LOCAL).is_none() {
            return;
        }
        let started = runtime.spawn(local::ensure_running(self.socket.clone()));
        let task = cx.spawn(async move |this, cx| {
            let outcome = started.await.unwrap_or_else(|e| Err(e.to_string()));
            let _ = this.update(cx, |this, cx| {
                let Some(daemon) = this.daemon(DaemonId::LOCAL) else {
                    return;
                };
                daemon.local = match outcome {
                    Ok(()) => LocalStart::Settled,
                    Err(reason) => LocalStart::Failed(reason),
                };
                if let Link::Live(connection) = &daemon.link {
                    connection.wake();
                }
                this.changed(DaemonId::LOCAL, [Topic::Status], cx);
            });
        });
        let daemon = self.daemon(DaemonId::LOCAL).expect("added first");
        daemon.local = LocalStart::Starting;
        daemon._tasks.truncate(1);
        daemon._tasks.push(task);
        self.changed(DaemonId::LOCAL, [Topic::Status], cx);
    }

    /// Try all connections now, as after the machine wakes.
    pub fn wake(&self) {
        for daemon in &self.list {
            if let Link::Live(connection) = &daemon.link {
                connection.wake();
            }
        }
    }

    /// Pair with the daemon at `endpoint` using a code from `hush pair` there, and
    /// connect. A pairing link parses into both with `hush_net::PairingUrl`.
    pub fn pair(
        &mut self,
        endpoint: Endpoint,
        code: String,
        cx: &mut Context<Self>,
    ) -> Task<Result<DaemonId, Failure>> {
        let Some(runtime) = &self.runtime else {
            return Task::ready(Err(unavailable(
                "This is a demo: there is nothing to pair.",
            )));
        };
        let secrets = self.secrets.clone();
        let name = self.client_name();
        let paired = runtime.spawn(async move {
            let paired = client::pair(&endpoint, &code, &name).await?;
            let entry = Paired {
                machine: paired.machine,
                address: endpoint.to_string(),
            };
            let token = paired.token.clone();
            tokio::task::spawn_blocking(move || secrets.set(paired.machine, &token))
                .await
                .map_err(|e| e.to_string())
                .and_then(|saved| saved)
                .map_err(|e| unavailable(format!("The token could not be saved: {e}")))?;
            Ok((entry, endpoint, paired.token))
        });
        cx.spawn(async move |this, cx| {
            let (entry, endpoint, token) = paired
                .await
                .unwrap_or_else(|e| Err(unavailable(e.to_string())))?;
            this.update(cx, |this, cx| {
                this.list
                    .retain(|d| d.paired.as_ref().is_none_or(|p| p.machine != entry.machine));
                let machine = Some(entry.machine);
                let connection = this.open(machine, endpoint, Credential::Device(token));
                let id = this.add(Some(entry), Link::Live(connection), cx);
                this.remember(cx);
                id
            })
            .map_err(|e| unavailable(e.to_string()))
        })
    }

    /// Disconnect a paired daemon and delete its token, there too if it can be reached.
    pub fn forget(&mut self, id: DaemonId, cx: &mut Context<Self>) {
        let Some(at) = self.list.iter().position(|d| d.id == id) else {
            return;
        };
        let Some(paired) = self.list[at].paired.clone() else {
            return;
        };
        let daemon = self.list.remove(at);
        self.remember(cx);
        let secrets = self.secrets.clone();
        if let Some(runtime) = &self.runtime {
            runtime.spawn_blocking(move || secrets.delete(paired.machine));
            if let Link::Live(connection) = daemon.link {
                runtime.spawn(async move {
                    let _ = connection.call_within(UNPAIR, Request::Unpair).await;
                });
            }
        }
        self.changed(id, [Topic::Everything, Topic::Status], cx);
    }

    fn remember(&self, cx: &mut Context<Self>) {
        let paired: Vec<&Paired> = self.list.iter().filter_map(|d| d.paired.as_ref()).collect();
        prefs::set("daemons", &paired, cx);
    }

    fn changed<const N: usize>(
        &mut self,
        daemon: DaemonId,
        topics: [Topic; N],
        cx: &mut Context<Self>,
    ) {
        self.grant_all();
        cx.emit(Changed {
            daemon,
            changes: topics.into_iter().collect(),
        });
    }

    fn watch(&mut self, interest: Interest) -> Watching {
        let wish = Rc::new(Wish {
            interest,
            guards: RefCell::default(),
        });
        self.grant(&wish);
        self.wishes.push(Rc::downgrade(&wish));
        Watching { _wish: wish }
    }

    /// Ask the daemons that can fulfil a wish now, and only them.
    fn grant(&self, wish: &Wish) {
        let able: Vec<DaemonId> = match wish.interest {
            Interest::Thread(thread) => {
                let home = self.read().thread(thread).map(|t| t.daemon);
                home.into_iter().collect()
            }
            Interest::Fleet => self.list.iter().map(|d| d.id).collect(),
            Interest::Job(daemon, _) => vec![daemon],
        };
        let mut guards = wish.guards.borrow_mut();
        guards.retain(|(id, _)| able.contains(id));
        for id in able {
            let asked = guards.iter().any(|(asked, _)| *asked == id);
            if let Some(connection) = self.connection(id).filter(|_| !asked) {
                let guard = match wish.interest {
                    Interest::Thread(thread) => connection.watch_thread(thread),
                    Interest::Fleet => connection.watch_fleet(),
                    Interest::Job(_, job) => connection.follow_job(job),
                };
                guards.push((id, guard));
            }
        }
    }

    /// Daemons connect, get paired and learn of threads after a view asked for data.
    fn grant_all(&mut self) {
        self.wishes.retain(|wish| wish.strong_count() > 0);
        for wish in self.wishes.iter().filter_map(Weak::upgrade) {
            self.grant(&wish);
        }
    }

    fn open(
        &self,
        machine: Option<MachineId>,
        endpoint: Endpoint,
        credential: Credential,
    ) -> Connection {
        let _inside = self.runtime.as_ref().expect("not a demo").enter();
        let options = Options::new(endpoint, credential, self.client_name());
        match (&self.secrets, machine) {
            (Secrets::Kept(keeper), Some(machine)) => keeper.open(machine, options),
            _ => Connection::open(options),
        }
    }

    /// How daemons list this app among their devices.
    fn client_name(&self) -> String {
        match &self.secrets {
            Secrets::Kept(keeper) => keeper.device(),
            _ => client_name(),
        }
    }

    fn add(&mut self, paired: Option<Paired>, link: Link, cx: &mut Context<Self>) -> DaemonId {
        let id = DaemonId(self.next_id);
        self.next_id += 1;
        let mut tasks = Vec::new();
        if let Link::Live(connection) = &link {
            tasks.push(pump(id, connection, cx));
        }
        self.list.push(Daemon {
            id,
            paired,
            link,
            local: LocalStart::Settled,
            _tasks: tasks,
        });
        self.changed(id, [Topic::Everything, Topic::Status], cx);
        id
    }

    /// Connect to a daemon paired earlier. Reading its token can wait for the user,
    /// so that happens on another thread.
    fn unlock(&mut self, paired: Paired, cx: &mut Context<Self>) {
        let runtime = self.runtime.as_ref().expect("not a demo");
        let (secrets, machine) = (self.secrets.clone(), paired.machine);
        let token = runtime.spawn_blocking(move || secrets.get(machine));
        let address = paired.address.clone();
        let id = self.add(Some(paired), Link::Opening, cx);
        let task = cx.spawn(async move |this, cx| {
            let token = token.await.unwrap_or_else(|e| Err(e.to_string()));
            let _ = this.update(cx, |this, cx| {
                let link = match (token, address.parse()) {
                    (Ok(token), Ok(endpoint)) => {
                        let credential = Credential::Device(token);
                        Link::Live(this.open(Some(machine), endpoint, credential))
                    }
                    (Err(why), _) => Link::Locked(format!("Pair this machine again: {why}")),
                    (_, Err(why)) => Link::Locked(format!("Pair this machine again: {why}")),
                };
                let Some(daemon) = this.daemon(id) else {
                    return;
                };
                if let Link::Live(connection) = &link {
                    daemon._tasks = vec![pump(id, connection, cx)];
                }
                daemon.link = link;
                this.changed(id, [Topic::Status], cx);
            });
        });
        self.daemon(id).expect("just added")._tasks.push(task);
    }

    fn daemon(&mut self, id: DaemonId) -> Option<&mut Daemon> {
        self.list.iter_mut().find(|d| d.id == id)
    }

    fn connection(&self, id: DaemonId) -> Option<&Connection> {
        match &self.get(id)?.link {
            Link::Live(connection) => Some(connection),
            _ => None,
        }
    }

    fn call(
        &mut self,
        id: DaemonId,
        limit: Duration,
        request: Request,
        cx: &mut Context<Self>,
    ) -> Task<Result<Response, Failure>> {
        match self.daemon(id).map(|d| &mut d.link) {
            Some(Link::Live(connection)) => {
                let connection = connection.clone();
                let mut answer =
                    Box::pin(async move { connection.call_within(limit, request).await });
                // The first poll hands the request over, so requests keep their order
                // and survive a dropped task.
                match (&mut answer).now_or_never() {
                    Some(answer) => Task::ready(answer),
                    None => cx.spawn(async move |_, _| answer.await),
                }
            }
            Some(Link::Demo(view)) => {
                let (answer, changes) = crate::demo::answer(view, request);
                cx.emit(Changed {
                    daemon: id,
                    changes,
                });
                Task::ready(answer)
            }
            Some(Link::Opening | Link::Locked(_)) | None => {
                Task::ready(Err(unavailable("That machine is not connected.")))
            }
        }
    }

    /// For the demo: as if a daemon went out of reach, or came back with `None`.
    pub(crate) fn lose(&mut self, id: DaemonId, reason: Option<String>, cx: &mut Context<Self>) {
        if let Some(daemon) = self.daemon(id) {
            daemon.local = reason.map_or(LocalStart::Settled, LocalStart::Failed);
        }
        self.changed(id, [Topic::Everything, Topic::Status], cx);
    }

    /// Change a demo daemon's state as its agents and machines would.
    pub(crate) fn play(
        &mut self,
        id: DaemonId,
        cx: &mut Context<Self>,
        act: impl FnOnce(&mut View) -> Changes,
    ) {
        let Some(Link::Demo(view)) = self.daemon(id).map(|d| &mut d.link) else {
            return;
        };
        let changes = act(view);
        if !changes.is_empty() {
            cx.emit(Changed {
                daemon: id,
                changes,
            });
        }
    }
}

impl Drop for Daemons {
    fn drop(&mut self) {
        // A plain drop would block the UI thread until blocking tasks finish.
        if let Some(runtime) = self.runtime.take() {
            runtime.shutdown_background();
        }
    }
}

fn unavailable(message: impl Into<String>) -> Failure {
    Failure::new(ErrorCode::Offline, message)
}

/// Carries a connection's updates over to GPUI.
fn pump(id: DaemonId, connection: &Connection, cx: &mut Context<Daemons>) -> Task<()> {
    let mut updates = connection.updates();
    cx.spawn(async move |this, cx| {
        while let Some(changes) = updates.next().await {
            let told = this.update(cx, |this, cx| {
                if changes.touches(Topic::Threads) || changes.touches(Topic::Status) {
                    this.grant_all();
                }
                cx.emit(Changed {
                    daemon: id,
                    changes,
                });
            });
            if told.is_err() {
                break;
            }
            // Whatever arrives meanwhile adds up to one more update.
            cx.background_executor().timer(PACE).await;
        }
    })
}

fn client_name() -> String {
    let os = if cfg!(target_os = "macos") {
        "Mac"
    } else {
        "Linux"
    };
    match local::hostname() {
        Some(host) => format!("hush for {os} on {host}"),
        None => format!("hush for {os}"),
    }
}

/// What views use, on any `cx`.
pub trait FleetExt {
    /// The merged state of all daemons. Borrow it for a frame or a handler, no longer:
    /// daemons' updates wait while it is held.
    fn fleet(&self) -> Fleet<'_>;
    /// The daemons themselves: their status, pairing and forgetting.
    fn daemons(&self) -> Entity<Daemons>;
    /// Ask a daemon for something. Keep the task until the answer comes: dropped with
    /// it goes a request that still waits for a connection.
    fn call(&mut self, daemon: DaemonId, request: Request) -> Task<Result<Response, Failure>> {
        self.call_within(daemon, client::CALL_TIMEOUT, request)
    }
    /// [`Self::call`] for what takes longer than half a minute, such as installing. When
    /// `limit` passes, the failure is [`ErrorCode::OutcomeUnknown`].
    fn call_within(
        &mut self,
        daemon: DaemonId,
        limit: Duration,
        request: Request,
    ) -> Task<Result<Response, Failure>>;
    /// [`Self::call`] when only a failure matters, which is shown as a toast.
    fn send(&mut self, daemon: DaemonId, request: Request);
    /// Keep a thread's transcript in the fleet until the guard is dropped.
    fn watch_thread(&mut self, thread: ThreadId) -> Watching;
    /// Collect machine samples until the guard is dropped.
    fn watch_fleet(&mut self) -> Watching;
    /// Collect a job's output until the guard is dropped.
    fn follow_job(&mut self, daemon: DaemonId, job: JobId) -> Watching;
    /// Fetch the page before a watched thread's oldest item. True when there is
    /// nothing older.
    fn load_older(&self, thread: ThreadId) -> Task<Result<bool, Failure>>;
}

/// Keeps data coming until dropped, whichever daemons connect meanwhile. Hold it in
/// the view that shows the data.
#[must_use = "dropping it stops watching"]
pub struct Watching {
    _wish: Rc<Wish>,
}

struct Wish {
    interest: Interest,
    guards: RefCell<Vec<(DaemonId, Watch)>>,
}

enum Interest {
    Thread(ThreadId),
    Fleet,
    Job(DaemonId, JobId),
}

impl FleetExt for App {
    fn fleet(&self) -> Fleet<'_> {
        self.global::<GlobalDaemons>().0.read(self).read()
    }

    fn daemons(&self) -> Entity<Daemons> {
        self.global::<GlobalDaemons>().0.clone()
    }

    fn call_within(
        &mut self,
        daemon: DaemonId,
        limit: Duration,
        request: Request,
    ) -> Task<Result<Response, Failure>> {
        self.daemons()
            .update(self, |daemons, cx| daemons.call(daemon, limit, request, cx))
    }

    fn send(&mut self, daemon: DaemonId, request: Request) {
        let answer = self.call(daemon, request);
        self.spawn(async move |cx| {
            if let Err(failure) = answer.await {
                cx.update(|cx| toast::failed(failure.message, cx));
            }
        })
        .detach();
    }

    fn watch_thread(&mut self, thread: ThreadId) -> Watching {
        self.daemons()
            .update(self, |d, _| d.watch(Interest::Thread(thread)))
    }

    fn watch_fleet(&mut self) -> Watching {
        self.daemons().update(self, |d, _| d.watch(Interest::Fleet))
    }

    fn follow_job(&mut self, daemon: DaemonId, job: JobId) -> Watching {
        self.daemons()
            .update(self, |d, _| d.watch(Interest::Job(daemon, job)))
    }

    fn load_older(&self, thread: ThreadId) -> Task<Result<bool, Failure>> {
        let daemon = self.fleet().thread(thread).map(|t| t.daemon);
        let daemons = self.daemons();
        let connection = daemon
            .and_then(|id| daemons.read(self).connection(id))
            .cloned();
        match connection {
            Some(connection) => self.spawn(async move |_| connection.load_older(thread).await),
            None => Task::ready(Ok(true)),
        }
    }
}

/// Repaint this view when any of `topics` changes in any daemon. Keep the
/// subscription in a field.
pub fn repaint_on<V: 'static>(
    topics: impl IntoIterator<Item = Topic>,
    cx: &mut Context<V>,
) -> Subscription {
    on_change(topics, cx, |_, _, cx| cx.notify())
}

/// Like [`repaint_on`], but decide in `act` what to do.
pub fn on_change<V: 'static>(
    topics: impl IntoIterator<Item = Topic>,
    cx: &mut Context<V>,
    mut act: impl FnMut(&mut V, &Changed, &mut Context<V>) + 'static,
) -> Subscription {
    let topics: Vec<Topic> = topics.into_iter().collect();
    cx.subscribe(&cx.daemons(), move |view, _, changed, cx| {
        if topics.iter().any(|topic| changed.changes.touches(*topic)) {
            act(view, changed, cx);
        }
    })
}
