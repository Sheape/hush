//! The sidebar, the window around it, the palette and notifications, on made-up data.
//! Import kit types by name: `use gpui_kit::*` shadows Rust's `#[test]`.

use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, Bounds, Empty, IntoElement as _, Pixels, Point, Role,
    Size, TestAppContext, VisualTestContext, Window, WindowBounds, WindowOptions, px, size,
    test::{ElementSnapshot, TestQueryExt as _, TestWindowExt as _},
};
use hush_app::{
    command_palette::rank,
    demo,
    fleet::{DaemonId, Fleet, FleetExt as _},
    nav::{self, Route},
    prefs::Prefs,
    probe,
    shell::{
        Shell,
        notify::{self, Note, System, Wanted},
    },
    sidebar::{
        Sidebar,
        outline::{Group, Known, Line, Outline, Reach},
    },
    theme::{self, TextSize},
    ui::{FINGER, Touch},
};
use hush_core::{
    agent::{Agent, AgentStatus},
    event::Event,
    ids::{AgentId, ProjectId, ThreadId},
    project::Thread,
    state::State,
    time::Timestamp,
};
use hush_net::client::View;
use proptest::{collection::vec, prelude::*};
use std::{cell::RefCell, collections::BTreeMap, rc::Rc, sync::LazyLock, time::Duration};
use uuid::Uuid;

const LARGE: Size<Pixels> = size(px(1320.), px(860.));
const SMALL: Size<Pixels> = size(px(820.), px(520.));

/// The app in a window, to be driven like a user would.
struct Desk<'a> {
    window: AnyWindowHandle,
    cx: &'a mut TestAppContext,
}

impl<'a> Desk<'a> {
    async fn open(cx: &'a mut TestAppContext) -> Self {
        Self::with(demo::views(), LARGE, None, cx).await
    }

    async fn with(
        views: Vec<View>,
        size: Size<Pixels>,
        system: Option<Rc<dyn System>>,
        cx: &'a mut TestAppContext,
    ) -> Self {
        Self::start(Prefs::default(), views, size, system, cx).await
    }

    async fn start(
        prefs: Prefs,
        views: Vec<View>,
        size: Size<Pixels>,
        system: Option<Rc<dyn System>>,
        cx: &'a mut TestAppContext,
    ) -> Self {
        let opened = cx.update(|cx| {
            hush_app::init(prefs, cx);
            demo::install_views(views, cx);
            cx.set_reduce_motion(true);
            let bounds = Bounds::new(Point::default(), size);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            };
            gpui_kit::open_window(options, cx, |window, cx| {
                cx.new(|cx| {
                    let mut shell = Shell::new(window, cx);
                    if let Some(system) = system {
                        shell.notify_through(system, window, cx);
                    }
                    shell
                })
            })
        });
        let window = opened.await.expect("the window opens").0;
        let mut desk = Self { window, cx };
        desk.draw();
        desk
    }

    fn draw(&mut self) {
        for _ in 0..2 {
            self.cx.run_until_parked();
            self.cx
                .update_window(self.window, |_, window, cx| window.render_frame(cx))
                .unwrap();
        }
        self.cx.run_until_parked();
    }

    fn act<R>(&mut self, act: impl FnOnce(&mut Window, &mut App) -> R) -> R {
        let result = self
            .cx
            .update_window(self.window, |_, window, cx| act(window, cx))
            .unwrap();
        self.draw();
        result
    }

    fn press(&mut self, keys: &str) {
        self.act(|window, cx| window.press(keys, cx));
    }
    fn type_text(&mut self, text: &str) {
        self.act(|window, cx| window.input(text, cx));
    }
    fn click(&mut self, id: impl Into<gpui_kit::ElementId>) {
        let id = id.into();
        self.act(|window, cx| window.click(id, cx));
    }
    fn wait(&mut self, time: Duration) {
        self.cx.executor().advance_clock(time);
        self.draw();
    }

    fn find(&mut self, id: impl Into<gpui_kit::ElementId>) -> Option<ElementSnapshot> {
        let id = id.into();
        self.act(|window, _| window.try_find(id))
    }
    fn shows(&mut self, id: &'static str) -> bool {
        self.find(id).is_some()
    }

    fn go(&mut self, page: &str) {
        self.act(|_, cx| nav::go(demo::route(page, cx).expect("a demo page"), cx));
    }
    fn route(&mut self) -> Route {
        self.cx.update(|cx| nav::current(cx))
    }
    fn thread(&mut self, page: &str) -> ThreadId {
        match self.cx.update(|cx| demo::route(page, cx)) {
            Some(Route::Thread(id)) => id,
            _ => panic!("{page} is a thread"),
        }
    }

    /// Opens the project of `page` in the rail.
    fn open_project_of(&mut self, page: &str) -> gpui_kit::SharedString {
        let thread = self.thread(page);
        let project = self
            .cx
            .update(|cx| cx.fleet().thread(thread).unwrap().project);
        let row = gpui_kit::SharedString::from(format!("project-{project}"));
        self.click(row.clone());
        row
    }

    /// The threads in view from top to bottom.
    fn listed(&mut self) -> Vec<ThreadId> {
        let titles = self.act(|window, _| window.find_all("title"));
        let thread = |title: &ElementSnapshot| {
            let mut path = title.path().iter().rev();
            path.find_map(|id| id.to_string().strip_prefix("thread-")?.parse().ok())
        };
        titles.iter().filter_map(thread).collect()
    }

    /// The thread's lead is in another state from now on.
    fn turn(&mut self, thread: ThreadId, status: AgentStatus) {
        self.cx.update(|cx| {
            let (daemon, mut agents) = {
                let fleet = cx.fleet();
                let daemon = fleet.thread(thread).expect("a thread").daemon;
                let agents: Vec<Agent> =
                    fleet.thread_agents(thread).map(|a| a.it.clone()).collect();
                (daemon, agents)
            };
            for agent in &mut agents {
                agent.status = match agent.parent {
                    None => status,
                    Some(_) => AgentStatus::Done,
                };
                let event = Event::Agent {
                    agent: agent.clone(),
                };
                demo::happen(daemon, event, cx);
            }
        });
        self.wait(Duration::from_millis(150));
    }
}

