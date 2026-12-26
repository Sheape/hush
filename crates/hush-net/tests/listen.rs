//! Where a daemon listens.

mod common;

use common::*;
use hush_net::{
    client::Status,
    server::{Error, Server},
};
use hush_protocol::Request;
use std::{
    fs,
    os::unix::{fs::PermissionsExt, net::UnixListener},
    sync::Arc,
};

fn second(f: &Fixture) -> Server {
    Server::new(f.config.clone(), Arc::new(f.hub.clone())).unwrap()
}

fn mode(path: impl AsRef<std::path::Path>) -> u32 {
    fs::metadata(path).unwrap().permissions().mode() & 0o777
}

#[tokio::test]
async fn one_daemon_at_a_time_owns_the_socket() {
    let f = Fixture::new().await;
    assert_eq!(mode(f.socket()), 0o600);
    assert_eq!(mode(f.socket().parent().unwrap()), 0o700);
    let client = f.connect().await;

    let other = second(&f);
    let error = other.listen_unix(f.socket()).await.unwrap_err();
    assert!(matches!(error, Error::AlreadyRunning(_)), "{error}");
    // The attempt did not disturb the first.
    client.call(Request::ListDevices).await.unwrap();

    f.server.shutdown().await;
    assert!(!f.socket().exists());
    other.listen_unix(f.socket()).await.unwrap();
    // The client notices the change by itself.
    let calling = client.call(Request::ListDevices).await;
    if calling.is_err() {
        status(&client, |s| matches!(s, Status::Online { .. })).await;
    }
}

#[tokio::test]
async fn a_socket_left_by_a_crash_is_replaced_but_nothing_else_is() {
    let f = Fixture::new().await;
    let path = f.dir.path().join("run/other.sock");
    drop(UnixListener::bind(&path).unwrap());
    assert!(path.exists());
    second(&f).listen_unix(&path).await.unwrap();

    let file = f.dir.path().join("run/notes.txt");
    fs::write(&file, "keep me").unwrap();
    let error = second(&f).listen_unix(&file).await.unwrap_err();
    assert!(matches!(error, Error::NotASocket(_)), "{error}");
    assert_eq!(fs::read(&file).unwrap(), b"keep me");

    let open = f.dir.path().join("open");
    fs::create_dir(&open).unwrap();
    fs::set_permissions(&open, fs::Permissions::from_mode(0o755)).unwrap();
    let error = second(&f)
        .listen_unix(open.join("hush.sock"))
        .await
        .unwrap_err();
    assert!(matches!(error, Error::NotPrivate(_)), "{error}");

    let long = f.dir.path().join("deep".repeat(30));
    let error = second(&f)
        .listen_unix(long.join("hush.sock"))
        .await
        .unwrap_err();
    assert!(error.to_string().contains("HUSH_SOCKET"), "{error}");
    assert!(!long.exists());
}

#[tokio::test]
async fn exposed_addresses_need_to_be_asked_for() {
    let f = Fixture::new().await;
    for addr in ["0.0.0.0:0", "[::]:0", "8.8.8.8:0", "[::ffff:0.0.0.0]:0"] {
        let addr = addr.parse().unwrap();
        let error = f.server.listen_tcp(addr).await.unwrap_err();
        assert!(matches!(error, Error::Exposed(_)), "{addr}: {error}");
    }
    let everywhere = "0.0.0.0:0".parse().unwrap();
    f.server.listen_tcp_exposed(everywhere).await.unwrap();
}
