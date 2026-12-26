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

pub type ConnId = u64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Caller {
    User,
    Agent(AgentId),
}

pub type Answer = Result<Response, Failure>;

#[async_trait::async_trait]
pub trait Daemon: Send + Sync + 'static {
    async fn connect(
        &self,
        conn: ConnId,
        caller: Caller,
        resume: Option<(DaemonRun, u64)>,
        pushes: mpsc::Sender<Push>,
    ) -> Result<Synced, Failure>;

    fn disconnect(&self, conn: ConnId);

    fn call(&self, conn: ConnId, caller: Caller, request: Request) -> oneshot::Receiver<Answer>;

    async fn agent(&self, token: &str) -> Option<AgentId>;
}

#[derive(Debug, Clone)]
pub struct Config {
    pub run: DaemonRun,
    pub machine: MachineId,
    pub version: String,
    pub devices: PathBuf,
    pub advertise: Option<String>,
    pub limits: Limits,
}

#[derive(Debug, Clone)]
pub struct Limits {
    pub heartbeat: Heartbeat,
    pub greeting: Duration,
    pub pairing_code: Duration,
    pub pushes: usize,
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

#[derive(Clone)]
pub struct Server(Arc<Inner>);

struct Inner {
    daemon: Arc<dyn Daemon>,
    config: Config,
    auth: Auth,
    next_conn: AtomicU64,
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

    pub async fn listen_unix(&self, path: impl AsRef<Path>) -> Result<(), Error> {
        listen::unix(&self.0, path.as_ref())
    }

    pub async fn listen_tcp(&self, addr: SocketAddr) -> Result<SocketAddr, Error> {
        if matches!(Reach::of(addr.ip()), Reach::Public | Reach::Everywhere) {
            return Err(Error::Exposed(addr));
        }
        listen::tcp(&self.0, addr).await
    }

    pub async fn listen_tcp_exposed(&self, addr: SocketAddr) -> Result<SocketAddr, Error> {
        listen::tcp(&self.0, addr).await
    }

    pub fn create_pairing_code(&self) -> Answer {
        self.0.create_pairing_code()
    }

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
