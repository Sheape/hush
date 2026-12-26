//! A client's end: one task that stays connected and keeps a copy of the daemon's
//! state.
//!
//! # Reading the state from a UI
//!
//! The [`View`] sits behind a read-write lock. Its only writer is the connection's
//! task, which decodes everything that has arrived first and then folds it in under
//! one short lock, so a UI thread that reads every frame waits microseconds at most,
//! even while many agents stream. The writer never queues for the lock, so a slow
//! frame delays the network, not other readers. Reading clones nothing.
//!
//! [`Updates`] says what changed, as a set that grows until it is looked at, so a UI
//! repaints at its own pace and skips what it does not show.
//!
//! # Runtime
//!
//! [`Connection::open`] and [`pair`] must be called inside a Tokio runtime with I/O
//! and time enabled. Everything else works from any thread or executor.

mod greet;
mod task;
mod view;

pub use view::{Changes, DaemonInfo, JobLog, Topic, Updates, View, ViewRef};

use crate::{Endpoint, Heartbeat};
use hush_core::ids::{JobId, MachineId, ThreadId};
use hush_protocol::{Auth, ErrorCode, Failure, Request, Response};
use std::{fmt, sync::Arc, time::Duration};
use task::{Command, Task};
use tokio::{
    sync::{
        mpsc::{self, UnboundedSender, WeakUnboundedSender},
        oneshot, watch,
    },
    time::Instant,
};
use view::Shared;

/// How a client proves who it is. To turn a pairing code into a token, use [`pair`].
#[derive(Clone, PartialEq, Eq)]
pub enum Credential {
    /// Enough on the daemon's own Unix socket.
    Local,
    /// The token from [`pair`].
    Device(String),
    /// The token a daemon gave an agent's MCP bridge.
    Agent(String),
}

impl fmt::Debug for Credential {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Local => "Local",
            Self::Device(_) => "Device(..)",
            Self::Agent(_) => "Agent(..)",
        })
    }
}

impl From<Credential> for Auth {
    fn from(credential: Credential) -> Self {
        match credential {
            Credential::Local => Self::Local,
            Credential::Device(token) => Self::Device { token },
            Credential::Agent(token) => Self::Agent { token },
        }
    }
}

#[derive(Debug, Clone)]
pub struct Options {
    pub endpoint: Endpoint,
    pub credential: Credential,
    /// Shown in the daemon's device list, e.g. "hush for Mac on m1-pro".
    pub client: String,
    /// The daemon follows a slower one than its own.
    pub heartbeat: Heartbeat,
    /// The first and the longest pause between attempts to connect. Each pause
    /// doubles the last and is then shortened by up to half at random.
    pub retry: (Duration, Duration),
}

