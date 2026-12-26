//! One client's connection, from handshake to close.

use super::{
    Answer, Caller, ConnId, Inner, Open,
    listen::Place,
    outbox::{Close, Next, Outbox},
};
use crate::{
    Heartbeat, MAX_FRAME, MAX_GREETING,
    link::{self, Io, Seen, Socket, Stream},
    lock,
};
use futures_util::{
    FutureExt as _, SinkExt, StreamExt,
    future::FusedFuture as _,
    stream::{SplitSink, SplitStream},
};
use hush_protocol::{
    Auth, Call, ErrorCode, Failure, Frame, Greeting, Hello, PROTOCOL, Push, Reply, Request,
    Sync as Synced, Welcome,
};
use serde::Deserialize;
use std::{
    future::poll_fn,
    net::IpAddr,
    pin::{Pin, pin},
    sync::Arc,
    task::Poll,
    time::Duration,
};
use tokio::{
    sync::{mpsc, oneshot},
    time::timeout,
};
use tokio_tungstenite::{
    WebSocketStream, accept_hdr_async_with_config,
    tungstenite::{
        self, Message, Utf8Bytes,
        handshake::server::{ErrorResponse, Request as HttpRequest, Response as HttpResponse},
        http::{StatusCode, header},
        protocol::Role,
    },
};

/// Requests one connection may have running at once.
const MAX_CALLS: usize = 256;
/// For a closing connection to take what is still meant for it.
const FAREWELL: Duration = Duration::from_secs(1);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Peer {
    Unix,
    Tcp(IpAddr),
}

pub async fn serve(server: Arc<Inner>, io: impl Io + 'static, peer: Peer, waiting: Place) {
    let (stream, seen) = Stream::new(io);
    let greeting = greet(&server, stream, peer);
    let greeted = timeout(server.config.limits.greeting, greeting).await;
    drop(waiting);
    if let Ok(Some(guest)) = greeted {
        host(&server, guest, seen).await;
    }
}

/// Someone who has proved who they are.
struct Guest {
    socket: Socket,
    caller: Caller,
    device: Option<String>,
    issued_token: Option<String>,
    hello: Hello,
}

/// A web page can open WebSockets to loopback and tailnet addresses, but its browser
/// always says which page it was. Nothing that belongs to hush sends this header.
#[allow(clippy::result_large_err)] // The library's signature.
fn reject_browsers(
    request: &HttpRequest,
    response: HttpResponse,
) -> Result<HttpResponse, ErrorResponse> {
    if !request.headers().contains_key(header::ORIGIN) {
        return Ok(response);
    }
    let mut refusal = ErrorResponse::new(Some("hush does not talk to web pages\n".into()));
    *refusal.status_mut() = StatusCode::FORBIDDEN;
    Err(refusal)
}

async fn greet(server: &Inner, stream: Stream, peer: Peer) -> Option<Guest> {
    let config = Some(link::config(MAX_GREETING));
    let mut socket = accept_hdr_async_with_config(stream, reject_browsers, config)
        .await
        .ok()?;
    let text = loop {
        match socket.next().await? {
            Ok(Message::Text(text)) => break text,
            Ok(Message::Ping(_) | Message::Pong(_)) => {}
            Ok(_) => return None,
            Err(e) => {
                if is_too_big(&e) {
                    let _ = socket.close(Some(Close::TooBig.frame())).await;
                }
                return None;
            }
        }
    };
    let identified = async {
        let hello = read_hello(&text)?;
        let (caller, device, issued_token) = identify(server, &hello, peer).await?;
        Ok((hello, caller, device, issued_token))
    };
    match identified.await {
        Ok((hello, caller, device, issued_token)) => Some(Guest {
            // A new socket on the same stream is the library's way to raise the
            // limit. Nothing is lost in between: clients wait for the answer.
            socket: WebSocketStream::from_raw_socket(
                socket.into_inner(),
                Role::Server,
                Some(link::config(MAX_FRAME)),
            )
            .await,
            caller,
            device,
            issued_token,
            hello,
        }),
        Err(failure) => {
            refuse(&mut socket, failure).await;
            None
        }
    }
}

