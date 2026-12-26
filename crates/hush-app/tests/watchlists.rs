//! The Watchlists page on made-up daemons: starting a watch, following it, ending it.

use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, Bounds, ElementId, Pixels, Point, ScrollDelta,
    TestAppContext, Window, WindowBounds, WindowOptions,
    base::test_support::{self, ElementSnapshot},
    component::WindowExt as _,
    point, px, size,
    test::TestWindowExt as _,
};
use hush_app::{
    demo,
    fleet::FleetExt as _,
    nav::{self, Route},
    prefs::Prefs,
    shell::Shell,
};
use hush_core::{
    agent::{Agent, AgentStatus},
    event::Event,
    ids::ThreadId,
    orchestration::Orchestration,
    project::Thread,
    time::Timestamp,
    watch::{Outcome, Reading, Watch, WatchKind, WatchSpec},
};
use hush_protocol::Request;
use std::time::Duration;

const MINUTE: i64 = 60_000;

struct Page<'a> {
    window: AnyWindowHandle,
    cx: &'a mut TestAppContext,
}

fn key(thread: ThreadId) -> u64 {
    thread.as_uuid().as_u128() as u64
}

fn spec(name: &str, kind: WatchKind) -> WatchSpec {
    WatchSpec {
        name: name.into(),
        instruction: "A new stable version comes out".into(),
        every_minutes: 60,
        kind,
    }
}

/// A watch whose readings are so many minutes old, newest first.
fn watch(name: &str, history: &[(i64, Outcome, &str)]) -> Watch {
    let now = Timestamp::now();
    let mut watch = *Watch::configure(spec(name, WatchKind::Change), None, now);
    for (age, outcome, summary) in history.iter().rev() {
        watch.record(Reading {
            at: Timestamp(now.0 - age * MINUTE),
            outcome: *outcome,
            summary: (*summary).into(),
        });
    }
    watch.next = Timestamp(now.0 + 20 * MINUTE);
    watch
}

async fn open(width: f32, cx: &mut TestAppContext) -> Page<'_> {
    let opened = cx.update(|cx| {
        hush_app::init(Prefs::default(), cx);
        demo::install(cx);
        cx.set_reduce_motion(true);
        nav::go(Route::Watchlists, cx);
        let bounds = Bounds::new(Point::default(), size(px(width), px(1000.)));
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            ..Default::default()
        };
        gpui_kit::open_window(options, cx, |window, cx| {
            cx.new(|cx| Shell::new(window, cx))
        })
    });
    let window = opened.await.expect("the window opens").0;
    let mut page = Page { window, cx };
    page.settle();
    demo::heard();
    page
}

impl Page<'_> {
    fn settle(&mut self) {
        for _ in 0..3 {
            self.cx.executor().advance_clock(Duration::from_millis(200));
            self.cx.run_until_parked();
            self.cx
                .update_window(self.window, |_, window, cx| window.render_frame(cx))
                .unwrap();
        }
        self.cx.run_until_parked();
    }

    fn act<R>(&mut self, f: impl FnOnce(&mut Window, &mut App) -> R) -> R {
        let result = self
            .cx
            .update_window(self.window, |_, window, cx| f(window, cx))
            .unwrap();
        self.settle();
        result
    }

    fn click(&mut self, id: impl Into<ElementId>) {
        let id = id.into();
        self.act(|window, cx| window.click(id, cx));
    }

    fn input(&mut self, text: &str) {
        self.act(|window, cx| window.input(text, cx));
    }

    fn press(&mut self, key: &str) {
        self.act(|window, cx| window.press(key, cx));
    }

    fn see(&mut self, id: impl Into<ElementId>) -> Option<ElementSnapshot> {
        let id = id.into();
        self.act(|window, _| window.try_find(id))
    }

    fn shows(&mut self, id: impl Into<ElementId>) -> bool {
        self.see(id).is_some()
    }

    fn is_off(&mut self, id: &'static str) -> bool {
        self.see(id).expect("a control").disabled() == Some(true)
    }

    fn label(&mut self, id: impl Into<ElementId>) -> String {
        let found = self.see(id).expect("something to read");
        found.label().expect("a label").into()
    }

    /// Conversations with one agent, all of them at rest.
    fn solo(&mut self) -> Vec<ThreadId> {
        let agents: Vec<Agent> = self.cx.update(|cx| {
            let fleet = cx.fleet();
            fleet.agents().map(|agent| agent.it.clone()).collect()
        });
        for mut agent in agents {
            agent.status = AgentStatus::Done;
            agent.queued.clear();
            self.agent(agent);
        }
        self.cx.update(|cx| {
            let fleet = cx.fleet();
            fleet
                .threads()
                .filter(|t| matches!(t.orchestration, Orchestration::Solo { .. }))
                .filter(|t| !t.archived && fleet.project(t.project).is_some_and(|p| p.trusted))
                .map(|t| t.id)
                .collect()
        })
    }

    fn agent(&mut self, agent: Agent) {
        self.act(|_, cx| {
            let daemon = cx.fleet().agent(agent.id).expect("known").daemon;
            demo::happen(daemon, Event::Agent { agent }, cx);
        });
    }

    fn status(&mut self, thread: ThreadId, status: AgentStatus) {
        let lead = self.thread(thread).lead;
        let mut agent = self
            .cx
            .update(|cx| cx.fleet().agent(lead).expect("its lead").it.clone());
        agent.status = status;
        self.agent(agent);
    }

    fn thread(&mut self, id: ThreadId) -> Thread {
        self.cx
            .update(|cx| cx.fleet().thread(id).expect("a thread").it.clone())
    }

    fn change(&mut self, id: ThreadId, change: impl FnOnce(&mut Thread)) {
        let mut thread = self.thread(id);
        change(&mut thread);
        self.act(|_, cx| {
            let daemon = cx.fleet().thread(id).expect("known").daemon;
            demo::happen(daemon, Event::Thread { thread }, cx);
        });
    }

    fn put(&mut self, id: ThreadId, watch: Watch) {
        self.change(id, |thread| thread.watch = Some(Box::new(watch)));
    }

    /// The rows from top to bottom.
    fn names(&mut self) -> Vec<String> {
        let rows = self.act(|window, _| test_support::snapshots(window));
        let mut rows: Vec<(Pixels, String)> = rows
            .iter()
            .filter(|row| {
                matches!(row.path().last(), Some(ElementId::NamedInteger(name, _)) if name.as_ref() == "watch")
            })
            .map(|row| (row.bounds().top(), row.label().unwrap_or_default().into()))
            .collect();
        rows.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap());
        rows.into_iter()
            .map(|(_, label)| label.split(". ").next().unwrap_or_default().to_owned())
            .collect()
    }
}