fn row(thread: ThreadId) -> gpui_kit::SharedString {
    format!("thread-{thread}").into()
}

// The window.

#[gpui_kit::test]
async fn titles_line_up_whatever_the_number_of_faces(cx: &mut TestAppContext) {
    let mut desk = Desk::open(cx).await;
    let titles = desk.act(|window, _| window.find_all("title"));
    assert!(titles.len() > 5);
    let left = titles[0].bounds().left();
    assert!(titles.iter().all(|title| title.bounds().left() == left));
}

#[gpui_kit::test]
async fn a_small_window_shows_the_side_panel_over_the_page(cx: &mut TestAppContext) {
    let mut desk = Desk::with(demo::views(), SMALL, None, cx).await;
    desk.go("thread");
    assert!(!desk.shows("drawer"));
    desk.press("secondary-alt-b");
    let drawer = desk.find("drawer").expect("the panel is over the page");
    assert_eq!(drawer.bounds().right(), SMALL.width);
    desk.press("escape");
    assert!(!desk.shows("drawer"));
    // It is not taken along to another page, nor does it keep the keyboard.
    desk.press("secondary-alt-b");
    desk.go("team");
    assert!(!desk.shows("drawer"));
    desk.press("secondary-u");
    assert_eq!(desk.route(), Route::Usage);
}

#[gpui_kit::test]
async fn the_layout_and_folded_projects_survive_a_restart(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("app.json");
    let mut desk = Desk::start(Prefs::load(file.clone()), demo::views(), LARGE, None, cx).await;
    let all = desk.listed();
    desk.press("secondary-0");
    desk.press("left");
    let folded = desk.listed();
    assert_ne!(folded, all);
    desk.press("secondary-b");
    assert!(!desk.shows("sidebar"));
    let mut desk = Desk::start(Prefs::load(file), demo::views(), LARGE, None, desk.cx).await;
    assert!(!desk.shows("sidebar"));
    desk.press("secondary-b");
    assert_eq!(desk.listed(), folded);
}

// The list.

