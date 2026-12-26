//! Reaching a daemon and being let in.

use crate::{
    Endpoint, Heartbeat, MAX_FRAME, Reach,
    link::{self, Seen, Socket, Stream},
};
use futures_util::{SinkExt, StreamExt};
use hush_protocol::{Auth, DaemonRun, ErrorCode, Failure, Greeting, Hello, PROTOCOL, Welcome};
use std::{io, path::Path, time::Duration};
use tokio::{
    net::{TcpStream, UnixStream},
    time::timeout,
};
use tokio_tungstenite::{client_async_with_config, tungstenite::Message};

const CONNECT: Duration = Duration::from_secs(10);

pub struct Greeted {
    pub socket: Socket,
    pub seen: Seen,
    pub exposed: bool,
    pub welcome: Welcome,
}

pub fn hello(
    client: &str,
    auth: Auth,
    resume: Option<(DaemonRun, u64)>,
    heartbeat: Heartbeat,
) -> Hello {
    Hello {
        protocol: PROTOCOL,
        client: client.into(),
        auth,
        resume,
        ping_secs: heartbeat.ping.as_secs() as u32,
    }
}

/// Fails with the daemon's refusal, or with [`ErrorCode::Offline`] and why it could
/// not be reached.
pub async fn greet(
    endpoint: &Endpoint,
    hello: &Hello,
    heartbeat: Heartbeat,
) -> Result<Greeted, Failure> {
    let offline = |why: String| Failure::new(ErrorCode::Offline, why);
    let silent = || offline(format!("{endpoint} does not answer."));

    let opened = timeout(CONNECT, open(endpoint)).await;
    let ((mut socket, seen), exposed) = opened.map_err(|_| silent())?.map_err(offline)?;

    let hello = serde_json::to_string(hello).expect("a greeting has string keys");
    let sent = socket.send(Message::text(hello)).await;
    sent.map_err(|e| offline(e.to_string()))?;

    // No time limit as long as bytes arrive: the state may be large and the network
    // slow.
    let mut check = heartbeat.check();
    let text = loop {
        tokio::select! {
            message = socket.next() => match message {
                Some(Ok(Message::Text(text))) => break text,
                Some(Ok(Message::Close(why))) => return Err(offline(link::closed_because(why))),
                Some(Ok(_)) => {}
                Some(Err(e)) => return Err(offline(e.to_string())),
                None => return Err(offline(link::closed_because(None))),
            },
            _ = check.tick() => if seen.at().elapsed() > heartbeat.dead {
                return Err(silent());
            },
        }
    };
    let greeting = serde_json::from_str(&text).map_err(|e| {
        offline(format!(
            "{endpoint} is not a hush daemon this app understands: {e}"
        ))
    })?;
    match greeting {
        Greeting::Refused { code, message } => Err(Failure { code, message }),
        Greeting::Welcome(welcome) if welcome.protocol != PROTOCOL => Err(offline(
            "The daemon speaks another version of the protocol. Update hush.".into(),
        )),
        Greeting::Welcome(welcome) => Ok(Greeted {
            socket,
            seen,
            exposed,
            welcome,
        }),
    }
}

async fn open(endpoint: &Endpoint) -> Result<((Socket, Seen), bool), String> {
    match endpoint {
        Endpoint::Unix(path) => {
            let stream = UnixStream::connect(path)
                .await
                .map_err(|e| no_socket(path, e))?;
            Ok((upgrade(endpoint, Stream::new(stream)).await?, false))
        }
        Endpoint::Tcp { host, port } => {
            let failed = |e: io::Error| match e.kind() {
                io::ErrorKind::ConnectionRefused => {
                    format!("{host} is up, but no hush daemon is listening on port {port}.")
                }
                _ => format!("Cannot reach {host}: {e}"),
            };
            let stream = TcpStream::connect((host.as_str(), *port))
                .await
                .map_err(failed)?;
            stream.set_nodelay(true).map_err(failed)?;
            let peer = stream.peer_addr().map_err(failed)?;
            let exposed = !Reach::of(peer.ip()).is_protected();
            if exposed {
                tracing::warn!(%peer, "this daemon is outside the tailnet: traffic is not encrypted");
            }
            Ok((upgrade(endpoint, Stream::new(stream)).await?, exposed))
        }
    }
}

fn no_socket(path: &Path, error: io::Error) -> String {
    match error.kind() {
        io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused => {
            "The hush daemon is not running on this machine.".into()
        }
        _ => format!("Cannot open {}: {error}", path.display()),
    }
}

async fn upgrade(
    endpoint: &Endpoint,
    (stream, seen): (Stream, Seen),
) -> Result<(Socket, Seen), String> {
    let url = match endpoint {
        Endpoint::Unix(_) => "ws://localhost/".into(),
        tcp => format!("{tcp}/"),
    };
    let config = Some(link::config(MAX_FRAME));
    let (socket, _) = client_async_with_config(url, stream, config)
        .await
        .map_err(|e| format!("{endpoint} did not accept the connection: {e}"))?;
    Ok((socket, seen))
}
