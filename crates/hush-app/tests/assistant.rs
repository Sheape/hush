//! Conversations and experiments in folders of their own, and what the Inbox says.

use futures_util::FutureExt as _;
use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, Bounds, ElementId, Point, TestAppContext, Window,
    WindowBounds, WindowOptions, px, size, test::TestWindowExt as _,
};
use hush_app::{
    composer::drafts,
    demo,
    fleet::{self, DaemonId, FleetExt as _, Secrets},
    nav::{self, Route},
    prefs::Prefs,
    shell::Shell,
    workspace::{InboxKind, inbox_count, inbox_items},
};
use hush_core::{
    agent::{Agent, AgentOrigin, AgentStatus, Persona},
    event::Event,
    harness::HarnessKind,
    ids::*,
    orchestration::Orchestration,
    project::{Project, Thread, WorkspaceKind},
    request::{Request, RequestBody},
    state::Transcript,
    time::Timestamp,
    transcript::{Item, ItemBody},
    watch::{Outcome, Reading, Watch, WatchKind, WatchSpec},
};
use hush_net::server::{Answer, Caller, Config, ConnId, Daemon, Limits, Server};
use hush_protocol::{
    DaemonRun, ErrorCode, Failure, Push, Request as Ask, Response, Sync as Synced,
};
use hush_store::Store;
use proptest::{prelude::*, test_runner::TestRunner};
use std::{
    cell::RefCell,
    collections::HashMap,
    path::Path,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::sync::{mpsc, oneshot};

const TALK: &str = "new conversation";
const TRY: &str = "new experiment";

struct Desk {
    cx: TestAppContext,
    window: AnyWindowHandle,
}

impl Drop for Desk {
    fn drop(&mut self) {
        self.cx.quit();
    }
}

impl Desk {
    fn new() -> Self {
        Self::with([1320., 900.], Prefs::default(), demo::install)
    }

    fn with([width, height]: [f32; 2], prefs: Prefs, install: impl FnOnce(&mut App)) -> Self {
        let cx = TestAppContext::single();
        cx.executor().allow_parking(); // for the scripted daemon's threads
        let opened = cx.update(|cx| {
            hush_app::init(prefs, cx);
            install(cx);
            let bounds = Bounds::new(Point::default(), size(px(width), px(height)));
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            };
            gpui_kit::open_window(options, cx, |window, cx| {
                cx.new(|cx| Shell::new(window, cx))
            })
        });
        cx.run_until_parked();
        let opened = opened.now_or_never().expect("no waiting for a window");
        let window = opened.expect("the window opens").0;
        let mut desk = Self { cx, window };
        desk.draw();
        demo::heard();
        desk
    }

    fn act<R>(&mut self, act: impl FnOnce(&mut Window, &mut App) -> R) -> R {
        let window = self.window;
        let done = self
            .cx
            .update_window(window, |_, window, cx| act(window, cx));
        self.draw();
        done.expect("the window is open")
    }

    /// Twice, because focus moves after a page is shown.
    fn draw(&mut self) {
        for _ in 0..2 {
            self.cx.run_until_parked();
            let window = self.window;
            self.cx
                .update_window(window, |_, window, cx| window.render_frame(cx))
                .expect("the window is open");
        }
        self.cx.run_until_parked();
    }

    fn read<R>(&mut self, read: impl FnOnce(&mut App) -> R) -> R {
        self.cx.update(read)
    }

    fn until(&mut self, what: &str, holds: impl Fn(&App) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            self.cx.executor().advance_clock(Duration::from_millis(20));
            self.draw();
            if self.cx.update(|cx| holds(cx)) {
                return;
            }
            assert!(Instant::now() < deadline, "never: {what}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn press(&mut self, keys: &str) {
        for key in keys.split(' ') {
            self.act(|window, cx| window.press(key, cx));
        }
    }

    fn write(&mut self, text: &str) {
        self.act(|window, cx| window.input(text, cx));
    }

    fn click(&mut self, id: impl Into<ElementId>) {
        self.act(|window, cx| window.click(id, cx));
    }

    fn shows(&mut self, id: impl Into<ElementId>) -> bool {
        self.act(|window, _| window.try_find(id).is_some())
    }

    fn go(&mut self, route: Route) {
        self.read(|cx| nav::go(route, cx));
        self.draw();
    }

    fn here(&mut self) -> Route {
        self.read(|cx| nav::current(cx))
    }

    fn draft(&mut self, key: &str) -> String {
        self.read(|cx| drafts::get(key, cx).text)
    }

    fn scratch(&mut self) -> Vec<Project> {
        self.read(|cx| {
            let fleet = cx.fleet();
            let mine = fleet.projects().filter(|p| p.workspace.is_some());
            mine.map(|p| p.it.clone()).collect()
        })
    }

    fn project(&mut self, id: ProjectId) -> Project {
        self.read(|cx| cx.fleet().project(id).unwrap().it.clone())
    }

    fn threads_in(&mut self, project: ProjectId) -> Vec<ThreadId> {
        self.read(|cx| {
            let fleet = cx.fleet();
            let mine = fleet.threads().filter(|t| t.project == project);
            mine.map(|t| t.id).collect()
        })
    }

    fn lead(&mut self, thread: ThreadId) -> Agent {
        self.read(|cx| {
            let fleet = cx.fleet();
            let lead = fleet.thread(thread).unwrap().lead;
            fleet.agent(lead).unwrap().it.clone()
        })
    }

    fn happen(&mut self, event: Event) {
        self.read(|cx| demo::happen(DaemonId::LOCAL, event, cx));
        self.draw();
    }

    fn turns(&mut self, thread: ThreadId, status: AgentStatus) {
        let agent = Agent {
            status,
            updated_at: Timestamp::now(),
            ..self.lead(thread)
        };
        self.happen(Event::Agent { agent });
    }

    /// Start something on `page`.
    fn begin(&mut self, page: Route, words: &str) -> (ProjectId, ThreadId) {
        self.go(page);
        if self.shows("new-experiment") {
            self.click("new-experiment");
        }
        self.write(words);
        self.press("enter");
        let Route::Thread(thread) = self.here() else {
            panic!("it did not start: {:?}", self.here());
        };
        let project = self.read(|cx| cx.fleet().thread(thread).unwrap().project);
        (project, thread)
    }
}

fn row(project: ProjectId) -> (&'static str, u64) {
    ("scratch", project.as_uuid().as_u128() as u64)
}

fn more(project: ProjectId) -> (&'static str, u64) {
    ("scratch-more", project.as_uuid().as_u128() as u64)
}

#[test]
fn a_question_starts_in_a_private_folder_and_is_listed() {
    let mut desk = Desk::new();
    desk.go(Route::Assistant);
    assert!(desk.shows("nothing-yet"), "the demo has no conversations");
    desk.write("Why do crabs walk sideways?");
    desk.press("enter");

    let heard = demo::heard();
    let [
        Ask::CreateWorkspace { kind, name },
        Ask::CreateThread {
            project,
            orchestration,
            prompt,
            worktree,
            ..
        },
    ] = &heard[..2]
    else {
        panic!("{heard:?}");
    };
    assert_eq!(*kind, WorkspaceKind::Conversation);
    assert_eq!(name, "Why do crabs walk sideways?");
    assert_eq!(prompt, "Why do crabs walk sideways?");
    assert!(matches!(orchestration, Orchestration::Solo { .. }) && !worktree);

    let threads = desk.threads_in(*project);
    assert_eq!(desk.here(), Route::Thread(threads[0]));
    assert_eq!(desk.draft(TALK), "");
    let said = desk.read(|cx| {
        let transcript = cx.fleet().transcript(threads[0]).cloned();
        transcript.expect("it has a transcript").items
    });
    assert!(
        said.iter()
            .any(|item| matches!(&item.body, ItemBody::Prompt { text, .. } if text == prompt)),
        "{said:?}"
    );

    desk.go(Route::Assistant);
    assert!(!desk.shows("nothing-yet"));
    desk.click(row(*project));
    assert_eq!(desk.here(), Route::Thread(threads[0]));
}

#[test]
fn what_was_chosen_and_written_is_kept() {
    let mut desk = Desk::new();
    desk.go(Route::Assistant);
    desk.click(("answers", HarnessKind::Codex as usize));
    desk.write("Half a thought");
    desk.go(Route::Fleet);
    desk.go(Route::Assistant);
    assert_eq!(desk.draft(TALK), "Half a thought");
    desk.press("enter");
    let Route::Thread(thread) = desk.here() else {
        panic!("it did not start");
    };
    assert_eq!(desk.lead(thread).spec.harness, HarnessKind::Codex);

    let (_, next) = desk.begin(Route::Assistant, "And another one");
    assert_eq!(
        desk.lead(next).spec.harness,
        HarnessKind::Codex,
        "remembered"
    );
}

#[test]
fn nothing_starts_without_words_or_a_machine() {
    let mut desk = Desk::new();
    desk.go(Route::Assistant);
    desk.press("enter");
    assert!(desk.shows("start-missing"));

    desk.write("Hello");
    for daemon in [0, 1] {
        desk.read(|cx| demo::lose(DaemonId::nth(daemon), Some("asleep"), cx));
    }
    desk.draw();
    demo::heard();
    desk.press("enter");
    assert!(demo::heard().is_empty() && desk.shows("start-missing"));
    assert_eq!(desk.draft(TALK), "Hello");

    desk.read(|cx| demo::lose(DaemonId::LOCAL, None, cx));
    desk.draw();
    desk.press("enter");
    assert!(matches!(desk.here(), Route::Thread(_)));
}

#[test]
fn whatever_is_written_gives_the_folder_a_name() {
    let desk = RefCell::new(Desk::new());
    let words = "[ \\t\\n\\u{7}]{0,3}[a-zé蟹]{1,9}([ \\n\\t\\u{1b}]{1,2}[a-z0-9“”蟹]{1,30}){0,12}";
    let config = ProptestConfig {
        cases: 24,
        failure_persistence: None,
        ..ProptestConfig::default()
    };
    TestRunner::new(config)
        .run(&words, |words| {
            let mut desk = desk.borrow_mut();
            desk.go(Route::Fleet);
            let draft = drafts::Draft {
                text: words.clone(),
                ..Default::default()
            };
            desk.read(|cx| drafts::give_back(TALK, draft, cx));
            desk.go(Route::Assistant);
            desk.press("enter");
            prop_assert!(matches!(desk.here(), Route::Thread(_)), "{words:?}");
            Ok(())
        })
        .unwrap();
}

#[test]
fn a_conversation_becomes_an_experiment_and_then_a_project() {
    let mut desk = Desk::new();
    let (project, thread) = desk.begin(Route::Assistant, "Time my shell");
    let path = desk.project(project).path;
    desk.go(Route::Assistant);
    desk.click(more(project));
    desk.press("down down enter");
    let kind = desk.project(project).workspace;
    assert_eq!(kind, Some(WorkspaceKind::Experiment));
    assert!(!desk.shows(row(project)), "it has left the conversations");

    desk.go(Route::Experiments);
    assert!(desk.shows(row(project)) && desk.shows("bench"));
    desk.click("keep-project");
    let kept = desk.project(project);
    assert_eq!((kept.workspace, kept.path), (None, path));
    assert_eq!(desk.here(), Route::Thread(thread));
    desk.go(Route::Experiments);
    assert!(!desk.shows("bench") && desk.shows("start-field"));
}

#[test]
fn an_experiment_shows_what_came_out_and_can_be_put_away() {
    let mut desk = Desk::with([1320., 900.], Prefs::default(), |cx| {
        demo::install(cx);
        demo::showcase(cx);
    });
    let mut made = desk.scratch().into_iter();
    let project = made
        .find(|it| it.workspace == Some(WorkspaceKind::Experiment) && !it.archived)
        .unwrap()
        .id;
    let thread = desk.threads_in(project)[0];
    desk.go(Route::Experiments);
    desk.click(row(project));
    desk.turns(thread, AgentStatus::Working);
    assert!(desk.shows("stop-experiment") && !desk.shows("bench-report"));

    let lead = desk.lead(thread);
    let item = Item {
        id: ItemId::new(),
        agent: lead.id,
        thread,
        turn: None,
        at: Timestamp::now(),
        started_at: None,
        ended_at: None,
        reactions: Vec::new(),
        reply_to: None,
        streaming: false,
        body: ItemBody::Text {
            text: "It has ten legs.".into(),
        },
    };
    desk.happen(Event::Item { item });
    assert!(!desk.shows("bench-report"), "it is still working");
    desk.turns(thread, AgentStatus::Done);
    assert!(!desk.shows("stop-experiment"), "it is done");
    desk.act(|window, _| window.find("bench-report"));

    desk.click("put-away");
    assert!(desk.project(project).archived);
    assert!(!desk.shows(row(project)) && desk.shows("bring-back"));
    desk.click("bring-back");
    assert!(!desk.project(project).archived);
    assert!(desk.shows(row(project)) && desk.shows("keep-project"));
}

#[test]
fn a_thread_archived_elsewhere_comes_back_whole() {
    let mut desk = Desk::new();
    let (project, thread) = desk.begin(Route::Experiments, "Draw a crab");
    let archive = Ask::UpdateThread {
        thread,
        title: None,
        archived: Some(true),
        links: None,
    };
    desk.read(|cx| cx.send(DaemonId::LOCAL, archive));
    desk.go(Route::Experiments);
    assert!(!desk.shows(row(project)));
    desk.click("show-put-away");
    desk.click(row(project));
    desk.click("bring-back");
    assert!(!desk.read(|cx| cx.fleet().thread(thread).unwrap().archived));
    assert!(desk.shows("keep-project"));
}

#[test]
fn a_small_window_keeps_the_list_within_reach() {
    let mut desk = Desk::with([720., 520.], Prefs::default(), demo::install);
    let (project, thread) = desk.begin(Route::Assistant, "Is this narrow?");
    desk.go(Route::Assistant);
    assert!(desk.shows("start-field") && !desk.shows(row(project)));
    desk.click("show-list");
    desk.click(row(project));
    assert_eq!(desk.here(), Route::Thread(thread));
}

#[test]
fn the_inbox_leads_to_what_waits_and_forgets_what_was_seen() {
    let mut desk = Desk::new();
    let (_, thread) = desk.begin(Route::Experiments, "Draw a crab");
    desk.go(Route::Fleet);
    desk.turns(thread, AgentStatus::Done);
    let finished = |items: Vec<hush_app::workspace::InboxItem>| {
        let mut items = items.into_iter();
        items.find(|i| i.thread == thread && i.kind == InboxKind::Completed)
    };
    assert!(finished(desk.read(|cx| inbox_items(cx))).unwrap().unread);

    desk.go(Route::Inbox);
    desk.act(|window, _| window.find("inbox"));
    assert!(
        finished(desk.read(|cx| inbox_items(cx))).unwrap().unread,
        "still marked while one looks at it"
    );
    desk.go(Route::Fleet);
    assert!(!finished(desk.read(|cx| inbox_items(cx))).unwrap().unread);

    let left = desk.read(|cx| inbox_count(cx));
    let asks = desk.read(|cx| cx.fleet().requests().count());
    assert_eq!(left, asks, "only what waits for an answer is left");
    let request = Request {
        id: RequestId::new(),
        agent: desk.lead(thread).id,
        thread,
        at: Timestamp::now(),
        item: None,
        body: RequestBody::Approval {
            title: "make crab".into(),
            detail: None,
            always: None,
        },
    };
    let id = request.id;
    desk.happen(Event::RequestOpened { request });
    assert_eq!(desk.read(|cx| inbox_count(cx)), left + 1);
    desk.go(Route::Inbox);
    desk.click(id.as_uuid());
    assert_eq!(desk.here(), Route::Thread(thread));
}

#[test]
fn the_inbox_opens_the_chosen_simultaneous_request_without_answering() {
    let mut desk = Desk::new();
    let (_, thread) = desk.begin(Route::Assistant, "Build the crab");
    let agent = desk.lead(thread).id;
    let at = Timestamp::now();
    let [first, second] = [RequestId::new(), RequestId::new()];
    desk.go(Route::Inbox);
    for (id, title) in [(first, "make crab"), (second, "make test")] {
        let request = Request {
            id,
            agent,
            thread,
            at,
            item: None,
            body: RequestBody::Approval {
                title: title.into(),
                detail: None,
                always: Some(title.into()),
            },
        };
        desk.happen(Event::RequestOpened { request });
        desk.act(|window, _| {
            let row = window.find(id.as_uuid());
            assert!(
                row.label()
                    .unwrap()
                    .ends_with(&format!("Wants your OK: {title}"))
            );
        });
    }
    desk.click(second.as_uuid());
    assert_eq!(desk.here(), Route::Thread(thread));
    desk.act(|window, _| {
        assert_eq!(
            window.find("always-covers").label(),
            Some("Always allow: make test")
        );
    });
    assert!(
        !demo::heard()
            .iter()
            .any(|ask| matches!(ask, Ask::Answer { .. }))
    );
    assert_eq!(
        desk.read(|cx| cx.fleet().thread_requests(thread).count()),
        2
    );
}

#[test]
fn quiet_checks_and_watches_stay_out_of_the_way() {
    let mut desk = Desk::new();
    let (project, thread) = desk.begin(Route::Assistant, "Watch the crab");
    let before = desk.read(|cx| inbox_items(cx).len());
    let reading = |outcome| Reading {
        at: Timestamp::now(),
        outcome,
        summary: "The crab moved".into(),
    };
    let watch = |history| {
        Some(Box::new(Watch {
            spec: WatchSpec {
                name: "Crab".into(),
                instruction: "Look at the crab".into(),
                every_minutes: 60,
                kind: WatchKind::Change,
            },
            paused: false,
            next: Timestamp::now(),
            history,
        }))
    };
    let mut watched = desk.read(|cx| cx.fleet().thread(thread).unwrap().it.clone());
    watched.watch = watch(vec![reading(Outcome::Quiet)]);
    let event = |thread: &Thread| Event::Thread {
        thread: thread.clone(),
    };
    desk.happen(event(&watched));
    assert_eq!(desk.read(|cx| inbox_items(cx).len()), before);
    desk.go(Route::Assistant);
    assert!(!desk.shows(row(project)), "it is listed under Watchlists");

    watched.watch = watch(vec![reading(Outcome::Changed), reading(Outcome::Quiet)]);
    desk.happen(event(&watched));
    assert_eq!(desk.read(|cx| inbox_items(cx).len()), before + 1);
}

// A daemon that fails half way ----------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq)]
enum Threads {
    Start,
    /// It says why not.
    Refuse,
    /// They start, and then the connection breaks before the answer.
    Vanish,
}

struct Script {
    store: Store,
    clients: HashMap<ConnId, mpsc::Sender<Push>>,
    threads: Threads,
    /// Never answered.
    hung: Vec<oneshot::Sender<Answer>>,
}

#[derive(Clone)]
struct Scripted(Arc<Mutex<Script>>);

impl Script {
    fn commit(&mut self, events: Vec<Event>) {
        for sequenced in self.store.commit(events).unwrap() {
            for pushes in self.clients.values() {
                let _ = pushes.try_send(Push::Event(sequenced.clone()));
            }
        }
    }

    fn answer(&mut self, request: Ask) -> Answer {
        match request {
            Ask::CreateWorkspace { kind, name } => {
                let id = ProjectId::new();
                let path = format!("/nowhere/{id}");
                let project = Project::new_workspace(id, path, kind, &name)
                    .map_err(|why| Failure::new(ErrorCode::Invalid, why))?;
                self.commit(vec![Event::Project { project }]);
                Ok(Response::Project { project: id })
            }
            Ask::CreateThread { .. } if self.threads == Threads::Refuse => {
                Err(Failure::new(ErrorCode::Failed, "The disk is full."))
            }
            Ask::CreateThread {
                project,
                orchestration,
                prompt,
                ..
            } => {
                let (thread, lead, now) = (ThreadId::new(), AgentId::new(), Timestamp::now());
                let (role, spec) = orchestration.initial_agents().remove(0);
                let spec = spec.clone();
                let agent = Agent {
                    id: lead,
                    thread,
                    parent: None,
                    origin: AgentOrigin::Thread,
                    persona: Persona::generate(7, []),
                    role,
                    task: None,
                    spec,
                    status: AgentStatus::Working,
                    activity: None,
                    machine: MachineId::new(),
                    cwd: "/nowhere".into(),
                    model_in_use: None,
                    session: None,
                    process: None,
                    context: None,
                    problem: None,
                    queued: Vec::new(),
                    checkout: None,
                    created_at: now,
                    updated_at: now,
                };
                let made = Thread {
                    id: thread,
                    project,
                    title: prompt,
                    orchestration,
                    lead,
                    run: None,
                    watch: None,
                    links: Vec::new(),
                    page_shared: false,
                    created_at: now,
                    updated_at: now,
                    archived: false,
                };
                self.commit(vec![Event::Thread { thread: made }, Event::Agent { agent }]);
                Ok(Response::Thread { thread })
            }
            Ask::OpenThread { .. } => Ok(Response::Transcript {
                transcript: Transcript::default(),
                complete: true,
            }),
            _ => Ok(Response::Done),
        }
    }
}

#[async_trait::async_trait]
impl Daemon for Scripted {
    async fn connect(
        &self,
        conn: ConnId,
        _: Caller,
        _: Option<(DaemonRun, u64)>,
        pushes: mpsc::Sender<Push>,
    ) -> Result<Synced, Failure> {
        let mut script = self.0.lock().unwrap();
        script.clients.insert(conn, pushes);
        let (seq, state) = script.store.snapshot().unwrap();
        Ok(Synced::Snapshot { seq, state })
    }

    fn disconnect(&self, conn: ConnId) {
        self.0.lock().unwrap().clients.remove(&conn);
    }

    fn call(&self, _: ConnId, _: Caller, request: Ask) -> oneshot::Receiver<Answer> {
        let (reply, answer) = oneshot::channel();
        let mut script = self.0.lock().unwrap();
        let vanishes =
            matches!(request, Ask::CreateThread { .. }) && script.threads == Threads::Vanish;
        if vanishes {
            script.clients.clear();
        }
        let result = script.answer(request);
        if vanishes {
            script.hung.push(reply);
        } else {
            let _ = reply.send(result);
        }
        answer
    }

    async fn agent(&self, _: &str) -> Option<AgentId> {
        None
    }
}

struct Half {
    desk: Desk,
    script: Scripted,
    _server: Server,
    _tokio: tokio::runtime::Runtime,
    _dir: tempfile::TempDir,
}

impl Half {
    fn new(threads: Threads) -> Self {
        // Directly below /tmp: a socket path has room for about 100 characters.
        let dir = tempfile::Builder::new()
            .prefix("hush-app")
            .tempdir_in("/tmp")
            .unwrap();
        let demo = demo::views().remove(0);
        let machine = demo.daemon.unwrap().machine;
        let mut store = Store::in_memory().unwrap();
        let machine_ = demo.state.machines[&machine].clone();
        store
            .commit(vec![Event::Machine { machine: machine_ }])
            .unwrap();
        let config = Config {
            run: DaemonRun(store.id().unwrap()),
            machine,
            version: "0.0.1".into(),
            devices: dir.path().join("devices.json"),
            advertise: None,
            limits: Limits::default(),
        };
        let script = Scripted(Arc::new(Mutex::new(Script {
            store,
            clients: HashMap::new(),
            threads,
            hung: Vec::new(),
        })));
        let tokio = tokio::runtime::Runtime::new().unwrap();
        let socket = dir.path().join("run/hush.sock");
        let server = tokio.block_on(async {
            let server = Server::new(config, Arc::new(script.clone())).unwrap();
            server.listen_unix(socket.clone()).await.unwrap();
            server
        });
        let desk = Desk::with([1320., 900.], Self::prefs(dir.path()), |cx| {
            fleet::connect(socket, Secrets::File(dir.path().join("tokens.json")), cx)
        });
        let mut half = Self {
            desk,
            script,
            _server: server,
            _tokio: tokio,
            _dir: dir,
        };
        half.desk.until("the daemon answers", |cx| {
            let daemons = cx.daemons();
            daemons.read(cx).list()[0].is_online() && !cx.fleet().machines().is_empty()
        });
        half
    }

    fn prefs(dir: &Path) -> Prefs {
        Prefs::load(dir.join("app.json"))
    }
}

#[test]
fn a_refused_start_keeps_the_words_and_goes_on_in_the_same_folder() {
    let mut half = Half::new(Threads::Refuse);
    let desk = &mut half.desk;
    desk.go(Route::Experiments);
    desk.write("Fill the disk");
    desk.press("enter");
    desk.until("it says what went wrong", |cx| {
        let fleet = cx.fleet();
        fleet.projects().any(|p| p.workspace.is_some())
    });
    let deadline = Instant::now() + Duration::from_secs(20);
    while !desk.shows("prompt-problem") {
        assert!(Instant::now() < deadline, "never: a reason");
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(desk.here(), Route::Experiments);
    assert_eq!(desk.draft(TRY), "Fill the disk");

    half.script.0.lock().unwrap().threads = Threads::Start;
    desk.press("enter");
    desk.until("it starts", |cx| {
        matches!(nav::current(cx), Route::Thread(_))
    });
    let made = desk.scratch();
    assert_eq!(made.len(), 1, "no second folder: {made:?}");
    assert_eq!(desk.threads_in(made[0].id).len(), 1);
    assert_eq!(desk.draft(TRY), "");
}

#[test]
fn an_empty_folder_from_before_can_be_filled_or_put_away() {
    let mut desk = Desk::new();
    let empty = Ask::CreateWorkspace {
        kind: WorkspaceKind::Conversation,
        name: "Left over".into(),
    };
    desk.read(|cx| cx.send(DaemonId::LOCAL, empty));
    desk.go(Route::Assistant);
    let project = desk.scratch()[0].id;
    desk.click(row(project));
    demo::heard();
    desk.write("Fill it");
    desk.press("enter");
    let heard = demo::heard();
    assert!(
        matches!(&heard[0], Ask::CreateThread { project: into, .. } if *into == project),
        "{heard:?}"
    );
    assert_eq!(desk.scratch().len(), 1);

    let empty = Ask::CreateWorkspace {
        kind: WorkspaceKind::Conversation,
        name: "Left over too".into(),
    };
    desk.read(|cx| cx.send(DaemonId::LOCAL, empty));
    desk.go(Route::Assistant);
    let mut made = desk.scratch().into_iter();
    let other = made.find(|it| it.id != project).unwrap().id;
    desk.click(more(other));
    desk.press("down down down enter");
    assert!(desk.project(other).archived && !desk.shows(row(other)));
}

#[test]
fn a_lost_answer_does_not_start_it_twice() {
    let mut half = Half::new(Threads::Vanish);
    let desk = &mut half.desk;
    desk.go(Route::Assistant);
    desk.write("Are you there?");
    desk.press("enter");
    desk.until("the thread shows up", |cx| {
        matches!(nav::current(cx), Route::Thread(_))
    });
    assert_eq!(desk.draft(TALK), "");
    let made = desk.scratch();
    assert_eq!(made.len(), 1);
    assert_eq!(desk.threads_in(made[0].id).len(), 1);
}
