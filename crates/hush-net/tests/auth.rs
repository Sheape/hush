//! Who gets in, and what they may do.

mod common;

use common::*;
use futures_util::{SinkExt, StreamExt};
use hush_net::{
    Endpoint, MAX_FRAME, MAX_GREETING, PairingUrl,
    client::{Connection, Credential, Status, pair},
    server::{Limits, Server},
};
use hush_protocol::*;
use std::{net::SocketAddr, sync::Arc, time::Duration};
use tokio::net::TcpStream;
use tokio_tungstenite::{
    WebSocketStream, client_async,
    tungstenite::{
        self, Message, client::IntoClientRequest, http::StatusCode,
        protocol::frame::coding::CloseCode,
    },
};

async fn refused(endpoint: Endpoint, credential: Credential) -> String {
    let connection = Connection::open(options(endpoint, credential));
    let settled = |s: &Status| !matches!(s, Status::Connecting);
    match status(&connection, settled).await {
        Status::Unauthorized { message } => message,
        other => panic!("{other:?}"),
    }
}

async fn pairing_error(addr: SocketAddr, code: &str) -> Failure {
    match pair(&tcp(addr), code, "a guesser").await {
        Ok(_) => panic!("`{code}` was accepted"),
        Err(failure) => failure,
    }
}

async fn devices(connection: &Connection) -> Vec<Device> {
    match connection.call(Request::ListDevices).await.unwrap() {
        Response::Devices { devices } => devices,
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn a_paired_device_stays_paired_until_revoked() {
    let f = Fixture::new().await;
    let local = f.connect().await;

    let Response::PairingCode { code, url, .. } =
        local.call(Request::CreatePairingCode).await.unwrap()
    else {
        panic!()
    };
    let link: PairingUrl = url.parse().unwrap();
    assert_eq!(link.endpoint(), tcp(f.tcp));
    // As someone might type it.
    let typed = link.code.to_lowercase().replace('-', " ");
    let paired = pair(&link.endpoint(), &typed, "Pixel\u{1b}[2J")
        .await
        .unwrap();
    assert_eq!(paired.machine, f.config.machine);
    assert!(pairing_error(f.tcp, &code).await.code == ErrorCode::Unauthorized);

    let stored = std::fs::read_to_string(&f.config.devices).unwrap();
    assert!(
        !stored.contains(&paired.token),
        "the token itself is on disk"
    );

    // A daemon that starts later still knows the device.
    let restarted = Server::new(f.config.clone(), Arc::new(f.hub.clone())).unwrap();
    let addr = restarted
        .listen_tcp("127.0.0.1:0".parse().unwrap())
        .await
        .unwrap();
    let credential = Credential::Device(paired.token);
    let elsewhere = Connection::open(options(tcp(addr), credential.clone()));
    online(&elsewhere).await;
    drop(elsewhere);

    let phone = Connection::open(options(tcp(f.tcp), credential));
    online(&phone).await;
    let listed = devices(&local).await;
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].name, "Pixel[2J");
    assert!(listed[0].connected && listed[0].last_seen.is_some());

    // Revoking ends its connection at once, and it can still hear that it worked.
    let device = listed[0].id.clone();
    let revoke = Request::RevokeDevice { device };
    assert_eq!(phone.call(revoke).await, Ok(Response::Done));
    status(&phone, |s| matches!(s, Status::Unauthorized { .. })).await;
    assert!(devices(&local).await.is_empty());
}

/// Closing a TCP connection that has something unread throws away what the other side has
/// not read yet, such as this answer.
#[tokio::test(flavor = "multi_thread")]
async fn a_busy_device_hears_that_it_revoked_itself() {
    let f = Fixture::new().await;
    let local = f.connect().await;
    for round in 0..50 {
        let paired = pair(&tcp(f.tcp), &f.code(), "Pixel").await.unwrap();
        let credential = Credential::Device(paired.token);
        let phone = Connection::open(options(tcp(f.tcp), credential));
        online(&phone).await;
        let device = devices(&local).await.remove(0).id;
        let more = async {
            let revoke = match round % 2 {
                0 => Request::RevokeDevice { device },
                _ => Request::Unpair,
            };
            tokio::join!(biased; phone.call(revoke), async {
                let calls = (0..100).map(|_| phone.call(Request::ListDevices));
                futures_util::future::join_all(calls).await
            })
        };
        assert_eq!(more.await.0, Ok(Response::Done), "round {round}");
        assert!(devices(&local).await.is_empty());
    }
    let failure = local.call(Request::Unpair).await.unwrap_err();
    assert_eq!(failure.code, ErrorCode::Invalid);
}

