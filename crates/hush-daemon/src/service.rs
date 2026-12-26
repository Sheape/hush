//! The running daemon: the hub on its thread, the server in front of it, and a clock.

use crate::{
    hub::{Caller, ConnId, Host, Hub, Msg},
    machine,
};
use hush_core::ids::AgentId;
use hush_fleet::cores::{Scopes, make_reads_fifo};
use hush_harness::Harness;
use hush_net::{
    Reach,
    server::{self, Answer, Config, Daemon, Server},
};
use hush_protocol::{DaemonRun, ErrorCode, Failure, Push, Request, Sync as Synced};
use hush_store::Store;
use std::{
    collections::HashMap,
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use tokio::{
    sync::{mpsc, oneshot},
    time::Instant,
};

#[derive(Debug, Clone)]
pub struct Options {
    pub data_dir: PathBuf,
    pub socket: PathBuf,
    /// The `hush` program, which harnesses run as `hush mcp`.
    pub exe: PathBuf,
    /// Holds `fleet.toml` and `skills/`, for configuring all machines.
    pub config_dir: PathBuf,
    /// Listen on the tailnet, on this port.
    pub tailnet: Option<u16>,
    /// Further addresses, for networks the user trusts.
    pub listen: Vec<SocketAddr>,
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("could not prepare {}: {source}", path.display())]
    Folder {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error(transparent)]
    Store(#[from] hush_store::Error),
    #[error(transparent)]
    Server(#[from] server::Error),
    #[error("the daemon stopped: {0}")]
    Stopped(String),
}

/// Run until `stop` completes.
pub async fn run(
    options: Options,
    harnesses: Vec<Arc<dyn Harness>>,
    stop: impl Future<Output = ()>,
) -> Result<(), Error> {
    private_dir(&options.data_dir)?;
    let store = Store::open(options.data_dir.join("hush.db"))?;
    let machine = machine::id(&store.id()?);
    let host = Host {
        machine,
        name: machine::name(),
        data_dir: options.data_dir.clone(),
        exe: options.exe,
        socket: options.socket.clone(),
        config_dir: options.config_dir,
        scopes: Scopes::detect().await,
        jobserver: make_reads_fifo(&std::env::var_os("PATH").unwrap_or_default()).await,
    };
    let (inbox, messages) = mpsc::unbounded_channel();
    let tasks = tokio::runtime::Handle::current();
    let hub = Hub::new(store, host, harnesses, inbox.clone(), tasks)?;
    let config = Config {
        run: hub.id(),
        machine,
        version: env!("CARGO_PKG_VERSION").into(),
        devices: options.data_dir.join("devices.json"),
        advertise: None,
        limits: Default::default(),
    };
    let (ended, mut hub_ended) = oneshot::channel();
    std::thread::Builder::new()
        .name("hub".into())
        .spawn(move || ended.send(hub.run(messages)))
        .expect("threads can be started");

    let server = Server::new(config, Arc::new(Front(inbox.clone())))?;
    server.listen_unix(&options.socket).await?;
    let mut doors = Doors::new(options.listen, options.tailnet);
    doors.open(&server).await?;
    tracing::info!(socket = %options.socket.display(), "ready");

    let mut clock = tokio::time::interval(Duration::from_secs(1));
    tokio::pin!(stop);
    let result = loop {
        tokio::select! {
            _ = &mut stop => break Ok(()),
            ended = &mut hub_ended => {
                let why = ended.map_or_else(|_| "a bug in the hub".into(), |r| r.err().unwrap_or_default());
                break Err(Error::Stopped(why));
            }
            _ = clock.tick() => {
                let _ = inbox.send(Msg::Tick);
                if let Err(error) = doors.open(&server).await {
                    break Err(error.into());
                }
            }
        }
    };
    server.shutdown().await;
    let (done, stopped) = oneshot::channel();
    if result.is_ok() && inbox.send(Msg::Shutdown { done }).is_ok() {
        let _ = stopped.await;
    }
    result
}

/// The addresses to listen on. One may be taken by another program for now, or appear
/// later: Tailscale can start after the daemon, and its address can change.
struct Doors {
    fixed: Vec<SocketAddr>,
    tailnet: Option<u16>,
    looked: Option<Instant>,
    open: Vec<SocketAddr>,
    /// The others: when to try again, and how long to wait after that.
    closed: HashMap<SocketAddr, (Instant, Duration)>,
}

/// How often to look for new tailnet addresses.
const LOOK: Duration = Duration::from_secs(20);
const FIRST_RETRY: Duration = Duration::from_secs(1);
const LAST_RETRY: Duration = Duration::from_secs(60);

impl Doors {
    fn new(fixed: Vec<SocketAddr>, tailnet: Option<u16>) -> Self {
        Self {
            fixed,
            tailnet,
            looked: None,
            open: vec![],
            closed: HashMap::new(),
        }
    }

    /// Open what can be opened now. Only an address that must not be used is an error.
    async fn open(&mut self, server: &Server) -> Result<(), server::Error> {
        let now = Instant::now();
        if self.looked.is_none_or(|at| now - at >= LOOK) {
            self.looked = Some(now);
            let mut wanted = self.fixed.clone();
            wanted.extend(self.tailnet.into_iter().flat_map(tailnet_addresses));
            // An old address of the tailnet does not come back.
            self.closed.retain(|addr, _| wanted.contains(addr));
            for addr in wanted.into_iter().filter(|a| !self.open.contains(a)) {
                self.closed.entry(addr).or_insert((now, FIRST_RETRY));
            }
        }
        let due = self.closed.iter_mut().filter(|(_, (at, _))| *at <= now);
        for (addr, (at, pause)) in due {
            match server.listen_tcp(*addr).await {
                Ok(_) => {
                    tracing::info!(%addr, "listening");
                    self.open.push(*addr);
                }
                Err(error @ server::Error::Exposed(_)) => return Err(error),
                Err(error) => {
                    // Once is enough.
                    if *pause == FIRST_RETRY {
                        tracing::warn!(%addr, %error, "cannot listen yet, will try again");
                    }
                    *at = now + *pause;
                    *pause = (*pause * 2).min(LAST_RETRY);
                }
            }
        }
        self.closed.retain(|addr, _| !self.open.contains(addr));
        Ok(())
    }
}

fn tailnet_addresses(port: u16) -> Vec<SocketAddr> {
    let interfaces = if_addrs::get_if_addrs().unwrap_or_default().into_iter();
    let ours = interfaces.filter(|i| Reach::of(i.ip()) == Reach::Tailnet && is_tunnel(&i.name));
    ours.map(|i| SocketAddr::new(i.ip(), port)).collect()
}

/// Internet providers give out addresses from Tailscale's IPv4 range too, but not on a
/// tunnel that a program on this machine made.
fn is_tunnel(interface: &str) -> bool {
    if cfg!(target_os = "macos") {
        interface.starts_with("utun")
    } else {
        Path::new("/sys/class/net")
            .join(interface)
            .join("tun_flags")
            .exists()
    }
}

fn private_dir(path: &PathBuf) -> Result<(), Error> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    let made = std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path);
    let private = |()| std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700));
    made.and_then(private).map_err(|source| Error::Folder {
        path: path.clone(),
        source,
    })
}