#[gpui_kit::test]
async fn touch_rows_keep_their_words_and_buttons_apart_at_any_text_size(cx: &mut TestAppContext) {
    let opened = cx.update(|cx| {
        cx.set_global(Touch {
            open_url: Rc::new(|_| {}),
            text_scale: 1.,
            notifications: Rc::new(|_| Empty.into_any_element()),
        });
        hush_app::init(Prefs::default(), cx);
        demo::install(cx);
        gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
            cx.new(|cx| Sidebar::new(window, cx))
        })
    });
    let window = opened.await.expect("the window opens").0;
    let mut desk = Desk { window, cx };
    for width in [320., 360., 411., 480.] {
        desk.cx
            .simulate_window_resize(window, size(px(width), px(6000.)));
        for (text, scale) in [
            (TextSize::Normal, 1.),
            (TextSize::Largest, 1.),
            (TextSize::Largest, 1.3),
            (TextSize::Largest, 2.),
        ] {
            desk.act(|_, cx| {
                cx.global_mut::<Touch>().text_scale = scale;
                theme::set_text_size(text, cx);
            });
            let at = format!("{width}, {text:?} x {scale}");
            let (mut rows, titles, states, buttons) = desk.act(|window, _| {
                let buttons = window.find_all_by_role(Role::Button);
                let rows: Vec<_> = buttons
                    .iter()
                    .filter(|e| {
                        let id = e.path().last().unwrap().to_string();
                        id.starts_with("thread-") || id.starts_with("project-")
                    })
                    .cloned()
                    .collect();
                (
                    rows,
                    window.find_all("title"),
                    window.find_all("state"),
                    buttons,
                )
            });
            rows.sort_by(|a, b| a.bounds().top().partial_cmp(&b.bounds().top()).unwrap());
            assert!(titles.len() > 5 && titles.len() == states.len(), "{at}");
            for pair in rows.windows(2) {
                assert!(pair[0].bounds().bottom() <= pair[1].bounds().top(), "{at}");
            }
            for (title, state) in titles.iter().zip(&states) {
                let row = rows.iter().find(|row| title.path().starts_with(row.path()));
                let row = row.expect("a title is in a row").bounds();
                let (title, state) = (title.bounds(), state.bounds());
                assert!(title.top() >= row.top(), "{at}: {title:?} in {row:?}");
                assert!(title.bottom() <= state.top(), "{at}: {title:?} {state:?}");
                assert!(state.bottom() <= row.bottom(), "{at}: {state:?} in {row:?}");
                assert!(title.size.width >= px(120.), "{at}: {title:?}");
            }
            for row in &rows {
                let inside = |e: &&ElementSnapshot| {
                    e.path().starts_with(row.path()) && e.path() != row.path()
                };
                for button in buttons.iter().filter(inside) {
                    let (button, row) = (button.bounds(), row.bounds());
                    assert!(
                        button.size.width >= FINGER && button.size.height >= FINGER,
                        "{at}: {button:?}"
                    );
                    assert!(
                        button.top() >= row.top()
                            && button.bottom() <= row.bottom()
                            && button.right() <= px(width),
                        "{at}: {button:?} in {row:?}"
                    );
                }
            }
        }
    }
}

#[gpui_kit::test]
async fn rows_stay_under_the_pointer_and_sort_when_it_leaves(cx: &mut TestAppContext) {
    let mut desk = Desk::open(cx).await;
    let done = desk.thread("review");
    desk.open_project_of("review");
    let before = desk.listed();
    assert_ne!(before[0], done);

    desk.act(|window, cx| window.hover(row(done), cx));
    desk.turn(done, AgentStatus::Waiting);
    assert_eq!(desk.listed(), before, "nothing moves under the pointer");

    desk.act(|window, cx| window.hover("title-machines", cx));
    let after = desk.listed();
    let place = |list: &[ThreadId]| list.iter().position(|id| *id == done).unwrap();
    assert!(
        place(&after) < place(&before),
        "it needs the user, so it goes up"
    );
}

#[gpui_kit::test]
async fn a_pointer_left_on_the_list_does_not_stop_it_for_good(cx: &mut TestAppContext) {
    let mut desk = Desk::open(cx).await;
    let done = desk.thread("review");
    desk.open_project_of("review");
    let before = desk.listed();
    desk.act(|window, cx| window.hover(row(done), cx));
    desk.turn(done, AgentStatus::Waiting);
    desk.wait(Duration::from_secs(9));
    assert_ne!(desk.listed(), before);
}

#[gpui_kit::test]
async fn the_keyboard_moves_folds_and_opens(cx: &mut TestAppContext) {
    let mut desk = Desk::open(cx).await;
    desk.go("usage");
    desk.press("secondary-0");
    let all = desk.listed();
    assert!(!all.is_empty());
    desk.press("left"); // the first row is a project
    assert!(desk.listed().is_empty());
    desk.press("right");
    assert_eq!(desk.listed(), all);
    desk.press("right"); // into the project
    desk.press("enter");
    assert_eq!(desk.route(), Route::Thread(all[0]));

    desk.press("secondary-0");
    desk.press("left"); // back to its project
    desk.press("down");
    desk.press("right");
    let others = desk.listed();
    assert!(others.iter().all(|thread| !all.contains(thread)));
    assert_eq!(desk.route(), Route::Thread(all[0]), "looking is not going");
    desk.press("enter");
    assert_eq!(desk.route(), Route::Thread(others[0]));
}

#[gpui_kit::test]
async fn archived_threads_wait_behind_a_toggle(cx: &mut TestAppContext) {
    let mut desk = Desk::open(cx).await;
    let thread = desk.thread("review");
    desk.go("review");
    let current = desk.listed().len();
    desk.press("secondary-0");
    desk.press("e");
    assert_eq!(desk.listed().len(), current - 1);
    assert!(!desk.listed().contains(&thread));
    desk.click("archive");
    assert!(desk.listed().contains(&thread));
    desk.click("archive");
    assert!(!desk.listed().contains(&thread));
    let archived = |desk: &mut Desk| {
        let archived = |cx: &mut App| cx.fleet().thread(thread).unwrap().archived;
        desk.cx.update(archived)
    };
    assert!(archived(&mut desk));
    desk.click("undo");
    assert!(!archived(&mut desk));
    assert!(desk.listed().contains(&thread));
}