#[tokio::test]
async fn a_revoked_device_cannot_come_back_with_a_code_it_kept() {
    let f = Fixture::new().await;
    let paired = pair(&tcp(f.tcp), &f.code(), "Pixel").await.unwrap();
    let phone = Connection::open(options(tcp(f.tcp), Credential::Device(paired.token)));
    online(&phone).await;
    let Ok(Response::PairingCode { code, .. }) = phone.call(Request::CreatePairingCode).await
    else {
        panic!()
    };
    let local = f.connect().await;
    let device = devices(&local).await.remove(0).id;
    let revoke = Request::RevokeDevice { device };
    local.call(revoke).await.unwrap();
    let failure = pairing_error(f.tcp, &code).await;
    assert_eq!(failure.code, ErrorCode::Unauthorized);
}

/// Whoever hangs up at once or never says a word must not keep the others out.
#[tokio::test]
async fn strangers_cannot_keep_a_paired_device_out() {
    let f = Fixture::new().await;
    // So that the strangers have one address and the device another.
    let Ok(both) = f.server.listen_tcp_exposed("[::]:0".parse().unwrap()).await else {
        return; // No IPv6 here.
    };
    let paired = pair(&tcp(f.tcp), &f.code(), "Pixel").await.unwrap();
    for _ in 0..100 {
        // Closed with a reset.
        let stream = TcpStream::connect(("127.0.0.1", both.port()))
            .await
            .unwrap();
        stream.set_zero_linger().unwrap();
    }
    let mut silent = vec![];
    for _ in 0..100 {
        // Those that are turned away may hear of it here already.
        silent.extend(TcpStream::connect(("127.0.0.1", both.port())).await);
    }
    let before = std::time::Instant::now();
    let credential = Credential::Device(paired.token);
    let device = SocketAddr::new(std::net::Ipv6Addr::LOCALHOST.into(), both.port());
    let phone = Connection::open(options(tcp(device), credential));
    online(&phone).await;
    assert!(before.elapsed() < Duration::from_secs(5));
}

#[tokio::test]
async fn wrong_credentials_are_refused() {
    let f = Fixture::new().await;
    let message = refused(tcp(f.tcp), Credential::Local).await;
    assert!(message.contains("hush pair"), "{message}");
    for endpoint in [tcp(f.tcp), f.unix()] {
        for token in ["", AGENT_TOKEN, &"0".repeat(64)] {
            refused(endpoint.clone(), Credential::Device(token.into())).await;
        }
        refused(endpoint, Credential::Agent("nobody's".into())).await;
    }
    // Agents run on the daemon's own machine.
    refused(tcp(f.tcp), Credential::Agent(AGENT_TOKEN.into())).await;
    assert_eq!(f.hub.run(|hub| hub.clients()).await, 0);
}

#[tokio::test]
async fn pairing_codes_expire() {
    let f = Fixture::with(Limits {
        pairing_code: Duration::from_millis(50),
        ..quick()
    })
    .await;
    let code = f.code();
    tokio::time::sleep(Duration::from_millis(60)).await;
    let failure = pairing_error(f.tcp, &code).await;
    assert_eq!(failure.code, ErrorCode::Unauthorized);
}

#[tokio::test]
async fn guessing_pairing_codes_is_stopped_before_it_gets_anywhere() {
    let f = Fixture::new().await;
    let code = f.code();
    for guess in 0..5 {
        pairing_error(f.tcp, &format!("AAAA-AAA{guess}")).await;
    }
    // Not even the right code tells a guesser anything now.
    let failure = pairing_error(f.tcp, &code).await;
    assert!(failure.message.contains("Too many"), "{failure}");
    // It is still good for someone else.
    pair(&f.unix(), &code, "not the guesser").await.unwrap();
}

#[tokio::test]
async fn agents_can_only_use_their_tools_and_others_cannot() {
    let f = Fixture::new().await;
    let agent = Connection::open(options(f.unix(), Credential::Agent(AGENT_TOKEN.into())));
    let tool = || Request::Tool(AgentTool::ListAgents);
    assert!(matches!(
        agent.call(tool()).await,
        Ok(Response::Tool { .. })
    ));
    for request in [
        Request::ListDevices,
        Request::CreatePairingCode,
        Request::DiscoverMachines,
    ] {
        let failure = agent.call(request).await.unwrap_err();
        assert_eq!(failure.code, ErrorCode::Forbidden);
    }
    assert!(agent.view().state.threads.is_empty());

    let user = f.connect().await;
    let failure = user.call(tool()).await.unwrap_err();
    assert_eq!(failure.code, ErrorCode::Forbidden);
}

// Below the client ------------------------------------------------------------------

type Raw = WebSocketStream<TcpStream>;

