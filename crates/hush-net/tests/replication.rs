//! That a client shows what the daemon has, whatever happens in between.

mod common;

use common::*;
use hush_core::{event::Event, ids::*, time::Timestamp};
use hush_net::{
    Heartbeat,
    client::{Connection, Status, Topic, Watch},
    server::Limits,
};
use hush_protocol::*;
use proptest::{collection::vec, prelude::*};
use std::{collections::BTreeMap, time::Duration};

/// Something that happens while a client is connected, or trying to be.
#[derive(Debug, Clone)]
enum Step {
    /// Several commits in a row, as when agents stream.
    Commit(Vec<Change>),
    Watch(usize),
    Unwatch(usize),
    LoadOlder(usize),
    /// The next page read is followed at once by this many new items.
    Busy(usize),
    /// Delete a thread and go on in a new one.
    Delete(usize),
    /// Change something through the client, which may or may not succeed.
    Rename(usize),
    /// The network fails after this many bytes.
    Cut(usize),
    /// The daemon decides the client is too slow.
    Drop,
    Wake,
    /// The UI reads for this long.
    HoldView(u64),
    Sleep(u64),
    /// Wait until the client is connected and shows what it watches.
    Settle,
}

#[derive(Debug, Clone)]
enum Change {
    NewItem(usize, String),
    /// Append to one of the latest items.
    Append(usize, usize, String),
    /// Replace any item, however old.
    Replace(usize, usize, String),
    Title(usize, String),
}

const THREADS: usize = 3;

fn change() -> impl Strategy<Value = Change> {
    let text = || "[a-zé]{0,6}";
    prop_oneof![
        6 => (0..THREADS, text()).prop_map(|(t, s)| Change::NewItem(t, s)),
        8 => (0..THREADS, 0..3usize, text()).prop_map(|(t, i, s)| Change::Append(t, i, s)),
        3 => (0..THREADS, any::<usize>(), text()).prop_map(|(t, i, s)| Change::Replace(t, i, s)),
        2 => (0..THREADS, text()).prop_map(|(t, s)| Change::Title(t, s)),
    ]
}

fn step() -> impl Strategy<Value = Step> {
    prop_oneof![
        10 => vec(change(), 1..12).prop_map(Step::Commit),
        3 => (0..THREADS).prop_map(Step::Watch),
        1 => (0..THREADS).prop_map(Step::Unwatch),
        3 => (0..THREADS).prop_map(Step::LoadOlder),
        2 => (1..4usize).prop_map(Step::Busy),
        1 => (0..THREADS).prop_map(Step::Delete),
        2 => (0..THREADS).prop_map(Step::Rename),
        2 => (0..3000usize).prop_map(Step::Cut),
        1 => Just(Step::Drop),
        1 => Just(Step::Wake),
        1 => (0..4u64).prop_map(Step::HoldView),
        5 => (0..12u64).prop_map(Step::Sleep),
        3 => Just(Step::Settle),
    ]
}

/// Turns [`Change`]s into events that fit the store.
struct Writer {
    threads: Vec<ThreadId>,
    items: Vec<Vec<(ItemId, String)>>,
}

impl Writer {
    fn events(&mut self, change: Change) -> Vec<Event> {
        match change {
            Change::NewItem(t, text) => {
                let id = ItemId::new();
                self.items[t].push((id, text.clone()));
                vec![text_event(self.threads[t], id, &text, true)]
            }
            Change::Append(t, back, text) => {
                let Some(at) = self.items[t].len().checked_sub(back + 1) else {
                    return vec![];
                };
                let (item, whole) = &mut self.items[t][at];
                let offset = whole.len() as u64;
                whole.push_str(&text);
                vec![Event::ItemDelta {
                    item: *item,
                    thread: self.threads[t],
                    offset,
                    text,
                }]
            }
            Change::Replace(t, at, text) => {
                if self.items[t].is_empty() {
                    return vec![];
                }
                let at = at % self.items[t].len();
                self.items[t][at].1.clone_from(&text);
                vec![text_event(
                    self.threads[t],
                    self.items[t][at].0,
                    &text,
                    false,
                )]
            }
            Change::Title(t, title) => vec![thread_event(self.threads[t], &title)],
        }
    }
}

