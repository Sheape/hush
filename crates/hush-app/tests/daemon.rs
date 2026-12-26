//! The app's fleet model against real servers, over a socket and over TCP.

#[path = "../../hush-net/tests/common/mod.rs"]
mod common;

use common::{Fixture, tcp, text_event};
use gpui_kit::{App, TestAppContext};
use hush_app::{
    fleet::{self, DaemonId, FleetExt as _, Secrets, Status},
    prefs::Prefs,
};
use hush_core::{
    event::Event,
    ids::{ItemId, ThreadId},
    transcript::ItemBody,
};
use hush_protocol::{ErrorCode, Request};
use std::{
    path::Path,
    time::{Duration, Instant},
};
use tokio::runtime::Runtime;

fn start(server: &Fixture, dir: &Path, cx: &mut TestAppContext) {
    // Real threads wake these tests, so the deterministic executor may park.
    cx.executor().allow_parking();
    let prefs = Prefs::load(dir.join("app.json"));
    let secrets = Secrets::File(dir.join("tokens.json"));
    cx.update(|cx| {
        hush_app::init(prefs, cx);
        fleet::connect(server.socket(), secrets, cx);
    });
}

fn until(cx: &mut TestAppContext, what: &str, holds: impl Fn(&App) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        // GPUI's timers are fake here, the network's are real.
        cx.executor().advance_clock(Duration::from_millis(20));
        cx.run_until_parked();
        if cx.update(|cx| holds(cx)) {
            return;
        }
        assert!(Instant::now() < deadline, "never: {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn rename(thread: ThreadId, title: &str) -> Request {
    Request::UpdateThread {
        thread,
        title: Some(title.into()),
        archived: None,
        links: None,
    }
}

#[gpui_kit::test]
async fn a_thread_asked_for_before_the_connection_streams(cx: &mut TestAppContext) {
    let tokio = Runtime::new().unwrap();
    let server = tokio.block_on(Fixture::new());
    let dir = tempfile::tempdir().unwrap();
    start(&server, dir.path(), cx);
    let thread = server.thread;
    let watching = cx.update(|cx| {
        assert!(
            cx.fleet().thread(thread).is_none(),
            "nothing has arrived yet"
        );
        cx.watch_thread(thread)
    });

    let item = ItemId::new();
    server
        .hub
        .commit(vec![text_event(thread, item, "One", true)]);
    server.hub.commit(vec![Event::ItemDelta {
        item,
        thread,
        offset: 3,
        text: " two".into(),
    }]);
    until(cx, "the text arrives", |cx| {
        let fleet = cx.fleet();
        let last = fleet.transcript(thread).and_then(|t| t.items.last());
        last.is_some_and(|i| matches!(&i.body, ItemBody::Text { text } if text == "One two"))
    });
    drop(watching);

    cx.update(|cx| cx.send(DaemonId::LOCAL, rename(thread, "Renamed")));
    until(cx, "the new title comes back", |cx| {
        cx.fleet()
            .thread(thread)
            .is_some_and(|t| t.title == "Renamed")
    });

    let gone = cx.update(|cx| cx.call(DaemonId::LOCAL, rename(ThreadId::new(), "")));
    let failure = gone.await.unwrap_err();
    assert_eq!(failure.code, ErrorCode::NotFound);
}

#[gpui_kit::test]
async fn a_paired_daemon_is_remembered_until_forgotten(cx: &mut TestAppContext) {
    let tokio = Runtime::new().unwrap();
    let (server, other) = tokio.block_on(async { (Fixture::new().await, Fixture::new().await) });
    let dir = tempfile::tempdir().unwrap();
    start(&server, dir.path(), cx);

    let wrong = cx.update(|cx| {
        cx.daemons()
            .update(cx, |d, cx| d.pair(tcp(other.tcp), "WRONG-CODE".into(), cx))
    });
    let failure = wrong.await.unwrap_err();
    assert_eq!(failure.code, ErrorCode::Unauthorized);

    let code = other.code();
    let paired = cx.update(|cx| {
        cx.daemons()
            .update(cx, |d, cx| d.pair(tcp(other.tcp), code, cx))
    });
    paired.await.unwrap();
    let both = |cx: &App| {
        let fleet = cx.fleet();
        fleet.thread(server.thread).is_some() && fleet.thread(other.thread).is_some()
    };
    until(cx, "threads of both show", both);

    // As after a restart: the token comes from the file.
    start(&server, dir.path(), cx);
    until(cx, "both connect again", both);
    let id = cx.update(|cx| cx.fleet().thread(other.thread).unwrap().daemon);
    cx.update(|cx| cx.daemons().update(cx, |d, cx| d.forget(id, cx)));
    cx.update(|cx| {
        assert!(cx.fleet().thread(other.thread).is_none());
        assert!(cx.fleet().thread(server.thread).is_some());
    });

    let tokens = dir.path().join("tokens.json");
    until(cx, "its token is deleted", |_| {
        !std::fs::read_to_string(&tokens)
            .unwrap()
            .contains(&other.config.machine.to_string())
    });
    until(cx, "the other no longer lets it in", |_| {
        let known = std::fs::read(&other.config.devices).unwrap();
        let known: serde_json::Value = serde_json::from_slice(&known).unwrap();
        known["devices"] == serde_json::json!([])
    });
    start(&server, dir.path(), cx);
    until(cx, "the first connects", |cx| {
        cx.fleet().thread(server.thread).is_some()
    });
    cx.update(|cx| {
        let daemons = cx.daemons();
        let list = daemons.read(cx).list();
        assert_eq!(list.len(), 1);
        assert!(matches!(list[0].status(), Status::Online { .. }));
    });
}