async fn raw(addr: SocketAddr) -> Raw {
    let stream = TcpStream::connect(addr).await.unwrap();
    client_async("ws://localhost/", stream).await.unwrap().0
}

async fn send_hello(socket: &mut Raw, credential: Credential) -> Greeting {
    let hello = Hello {
        protocol: PROTOCOL,
        client: "raw".into(),
        auth: credential.into(),
        resume: None,
        ping_secs: 0,
    };
    let text = serde_json::to_string(&hello).unwrap();
    socket.send(Message::text(text)).await.unwrap();
    next_as(socket).await
}

async fn next_as<T: serde::de::DeserializeOwned>(socket: &mut Raw) -> T {
    loop {
        if let Message::Text(text) = socket.next().await.unwrap().unwrap() {
            return serde_json::from_str(&text).unwrap();
        }
    }
}

/// Whether the daemon hung up, saying "too big" if the message got through before
/// the reset that follows.
async fn hung_up(socket: &mut Raw) -> bool {
    loop {
        match socket.next().await {
            Some(Ok(Message::Close(Some(close)))) => return close.code == CloseCode::Size,
            Some(Ok(_)) => {}
            Some(Err(_)) | None => return true,
        }
    }
}

/// The start of a frame that claims `len` bytes and never sends them.
async fn announce(socket: &mut Raw, len: usize) {
    use tokio::io::AsyncWriteExt;
    let mut header = vec![0x81, 0x80 | 127];
    header.extend((len as u64).to_be_bytes());
    header.extend([0; 4]);
    socket.get_mut().write_all(&header).await.unwrap();
}

#[tokio::test]
async fn a_frame_is_refused_by_its_announced_size() {
    // Long enough that only the size can be the reason to hang up.
    let mut limits = quick();
    limits.heartbeat.dead = Duration::from_secs(60);
    limits.greeting = Duration::from_secs(60);
    let f = Fixture::with(limits).await;
    let token = f.device().await;
    let wait = Duration::from_secs(20);

    let mut stranger = raw(f.tcp).await;
    announce(&mut stranger, MAX_GREETING + 1).await;
    assert!(
        tokio::time::timeout(wait, hung_up(&mut stranger))
            .await
            .unwrap()
    );

    let mut device = raw(f.tcp).await;
    let greeting = send_hello(&mut device, token).await;
    assert!(matches!(greeting, Greeting::Welcome(_)));
    // More than a stranger may send is fine now.
    let request = Request::Search {
        text: "x".repeat(2 * MAX_GREETING),
    };
    let call = serde_json::to_string(&Call { id: 7, request }).unwrap();
    device.send(Message::text(call)).await.unwrap();
    let Frame::Reply(reply) = next_as(&mut device).await else {
        panic!()
    };
    assert_eq!((reply.id, reply.result), (7, Ok(Response::Done)));
    announce(&mut device, MAX_FRAME + 1).await;
    assert!(
        tokio::time::timeout(wait, hung_up(&mut device))
            .await
            .unwrap()
    );
}

#[tokio::test]
async fn web_pages_cannot_connect() {
    let f = Fixture::new().await;
    for origin in ["http://localhost:3000", "https://example.com", "null"] {
        let mut request = "ws://localhost/".into_client_request().unwrap();
        request
            .headers_mut()
            .insert("Origin", origin.parse().unwrap());
        let stream = TcpStream::connect(f.tcp).await.unwrap();
        match client_async(request, stream).await {
            Err(tungstenite::Error::Http(response)) => {
                assert_eq!(response.status(), StatusCode::FORBIDDEN);
            }
            other => panic!("{origin}: {other:?}"),
        }
    }
}

#[tokio::test]
async fn other_versions_get_an_answer_they_can_show() {
    let f = Fixture::new().await;
    // A protocol whose greeting this daemon cannot even parse.
    let mut socket = raw(f.tcp).await;
    let hello = r#"{"protocol": 99, "auth": "telepathy"}"#;
    socket.send(Message::text(hello)).await.unwrap();
    let Greeting::Refused { code, message } = next_as(&mut socket).await else {
        panic!()
    };
    assert_eq!(code, ErrorCode::Unsupported);
    assert!(message.contains("Update the hush daemon"), "{message}");

    // A request from the future does not cost the connection.
    let mut socket = raw(f.tcp).await;
    send_hello(&mut socket, f.device().await).await;
    let call = r#"{"id": 3, "request": {"do": "make_coffee", "cups": 2}}"#;
    socket.send(Message::text(call)).await.unwrap();
    let Frame::Reply(reply) = next_as(&mut socket).await else {
        panic!()
    };
    assert_eq!(reply.id, 3);
    assert_eq!(reply.result.unwrap_err().code, ErrorCode::Unsupported);
}