#[gpui_kit::test]
async fn a_watch_starts_only_after_its_terms_are_shown(cx: &mut TestAppContext) {
    let mut page = open(1280., cx).await;
    let thread = page.solo()[0];
    let title = page.thread(thread).title;
    assert!(page.shows("empty"), "nothing is watched at first");

    page.click("new-watch");
    page.input("Zed releases");
    page.click("watch-instruction");
    page.input("A new stable version of Zed comes out");
    assert!(page.is_off("save-watch"), "nobody was chosen to look");
    assert!(!page.shows("watch-terms"));

    page.click("watch-thread");
    page.input(&title);
    page.press("enter");
    assert!(
        page.shows("watch-terms"),
        "who looks, what they may do, the cost"
    );
    assert_eq!(demo::heard(), [], "nothing was asked for yet");

    page.click("save-watch");
    let wanted = WatchSpec {
        name: "Zed releases".into(),
        instruction: "A new stable version of Zed comes out".into(),
        every_minutes: 60,
        kind: WatchKind::Change,
    };
    let asked = Request::SetWatch {
        thread,
        spec: Some(wanted.clone()),
    };
    assert_eq!(demo::heard(), [asked]);
    assert_eq!(page.label("watch-title"), "Zed releases");
    assert_eq!(page.thread(thread).watch.expect("it is kept").spec, wanted);
}

#[gpui_kit::test]
async fn only_a_conversation_that_can_keep_a_watch_is_offered(cx: &mut TestAppContext) {
    let mut page = open(1280., cx).await;
    let solo = page.solo();
    page.click("new-watch");
    assert!(page.shows("watch-thread"));

    // Each stops being one for another reason, while the form is open.
    for (at, thread) in solo.into_iter().enumerate() {
        page.change(thread, |thread| match at % 2 {
            0 => thread.archived = true,
            _ => thread.watch = Some(Box::new(watch("Taken", &[]))),
        });
    }
    assert!(!page.shows("watch-thread"));
    assert!(page.shows("start-conversation"), "it says how to get one");
}

#[gpui_kit::test]
async fn a_project_can_open_a_watch_or_start_one(cx: &mut TestAppContext) {
    let mut page = open(720., cx).await;
    let thread = page.solo()[0];
    page.put(
        thread,
        watch("Zed releases", &[(5, Outcome::Quiet, "No change.")]),
    );
    page.act(|_, cx| nav::go(Route::Thread(thread), cx));
    page.act(|_, cx| nav::open_watch(Some(thread), cx));
    assert!(page.shows("pause-watch"));
    page.act(|_, cx| nav::open_watch(None, cx));
    assert!(page.shows("save-watch"));
    assert!(!page.shows("pause-watch"));
}