fn read_hello(text: &str) -> Result<Hello, Failure> {
    #[derive(Deserialize)]
    struct Version {
        protocol: u32,
    }
    let theirs = serde_json::from_str::<Version>(text).map(|v| v.protocol);
    if let Ok(theirs) = theirs
        && theirs != PROTOCOL
    {
        let older = if theirs < PROTOCOL {
            "this app"
        } else {
            "the hush daemon"
        };
        return Err(Failure::new(
            ErrorCode::Unsupported,
            format!("The app and the daemon are too far apart in version. Update {older}."),
        ));
    }
    serde_json::from_str(text)
        .map_err(|e| Failure::new(ErrorCode::Invalid, format!("Not a hush greeting: {e}")))
}

type Identity = (Caller, Option<String>, Option<String>);

async fn identify(server: &Inner, hello: &Hello, peer: Peer) -> Result<Identity, Failure> {
    let unauthorized = |message| Failure::new(ErrorCode::Unauthorized, message);
    match &hello.auth {
        Auth::Local => match peer {
            Peer::Unix => Ok((Caller::User, None, None)),
            Peer::Tcp(_) => Err(unauthorized(
                "This device must be paired first. Run `hush pair` on the daemon's machine.",
            )),
        },
        Auth::Device { token } => {
            let device = server.auth.device(token)?;
            Ok((Caller::User, Some(device), None))
        }
        Auth::Pairing { code } => {
            let ip = match peer {
                Peer::Unix => None,
                Peer::Tcp(ip) => Some(ip),
            };
            let (device, token) = server.auth.pair(code, &hello.client, ip)?;
            Ok((Caller::User, Some(device), Some(token)))
        }
        // Its bridge runs beside it, so a token from elsewhere has leaked.
        Auth::Agent { .. } if peer != Peer::Unix => Err(unauthorized(
            "Agents connect on the daemon's own machine only.",
        )),
        Auth::Agent { token } => match server.daemon.agent(token).await {
            Some(agent) => Ok((Caller::Agent(agent), None, None)),
            None => Err(unauthorized("This agent's session with hush has ended.")),
        },
    }
}

async fn refuse(socket: &mut Socket, failure: Failure) {
    let refusal = Greeting::Refused {
        code: failure.code,
        message: failure.message,
    };
    let farewell = async {
        socket.send(Message::text(encode(&refusal))).await?;
        socket.close(None).await
    };
    let _ = timeout(FAREWELL, farewell).await;
}

/// Undoes what connecting did, however the connection ends.
struct Registered<'a> {
    server: &'a Inner,
    conn: ConnId,
    attached: bool,
}

impl Drop for Registered<'_> {
    fn drop(&mut self) {
        lock(&self.server.open).remove(&self.conn);
        if self.attached {
            self.server.daemon.disconnect(self.conn);
        }
    }
}