async fn converges(history: usize, steps: Vec<Step>) {
    let f = Fixture::new().await;
    let proxy = Proxy::new(f.tcp).await;
    let mut writer = Writer {
        threads: vec![f.thread, ThreadId::new(), ThreadId::new()],
        items: vec![vec![]; THREADS],
    };
    let titled = writer.threads.iter().map(|t| thread_event(*t, "new"));
    f.hub.commit(titled.collect());
    for n in 0..history * THREADS {
        let events = writer.events(Change::NewItem(n % THREADS, n.to_string()));
        f.hub.commit(events);
    }

    let client = Connection::open(options(tcp(proxy.addr), f.device().await));
    let mut watches: BTreeMap<ThreadId, Watch> = BTreeMap::new();
    let mut calls = tokio::task::JoinSet::new();
    for step in steps {
        match step {
            Step::Commit(changes) => {
                for change in changes {
                    let events = writer.events(change);
                    f.hub.commit(events);
                }
            }
            Step::Watch(t) => {
                let thread = writer.threads[t];
                watches.insert(thread, client.watch_thread(thread));
            }
            Step::Unwatch(t) => drop(watches.remove(&writer.threads[t])),
            Step::LoadOlder(t) => {
                let (client, thread) = (client.clone(), writer.threads[t]);
                calls.spawn(async move { drop(client.load_older(thread).await) });
            }
            Step::Busy(items) => f.hub.post(move |hub| hub.after_page = items),
            Step::Delete(t) => {
                let thread = std::mem::replace(&mut writer.threads[t], ThreadId::new());
                writer.items[t].clear();
                let again = thread_event(writer.threads[t], "again");
                f.hub.commit(vec![Event::ThreadDeleted { thread }, again]);
            }
            Step::Rename(t) => {
                let (client, thread) = (client.clone(), writer.threads[t]);
                let title = format!("renamed {}", calls.len());
                calls.spawn(async move {
                    let request = Request::UpdateThread {
                        thread,
                        title: Some(title.clone()),
                        archived: None,
                        links: None,
                    };
                    match client.call(request).await {
                        Ok(_) => {}
                        Err(e) => assert!(
                            matches!(
                                e.code,
                                ErrorCode::Offline
                                    | ErrorCode::OutcomeUnknown
                                    | ErrorCode::NotFound
                            ),
                            "{e:?}"
                        ),
                    }
                });
            }
            Step::Cut(bytes) => proxy.cut_after(bytes),
            Step::Drop => f.hub.post(Hub::drop_clients),
            Step::Wake => client.wake(),
            Step::HoldView(ms) => {
                let view = client.view();
                std::thread::sleep(Duration::from_millis(ms));
                drop(view);
            }
            Step::Settle => {
                let watched: Vec<ThreadId> = watches.keys().copied().collect();
                eventually(async || f.in_sync(&client, &watched).await).await;
            }
            Step::Sleep(ms) => tokio::time::sleep(Duration::from_millis(ms)).await,
        }
    }

    f.hub.post(|hub| hub.after_page = 0);
    let watched: Vec<ThreadId> = watches.keys().copied().collect();
    eventually(async || f.in_sync(&client, &watched).await).await;
    while let Some(call) = calls.join_next().await {
        call.unwrap();
    }
    // Scrolled back to the start, a transcript is all there.
    for thread in watched {
        if !writer.threads.contains(&thread) {
            continue;
        }
        let all = f.hub.run(move |hub| hub.transcript(thread)).await;
        eventually(async || {
            while !client.load_older(thread).await.map_err(|e| e.message)? {}
            // A late cut may have the client load it all over again.
            match client.view().state.transcripts.get(&thread) {
                Some(shown) if shown.items == all => Ok(()),
                shown => Err(format!("{shown:#?}\nis not\n{all:#?}")),
            }
        })
        .await;
    }
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 64, max_shrink_iters: 12, failure_persistence: None, ..ProptestConfig::default() })]

    /// Events, scrolling, drops at any byte and reconnects in any order: in the end
    /// the client shows what the daemon has.
    #[test]
    fn a_client_always_converges(history in 0..20usize, steps in vec(step(), 1..60)) {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap()
            .block_on(converges(history, steps));
    }
}

#[tokio::test]
async fn an_answer_never_arrives_before_what_it_caused() {
    let f = Fixture::new().await;
    let noise = {
        let (hub, thread) = (f.hub.clone(), ThreadId::new());
        tokio::spawn(async move {
            for n in 0..u64::MAX {
                // Waits for its turn: otherwise it would fill the hub's inbox faster
                // than the hub works it off, and every call would wait behind that.
                let event = thread_event(thread, &n.to_string());
                hub.run(|hub| hub.commit(vec![event])).await;
            }
        })
    };
    let client = f.connect().await;
    for n in 0..300 {
        let title = format!("title {n}");
        let request = Request::UpdateThread {
            thread: f.thread,
            title: Some(title.clone()),
            archived: None,
            links: None,
        };
        client.call(request).await.unwrap();
        assert_eq!(client.view().state.threads[&f.thread].title, title);
    }
    noise.abort();

    // And requests are handled in the order they were made.
    let titles = (0..50).map(|n| n.to_string());
    let calls = titles.clone().map(|title| {
        client.call(Request::UpdateThread {
            thread: f.thread,
            title: Some(title),
            archived: None,
            links: None,
        })
    });
    futures_util::future::join_all(calls).await;
    let seen = f.hub.run(|hub| hub.titles.split_off(300)).await;
    assert!(seen.into_iter().eq(titles));
}

