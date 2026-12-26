//! What a phone does while nobody looks at it, against a whole daemon with pretend agents.

#[path = "../../hush-fleet/tests/support/fake_ssh.rs"]
mod fake_ssh;
mod support;

use gpui_kit::{App, TestAppContext};
use hush_android::link::{Device, Link, Notice};
use hush_app::{
    composer::everything_allowed,
    fleet::{self, FleetExt as _, Keeper as _, Paired},
    prefs::Prefs,
};
use hush_core::{
    agent::AgentSpec,
    harness::{HarnessKind, Permission},
    ids::{MachineId, RequestId, ThreadId},
    orchestration::Orchestration,
    transcript::ItemBody,
};
use hush_net::{
    Endpoint,
    client::{self, Connection, Credential, Options},
};
use hush_protocol::{Request, Response};
use proptest::prelude::*;
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{sync::oneshot, time::Instant};

/// Notifications and keys, as Android would hold them.
#[derive(Debug, Default)]
struct FakePhone(Mutex<Held>);

#[derive(Debug, Default)]
struct Held {
    tokens: BTreeMap<MachineId, String>,
    /// `None` for one that an earlier process put up.
    notices: BTreeMap<RequestId, Option<Notice>>,
    failed: Vec<RequestId>,
    says: Option<String>,
}

impl Device for FakePhone {
    fn name(&self) -> String {
        "a test".into()
    }
    fn token(&self, machine: MachineId) -> Result<String, String> {
        let token = self.0.lock().unwrap().tokens.get(&machine).cloned();
        token.ok_or_else(|| "none".into())
    }
    fn keep(&self, machine: MachineId, token: &str) -> Result<(), String> {
        self.0.lock().unwrap().tokens.insert(machine, token.into());
        Ok(())
    }
    fn forget(&self, machine: MachineId) -> Result<(), String> {
        self.0.lock().unwrap().tokens.remove(&machine);
        Ok(())
    }
    fn show(&self, notice: &Notice) {
        let notices = &mut self.0.lock().unwrap().notices;
        notices.insert(notice.request, Some(notice.clone()));
    }
    fn shown(&self, _: MachineId) -> Vec<RequestId> {
        self.0.lock().unwrap().notices.keys().copied().collect()
    }
    fn withdraw(&self, _: MachineId, request: RequestId) {
        self.0.lock().unwrap().notices.remove(&request);
    }
    fn failed(&self, _: MachineId, request: RequestId, _: &str) {
        self.0.lock().unwrap().failed.push(request);
    }
    fn say(&self, words: Option<&str>) {
        self.0.lock().unwrap().says = words.map(Into::into);
    }
}

impl FakePhone {
    fn notices(&self) -> Vec<Notice> {
        let held = self.0.lock().unwrap();
        held.notices.values().flatten().cloned().collect()
    }
    fn is_clear(&self) -> bool {
        self.0.lock().unwrap().notices.is_empty()
    }
}

struct World {
    dir: tempfile::TempDir,
    address: String,
    phone: Arc<FakePhone>,
    paired: Paired,
    /// Someone at a computer.
    desk: Connection,
    _stop: oneshot::Sender<()>,
}

async fn world() -> World {
    fake_ssh::seal();
    // The first folder on the sealed PATH belongs to the tests.
    let path = std::env::var_os("PATH").unwrap();
    support::pretend_installed(&std::env::split_paths(&path).next().unwrap());
    let dir = tempfile::Builder::new()
        .prefix("hush")
        .tempdir_in("/tmp")
        .unwrap();
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = port.local_addr().unwrap();
    drop(port);
    let (_stop, stopped) = oneshot::channel();
    let home = dir.path().to_owned();
    tokio::spawn(async move {
        let stop = async { drop(stopped.await) };
        support::serve(&home, address, stop).await.unwrap();
    });
    let socket = Endpoint::Unix(dir.path().join("run/hush.sock"));
    let desk = Connection::open(Options::new(socket, Credential::Local, "a desk"));
    let code = until("the daemon", async || {
        match desk.call(Request::CreatePairingCode).await {
            Ok(Response::PairingCode { code, .. }) => Some(code),
            _ => None,
        }
    });
    let code = code.await;
    let address = format!("ws://{address}");
    let paired = client::pair(&address.parse().unwrap(), &code, "a phone")
        .await
        .unwrap();
    let phone = Arc::new(FakePhone::default());
    let machine = paired.machine;
    phone.keep(machine, &paired.token).unwrap();
    World {
        paired: Paired {
            machine,
            address: address.clone(),
        },
        dir,
        address,
        phone,
        desk,
        _stop,
    }
}