#[gpui_kit::test]
async fn deleting_asks_first(cx: &mut TestAppContext) {
    let mut desk = Desk::open(cx).await;
    let thread = desk.thread("lanes");
    desk.go("lanes");
    let exists = |desk: &mut Desk| desk.cx.update(|cx| cx.fleet().thread(thread).is_some());
    let delete = || Box::new(hush_app::sidebar::DeleteThread);

    desk.act(|window, cx| window.dispatch_action(delete(), cx));
    assert!(desk.shows("worktrees"), "it says what stays on disk");
    desk.press("enter"); // Cancel has the focus
    assert!(exists(&mut desk));

    desk.wait(Duration::from_secs(1));
    desk.act(|window, cx| window.dispatch_action(delete(), cx));
    desk.click("ok");
    assert!(!exists(&mut desk));
    assert_eq!(desk.route(), Route::NewThread);
}

#[gpui_kit::test]
async fn searching_filters_titles_at_once_and_then_finds_messages(cx: &mut TestAppContext) {
    let mut desk = Desk::open(cx).await;
    let review = desk.thread("review");
    desk.press("secondary-p");
    desk.type_text("retry upl");
    assert_eq!(desk.listed(), [review]);
    desk.press("enter");
    assert_eq!(desk.route(), Route::Thread(review));

    desk.press("secondary-p"); // selects what is there
    desk.type_text("jitter");
    assert!(desk.listed().is_empty());
    desk.wait(Duration::from_secs(1));
    desk.go("usage");
    desk.press("secondary-p");
    desk.press("enter");
    assert_eq!(desk.route(), Route::Thread(review));

    desk.press("secondary-p");
    desk.press("escape");
    let listed = desk.listed();
    assert!(listed.len() > 1 && listed.contains(&review));
}

#[gpui_kit::test]
async fn a_project_is_left_and_found_again_at_the_same_thread(cx: &mut TestAppContext) {
    let mut desk = Desk::open(cx).await;
    desk.go("review");
    let review = desk.thread("review");
    let first = desk.listed();
    assert!(first.contains(&review));
    let home = desk.open_project_of("review");
    desk.open_project_of("thread");
    assert!(!desk.listed().contains(&review));
    desk.click(home);
    assert_eq!(desk.route(), Route::Thread(review));
    assert_eq!(desk.listed(), first);
}

#[gpui_kit::test]
async fn a_narrow_window_shows_the_projects_over_the_page(cx: &mut TestAppContext) {
    let mut desk = Desk::with(demo::views(), SMALL, None, cx).await;
    desk.go("thread");
    assert!(!desk.shows("sidebar"));
    desk.press("secondary-b");
    let rail = desk.find("rail-drawer").expect("the rail is over the page");
    assert_eq!(rail.bounds().left(), px(0.));
    desk.press("escape");
    assert!(!desk.shows("rail-drawer"));
    desk.press("secondary-p");
    desk.type_text("retry upl");
    desk.press("enter");
    let review = desk.thread("review");
    assert_eq!(desk.route(), Route::Thread(review));
    assert!(!desk.shows("rail-drawer"), "it leaves with what was chosen");
}

#[gpui_kit::test]
async fn nothing_overlaps_in_the_title_bar_of_a_small_window(cx: &mut TestAppContext) {
    // A tiling window manager does not care for the least size the window asks for.
    for width in [390., 600., 720., 900., 1100., 1240.] {
        let mut desk = Desk::with(demo::views(), size(px(width), px(520.)), None, cx).await;
        desk.go("review");
        let ids = [
            "scope-assistant",
            "scope-projects",
            "breadcrumb",
            "open-inbox",
            "open-watchlists",
            "open-experiments",
            "title-waiting",
            "title-limits",
            "title-machines",
            "palette",
            "title-more",
            "toggle-side-panel",
        ];
        let shown: Vec<_> = ids
            .into_iter()
            .filter_map(|id| Some((id, desk.find(id)?.bounds())))
            .collect();
        for pair in shown.windows(2) {
            let ((left, a), (right, b)) = (&pair[0], &pair[1]);
            assert!(a.right() <= b.left(), "{left} and {right} at {width}");
        }
        let (last, place) = shown.last().unwrap();
        assert_eq!(*last, "toggle-side-panel");
        assert!(place.right() <= px(width), "{last} at {width}");
    }
}

#[gpui_kit::test]
async fn panels_first_shown_later_have_their_usual_width(cx: &mut TestAppContext) {
    let width = |desk: &mut Desk, id| f32::from(desk.find(id).unwrap().bounds().size.width);
    let mut desk = Desk::open(cx).await;
    desk.go("review");
    let (rail, side) = (width(&mut desk, "sidebar"), width(&mut desk, "side-panel"));
    assert!(
        (rail - 212.).abs() < 2. && (side - 312.).abs() < 2.,
        "{rail} {side}"
    );
    for page in ["usage", "team"] {
        desk.go(page);
    }
    assert_eq!(width(&mut desk, "sidebar"), rail);
    assert_eq!(width(&mut desk, "side-panel"), side);
}