async fn host(server: &Arc<Inner>, guest: Guest, seen: Seen) {
    let limits = &server.config.limits;
    let Guest {
        mut socket,
        caller,
        device,
        issued_token,
        hello,
    } = guest;

    let conn = server.next_conn();
    let outbox = Arc::new(Outbox::new(limits.queue_bytes));
    let open = Open {
        device: device.clone(),
        outbox: outbox.clone(),
    };
    lock(&server.open).insert(conn, open);
    let mut registered = Registered {
        server,
        conn,
        attached: false,
    };
    // Checked again now that revoking and stopping would find this connection.
    if *server.stopping.borrow() || device.is_some_and(|d| !server.auth.is_paired(&d)) {
        return;
    }

    let mut resume = hello.resume;
    let (welcome, pushed) = loop {
        let resuming = resume.is_some();
        let (pushes, pushed) = mpsc::channel(limits.pushes);
        let synced = server.daemon.connect(conn, caller, resume.take(), pushes);
        let sync = match synced.await {
            Ok(Synced::None) if caller == Caller::User => Err(Failure::new(
                ErrorCode::Failed,
                "The daemon could not read its state.",
            )),
            other => other,
        };
        let sync = match sync {
            Ok(sync) => sync,
            Err(failure) => return refuse(&mut socket, failure).await,
        };
        registered.attached = true;
        let welcome = encode(&Greeting::Welcome(Welcome {
            protocol: PROTOCOL,
            version: server.config.version.clone(),
            run: server.config.run.clone(),
            machine: server.config.machine,
            sync,
            issued_token: issued_token.clone(),
        }));
        if welcome.len() <= MAX_FRAME {
            break (welcome, pushed);
        }
        if !resuming {
            tracing::error!(bytes = welcome.len(), "the snapshot is too large to send");
            let failure = Failure::new(ErrorCode::Failed, "The daemon's state is too large.");
            return refuse(&mut socket, failure).await;
        }
    };
    outbox.push(welcome);

    let asked = Heartbeat::every(Duration::from_secs(hello.ping_secs.into()));
    let heartbeat = if asked.ping > limits.heartbeat.ping {
        asked
    } else {
        limits.heartbeat
    };
    let (sink, mut incoming) = socket.split();
    let mut writer = pin!(write(sink, &outbox, heartbeat.ping).fuse());
    let session = Session {
        server,
        conn,
        caller,
        outbox: &outbox,
        pending: vec![],
        pushed,
    };
    let ended = tokio::select! {
        ended = session.run(&mut incoming, &seen, heartbeat) => ended,
        () = &mut writer => None,
    };
    if let Some(why) = ended {
        outbox.close(why);
    }
    if outbox.is_closed() {
        let farewell = async {
            if !writer.is_terminated() {
                writer.await;
            }
            // Closing a connection with something unread would reset it, and the client
            // would lose what it has not read yet.
            while let Some(Ok(_)) = incoming.next().await {}
        };
        let _ = timeout(FAREWELL, farewell).await;
    }
}

/// Writes until the outbox closes or the stream fails.
async fn write(mut sink: SplitSink<Socket, Message>, outbox: &Outbox, ping: Duration) {
    let mut ping = link::every(ping);
    loop {
        let sent = tokio::select! {
            next = outbox.next() => match next {
                Next::Frames(frames) => async {
                    for frame in frames {
                        sink.feed(Message::Text(frame)).await?;
                    }
                    sink.flush().await
                }.await,
                Next::Close(why) => {
                    let _ = sink.send(Message::Close(Some(why.frame()))).await;
                    return;
                }
            },
            _ = ping.tick() => sink.send(Message::Ping(Default::default())).await,
        };
        if sent.is_err() {
            return;
        }
    }
}

/// A request the daemon has not answered yet.
struct Pending {
    id: u64,
    /// See rule 2 of the [module documentation](super).
    is_page: bool,
    answer: oneshot::Receiver<Answer>,
}

struct Session<'a> {
    server: &'a Inner,
    conn: ConnId,
    caller: Caller,
    outbox: &'a Outbox,
    pending: Vec<Pending>,
    pushed: mpsc::Receiver<Push>,
}

