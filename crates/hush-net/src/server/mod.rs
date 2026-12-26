//! The daemon's end: listeners, authentication, and one task per connection.
//!
//! The daemon's logic stays behind [`Daemon`]. Everything about devices and pairing
//! is answered here and never reaches it.
//!
//! # Order
//!
//! A daemon decides on one thread what each client sees, and the client must see it
//! in that order even though snapshots, answers and pushes take different channels.
//! The rules, which [`Daemon`] states from the other side:
//!
//! 1. The answer to the greeting is sent before any push. [`Daemon::connect`] fixes
//!    the snapshot and the start of the push stream together, so none is lost.
//! 2. The answer to a request that reads a page ([`Request::OpenThread`],
//!    [`Request::OlderItems`], [`Request::JobOutput`]) is sent before any push made
//!    after it. Pushes made before it may follow it: replaying them ends in the same
//!    state.
//! 3. Any other answer is sent after every push made before it, so once a call
//!    returns, the client's state already shows what the call did.
//!
//! # Slow clients
//!
//! Each connection has a bounded queue. When it is full, or the daemon finds the
//! push channel full, the connection is closed; the client reconnects and catches up
//! from its last seq. Machine samples wait apart from it and only the newest few are
//! kept, so they are lost long before that. The daemon itself never waits.

mod auth;
mod conn;
mod listen;
mod outbox;

use crate::{Heartbeat, PairingUrl, Reach, lock};
use auth::Auth;
use hush_core::ids::{AgentId, MachineId};
use hush_protocol::{DaemonRun, ErrorCode, Failure, Push, Request, Response, Sync as Synced};
use outbox::{Close, Outbox};
use std::{
    collections::HashMap,
    io,
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::{
    sync::{mpsc, oneshot, watch},
    task::JoinHandle,
};

/// Numbers connections. Never reused while the daemon runs.
pub type ConnId = u64;

/// Who is at the other end of a connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Caller {
    /// The user, on this machine or a paired device.
    User,
    /// An agent, through its MCP bridge. Only [`Request::Tool`] gets through.
    Agent(AgentId),
}

pub type Answer = Result<Response, Failure>;

/// The daemon as seen by its connections.
#[async_trait::async_trait]
pub trait Daemon: Send + Sync + 'static {
    /// Attach a client. The returned snapshot and the first push must be fixed in
    /// one step, so that `pushes` carries exactly what comes after the snapshot.
    /// Agents get [`Synced::None`] and no pushes.
    ///
    /// Called again for the same connection, without `resume`, if what was missed
    /// turns out too large to send; that replaces the first call.
    ///
    /// Send with `try_send` and drop the sender if that fails: the connection then
    /// ends and the client catches up when it returns.
    async fn connect(
        &self,
        conn: ConnId,
        caller: Caller,
        resume: Option<(DaemonRun, u64)>,
        pushes: mpsc::Sender<Push>,
    ) -> Result<Synced, Failure>;

    /// The connection ended. Not called if [`Self::connect`] failed.
    fn disconnect(&self, conn: ConnId);

    /// Start handling a request and return where its answer will arrive. Called in
    /// the order the client sent its requests. The answer must be sent from where
    /// pushes are made, as the module documentation explains. A request outlives its
    /// connection; the receiver is then dropped.
    fn call(&self, conn: ConnId, caller: Caller, request: Request) -> oneshot::Receiver<Answer>;

    /// The agent an MCP bridge's token was made for.
    async fn agent(&self, token: &str) -> Option<AgentId>;
}

#[derive(Debug, Clone)]
pub struct Config {
    pub run: DaemonRun,
    pub machine: MachineId,
    pub version: String,
    /// The file that remembers paired devices. It holds hashes, not tokens.
    pub devices: PathBuf,
    /// Host for pairing links, such as the machine's MagicDNS name. Defaults to the
    /// best address listened on.
    pub advertise: Option<String>,
    pub limits: Limits,
}

/// The defaults suit production; tests shorten them.
#[derive(Debug, Clone)]
pub struct Limits {
    pub heartbeat: Heartbeat,
    /// For a new connection to say who it is.
    pub greeting: Duration,
    pub pairing_code: Duration,
    /// Capacity of the channel given to [`Daemon::connect`].
    pub pushes: usize,
    /// Bytes waiting to be written to one client. A single larger frame may still
    /// be sent to a client that is otherwise up to date.
    pub queue_bytes: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            heartbeat: Heartbeat::default(),
            greeting: Duration::from_secs(10),
            pairing_code: Duration::from_secs(10 * 60),
            pushes: 4096,
            queue_bytes: 16 << 20,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("a hush daemon is already running on {}", .0.display())]
    AlreadyRunning(PathBuf),
    #[error("{} must be private to you; run `chmod 700` on it", .0.display())]
    NotPrivate(PathBuf),
    #[error("{} exists and is not a socket", .0.display())]
    NotASocket(PathBuf),
    #[error(
        "{} is too long for a socket; set HUSH_SOCKET to a path of at most 100 bytes", .0.display()
    )]
    PathTooLong(PathBuf),
    #[error(
        "refusing to listen on {0}: it is reachable from outside your tailnet and traffic is not encrypted"
    )]
    Exposed(SocketAddr),
    #[error("cannot {what}: {source}")]
    Io { what: String, source: io::Error },
}

impl Error {
    fn io(what: impl Into<String>) -> impl FnOnce(io::Error) -> Self {
        let what = what.into();
        move |source| Self::Io { what, source }
    }
}

/// A running server. Clones are handles to the same one.
#[derive(Clone)]
pub struct Server(Arc<Inner>);