#[tokio::test]
async fn a_short_absence_is_caught_up_and_a_long_one_starts_afresh() {
    let f = Fixture::new().await;
    let proxy = Proxy::new(f.tcp).await;
    let client = Connection::open(options(tcp(proxy.addr), f.device().await));
    online(&client).await;

    for (missed, fresh) in [(20, false), (hush_store::LOG_KEEP * 2, true)] {
        proxy.set(Net::Down);
        status(&client, |s| matches!(s, Status::Offline { .. })).await;
        let failure = client.call(Request::ListDevices).await.unwrap_err();
        assert_eq!(failure.code, ErrorCode::Offline);
        client.updates().take();
        let mut updates = client.updates();
        updates.take();

        let thread = f.thread;
        let title = |n| thread_event(thread, &format!("{missed} {n}"));
        f.hub.commit((0..missed).map(title).collect());
        proxy.set(Net::Up);
        client.wake();
        eventually(async || f.in_sync(&client, &[]).await).await;
        assert_eq!(updates.take().iter().any(|t| t == Topic::Everything), fresh);
    }
}

#[tokio::test]
async fn a_call_cut_off_midway_says_the_outcome_is_unknown() {
    let f = Fixture::new().await;
    let proxy = Proxy::new(f.tcp).await;
    let client = Connection::open(options(tcp(proxy.addr), f.device().await));
    online(&client).await;

    // It got there, but nobody hears back.
    let (failure, ()) = tokio::join!(client.call(Request::RefreshLimits), async {
        tokio::time::sleep(Duration::from_millis(100)).await;
        proxy.cut_after(0);
    });
    assert_eq!(failure.unwrap_err().code, ErrorCode::OutcomeUnknown);

    online(&client).await;
    let slow = client.call_within(Duration::from_millis(50), Request::RefreshLimits);
    assert_eq!(slow.await.unwrap_err().code, ErrorCode::OutcomeUnknown);
    // Time running out does not cost the connection.
    client.call(Request::ListDevices).await.unwrap();
}

#[tokio::test]
async fn a_silent_network_is_noticed_by_both_ends() {
    let f = Fixture::new().await;
    let proxy = Proxy::new(f.tcp).await;
    let client = Connection::open(options(tcp(proxy.addr), f.device().await));
    online(&client).await;
    // Quiet for longer than it takes to be declared dead, but not dead.
    let quiet = tokio::time::sleep(quick().heartbeat.dead * 2);
    let mut statuses = client.watch_status();
    tokio::select! {
        () = quiet => {}
        _ = statuses.changed() => panic!("{:?}", client.status()),
    }

    proxy.set(Net::Silent);
    status(&client, |s| !matches!(s, Status::Online { .. })).await;
    eventually(async || match f.hub.run(|hub| hub.clients()).await {
        0 => Ok(()),
        n => Err(format!("{n} clients are still connected")),
    })
    .await;
    proxy.set(Net::Up);
    online(&client).await;
}

#[tokio::test]
async fn a_phone_can_ask_for_a_slower_heartbeat() {
    let f = Fixture::new().await;
    let proxy = Proxy::new(f.tcp).await;
    let mut options = options(tcp(proxy.addr), f.device().await);
    // Slower than the daemon would otherwise put up with.
    options.heartbeat = Heartbeat::every(quick().heartbeat.dead * 2);
    let client = Connection::open(options);
    online(&client).await;
    let mut statuses = client.watch_status();
    let before = proxy.reads();
    tokio::select! {
        () = tokio::time::sleep(quick().heartbeat.dead * 5) => {}
        _ = statuses.changed() => panic!("{:?}", client.status()),
    }
    // Two pings each way and their answers, and one round that was just under way.
    let reads = proxy.reads() - before;
    assert!(reads <= 12, "the network was used {reads} times");
    client.call(Request::ListDevices).await.unwrap();
}