/// Closed with its panel, it can be opened again.
async fn side_talk_opens(size: Size<Pixels>, panel: &'static str, cx: &mut TestAppContext) {
    let mut desk = Desk::with(demo::views(), size, None, cx).await;
    let thread = desk.thread("thread");
    let head = desk.cx.update(|cx| {
        let fleet = cx.fleet();
        let items = &fleet.transcript(thread).unwrap().items;
        items.iter().find_map(|item| item.reply_to).unwrap()
    });
    desk.go("thread");
    desk.act(|_, cx| nav::go_to(thread, nav::Spot::Item(head), cx));
    if desk.shows("side-panel") {
        desk.press("secondary-alt-b");
    }
    for _ in 0..2 {
        assert!(!desk.shows("side-talk") && !desk.shows("side-panel"));
        desk.click((gpui_kit::ElementId::from("replies"), head.to_string()));
        assert!(desk.shows("side-talk") && desk.shows(panel));
        desk.press("secondary-alt-b");
    }
    assert!(!desk.shows("side-talk") && !desk.shows("side-panel"));
}

#[gpui_kit::test]
async fn a_side_talk_brings_its_panel_along(cx: &mut TestAppContext) {
    side_talk_opens(LARGE, "side-talk", cx).await;
}

#[gpui_kit::test]
async fn a_side_talk_opens_over_a_narrow_page(cx: &mut TestAppContext) {
    side_talk_opens(size(px(820.), px(860.)), "drawer", cx).await;
}

#[gpui_kit::test]
async fn threads_of_a_machine_that_went_away_stay_readable(cx: &mut TestAppContext) {
    let mut desk = Desk::open(cx).await;
    let away = desk.cx.update(|cx| cx.daemons().read(cx).list()[1].id);
    let theirs: Vec<ThreadId> = desk.cx.update(|cx| {
        let fleet = cx.fleet();
        let threads = fleet.threads().filter(|t| t.daemon == away);
        threads.map(|t| t.id).collect()
    });
    let machines = |desk: &mut Desk| {
        let glance = desk.find("title-machines").unwrap();
        glance.label().unwrap().to_string()
    };
    assert_eq!(machines(&mut desk), "3 of 3 machines online");
    desk.act(|_, cx| demo::lose(away, Some("The connection was closed."), cx));
    assert!(desk.find(("lost", 1_usize)).is_some());
    // The other daemon still reaches it, but the app does not.
    assert_eq!(machines(&mut desk), "2 of 3 machines online");
    desk.press("secondary-p");
    let title = desk
        .cx
        .update(|cx| cx.fleet().thread(theirs[0]).unwrap().title.clone());
    desk.type_text(&title);
    assert_eq!(desk.listed(), [theirs[0]]);
    desk.press("enter");
    assert_eq!(desk.route(), Route::Thread(theirs[0]));
    desk.act(|_, cx| demo::lose(away, None, cx));
    assert!(desk.find(("lost", 1_usize)).is_none());
}

#[gpui_kit::test]
async fn thousands_of_threads_draw_only_what_is_in_view(cx: &mut TestAppContext) {
    let mut desk = Desk::with(demo::many(40, 100), LARGE, None, cx).await;
    assert!(desk.listed().len() < 40);
    let renders = |desk: &mut Desk| desk.cx.update(|cx| probe::renders("sidebar", cx));
    let before = renders(&mut desk);
    desk.cx.update(demo::play);
    for _ in 0..40 {
        desk.cx.executor().advance_clock(Duration::from_millis(50));
        desk.cx.run_until_parked();
    }
    assert_eq!(
        renders(&mut desk),
        before,
        "agents at work change nothing here"
    );
}

// The palette.

#[gpui_kit::test]
async fn the_palette_puts_what_is_meant_first(cx: &mut TestAppContext) {
    let mut desk = Desk::open(cx).await;
    let review = desk.thread("review");
    let cases = [
        ("nt", Route::NewThread),
        ("fleet", Route::Fleet),
        ("usa", Route::Usage),
        ("backoff retry", Route::Thread(review)),
        ("rtry upl", Route::Thread(review)),
    ];
    for (text, route) in cases {
        let away = if route == Route::Fleet {
            "usage"
        } else {
            "fleet"
        };
        desk.go(away);
        desk.press("secondary-k");
        desk.type_text(text);
        desk.press("enter");
        desk.wait(Duration::from_secs(1));
        assert_eq!(desk.route(), route, "{text}");
    }
}

// First run.