/// Passes what connections ask on to the hub.
struct Front(mpsc::UnboundedSender<Msg>);

#[async_trait::async_trait]
impl Daemon for Front {
    async fn connect(
        &self,
        conn: ConnId,
        caller: Caller,
        resume: Option<(DaemonRun, u64)>,
        pushes: mpsc::Sender<Push>,
    ) -> Result<Synced, Failure> {
        let (reply, sync) = oneshot::channel();
        let _ = self.0.send(Msg::Connect {
            conn,
            caller,
            resume,
            pushes,
            reply,
        });
        sync.await
            .map_err(|_| Failure::new(ErrorCode::Failed, "The daemon is stopping."))
    }

    fn disconnect(&self, conn: ConnId) {
        let _ = self.0.send(Msg::Disconnect { conn });
    }

    fn call(&self, conn: ConnId, caller: Caller, request: Request) -> oneshot::Receiver<Answer> {
        let (reply, answer) = oneshot::channel();
        let _ = self.0.send(Msg::Call {
            conn,
            caller,
            request,
            reply,
        });
        answer
    }

    async fn agent(&self, token: &str) -> Option<AgentId> {
        let (reply, agent) = oneshot::channel();
        let token = token.to_string();
        let _ = self.0.send(Msg::WhoIs { token, reply });
        agent.await.ok().flatten()
    }
}