impl Session<'_> {
    /// Returns why to close, or `None` if the connection is gone already or the
    /// outbox closed.
    async fn run(
        mut self,
        incoming: &mut SplitStream<Socket>,
        seen: &Seen,
        heartbeat: Heartbeat,
    ) -> Option<Close> {
        let mut check = heartbeat.check();
        loop {
            tokio::select! {
                () = self.outbox.closed() => return None,
                message = incoming.next() => match message {
                    Some(Ok(Message::Text(text))) => {
                        if let Err(why) = self.receive(&text) {
                            return Some(why);
                        }
                    }
                    Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
                    Some(Ok(Message::Close(_))) | None => return None,
                    Some(Ok(_)) => return Some(Close::Protocol),
                    Some(Err(e)) => return is_too_big(&e).then_some(Close::TooBig),
                },
                // Agents get no pushes, so for them a closed channel means nothing.
                push = self.pushed.recv(), if self.caller == Caller::User => match push {
                    Some(push) => self.forward(push),
                    None => return Some(Close::TooSlow),
                },
                (at, answer) = first_answer(&mut self.pending) => {
                    let answered = self.pending.swap_remove(at);
                    if !answered.is_page {
                        // Rule 3.
                        for _ in 0..self.pushed.len() {
                            if let Ok(push) = self.pushed.try_recv() {
                                self.forward(push);
                            }
                        }
                    }
                    self.reply(answered.id, answer);
                }
                _ = check.tick() => if seen.at().elapsed() > heartbeat.dead {
                    return None;
                },
            }
        }
    }

    fn receive(&mut self, text: &Utf8Bytes) -> Result<(), Close> {
        let Call { id, request } = match serde_json::from_str(text) {
            Ok(call) => call,
            Err(error) => {
                #[derive(Deserialize)]
                struct Id {
                    id: u64,
                }
                let Id { id } = serde_json::from_str(text).map_err(|_| Close::Protocol)?;
                let code = if error.to_string().starts_with("unknown variant") {
                    ErrorCode::Unsupported
                } else {
                    ErrorCode::Invalid
                };
                let message = format!("This daemon does not understand the request: {error}");
                self.reply(id, Err(Failure::new(code, message)));
                return Ok(());
            }
        };
        let is_tool = matches!(request, Request::Tool(_));
        if is_tool != matches!(self.caller, Caller::Agent(_)) {
            let message = if is_tool {
                "Only an agent can use its tools."
            } else {
                "Agents can only use their tools."
            };
            self.reply(id, Err(Failure::new(ErrorCode::Forbidden, message)));
        } else if let Some(answer) = self.server.own_request(self.conn, &request) {
            self.reply(id, answer);
        } else if self.pending.len() == MAX_CALLS {
            let message = "Too many requests are running. Wait for some to finish.";
            self.reply(id, Err(Failure::new(ErrorCode::Conflict, message)));
        } else {
            let is_page = matches!(
                request,
                Request::OpenThread { .. } | Request::OlderItems { .. } | Request::JobOutput { .. }
            );
            let answer = self.server.daemon.call(self.conn, self.caller, request);
            self.pending.push(Pending {
                id,
                is_page,
                answer,
            });
        }
        Ok(())
    }

    fn forward(&mut self, push: Push) {
        // Rule 2: an answer sent before this push is visible by now.
        let mut pages = vec![];
        self.pending.retain_mut(|p| {
            if !p.is_page {
                return true;
            }
            let answer = match p.answer.try_recv() {
                Ok(answer) => answer,
                Err(oneshot::error::TryRecvError::Empty) => return true,
                Err(oneshot::error::TryRecvError::Closed) => Err(unanswered()),
            };
            pages.push((p.id, answer));
            false
        });
        for (id, answer) in pages {
            self.reply(id, answer);
        }

        let is_sample = matches!(push, Push::Sample { .. });
        let frame = encode(&Frame::Push(push));
        if is_sample {
            self.outbox.push_sample(frame);
        } else if frame.len() <= MAX_FRAME {
            self.outbox.push(frame);
        } else {
            // Closing instead would not help: the client would come back for it.
            tracing::error!(bytes = frame.len(), "a push is too large to send");
        }
    }

    fn reply(&self, id: u64, result: Answer) {
        let mut frame = encode(&Frame::Reply(Reply { id, result }));
        if frame.len() > MAX_FRAME {
            let failure = Failure::new(ErrorCode::Failed, "The answer is too large to send.");
            frame = encode(&Frame::Reply(Reply {
                id,
                result: Err(failure),
            }));
        }
        self.outbox.push(frame);
    }
}

/// Waits for any pending request to be answered, or forever if there is none.
async fn first_answer(pending: &mut [Pending]) -> (usize, Answer) {
    poll_fn(|cx| {
        for (at, p) in pending.iter_mut().enumerate() {
            if let Poll::Ready(answer) = Pin::new(&mut p.answer).poll(cx) {
                return Poll::Ready((at, answer.unwrap_or_else(|_| Err(unanswered()))));
            }
        }
        Poll::Pending
    })
    .await
}

fn unanswered() -> Failure {
    Failure::new(
        ErrorCode::OutcomeUnknown,
        "The daemon stopped before it finished this.",
    )
}

fn is_too_big(error: &tungstenite::Error) -> bool {
    matches!(error, tungstenite::Error::Capacity(_))
}

fn encode(value: &impl serde::Serialize) -> String {
    serde_json::to_string(value).expect("protocol types have string keys and cannot fail")
}
