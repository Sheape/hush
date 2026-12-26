use super::{
    Error, Inner, auth,
    conn::{self, Peer},
};
use crate::{Reach, link::Io, lock};
use std::{
    fs::{self, File, OpenOptions, TryLockError},
    io::{
        self,
        ErrorKind::{ConnectionAborted, ConnectionReset, InvalidInput, NotConnected},
    },
    net::SocketAddr,
    os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    net::{TcpListener, UnixListener},
    time::Instant,
};

const MAX_WAITING: usize = 64;
const MAX_WAITING_EACH: usize = 8;
const COMPLAIN_EVERY: Duration = Duration::from_secs(60);

#[derive(Clone, Default)]
struct Waiting(Arc<Mutex<Vec<Peer>>>);

impl Waiting {
    fn place(&self, peer: Peer) -> Option<Place> {
        let peer = match peer {
            Peer::Unix => peer,
            Peer::Tcp(ip) => Peer::Tcp(auth::network(ip)),
        };
        let mut waiting = lock(&self.0);
        let same = waiting.iter().filter(|p| **p == peer).count();
        let each = match peer {
            Peer::Unix => MAX_WAITING,
            Peer::Tcp(_) => MAX_WAITING_EACH,
        };
        (waiting.len() < MAX_WAITING && same < each).then(|| {
            waiting.push(peer);
            Place {
                waiting: self.clone(),
                peer,
            }
        })
    }
}

pub struct Place {
    waiting: Waiting,
    peer: Peer,
}

impl Drop for Place {
    fn drop(&mut self) {
        let mut waiting = lock(&self.waiting.0);
        if let Some(at) = waiting.iter().position(|p| *p == self.peer) {
            waiting.swap_remove(at);
        }
    }
}

struct Claim {
    socket: PathBuf,
    _lock: File,
}

impl Drop for Claim {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.socket);
    }
}

fn claim(path: &Path) -> Result<Claim, Error> {
    if std::os::unix::net::SocketAddr::from_pathname(path).is_err() {
        return Err(Error::PathTooLong(path.into()));
    }
    let dir = match path.parent() {
        Some(dir) if !dir.as_os_str().is_empty() => dir,
        _ => Path::new("."),
    };
    let making = || format!("create {}", dir.display());
    if !dir.exists() {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)
            .map_err(Error::io(making()))?;
    }
    let mode = fs::metadata(dir).map_err(Error::io(making()))?.mode();
    if mode & 0o077 != 0 {
        return Err(Error::NotPrivate(dir.into()));
    }

    let mut lock = path.as_os_str().to_owned();
    lock.push(".lock");
    let locking = || format!("lock {}", Path::new(&lock).display());
    let file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(&lock)
        .map_err(Error::io(locking()))?;
    file.try_lock().map_err(|e| match e {
        TryLockError::WouldBlock => Error::AlreadyRunning(path.into()),
        TryLockError::Error(e) => Error::io(locking())(e),
    })?;

    match fs::symlink_metadata(path) {
        Ok(found) if !found.file_type().is_socket() => {
            return Err(Error::NotASocket(path.into()));
        }
        Ok(_) => fs::remove_file(path)
            .map_err(Error::io(format!("remove the old {}", path.display())))?,
        Err(_) => {}
    }
    Ok(Claim {
        socket: path.into(),
        _lock: file,
    })
}

pub fn unix(server: &Arc<Inner>, path: &Path) -> Result<(), Error> {
    let claim = claim(path)?;
    let listening = || format!("listen on {}", path.display());
    let listener = UnixListener::bind(path).map_err(Error::io(listening()))?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600)).map_err(Error::io(listening()))?;
    let me = fs::symlink_metadata(path)
        .map_err(Error::io(listening()))?
        .uid();

    serve(
        server,
        Listener::Unix {
            listener,
            me,
            _claim: claim,
        },
    );
    Ok(())
}

pub async fn tcp(server: &Arc<Inner>, addr: SocketAddr) -> Result<SocketAddr, Error> {
    let listening = || format!("listen on {addr}");
    let listener = TcpListener::bind(addr)
        .await
        .map_err(Error::io(listening()))?;
    let addr = listener.local_addr().map_err(Error::io(listening()))?;
    if !Reach::of(addr.ip()).is_protected() {
        tracing::warn!(
            %addr,
            "listening outside the tailnet: traffic there, including device tokens, is not encrypted"
        );
    }
    lock(&server.tcp).push(addr);
    serve(server, Listener::Tcp(listener));
    Ok(addr)
}

enum Listener {
    Unix {
        listener: UnixListener,
        me: u32,
        _claim: Claim,
    },
    Tcp(TcpListener),
}

impl Listener {
    async fn accept(&self) -> io::Result<(Box<dyn Io>, Peer)> {
        match self {
            Self::Unix { listener, me, .. } => {
                let (stream, _) = listener.accept().await?;
                let them = stream.peer_cred()?.uid();
                if them != *me && them != 0 {
                    return Err(io::ErrorKind::PermissionDenied.into());
                }
                Ok((Box::new(stream), Peer::Unix))
            }
            Self::Tcp(listener) => {
                let (stream, peer) = listener.accept().await?;
                let _ = stream.set_nodelay(true);
                Ok((Box::new(stream), Peer::Tcp(peer.ip())))
            }
        }
    }
}

fn is_gone(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        NotConnected | ConnectionAborted | ConnectionReset | InvalidInput
    )
}

fn serve(server: &Arc<Inner>, listener: Listener) {
    let owner = server.clone();
    let task = tokio::spawn(async move {
        let server = owner;
        let waiting = Waiting::default();
        let mut complained: Option<Instant> = None;
        let mut stopping = server.stopping.subscribe();
        loop {
            let accepted = tokio::select! {
                accepted = listener.accept() => accepted,
                _ = stopping.wait_for(|stop| *stop) => return,
            };
            match accepted {
                Ok((stream, peer)) => {
                    if let Some(place) = waiting.place(peer) {
                        tokio::spawn(conn::serve(server.clone(), stream, peer, place));
                    } else if complained.is_none_or(|at| at.elapsed() >= COMPLAIN_EVERY) {
                        complained = Some(Instant::now());
                        tracing::warn!(?peer, "too many connections are waiting to sign in");
                    }
                }
                Err(error) if is_gone(&error) => {}
                Err(error) => {
                    tracing::warn!(%error, "cannot accept a connection");
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            }
        }
    });
    lock(&server.listeners).push(task);
}
