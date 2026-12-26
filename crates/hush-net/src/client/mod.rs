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

#[derive(Clone, PartialEq, Eq)]
pub enum Credential {
    Local,
    Device(String),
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
    pub client: String,
    pub heartbeat: Heartbeat,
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
    Connecting,
    Online { exposed: bool },
    Offline { reason: String },
    Unauthorized { message: String },
}

pub const CALL_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Clone)]
pub struct Connection {
    shared: Arc<Shared>,
    commands: UnboundedSender<Command>,
}

impl Connection {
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

    pub fn view(&self) -> ViewRef<'_> {
        self.shared.read()
    }

    pub fn updates(&self) -> Updates {
        self.shared.subscribe()
    }

    pub async fn call(&self, request: Request) -> Result<Response, Failure> {
        self.call_within(CALL_TIMEOUT, request).await
    }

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

    pub fn watch_thread(&self, thread: ThreadId) -> Watch {
        self.watch(Interest::Thread(thread))
    }

    pub async fn load_older(&self, thread: ThreadId) -> Result<bool, Failure> {
        self.ask(|answer| Command::Older { thread, answer }).await
    }

    pub fn watch_fleet(&self) -> Watch {
        self.watch(Interest::Fleet)
    }

    pub fn follow_job(&self, job: JobId) -> Watch {
        self.watch(Interest::Job(job))
    }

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

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Interest {
    Fleet,
    Thread(ThreadId),
    Job(JobId),
}

#[must_use = "dropping it stops watching"]
pub struct Watch {
    interest: Interest,
    waiting: oneshot::Receiver<Result<(), Failure>>,
    commands: WeakUnboundedSender<Command>,
}

impl Watch {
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

#[derive(Clone)]
pub struct Paired {
    pub token: String,
    pub machine: MachineId,
}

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