impl World {
    /// The process, as Android starts it for the service.
    fn link(&self) -> &'static Arc<Link> {
        // It lives as long as the process, and its threads cannot be waited for in here.
        Box::leak(Box::new(Link::start(
            self.phone.clone(),
            vec![self.paired.clone()],
        )))
    }

    async fn thread(&self, prompt: &str) -> ThreadId {
        let path = self.dir.path().join("project");
        std::fs::create_dir_all(&path).unwrap();
        let project = Request::AddProject {
            path: path.display().to_string(),
            name: Some("shells".into()),
            trusted: true,
        };
        let Ok(Response::Project { project }) = self.desk.call(project).await else {
            panic!("no project")
        };
        let thread = Request::CreateThread {
            project,
            title: None,
            orchestration: Orchestration::Solo {
                agent: AgentSpec {
                    harness: HarnessKind::ClaudeCode,
                    model: None,
                    effort: None,
                    permission: Permission::Ask,
                },
            },
            prompt: prompt.into(),
            images: vec![],
            worktree: false,
        };
        match self.desk.call(thread).await {
            Ok(Response::Thread { thread }) => thread,
            other => panic!("{other:?}"),
        }
    }

    async fn notice(&self) -> Notice {
        until("a notification", async || self.phone.notices().pop()).await
    }

    /// Wait until the agent has said this.
    async fn heard(&self, thread: ThreadId, words: &str) {
        until(words, async || {
            let page = self.desk.call(Request::OpenThread { thread }).await.ok()?;
            let Response::Transcript { transcript, .. } = page else {
                return None;
            };
            let said = |body: &ItemBody| matches!(body, ItemBody::Text { text } if text == words);
            transcript
                .items
                .iter()
                .any(|item| said(&item.body))
                .then_some(())
        })
        .await
    }
}