#[gpui_kit::test]
async fn the_first_run_says_what_is_missing(cx: &mut TestAppContext) {
    let mut desk = Desk::with(vec![View::default()], LARGE, None, cx).await;
    desk.act(|_, cx| demo::lose(DaemonId::LOCAL, Some("Not installed."), cx));
    assert!(desk.shows("start-daemon"));
    desk.click("connect-machine");
    assert!(desk.shows("pair"));
    assert!(!desk.shows("start-daemon"));
    desk.press("secondary-,");
    assert!(!desk.shows("first-run"), "settings can always be reached");
}

#[gpui_kit::test]
async fn the_first_project_is_added_but_not_trusted_yet(cx: &mut TestAppContext) {
    let mut views = demo::views();
    views.truncate(1);
    views[0].state.projects.clear();
    views[0].state.threads.clear();
    let mut desk = Desk::with(views, LARGE, None, cx).await;
    desk.click("add-first-project");
    desk.type_text("/Users/robin/code");
    desk.press("enter");
    desk.type_text("kelp");
    desk.press("enter");
    desk.wait(Duration::from_secs(1));
    let trusted: Vec<bool> = desk.cx.update(|cx| {
        let fleet = cx.fleet();
        fleet.projects().map(|project| project.trusted).collect()
    });
    assert_eq!(trusted, [false]);
    assert!(!desk.shows("first-run"));
    assert!(desk.shows("trust"), "the page asks");
}

// Notifications.

#[derive(Default)]
struct Recorder {
    shown: RefCell<Vec<Note>>,
    withdrawn: RefCell<Vec<String>>,
    badge: RefCell<usize>,
}

impl System for Recorder {
    fn show(&self, note: Note, _: &mut App) {
        self.shown.borrow_mut().push(note);
    }
    fn withdraw(&self, tag: &str, _: &mut App) {
        self.withdrawn.borrow_mut().push(tag.into());
    }
    fn badge(&self, count: usize, _: &mut App) {
        *self.badge.borrow_mut() = count;
    }
}

impl Recorder {
    fn take(&self) -> Vec<Note> {
        std::mem::take(&mut self.shown.borrow_mut())
    }
}

impl Desk<'_> {
    fn leave(&mut self) {
        VisualTestContext::from_window(self.window, self.cx).deactivate_window();
    }
    fn come_back(&mut self) {
        self.act(|window, _| window.activate_window());
    }
}

#[gpui_kit::test]
async fn notes_come_only_while_the_app_is_not_in_front(cx: &mut TestAppContext) {
    let system = Rc::new(Recorder::default());
    let mut desk = Desk::with(demo::views(), LARGE, Some(system.clone()), cx).await;
    let thread = desk.thread("review");
    assert_eq!(*system.badge.borrow(), 2);
    desk.come_back();
    desk.turn(thread, AgentStatus::Waiting);
    desk.wait(Duration::from_secs(30));
    assert_eq!(system.take(), []);
    assert_eq!(*system.badge.borrow(), 3);

    desk.leave();
    desk.turn(thread, AgentStatus::Working);
    desk.wait(Duration::from_secs(30));
    assert_eq!(system.take(), [], "work is no news");
    desk.turn(thread, AgentStatus::Done);
    desk.wait(Duration::from_secs(30));
    let shown = system.take();
    assert_eq!(shown.len(), 1);
    assert_eq!(shown[0].title, "Retry uploads with backoff");
    assert_eq!(shown[0].body, "Finished, in tidepool-api");

    desk.act(|_, cx| notify::open(&shown[0].tag, cx));
    assert_eq!(desk.route(), Route::Thread(thread));
    desk.come_back();
    assert_eq!(*system.withdrawn.borrow(), [shown[0].tag.clone()]);
}

#[gpui_kit::test]
async fn a_storm_becomes_one_note_and_moments_none(cx: &mut TestAppContext) {
    let system = Rc::new(Recorder::default());
    let mut desk = Desk::with(demo::views(), LARGE, Some(system.clone()), cx).await;
    desk.leave();
    let threads: Vec<ThreadId> = desk.cx.update(|cx| {
        let fleet = cx.fleet();
        fleet.threads().map(|t| t.id).collect()
    });
    for thread in &threads {
        desk.turn(*thread, AgentStatus::Working);
    }
    // It looks finished until the next agent starts.
    desk.turn(threads[0], AgentStatus::Done);
    desk.turn(threads[0], AgentStatus::Working);
    desk.wait(Duration::from_secs(30));
    assert_eq!(system.take(), []);

    for round in 0..6 {
        for thread in &threads {
            let status = match round % 2 {
                0 => AgentStatus::Waiting,
                _ => AgentStatus::Working,
            };
            desk.turn(*thread, status);
        }
    }
    desk.wait(Duration::from_secs(30));
    // A minute at most went by.
    assert!(system.take().len() <= 6);

    for thread in &threads {
        desk.turn(*thread, AgentStatus::Failed);
    }
    desk.wait(Duration::from_secs(30));
    let shown = system.take();
    assert!((1..=2).contains(&shown.len()), "{shown:?}");
    assert!(shown[0].body.ends_with("failed"), "{shown:?}");
}