#[gpui_kit::test]
async fn a_watch_is_managed_from_its_page(cx: &mut TestAppContext) {
    let mut page = open(1280., cx).await;
    let thread = page.solo()[0];
    page.put(
        thread,
        watch("Zed releases", &[(5, Outcome::Quiet, "No change.")]),
    );
    demo::heard();

    page.click("pause-watch");
    let pause = |paused| Request::PauseWatch { thread, paused };
    assert_eq!(demo::heard(), [pause(true)]);
    page.click("pause-watch");
    assert_eq!(demo::heard(), [pause(false)]);

    page.click("edit-watch");
    page.press("end");
    page.input(" and previews");
    page.click("save-watch");
    let changed = WatchSpec {
        name: "Zed releases and previews".into(),
        ..spec("", WatchKind::Change)
    };
    let asked = Request::SetWatch {
        thread,
        spec: Some(changed),
    };
    assert_eq!(demo::heard(), [asked]);
    assert_eq!(page.label("watch-title"), "Zed releases and previews");

    page.click("check-watch");
    assert_eq!(demo::heard(), [Request::CheckWatch { thread }]);

    // A slip does not end it.
    page.click("remove-watch");
    assert!(page.act(|window, cx| window.has_active_dialog(cx)));
    page.press("enter"); // Cancel has the focus
    assert_eq!(demo::heard(), []);
    page.click("remove-watch");
    page.click("ok");
    assert_eq!(demo::heard(), [Request::SetWatch { thread, spec: None }]);
    assert!(page.shows("empty"));
}

#[gpui_kit::test]
async fn what_needs_the_user_comes_first_and_says_why(cx: &mut TestAppContext) {
    let mut page = open(1280., cx).await;
    let solo = page.solo();
    let quiet = (10, Outcome::Quiet, "No change.");
    page.put(solo[0], watch("Quiet", &[quiet]));
    page.put(
        solo[1],
        watch("News", &[(5, Outcome::Changed, "Version 2"), quiet]),
    );
    let blocked = watch("Blocked", &[(5, Outcome::Blocked, "Sign in first")]);
    // As the daemon does, a block pauses it.
    assert!(blocked.paused);
    page.put(solo[2], blocked);
    assert_eq!(page.names(), ["Blocked", "News", "Quiet"]);
    assert!(page.label("watch-notice").contains("Sign in first"));

    page.click(("watch", key(solo[1])));
    assert_eq!(page.label("watch-title"), "News");
    assert_eq!(
        page.see(("watch", key(solo[1]))).unwrap().selected(),
        Some(true)
    );
    let readings = |page: &mut Page| {
        let all = page.act(|window, _| test_support::snapshots(window));
        all.iter()
            .filter(|e| {
                matches!(e.path().last(), Some(ElementId::NamedInteger(name, _)) if name.as_ref() == "reading")
            })
            .count()
    };
    assert_eq!(readings(&mut page), 2);
    page.click("only-news");
    assert_eq!(readings(&mut page), 1, "the quiet check is left out");

    // The daemon would refuse these while the agent works.
    page.status(solo[1], AgentStatus::Working);
    assert!(page.is_off("check-watch"));
    page.status(solo[1], AgentStatus::Waiting);
    assert_eq!(page.names()[1], "News", "both need the user, by name");
    assert!(page.label(("watch", key(solo[1]))).contains("Needs you"));
}

async fn stays_inside(width: f32, cx: &mut TestAppContext) {
    let mut page = open(width, cx).await;
    let thread = page.solo()[0];
    let long = "a name with no hope of fitting on one line ".repeat(2);
    let long = &long[..80];
    page.put(thread, watch(long, &[(5, Outcome::Blocked, long)]));
    let inside = |page: &mut Page, ids: &[&'static str]| {
        for id in ids {
            let bounds = page.see(*id).unwrap_or_else(|| panic!("no {id}")).bounds();
            assert!(bounds.left() >= px(0.), "{id}: {bounds:?}");
            assert!(bounds.right() <= px(width), "{id}: {bounds:?}");
        }
    };
    assert!(!page.shows("watch-title"), "the list comes first");
    inside(&mut page, &["new-watch"]);
    page.click(("watch", key(thread)));
    assert!(!page.shows("watches"), "one at a time");
    inside(
        &mut page,
        &[
            "watch-title",
            "check-watch",
            "pause-watch",
            "edit-watch",
            "remove-watch",
            "watch-notice",
            "answer-watch",
            "open-conversation",
        ],
    );
    page.click("edit-watch");
    inside(
        &mut page,
        &[
            "kind-change",
            "kind-report",
            "watch-every",
            "watch-terms",
            "save-watch",
        ],
    );
    let down = ScrollDelta::Pixels(point(px(0.), px(-2000.)));
    page.act(|window, cx| window.scroll(("watch-form", key(thread)), down, cx));
    page.click("cancel-watch");
    assert!(page.shows("watch-title"), "back to the watch");
    page.click("all-watches");
    assert!(page.shows("watches"));
}

#[gpui_kit::test]
async fn a_small_window_has_room_for_everything(cx: &mut TestAppContext) {
    stays_inside(820., cx).await;
}

#[gpui_kit::test]
async fn a_phone_has_room_for_everything(cx: &mut TestAppContext) {
    stays_inside(390., cx).await;
}