#[tokio::test]
async fn a_client_that_stops_reading_is_cut_off_and_the_daemon_never_waits() {
    // Silence alone would take a minute to be noticed.
    let heartbeat = Heartbeat {
        dead: Duration::from_secs(60),
        ..quick().heartbeat
    };
    let f = Fixture::with(Limits {
        queue_bytes: 256 << 10,
        heartbeat,
        ..quick()
    })
    .await;
    let proxy = Proxy::new(f.tcp).await;
    let slow = Connection::open(options(tcp(proxy.addr), f.device().await));
    online(&slow).await;
    let healthy = f.connect().await;
    let _fleet = (healthy.watch_fleet(), slow.watch_fleet());
    eventually(async || f.in_sync(&slow, &[]).await).await;

    proxy.set(Net::Silent);
    // Samples alone never fill the queue, however many there are.
    let sample = |n: i64| Push::Sample {
        sample: serde_json::from_value(serde_json::json!({
            "machine": MachineId::from(uuid_of(1)), "at": n, "cores": vec![1.5; 200],
            "cpu_percent": 1.0, "load1": 1.0, "memory_used": 1, "memory_total": 2, "agents": [],
        }))
        .unwrap(),
    };
    for burst in 0..20 {
        let samples: Vec<Push> = (0..200).map(|n| sample(burst * 200 + n)).collect();
        f.hub
            .run(move |hub| samples.iter().for_each(|s| hub.push_sample(s)))
            .await;
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert_eq!(
        f.hub.run(|hub| hub.clients()).await,
        2,
        "samples cost the connection"
    );

    let long = "x".repeat(10_000);
    let mut n = 0;
    while f.hub.run(|hub| hub.clients()).await == 2 {
        n += 1;
        assert!(n < 20_000, "the slow client is still connected");
        f.hub
            .commit(vec![thread_event(f.thread, &format!("{n} {long}"))]);
    }

    eventually(async || f.in_sync(&healthy, &[]).await).await;
    proxy.set(Net::Up);
    eventually(async || f.in_sync(&slow, &[]).await).await;
}

fn uuid_of(n: u128) -> uuid::Uuid {
    uuid::Uuid::from_u128(n)
}

#[tokio::test]
async fn only_the_last_watch_closes_job_output() {
    let f = Fixture::new().await;
    let client = f.connect().await;
    let job = JobId::new();
    let first = client.follow_job(job);
    let mut second = client.follow_job(job);
    second.ready().await.unwrap();
    drop(first);
    // A subsequent call has reached the daemon, so any close has too.
    client.call(Request::GetManifest).await.unwrap();
    assert!(f.hub.run(move |hub| hub.following(job)).await);
    drop(second);
    client.call(Request::GetManifest).await.unwrap();
    assert!(!f.hub.run(move |hub| hub.following(job)).await);
    assert!(!client.view().logs.contains_key(&job));

    f.hub.post(move |hub| hub.print(job, "début\n"));
    let mut reopened = client.follow_job(job);
    reopened.ready().await.unwrap();
    assert_eq!(client.view().logs[&job].text, "début\n");
    assert!(f.hub.run(move |hub| hub.following(job)).await);
}

#[tokio::test]
async fn samples_and_job_output_continue_after_a_reconnect() {
    let f = Fixture::new().await;
    let client = f.connect().await;
    let job = JobId::new();
    f.hub.post(move |hub| hub.print(job, "début\n"));
    let mut following = client.follow_job(job);
    following.ready().await.unwrap();
    let mut fleet = client.watch_fleet();
    fleet.ready().await.unwrap();

    for n in 0..200 {
        f.hub
            .post(move |hub| hub.print(job, &format!("ligne {n}…\n")));
        if n % 40 == 0 {
            f.hub.run(Hub::drop_clients).await;
        }
    }
    eventually(async || {
        let log = f.hub.run(|hub| hub.log.clone()).await;
        match client.view().logs.get(&job) {
            Some(shown) if shown.text == log => Ok(()),
            shown => Err(format!("{shown:?}")),
        }
    })
    .await;

    let sample = Push::Sample {
        sample: hush_core::fleet::MachineSample {
            machine: f.config.machine,
            at: Timestamp(1),
            cores: vec![],
            cpu_percent: 1.0,
            load1: 1.0,
            memory_used: 1,
            memory_total: 2,
            agents: vec![],
        },
    };
    eventually(async || {
        let sample = sample.clone();
        f.hub.run(move |hub| hub.push_sample(&sample)).await;
        match client.view().samples.is_empty() {
            true => Err("no samples"),
            false => Ok(()),
        }
    })
    .await;
    drop((following, fleet));
    eventually(async || match client.view().logs.is_empty() {
        true => Ok(()),
        false => Err("the log is still kept"),
    })
    .await;
}