async fn until<T>(what: &str, mut look: impl AsyncFnMut() -> Option<T>) -> T {
    let start = Instant::now();
    loop {
        if let Some(found) = look().await {
            return found;
        }
        assert!(start.elapsed() < Duration::from_secs(30), "no {what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_approval_is_answered_from_its_notification() {
    let world = world().await;
    let link = world.link();
    for (allow, reply) in [(true, "Allowed."), (false, "Denied.")] {
        let thread = world.thread("run cargo clean").await;
        let notice = world.notice().await;
        assert_eq!(
            (notice.text.as_str(), notice.answerable),
            ("cargo clean", true)
        );
        assert_eq!(notice.thread, thread);
        assert!(notice.place.starts_with("shells on "), "{}", notice.place);

        link.answer(notice.machine, notice.request, allow);
        world.heard(thread, reply).await;
        until("withdrawal", async || world.phone.is_clear().then_some(())).await;
    }
    assert!(world.phone.0.lock().unwrap().failed.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn what_is_answered_elsewhere_is_withdrawn() {
    let world = world().await;
    let _link = world.link();
    let thread = world.thread("ask Which shell?").await;
    let notice = world.notice().await;
    assert_eq!(
        (notice.text.as_str(), notice.answerable),
        ("Which shell?", false)
    );
    let answer = Request::Answer {
        request: notice.request,
        answer: hush_core::request::Answer::Dismiss,
    };
    world.desk.call(answer).await.unwrap();
    world.heard(thread, "No answer.").await;
    until("withdrawal", async || world.phone.is_clear().then_some(())).await;
}

/// Android ends the process, and a press on the notification starts a new one.
#[tokio::test(flavor = "multi_thread")]
async fn a_new_process_answers_and_clears_what_the_last_one_showed() {
    let world = world().await;
    let thread = world.thread("run cargo clean").await;
    let request = until("a request", async || {
        world.desk.view().state.requests.keys().next().copied()
    });
    let request = request.await;
    let stale = RequestId::new();
    for shown in [request, stale] {
        world.phone.0.lock().unwrap().notices.insert(shown, None);
    }
    world.link().answer(world.paired.machine, request, true);
    world.heard(thread, "Allowed.").await;
    until("withdrawal", async || world.phone.is_clear().then_some(())).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_is_announced_to_someone_who_looks_at_the_app() {
    let world = world().await;
    let link = world.link();
    world.thread("run one").await;
    world.notice().await;
    link.in_front(true);
    until("withdrawal", async || world.phone.is_clear().then_some(())).await;
    world.thread("run two").await;
    until("both requests", async || {
        (world.desk.view().state.requests.len() == 2).then_some(())
    })
    .await;
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert!(world.phone.is_clear());
    // Only what is new counts after that.
    link.in_front(false);
    world.thread("run three").await;
    assert_eq!(world.notice().await.text, "three");
    assert_eq!(world.phone.notices().len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_answer_that_cannot_be_sent_is_reported() {
    let world = world().await;
    let nowhere = MachineId::new();
    let request = RequestId::new();
    world.link().answer(nowhere, request, true);
    until("a report", async || {
        let failed = &world.phone.0.lock().unwrap().failed;
        failed.contains(&request).then_some(())
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_service_says_what_it_listens_to_until_nothing_is_left() {
    let world = world().await;
    let link = world.link();
    until("words", async || {
        let says = world.phone.0.lock().unwrap().says.clone()?;
        says.starts_with("Connected to ").then_some(())
    })
    .await;
    // The window asks for the same connection, and does not get a second one.
    let token = Credential::Device(link.token(world.paired.machine).unwrap());
    let options = Options::new(world.address.parse().unwrap(), token, "window");
    let same = link.open(world.paired.machine, options);
    until("status", async || {
        matches!(same.status(), client::Status::Online { .. }).then_some(())
    })
    .await;

    link.forget(world.paired.machine).unwrap();
    let held = world.phone.0.lock().unwrap();
    assert_eq!((&held.says, held.tokens.len()), (&None, 0));
}

/// The window and the service share one connection, and the machine hears of it on that.
#[gpui_kit::test]
fn a_machine_removed_in_the_app_no_longer_lists_the_phone(cx: &mut TestAppContext) {
    let tokio = tokio::runtime::Runtime::new().unwrap();
    let world = tokio.block_on(world());
    let listed = || match tokio.block_on(world.desk.call(Request::ListDevices)) {
        Ok(Response::Devices { devices }) => devices.len(),
        other => panic!("{other:?}"),
    };
    assert_eq!(listed(), 1);
    let file = world.dir.path().join("app.json");
    let known = serde_json::json!({ "daemons": [&world.paired] });
    std::fs::write(&file, known.to_string()).unwrap();
    cx.executor().allow_parking(); // real threads wake this test
    cx.update(|cx| {
        hush_app::init(Prefs::load(file.clone()), cx);
        fleet::connect_paired(world.link().clone(), cx);
    });
    let wait = |what: &str, holds: &dyn Fn(&App) -> bool| {
        let start = Instant::now();
        while !cx.update(|cx| holds(cx)) {
            assert!(start.elapsed() < Duration::from_secs(20), "never: {what}");
            std::thread::sleep(Duration::from_millis(10));
            cx.run_until_parked();
        }
    };
    wait("it is online", &|cx| {
        cx.daemons().read(cx).list().iter().any(|d| d.is_online())
    });
    cx.update(|cx| {
        cx.daemons().update(cx, |daemons, cx| {
            let id = daemons.list()[0].id;
            daemons.forget(id, cx);
        })
    });
    let start = Instant::now();
    while listed() > 0 {
        assert!(start.elapsed() < Duration::from_secs(20), "still listed");
        std::thread::sleep(Duration::from_millis(10));
    }
    let left = || world.phone.0.lock().unwrap().tokens.len();
    while left() > 0 {
        assert!(
            start.elapsed() < Duration::from_secs(20),
            "the phone keeps its key"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    cx.run_until_parked(); // the app saves its list, which needs the folder
    let saved = std::fs::read_to_string(&file).unwrap();
    assert!(!saved.contains("ws://"), "{saved}");
}

/// The service stops itself when there is nothing to listen to, and asks right away.
#[tokio::test(flavor = "multi_thread")]
async fn a_new_process_knows_at_once_that_it_has_machines() {
    let phone = Arc::new(FakePhone::default());
    let paired = Paired {
        machine: MachineId::new(),
        address: "ws://127.0.0.1:1".into(),
    };
    let says = || phone.0.lock().unwrap().says.clone();
    let _link = Box::leak(Box::new(Link::start(phone.clone(), vec![paired])));
    assert!(says().is_some());
    // Its key is gone, and only the user can change that.
    let again = "127.0.0.1 has to be paired again";
    until(again, async || {
        (says().as_deref() == Some(again)).then_some(())
    })
    .await;
}

proptest! {
    #![proptest_config(ProptestConfig { failure_persistence: None, ..Default::default() })]

    /// A yes in a notification must not cover something that the notification left out.
    #[test]
    fn a_notice_that_can_be_answered_shows_everything(
        title in "[a-z …(]{1,40}",
        detail in proptest::option::of("[a-z \n\u{202e}\u{7}…]{0,80}"),
    ) {
        let (text, complete) = everything_allowed(&title, detail.as_deref());
        if complete {
            // What could deceive the reader is spelled out.
            let odd = |c: char| c.is_control() && c != '\n' || c == '\u{202e}';
            let shown = |part: &str| {
                let mut words = part.split(|c: char| c.is_whitespace() || odd(c));
                words.all(|word| text.contains(word))
            };
            let start = title.trim_end_matches('…');
            prop_assert!(shown(start), "{text:?}");
            prop_assert!(!title.ends_with('…') || detail.is_some(), "{text:?}");
            prop_assert!(detail.as_deref().is_none_or(shown), "{text:?}");
            prop_assert!(!text.contains(odd), "{text:?}");
        }
    }
}