impl Options {
    pub fn new(endpoint: Endpoint, credential: Credential, client: impl Into<String>) -> Self {
        Self {
            endpoint,
            credential,
            client: client.into(),
            heartbeat: Heartbeat::default(),
            retry: (Duration::from_millis(250), Duration::from_secs(20)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    /// The first attempt, or the first after losing the connection or waking.
    Connecting,
    Online {
        /// The daemon is on neither this machine nor the tailnet, so others on the
        /// network could read the traffic and the device's token. Warn the user.
        exposed: bool,
    },
    /// Trying again from time to time.
    Offline { reason: String },
    /// The daemon refused the credential. Trying again waits for
    /// [`Connection::wake`]; usually the device has to be paired again.
    Unauthorized { message: String },
}

/// How long [`Connection::call`] waits.
pub const CALL_TIMEOUT: Duration = Duration::from_secs(30);

/// A handle to a connection that keeps itself alive. Clones share it, and it closes
/// when the last one is dropped.
#[derive(Clone)]
pub struct Connection {
    shared: Arc<Shared>,
    commands: UnboundedSender<Command>,
}

impl Connection {
    /// Start connecting and return at once.
    pub fn open(options: Options) -> Self {
        let shared = Arc::new(Shared::new());
        let (commands, received) = mpsc::unbounded_channel();
        tokio::spawn(Task::new(options, shared.clone(), received).run());
        Self { shared, commands }
    }

    pub fn status(&self) -> Status {
        self.shared.status.borrow().clone()
    }

    pub fn watch_status(&self) -> watch::Receiver<Status> {
        self.shared.status.subscribe()
    }

    /// The state as of now. Do not hold it across an `await` or a call: nothing new
    /// arrives until it is dropped.
    pub fn view(&self) -> ViewRef<'_> {
        self.shared.read()
    }

    pub fn updates(&self) -> Updates {
        self.shared.subscribe()
    }

    /// Ask the daemon for something. By the time this returns, [`Self::view`] shows
    /// what the request changed.
    ///
    /// Two failures come from here rather than from the daemon.
    /// [`ErrorCode::Offline`] means the request was never sent.
    /// [`ErrorCode::OutcomeUnknown`] means it was sent and the connection was lost,
    /// or time ran out, before the answer came: look at the state before repeating
    /// it. While connecting, requests wait; while offline, they fail at once.
    ///
    /// Use [`Self::watch_thread`] and its siblings for [`Request::OpenThread`],
    /// [`Request::CloseThread`], [`Request::OlderItems`] and
    /// [`Request::WatchFleet`]. Sent from here they would interfere with those.
    pub async fn call(&self, request: Request) -> Result<Response, Failure> {
        self.call_within(CALL_TIMEOUT, request).await
    }

    /// [`Self::call`] with another time limit.
    pub async fn call_within(
        &self,
        timeout: Duration,
        request: Request,
    ) -> Result<Response, Failure> {
        let deadline = Instant::now() + timeout;
        self.ask(|answer| Command::Call {
            request,
            deadline,
            answer,
        })
        .await
    }

    /// Keep a thread's transcript in the view until the result is dropped, across
    /// reconnects. Watching it twice is fine.
    pub fn watch_thread(&self, thread: ThreadId) -> Watch {
        self.watch(Interest::Thread(thread))
    }

    /// Load the page before the oldest item of a watched thread. Returns whether the
    /// transcript now reaches back to its beginning.
    pub async fn load_older(&self, thread: ThreadId) -> Result<bool, Failure> {
        self.ask(|answer| Command::Older { thread, answer }).await
    }

    /// Collect machine samples until the result is dropped.
    pub fn watch_fleet(&self) -> Watch {
        self.watch(Interest::Fleet)
    }

    /// Collect a job's output until the result is dropped.
    pub fn follow_job(&self, job: JobId) -> Watch {
        self.watch(Interest::Job(job))
    }

    /// Call when the device wakes or its network changes: tries to connect now, and
    /// checks a connection that looks alive.
    pub fn wake(&self) {
        let _ = self.commands.send(Command::Wake);
    }

    fn watch(&self, interest: Interest) -> Watch {
        let (ready, waiting) = oneshot::channel();
        let _ = self.commands.send(Command::Watch { interest, ready });
        Watch {
            interest,
            waiting,
            commands: self.commands.downgrade(),
        }
    }

    async fn ask<T>(
        &self,
        command: impl FnOnce(oneshot::Sender<Result<T, Failure>>) -> Command,
    ) -> Result<T, Failure> {
        let gone = |code| Failure::new(code, "The connection was closed.");
        let (answer, answered) = oneshot::channel();
        self.commands
            .send(command(answer))
            .map_err(|_| gone(ErrorCode::Offline))?;
        answered
            .await
            .unwrap_or_else(|_| Err(gone(ErrorCode::OutcomeUnknown)))
    }
}

/// Something a client wants kept up to date, on this connection and the next.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Interest {
    Fleet,
    Thread(ThreadId),
    Job(JobId),
}

/// Keeps something in the [`View`] until dropped.
#[must_use = "dropping it stops watching"]
pub struct Watch {
    interest: Interest,
    waiting: oneshot::Receiver<Result<(), Failure>>,
    commands: WeakUnboundedSender<Command>,
}

impl Watch {
    /// Wait for the first data. With [`ErrorCode::Offline`] it will still come once
    /// there is a connection; other failures are the daemon's. For one use.
    pub async fn ready(&mut self) -> Result<(), Failure> {
        (&mut self.waiting).await.unwrap_or_else(|_| {
            Err(Failure::new(
                ErrorCode::Offline,
                "The connection was closed.",
            ))
        })
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        if let Some(commands) = self.commands.upgrade() {
            let _ = commands.send(Command::Unwatch(self.interest));
        }
    }
}

/// What pairing gives a device.
#[derive(Clone)]
pub struct Paired {
    /// Keep it in the system's keychain and use it as [`Credential::Device`].
    pub token: String,
    pub machine: MachineId,
}

/// Exchange a pairing code for a token. If the connection breaks before the answer,
/// the code may be used up: get a new one.
pub async fn pair(endpoint: &Endpoint, code: &str, client: &str) -> Result<Paired, Failure> {
    let auth = Auth::Pairing { code: code.into() };
    let heartbeat = Heartbeat::default();
    let hello = greet::hello(client, auth, None, heartbeat);
    let greeted = greet::greet(endpoint, &hello, heartbeat).await?;
    let welcome = greeted.welcome;
    let token = welcome
        .issued_token
        .ok_or_else(|| Failure::new(ErrorCode::Unsupported, "The daemon did not issue a token."))?;
    Ok(Paired {
        token,
        machine: welcome.machine,
    })
}