#[gpui_kit::test]
async fn unwanted_notes_and_badges_do_not_come(cx: &mut TestAppContext) {
    let system = Rc::new(Recorder::default());
    let mut desk = Desk::with(demo::views(), LARGE, Some(system.clone()), cx).await;
    let thread = desk.thread("review");
    let off = Wanted {
        needs_you: false,
        badge: false,
        ..Wanted::default()
    };
    desk.act(|_, cx| off.set(cx));
    desk.leave();
    desk.turn(thread, AgentStatus::Waiting);
    desk.wait(Duration::from_secs(30));
    assert_eq!(system.take(), []);
    assert_eq!(*system.badge.borrow(), 0);
}

// The order, whatever the fleet does.

/// Few enough threads that two fleets share most.
const THREADS: u8 = 12;

#[derive(Debug, Clone)]
struct It {
    project: u8,
    status: AgentStatus,
    at: i64,
    archived: bool,
    /// Which of two daemons has it.
    second: bool,
}

fn threads() -> impl Strategy<Value = BTreeMap<u8, It>> {
    let status = prop::sample::select(vec![
        AgentStatus::Idle,
        AgentStatus::Working,
        AgentStatus::Waiting,
        AgentStatus::Done,
        AgentStatus::Failed,
    ]);
    let thread = (0..3_u8, status, 0..50_i64, prop::bool::weighted(0.2)).prop_map(
        |(project, status, at, archived)| It {
            second: project == 2,
            project,
            status,
            at,
            archived,
        },
    );
    prop::collection::btree_map(0..THREADS, thread, 0..THREADS as usize)
}

fn id<T: From<Uuid>>(kind: u8, n: u8) -> T {
    Uuid::from_u128(u128::from(kind) << 8 | u128::from(n)).into()
}

static EXAMPLE: LazyLock<State> = LazyLock::new(|| demo::views().remove(0).state);

fn views(threads: &BTreeMap<u8, It>) -> [View; 2] {
    let mut views = [View::default(), View::default()];
    let thread = EXAMPLE.threads.values().next().expect("a thread");
    let agent = &EXAMPLE.agents[&thread.lead];
    let project = EXAMPLE.projects.values().next().expect("a project");
    for (n, it) in threads {
        let state = &mut views[usize::from(it.second)].state;
        let project_id: ProjectId = id(1, it.project);
        let mut project = project.clone();
        project.id = project_id;
        state.projects.insert(project_id, project);
        let lead: AgentId = id(3, *n);
        let thread = Thread {
            id: id(2, *n),
            project: project_id,
            lead,
            archived: it.archived,
            updated_at: Timestamp(it.at),
            ..thread.clone()
        };
        let agent = Agent {
            id: lead,
            thread: thread.id,
            parent: None,
            status: it.status,
            updated_at: Timestamp(it.at),
            ..agent.clone()
        };
        state.threads.insert(thread.id, thread);
        state.agents.insert(lead, agent);
    }
    views
}

fn outline(views: &[View; 2], second_online: bool, held: Option<&Outline>) -> Outline {
    let known = |n: u32, online| Known {
        id: Fleet::of([(n, true, &VIEW as &View)])
            .projects()
            .next()
            .expect("a project")
            .daemon,
        name: format!("machine {n}").into(),
        reach: if online {
            Reach::Online
        } else {
            Reach::Offline
        },
    };
    let daemons = [known(0, true), known(1, second_online)];
    let fleet = Fleet::of([(0, true, &views[0]), (1, second_online, &views[1])]);
    Outline::of(&fleet, &daemons, held)
}

static VIEW: LazyLock<View> = LazyLock::new(|| demo::views().remove(0));

fn ids(outline: &Outline) -> Vec<ThreadId> {
    outline.threads().map(|line| line.id).collect()
}

/// Rows that were there stay in order, and what is new to a project comes after them.
/// The archive is a list of its own: who was in there is new to the project.
fn check_held(old: &[Group], new: &[Group]) -> Result<(), TestCaseError> {
    let place = |group: &Group| old.iter().position(|g| g.id == group.id);
    let places: Vec<usize> = new.iter().map(|g| place(g).unwrap_or(usize::MAX)).collect();
    prop_assert!(places.is_sorted(), "projects {places:?}");
    for group in new {
        let old = old.iter().find(|g| g.id == group.id);
        let place = |line: &Line| {
            let mut old = old.iter().flat_map(|g| &g.threads);
            old.position(|t| t.id == line.id).unwrap_or(usize::MAX)
        };
        let places: Vec<usize> = group.threads.iter().map(place).collect();
        prop_assert!(places.is_sorted(), "{places:?}");
    }
    Ok(())
}