struct Inner {
    daemon: Arc<dyn Daemon>,
    config: Config,
    auth: Auth,
    next_conn: AtomicU64,
    /// Authenticated connections.
    open: Mutex<HashMap<ConnId, Open>>,
    tcp: Mutex<Vec<SocketAddr>>,
    listeners: Mutex<Vec<JoinHandle<()>>>,
    stopping: watch::Sender<bool>,
}

struct Open {
    device: Option<String>,
    outbox: Arc<Outbox>,
}

impl Server {
    /// Does not listen anywhere yet.
    pub fn new(config: Config, daemon: Arc<dyn Daemon>) -> Result<Self, Error> {
        let auth = Auth::open(&config.devices, config.limits.pairing_code)
            .map_err(Error::io(format!("read {}", config.devices.display())))?;
        Ok(Self(Arc::new(Inner {
            daemon,
            config,
            auth,
            next_conn: AtomicU64::new(1),
            open: Mutex::default(),
            tcp: Mutex::default(),
            listeners: Mutex::default(),
            stopping: watch::Sender::new(false),
        })))
    }

    /// Listen on a Unix socket, whose connections need no token. Its directory is
    /// created if missing and must be accessible to this user only.
    ///
    /// `<path>.lock` is held while the server runs, which tells a running daemon
    /// from a socket file left behind by one that died.
    pub async fn listen_unix(&self, path: impl AsRef<Path>) -> Result<(), Error> {
        listen::unix(&self.0, path.as_ref())
    }

    /// Listen on a loopback, tailnet or private address and return it, with the port
    /// filled in if `addr` left it open. May be called again later, since Tailscale
    /// may come up after the daemon does.
    pub async fn listen_tcp(&self, addr: SocketAddr) -> Result<SocketAddr, Error> {
        if matches!(Reach::of(addr.ip()), Reach::Public | Reach::Everywhere) {
            return Err(Error::Exposed(addr));
        }
        listen::tcp(&self.0, addr).await
    }

    /// Like [`Self::listen_tcp`] for any address. Device tokens cross such a network
    /// unencrypted, so only call this when the user explicitly asked for it.
    pub async fn listen_tcp_exposed(&self, addr: SocketAddr) -> Result<SocketAddr, Error> {
        listen::tcp(&self.0, addr).await
    }

    /// A code and link to pair one device with, for `hush pair` and the app.
    pub fn create_pairing_code(&self) -> Answer {
        self.0.create_pairing_code()
    }

    /// Stop listening, tell clients the daemon is going away and wait briefly for
    /// them to have been told. Afterwards the socket path is free.
    pub async fn shutdown(&self) {
        self.0.stopping.send_replace(true);
        let listeners = std::mem::take(&mut *lock(&self.0.listeners));
        for listener in listeners {
            let _ = listener.await;
        }
        for open in lock(&self.0.open).values() {
            open.outbox.close(Close::Stopping);
        }
        for _ in 0..200 {
            if lock(&self.0.open).is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }
}

impl Inner {
    /// Requests about devices, which the daemon never sees.
    fn own_request(&self, conn: ConnId, request: &Request) -> Option<Answer> {
        Some(match request {
            Request::ListDevices => {
                let connected: Vec<String> = lock(&self.open)
                    .values()
                    .filter_map(|o| o.device.clone())
                    .collect();
                Ok(Response::Devices {
                    devices: self.auth.devices(&connected),
                })
            }
            Request::RevokeDevice { device } => self.revoke(conn, device),
            Request::Unpair => {
                let own = lock(&self.open).get(&conn).and_then(|o| o.device.clone());
                match own {
                    Some(device) => self.revoke(conn, &device),
                    None => Err(Failure::new(
                        ErrorCode::Invalid,
                        "Only a paired device can do this.",
                    )),
                }
            }
            Request::CreatePairingCode => self.create_pairing_code(),
            _ => return None,
        })
    }

    fn revoke(&self, conn: ConnId, device: &str) -> Answer {
        let result = self.auth.revoke(device);
        for (id, open) in lock(&self.open).iter() {
            if open.device.as_deref() == Some(device) {
                // A device that revokes itself still gets the answer.
                open.outbox.close(if *id == conn {
                    Close::RevokedItself
                } else {
                    Close::Revoked
                });
            }
        }
        result.map(|()| Response::Done)
    }

    fn create_pairing_code(&self) -> Answer {
        let rank = |addr: &SocketAddr| match Reach::of(addr.ip()) {
            Reach::Tailnet => 0,
            Reach::Private => 1,
            Reach::Public => 2,
            Reach::Loopback => 3,
            Reach::Everywhere => 4,
        };
        let best = lock(&self.tcp).iter().copied().min_by_key(rank);
        let host = |addr: SocketAddr| match &self.config.advertise {
            Some(host) => Some(host.clone()),
            None if addr.ip().is_unspecified() => None,
            None => Some(addr.ip().to_string()),
        };
        let Some((host, port)) = best.and_then(|a| Some((host(a)?, a.port()))) else {
            return Err(Failure::new(
                ErrorCode::Conflict,
                "The daemon has no address another device could reach. Is Tailscale running?",
            ));
        };
        let code = self.auth.new_code().map_err(|e| {
            Failure::new(
                ErrorCode::Failed,
                format!("Cannot make a pairing code: {e}"),
            )
        })?;
        let url = PairingUrl {
            host,
            port,
            code: code.clone(),
        };
        Ok(Response::PairingCode {
            code,
            url: url.to_string(),
            expires_in_secs: self.config.limits.pairing_code.as_secs() as u32,
        })
    }

    fn next_conn(&self) -> ConnId {
        self.next_conn.fetch_add(1, Ordering::Relaxed)
    }
}