/// Found by the property test below, which took places in the archive for places in the
/// project.
#[test]
fn a_thread_restored_while_rows_are_held_goes_last() {
    let thread = |at, archived| It {
        project: 1,
        status: AgentStatus::Idle,
        at,
        archived,
        second: false,
    };
    let before = BTreeMap::from([
        (2, thread(0, true)),
        (3, thread(1, false)),
        (9, thread(0, false)),
    ]);
    let after = BTreeMap::from([(2, thread(9, false)), (9, thread(0, false))]);
    let old = outline(&views(&before), true, None);
    let new = outline(&views(&after), true, Some(&old));
    assert_eq!(ids(&new), [id(2, 9), id(2, 2)]);
}

proptest! {
    #[test]
    fn who_needs_the_user_comes_first_and_nobody_is_lost(
        threads in threads(),
        online in any::<bool>(),
    ) {
        let outline = outline(&views(&threads), online, None);
        let mut listed = ids(&outline);
        listed.sort();
        let all: Vec<ThreadId> = threads.keys().map(|n| id(2, *n)).collect();
        prop_assert_eq!(listed, all);

        let place = |line: &Line| {
            let active = line.online && line.status.is_active();
            let since = if active { i64::MAX } else { line.status.since.0 };
            (line.needs_you(), since)
        };
        for group in outline.projects.iter().chain(&outline.archived) {
            prop_assert!(group.threads.is_sorted_by_key(|line| std::cmp::Reverse(place(line))));
        }
        let needs = |g: &Group| g.waiting() == 0;
        prop_assert!(outline.projects.is_sorted_by_key(needs));
        for line in outline.archived.iter().flat_map(|g| &g.threads) {
            prop_assert!(line.archived);
        }
    }

    #[test]
    fn a_step_of_an_agent_at_work_changes_nothing(threads in threads(), later in 50..99_i64) {
        let before = outline(&views(&threads), true, None);
        let mut moved = threads.clone();
        for it in moved.values_mut() {
            if matches!(it.status, AgentStatus::Working | AgentStatus::Waiting) {
                it.at = later;
            }
        }
        prop_assert_eq!(before, outline(&views(&moved), true, None));
    }

    #[test]
    fn rows_keep_their_order_while_held(before in threads(), after in threads()) {
        let old = outline(&views(&before), true, None);
        let new = outline(&views(&after), true, Some(&old));
        let mut listed = ids(&new);
        listed.sort();
        let all: Vec<ThreadId> = after.keys().map(|n| id(2, *n)).collect();
        prop_assert_eq!(listed, all);

        check_held(&old.projects, &new.projects)?;
        check_held(&old.archived, &new.archived)?;
    }

    // The palette's ranking.

    #[test]
    fn what_is_typed_from_a_title_finds_it(
        title in "[a-zA-Zäöüß]{1,8}( [a-zA-Zäöüß]{1,8}){0,4}",
        pick in vec(any::<prop::sample::Index>(), 1..3),
        length in 1..9_usize,
    ) {
        let words: Vec<&str> = title.split(' ').collect();
        let picked = pick.iter().map(|at| words[at.index(words.len())]);
        let picked: Vec<String> = picked.map(|w| w.chars().take(length).collect()).collect();
        let query = picked.join(" ");
        let fit = rank::fit(&rank::words(&query), &rank::Text::new(&title), &[]);
        let fit = fit.expect("the start of its words finds a title");
        let found: String = rank::as_bytes(&title, &fit.marks)
            .into_iter()
            .map(|at| &title[at])
            .collect();
        prop_assert!(!found.is_empty());
        let mut end = 0;
        for mark in &fit.marks {
            prop_assert!(mark.start >= end && mark.start < mark.end);
            end = mark.end;
        }
    }

    #[test]
    fn every_word_has_to_be_found(
        title in "[a-c ]{0,12}", beside in "[a-c ]{0,12}", query in "[a-c]{1,3}( [a-c]{1,3}){0,2}",
    ) {
        let title = rank::Text::new(&title);
        let beside = [rank::Text::new(&beside)];
        let all = rank::fit(&rank::words(&query), &title, &beside).is_some();
        let each = query
            .split(' ')
            .all(|word| rank::fit(&rank::words(word), &title, &beside).is_some());
        prop_assert_eq!(all, each);
    }

    #[test]
    fn a_better_find_ranks_higher(word in "[b-y]{3,6}", other in "[0-9]{3,8}") {
        let points = |title: String| {
            let fit = rank::fit(&rank::words(&word), &rank::Text::new(&title), &[]);
            fit.expect("it is in there").points
        };
        let whole = points(format!("{word} {other}"));
        let later = points(format!("{other} {word}"));
        let start = points(format!("{other} {word}zz"));
        let inside = points(format!("{other} a{word}z"));
        prop_assert!(whole > later && later > start && start > inside);
    }
}
