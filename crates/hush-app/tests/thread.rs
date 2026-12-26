//! A thread's page, driven as a user would. Import kit types by name: `use gpui_kit::*`
//! shadows Rust's `#[test]`.

#[path = "../../hush-net/tests/common/mod.rs"]
mod common;

use common::Fixture;
use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, Bounds, ClipboardItem, ElementId, Empty,
    IntoElement as _, Pixels, Point, ScrollDelta, TestAppContext, Window, WindowBounds,
    WindowOptions, point, px, size,
    test::{TestQueryExt as _, TestWindowExt as _},
};
use hush_app::{
    demo,
    fleet::{self, DaemonId, FleetExt as _, Secrets},
    nav::{self, Route},
    prefs::Prefs,
    probe,
    shell::Shell,
    theme::{self, TextSize},
    ui::{Touch, fmt},
};
use hush_core::{
    agent::{Agent, AgentOrigin, AgentStatus},
    event::Event,
    harness::HarnessKind,
    ids::*,
    orchestration::{Task, TaskState},
    project::Thread,
    request::{Request, RequestBody},
    time::Timestamp,
    transcript::*,
    usage::{UsageRecord, UsageTotal},
};
use hush_store::Store;
use std::{
    rc::Rc,
    time::{Duration, Instant},
};
use tokio::runtime::Runtime;

struct Page<'a> {
    window: AnyWindowHandle,
    thread: ThreadId,
    cx: &'a mut TestAppContext,
}

async fn show(cx: &mut TestAppContext, wide: f32, high: f32) -> AnyWindowHandle {
    let opened = cx.update(|cx| {
        cx.set_reduce_motion(true); // so that dialogs are there at once
        let bounds = Bounds::new(Point::default(), size(px(wide), px(high)));
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            ..Default::default()
        };
        gpui_kit::open_window(options, cx, |window, cx| {
            cx.new(|cx| Shell::new(window, cx))
        })
    });
    opened.await.expect("the window opens").0
}

async fn open<'a>(page: &str, wide: f32, cx: &'a mut TestAppContext) -> Page<'a> {
    open_sized(page, wide, 860., cx).await
}

async fn open_sized<'a>(page: &str, wide: f32, high: f32, cx: &'a mut TestAppContext) -> Page<'a> {
    let thread = cx.update(|cx| {
        hush_app::init(Prefs::default(), cx);
        demo::install(cx);
        let route = demo::route(page, cx).expect("a demo page");
        nav::go(route, cx);
        match route {
            Route::Thread(thread) => thread,
            _ => panic!("a thread"),
        }
    });
    let window = show(cx, wide, high).await;
    let mut page = Page { window, thread, cx };
    page.settle();
    page
}

/// The button that floats over the rows of a transcript scrolled up.
fn to_latest() -> ElementId {
    (ElementId::from("rows"), "jump-to-latest").into()
}

impl Page<'_> {
    fn act<R>(&mut self, act: impl FnOnce(&mut Window, &mut App) -> R) -> R {
        let result = self
            .cx
            .update_window(self.window, |_, window, cx| act(window, cx));
        self.settle();
        result.expect("the window is open")
    }
    fn settle(&mut self) {
        for _ in 0..3 {
            self.cx.executor().advance_clock(Duration::from_millis(200));
            self.cx.run_until_parked();
            self.cx
                .update_window(self.window, |_, window, cx| window.render_frame(cx))
                .expect("the window is open");
        }
    }
    fn click(&mut self, id: impl Into<ElementId>) {
        self.act(|window, cx| window.click(id, cx));
    }
    fn press(&mut self, keys: &str) {
        self.act(|window, cx| window.press(keys, cx));
    }
    fn write(&mut self, text: &str) {
        self.press("secondary-a");
        self.act(|window, cx| window.input(text, cx));
    }
    fn shows(&mut self, id: impl Into<ElementId>) -> bool {
        self.act(|window, _| window.try_find(id).is_some_and(|found| found.visible()))
    }
    fn copied(&mut self) -> Option<String> {
        let read = |cx: &mut App| cx.read_from_clipboard().and_then(|item| item.text());
        self.cx.update(read)
    }
    fn happens(&mut self, event: Event) {
        self.act(|_, cx| demo::happen(DaemonId::LOCAL, event, cx));
    }
    fn labels(&mut self) -> Vec<String> {
        let label = |e: gpui_kit::base::test_support::ElementSnapshot| {
            e.label().map(|label| label.to_string())
        };
        self.act(|window, _| window.elements().into_iter().filter_map(label).collect())
    }
    fn labelled(&mut self, label: &str) -> usize {
        self.act(|window, _| window.find_all_by_label(label).len())
    }
    fn scroll(&mut self, by: f32) {
        let delta = ScrollDelta::Pixels(point(px(0.), px(by)));
        self.act(|window, cx| window.scroll("transcript", delta, cx));
    }
    /// Open the folded runs on screen, the lowest first so that the others stay.
    fn unfold(&mut self) {
        self.act(|window, cx| {
            let button = window.try_find(to_latest()).map(|button| button.bounds());
            let runs = window.elements().into_iter().rev().filter(|e| {
                let run = matches!(e.path().last(), Some(ElementId::NamedInteger(name, _)) if name == "run");
                let covered = button.is_some_and(|button| button.contains(&e.bounds().center()));
                run && e.visible() && !covered && e.expanded() == Some(false)
            });
            for run in runs.collect::<Vec<_>>() {
                window.click(run.path().last().unwrap().clone(), cx);
            }
        });
    }
    /// An item comes in or changes, and is brought to the top, out of its run.
    fn look_at(&mut self, item: Item) {
        let (thread, id) = (item.thread, item.id);
        self.happens(Event::Item { item });
        self.act(|_, cx| nav::go_to(thread, nav::Spot::Item(id), cx));
    }
    fn send_to(&mut self, recipient: AgentId, draft: &str) {
        self.click("composer");
        self.act(|window, cx| window.input(draft, cx));
        self.press("enter");
        let last = self.items().pop().unwrap();
        assert!(matches!(&last.body, ItemBody::Prompt { text, .. } if text == draft));
        assert_eq!(last.agent, recipient);
    }
    fn thread(&mut self) -> Thread {
        let thread = self.thread;
        self.cx
            .update(|cx| cx.fleet().thread(thread).expect("there").it.clone())
    }
    fn agents(&mut self) -> Vec<Agent> {
        let thread = self.thread;
        self.cx.update(|cx| {
            cx.fleet()
                .thread_agents(thread)
                .map(|a| a.it.clone())
                .collect()
        })
    }
    fn items(&mut self) -> Vec<Item> {
        let thread = self.thread;
        self.cx
            .update(|cx| cx.fleet().transcript(thread).expect("loaded").items.clone())
    }
}

fn of(part: &'static str, id: ItemId) -> ElementId {
    (ElementId::from(part), id.to_string()).into()
}

fn face(agent: AgentId) -> ElementId {
    ElementId::Uuid(agent.as_uuid())
}

#[gpui_kit::test]
async fn the_title_is_changed_in_place(cx: &mut TestAppContext) {
    let mut page = open("thread", 1320., cx).await;
    let before = page.thread().title;
    page.click("thread-title");
    page.write("Never mind");
    page.press("escape");
    assert_eq!(page.thread().title, before);

    page.press("secondary-alt-r");
    page.write("  Faster uploads ");
    page.press("enter");
    assert_eq!(page.thread().title, "Faster uploads");
    assert!(!page.shows("title-input"));

    page.click("thread-title");
    page.write(" ");
    page.press("enter");
    assert_eq!(
        page.thread().title,
        "Faster uploads",
        "a thread keeps a title"
    );
}

#[gpui_kit::test]
async fn links_are_pasted_edited_and_removed(cx: &mut TestAppContext) {
    let mut page = open("solo", 1320., cx).await;
    let before = page.thread().links.len();
    let url = "https://github.com/acme/skylark/pull/77";
    page.cx.update(|cx| {
        cx.write_to_clipboard(ClipboardItem::new_string(format!(" {url}\n")));
    });
    page.press("secondary-alt-l");
    page.press("enter"); // what was copied is filled in
    let links = page.thread().links;
    assert_eq!(links.len(), before + 1);
    assert_eq!(links[before].url, url);

    page.click(("link-menu", before));
    page.press("down");
    page.press("enter");
    page.click("link-url");
    page.write("not an address");
    page.press("enter");
    assert!(page.shows("link-url"), "it says what is wrong and stays");
    assert_eq!(page.thread().links[before].url, url);
    page.write("https://example.org/plan");
    page.click("link-title");
    page.write("The plan");
    page.press("enter");
    let links = page.thread().links;
    assert_eq!(links.len(), before + 1, "changed, not added");
    assert_eq!(links[before].url, "https://example.org/plan");
    assert_eq!(links[before].title.as_deref(), Some("The plan"));

    page.click(("link-menu", before));
    page.press("up"); // the last one is Remove
    page.press("enter");
    assert_eq!(page.thread().links.len(), before);
}

#[gpui_kit::test]
async fn stopping_several_agents_asks_first(cx: &mut TestAppContext) {
    let mut page = open("busy", 1320., cx).await;
    let active = |page: &mut Page| {
        let agents = page.agents();
        agents.iter().filter(|a| a.status.is_active()).count()
    };
    let running = active(&mut page);
    assert!(running > 1);
    page.click("stop");
    assert_eq!(active(&mut page), running, "not before the answer");
    page.press("escape");
    assert_eq!(active(&mut page), running);
    page.press("secondary-.");
    page.click("ok");
    assert_eq!(active(&mut page), 0);
    assert!(!page.shows("stop"), "nothing is left to stop");
}

#[gpui_kit::test]
async fn an_agent_chosen_in_the_strip_filters_and_is_written_to(cx: &mut TestAppContext) {
    let mut page = open("team", 1320., cx).await;
    let lead = page.thread().lead;
    let other = page.agents().into_iter().find(|a| a.id != lead).unwrap();
    page.click(face(other.id));
    let of_others = |page: &mut Page| {
        let agents = page.agents();
        let others = agents.iter().filter(|a| a.id != other.id);
        others
            .map(|a| page.labelled(&a.persona.name))
            .collect::<Vec<_>>()
    };
    let shown = of_others(&mut page);
    assert!(
        shown.iter().all(|n| *n == 0),
        "others still speak: {shown:?}"
    );

    page.send_to(other.id, "Only for you");

    // Once more shows everyone, and so do the keys.
    page.click(face(other.id));
    page.press("secondary-alt-right");
    page.press("secondary-alt-up");
    let everyone = page.act(|window, _| window.find("everyone").selected());
    assert_eq!(everyone, Some(true));
}

#[gpui_kit::test]
async fn an_agent_gets_another_name_and_face(cx: &mut TestAppContext) {
    let mut page = open("solo", 1320., cx).await;
    let agent = page.agents().remove(0);
    page.act(|window, cx| window.right_click(face(agent.id), cx));
    page.press("down");
    page.press("enter");
    page.click("agent-name");
    page.write("Marmalade");
    page.click(("face", 3_usize));
    page.click("save");
    let now = page.agents().remove(0).persona;
    assert_eq!(now.name, "Marmalade");
    assert_ne!(now.avatar_seed, agent.persona.avatar_seed);
}

/// The messages of the thread, oldest first.
/// The messages of the main conversation: replies are read beside it.
fn messages(items: &[Item]) -> Vec<(ItemId, String)> {
    let text = |item: &Item| match &item.body {
        ItemBody::Text { text } | ItemBody::Prompt { text, .. } => Some((item.id, text.clone())),
        _ => None,
    };
    let main = items.iter().filter(|item| item.reply_to.is_none());
    main.filter_map(text).collect()
}

#[gpui_kit::test]
async fn a_message_is_copied_with_the_button_and_the_menu(cx: &mut TestAppContext) {
    let mut page = open("solo", 1320., cx).await;
    let items = page.items();
    let (last, text) = messages(&items).pop().unwrap();
    page.act(|window, cx| window.hover(of("message", last), cx));
    page.click(of("copy", last));
    assert_eq!(page.copied(), Some(text.clone()));

    page.cx
        .update(|cx| cx.write_to_clipboard(ClipboardItem::new_string("else".into())));
    page.act(|window, cx| window.right_click(of("message", last), cx));
    page.press("down");
    page.press("enter");
    assert_eq!(page.copied(), Some(text));
}

#[gpui_kit::test]
async fn any_message_is_copied_with_the_keys(cx: &mut TestAppContext) {
    let mut page = open("thread", 1320., cx).await;
    let items = page.items();
    let all = messages(&items);
    page.click("composer");
    page.act(|window, cx| window.input("half a thought", cx));
    for up in [0, 1, 3, all.len() + 5] {
        page.press("secondary-alt-c");
        assert!(page.shows("pick-message"));
        for _ in 0..up {
            page.press("up");
        }
        let (item, text) = &all[(all.len() - 1).saturating_sub(up)];
        assert!(page.shows(of("message", *item)));
        page.press("enter");
        assert_eq!(page.copied().as_ref(), Some(text));
        assert!(!page.shows("pick-message"));
    }
    // Back in the composer, and at the end.
    page.press("secondary-a");
    page.press("secondary-c");
    assert_eq!(page.copied().as_deref(), Some("half a thought"));
    assert!(page.shows(of("message", all.last().unwrap().0)));

    page.press("secondary-alt-c");
    page.press("up");
    page.press("down");
    page.press("escape");
    assert!(!page.shows("pick-message"));
    assert_eq!(page.copied().as_deref(), Some("half a thought"));
    // A click elsewhere ends it too. Only the window in front hears of that.
    page.act(|window, _| window.activate_window());
    page.press("secondary-alt-c");
    page.click("composer");
    assert!(!page.shows("pick-message"));
}

#[gpui_kit::test]
async fn a_delegation_opens_the_agent_that_was_started(cx: &mut TestAppContext) {
    let mut page = open("thread", 1320., cx).await;
    let started = page.items().into_iter().find_map(|item| match item.body {
        ItemBody::AgentStarted { agent } => Some((item.id, agent)),
        _ => None,
    });
    let (item, agent) = started.expect("someone delegated");
    let thread = page.thread;
    page.act(|_, cx| nav::go_to(thread, nav::Spot::Item(item), cx));
    let started = |e: &gpui_kit::base::test_support::ElementSnapshot| matches!(e.path().last(), Some(ElementId::NamedInteger(name, _)) if name == "started");
    let agents = page.agents();
    let name = &agents.iter().find(|a| a.id == agent).unwrap().persona.name;
    page.act(|window, cx| {
        let cards = window.elements().into_iter().filter(started);
        let card = cards
            .filter(|e| e.label().is_some_and(|label| label.contains(name.as_str())))
            .find(|e| e.visible());
        window.click(card.expect("on screen").path().last().unwrap().clone(), cx);
    });
    let chosen = page.act(|window, _| window.find(face(agent)).selected());
    assert_eq!(chosen, Some(true));
}

async fn from_fleet<'a>(name: &str, wide: f32, cx: &'a mut TestAppContext) -> Page<'a> {
    let thread = cx.update(|cx| {
        hush_app::init(Prefs::default(), cx);
        let mut views = demo::views();
        for transcript in views[0].state.transcripts.values_mut() {
            transcript.items.clear();
        }
        demo::install_views(views, cx);
        nav::go(Route::Fleet, cx);
        let Some(Route::Thread(thread)) = demo::route(name, cx) else {
            panic!("a demo thread")
        };
        thread
    });
    let window = show(cx, wide, 3000.).await;
    let mut page = Page { window, thread, cx };
    page.settle();
    page
}

#[gpui_kit::test]
async fn an_agent_on_the_fleet_page_opens_in_its_thread(cx: &mut TestAppContext) {
    let mut page = from_fleet("thread", 1320., cx).await;
    let lead = page.thread().lead;
    let agents = page.agents();
    let shown = |window: &mut Window, _: &mut App| {
        let mut workers = agents.iter().filter(|a| a.origin == AgentOrigin::Delegated);
        workers.find_map(|agent| {
            let label = format!("Open the thread of {}", agent.persona.name);
            let row = window.find_all_by_label(&label).into_iter().next()?;
            // One with cores on two machines has a row in the card of each.
            let mut above = row.path().iter();
            let card = above
                .find(|id| matches!(id, ElementId::NamedInteger(name, _) if name == "machine"))?;
            let (card, own) = (card.clone(), row.path().last()?.clone());
            row.visible().then_some((agent.id, card, own))
        })
    };
    let (agent, card, row) = page.act(shown).expect("a worker is on the page");
    let click = |page: &mut Page| {
        page.act(|window, cx| window.within(card.clone()).click(row.clone(), cx));
    };
    let thread = page.thread;
    click(&mut page);
    assert_eq!(page.cx.update(|cx| nav::current(cx)), Route::Thread(thread));
    assert!(!page.shows("transcript"));
    page.happens(said(thread, lead, "Lead's answer".into()));
    page.happens(said(thread, agent, "Worker's answer".into()));
    let items = page.items();
    let (first, second) = (items[0].id, items[1].id);
    assert!(page.shows(of("message", second)));
    assert!(!page.shows(of("message", first)));
    page.send_to(agent, "For the worker");

    page.act(|_, cx| nav::go_to(thread, nav::Spot::Item(first), cx));
    assert!(page.shows(of("message", first)));
    assert!(page.shows(of("message", second)));
    page.send_to(lead, "For the lead");

    page.click("view-page");
    assert!(page.shows("page-blocks"));
    page.act(|_, cx| nav::go(Route::Fleet, cx));
    page.act(|_, cx| nav::go(Route::Thread(thread), cx));
    assert!(page.shows("page-blocks"));
    page.act(|_, cx| nav::go(Route::Fleet, cx));
    click(&mut page);
    assert!(!page.shows("page-blocks"));
    assert!(page.shows(of("message", second)));
    assert!(!page.shows(of("message", first)));
    page.send_to(agent, "Back to the worker");
    page.click("view-map");
    page.act(|_, cx| nav::go_to(thread, nav::Spot::Agent(agent), cx));
    assert!(page.shows(of("message", second)));
    assert!(!page.shows(of("message", first)));
}

#[gpui_kit::test]
async fn a_link_to_this_thread_closes_the_project_drawer(cx: &mut TestAppContext) {
    let mut page = open("thread", 820., cx).await;
    let thread = page.thread;
    let (item, _) = messages(&page.items()).pop().unwrap();
    page.press("secondary-b");
    assert!(page.shows("rail-drawer"));
    page.act(|_, cx| nav::go_to(thread, nav::Spot::Item(item), cx));
    assert!(!page.shows("rail-drawer"));
    assert!(page.shows(of("message", item)));
}

#[gpui_kit::test]
async fn a_long_prompt_is_cut_until_all_of_it_is_asked_for(cx: &mut TestAppContext) {
    let mut page = open("solo", 1320., cx).await;
    let lead = page.thread().lead;
    let mut event = said(page.thread, lead, String::new());
    let Event::Item { item } = &mut event else {
        unreachable!()
    };
    let id = item.id;
    let lines: Vec<String> = (0..40)
        .map(|n| format!("Line {n} of what I want."))
        .collect();
    let text = lines.join("\n\n");
    item.body = ItemBody::Prompt {
        text: text.clone(),
        from: None,
        images: Vec::new(),
    };
    page.happens(event);
    let tall =
        |page: &mut Page| page.act(|window, _| window.find(of("message", id)).bounds().size.height);
    let cut = tall(&mut page);
    page.act(|window, cx| window.right_click(of("message", id), cx));
    page.press("down");
    page.press("enter");
    assert_eq!(page.copied(), Some(text), "copying gives all of it");
    page.click(of("more", id));
    assert!(tall(&mut page) > cut * 2.);
    // The button is at the end of it.
    page.press("secondary-alt-down");
    page.click(of("more", id));
    assert_eq!(tall(&mut page), cut);
}

#[gpui_kit::test]
async fn the_board_of_a_team_follows_its_tasks(cx: &mut TestAppContext) {
    let mut page = open("team", 1320., cx).await;
    let thread = page.thread;
    let tasks = |page: &mut Page| -> Vec<Task> {
        let read = |cx: &mut App| {
            let fleet = cx.fleet();
            fleet.thread_tasks(thread).map(|t| t.it.clone()).collect()
        };
        page.cx.update(read)
    };
    let shown = |page: &mut Page| -> Vec<String> {
        let state = |label: &String| {
            [", In progress", ", Open", ", Waits", ", Done"]
                .iter()
                .any(|s| label.ends_with(s))
        };
        page.labels().into_iter().filter(state).collect()
    };
    let before = tasks(&mut page);
    assert_eq!(shown(&mut page).len(), before.len());
    let waits = |task: &Task, all: &[Task]| {
        let open = |id: &TaskId| {
            all.iter()
                .any(|t| t.id == *id && t.state != TaskState::Done)
        };
        task.state == TaskState::Open && task.blocked_by.iter().any(open)
    };
    let blocked = before
        .iter()
        .find(|t| waits(t, &before))
        .expect("one waits");
    let line = |title: &str, state: &str| format!("{title}, {state}");
    assert!(shown(&mut page).contains(&line(&blocked.title, "Waits")));

    // Everything it waits for gets done.
    for mut task in before.clone() {
        if blocked.blocked_by.contains(&task.id) {
            task.state = TaskState::Done;
            page.happens(Event::Task { task });
        }
    }
    let now = shown(&mut page);
    assert!(now.contains(&line(&blocked.title, "Open")), "{now:?}");
    let last = now.iter().rposition(|l| !l.ends_with("Done")).unwrap();
    let first = now.iter().position(|l| l.ends_with("Done")).unwrap();
    assert!(last < first, "what is done comes last: {now:?}");

    // A long board folds what is done.
    for n in 0..12 {
        let mut task = before[0].clone();
        task.id = TaskId::new();
        task.title = format!("Old task {n}");
        task.state = TaskState::Done;
        page.happens(Event::Task { task });
    }
    let done = |page: &mut Page| shown(page).iter().filter(|l| l.ends_with("Done")).count();
    assert_eq!(done(&mut page), 0);
    page.click("finished-tasks");
    assert!(done(&mut page) >= 12);
    let task = Task {
        state: TaskState::Dropped,
        ..tasks(&mut page).pop().unwrap()
    };
    let title = task.title.clone();
    page.happens(Event::Task { task });
    assert!(
        !shown(&mut page).iter().any(|l| l.starts_with(&title)),
        "dropped"
    );
}

fn used(agent: &Agent, total: UsageTotal) -> Event {
    let record = UsageRecord {
        key: "turn".into(),
        agent: agent.id,
        thread: agent.thread,
        project: ProjectId::new(),
        machine: agent.machine,
        turn: None,
        harness: agent.spec.harness,
        model: String::new(),
        tokens: total.tokens,
        cost: None,
        on_plan: None,
        at: Timestamp::now(),
    };
    Event::Usage { record, total }
}

#[gpui_kit::test]
async fn a_thread_says_who_pays_for_it(cx: &mut TestAppContext) {
    let mut page = open("solo", 1320., cx).await;
    let agent = page.agents().remove(0);
    let usage = page.cx.update(|cx| cx.fleet().agent_usage(agent.id));
    assert!(usage.micro_usd > 0, "something to say");
    let mut spend = |harness, total: UsageTotal| -> Vec<String> {
        let mut agent = agent.clone();
        agent.spec.harness = harness;
        page.happens(Event::Agent {
            agent: agent.clone(),
        });
        page.happens(used(&agent, total));
        page.cx.executor().advance_clock(Duration::from_secs(6)); // it asks at most that often
        page.settle();
        let kinds = ["Paid", "Covered by plans", "Cost: ", "At API prices"];
        let mut labels = page.labels();
        labels.retain(|label| kinds.iter().any(|kind| label.starts_with(kind)));
        labels
    };
    let nothing = UsageTotal::default();
    assert_eq!(spend(HarnessKind::ClaudeCode, nothing), ["Cost: None yet"]);
    // In the demo everything but DeepSeek is on a plan, and Freehand never says.
    let cases = [
        (HarnessKind::ClaudeCode, "Covered by plans"),
        (HarnessKind::DeepSeek, "Paid"),
        (HarnessKind::Freehand, "Paid or covered"),
    ];
    for (n, (harness, kind)) in cases.into_iter().enumerate() {
        let mut total = usage;
        total.micro_usd += 1_000_000 * n as u64;
        let line = format!("{kind}: {}", fmt::cost(&total).unwrap());
        assert_eq!(spend(harness, total), [line], "and nothing else");
    }
}

#[gpui_kit::test]
async fn a_thread_of_a_lost_machine_says_so_until_it_is_back(cx: &mut TestAppContext) {
    let mut page = open("solo", 1320., cx).await;
    let (away, thread) = page.cx.update(|cx| {
        let fleet = cx.fleet();
        let away = fleet.threads().find(|t| t.daemon != DaemonId::LOCAL);
        let away = away.expect("the Linux box has threads");
        (away.daemon, away.id)
    });
    // It was never opened, so nothing of it is here.
    page.cx.update(|cx| {
        let mut views = demo::views();
        views[1].state.transcripts.remove(&thread);
        demo::install_views(views, cx);
    });
    page.act(|_, cx| demo::lose(away, Some("No answer."), cx));
    page.act(|_, cx| nav::go(Route::Thread(thread), cx));
    let says = |page: &mut Page, title: &str| page.labels().iter().any(|l| l.contains(title));
    assert!(says(&mut page, "Not loaded"), "{:?}", page.labels());
    assert!(says(&mut page, "Was working") && !page.shows("stop"));
    page.act(|_, cx| demo::lose(away, None, cx));
    assert!(says(&mut page, "Loading the conversation"));
    assert!(!says(&mut page, "Was working") && page.shows("stop"));
}

/// A finished step to look into, wherever it is folded away.
fn calls(items: &[Item]) -> impl Iterator<Item = (ItemId, &ToolCall)> {
    items.iter().filter_map(|item| match &item.body {
        ItemBody::Tool(call) => Some((item.id, call)),
        _ => None,
    })
}

#[gpui_kit::test]
async fn a_tool_row_unfolds_to_what_went_in_and_out(cx: &mut TestAppContext) {
    let mut page = open("thread", 1320., cx).await;
    let items = page.items();
    let (edit, _) = calls(&items).find(|(_, call)| call.diff.is_some()).unwrap();
    // As from a search: it unfolds the run around it and brings it to the top, clear of
    // what floats above the end.
    let thread = page.thread;
    page.act(|_, cx| nav::go_to(thread, nav::Spot::Item(edit), cx));
    let tall = |page: &mut Page| {
        page.act(|window, _| {
            let details = window.try_find(of("details", edit))?;
            Some(details.bounds().size.height)
        })
    };
    assert_eq!(tall(&mut page), None);
    page.click(of("tool", edit));
    assert!(tall(&mut page).is_some_and(|tall| tall > px(60.)), "a diff");
    page.click(of("tool", edit));
    assert_eq!(tall(&mut page), None);
}

fn called(
    thread: ThreadId,
    agent: AgentId,
    class: ToolClass,
    name: &str,
    title: &str,
    status: ToolStatus,
) -> Item {
    let call = ToolCall {
        call_id: title.into(),
        name: name.into(),
        class,
        title: title.into(),
        input: Default::default(),
        output: String::new(),
        diff: None,
        status,
        exit_code: None,
    };
    Item {
        id: ItemId::new(),
        agent,
        thread,
        turn: None,
        at: Timestamp::now(),
        started_at: None,
        ended_at: None,
        reactions: Vec::new(),
        reply_to: None,
        streaming: status == ToolStatus::Running,
        body: ItemBody::Tool(call),
    }
}

#[gpui_kit::test]
async fn a_call_that_waits_for_the_user_says_so(cx: &mut TestAppContext) {
    let mut page = open("solo", 1320., cx).await;
    let lead = page.thread().lead;
    let call = |title| {
        let (class, status) = (ToolClass::Command, ToolStatus::Running);
        let mut item = called(page.thread, lead, class, "Bash", title, status);
        item.at = Timestamp(item.at.0 - 35_000);
        item
    };
    let (asked, other) = (call("push"), call("build"));
    let asks = |item: Option<ItemId>| Request {
        id: RequestId::new(),
        agent: lead,
        thread: asked.thread,
        at: Timestamp::now(),
        item,
        body: RequestBody::Approval {
            title: "push".into(),
            detail: None,
            always: None,
        },
    };
    page.look_at(other.clone());
    page.look_at(asked.clone());
    // A harness that does not name the call: no guess, although only one can be meant.
    let unnamed = asks(None);
    page.happens(Event::RequestOpened {
        request: unnamed.clone(),
    });
    assert_eq!(page.labelled("Command: push, Running"), 1);
    page.happens(Event::RequestClosed {
        request: unnamed.id,
        thread: unnamed.thread,
    });

    let request = asks(Some(asked.id));
    page.happens(Event::RequestOpened {
        request: request.clone(),
    });
    assert_eq!(page.labelled("Command: push, Waiting for you"), 1);
    assert_eq!(page.labelled("Command: build, Running"), 1);
    page.act(|_, cx| demo::lose(DaemonId::LOCAL, Some("No answer."), cx));
    assert_eq!(page.labelled("Command: push, Was waiting for you"), 1);
    page.act(|_, cx| demo::lose(DaemonId::LOCAL, None, cx));

    // Answered in the card. From then on the time is its own.
    page.click("allow");
    assert_eq!(page.labelled("Command: push, Running"), 1);
    let mut items = page.items().into_iter();
    let mut item = items.find(|item| item.id == asked.id).unwrap();
    let started = item.started_at.expect("it was allowed");
    let ItemBody::Tool(done) = &mut item.body else {
        unreachable!()
    };
    done.status = ToolStatus::Ok;
    item.ended_at = Some(started.plus(Duration::from_millis(400)));
    page.look_at(item.clone());
    assert_eq!(page.labelled("Command: push, Done"), 1, "35 s of waiting");
    item.ended_at = Some(started.plus(Duration::from_secs(3)));
    page.look_at(item);
    assert_eq!(page.labelled("Command: push, Done, 3s"), 1);

    // Denied, it never ran.
    let request = asks(Some(other.id));
    page.happens(Event::RequestOpened { request });
    page.click("deny");
    assert_eq!(page.labelled("Command: build, Declined"), 1);
}

#[gpui_kit::test]
async fn a_tool_call_is_named_once(cx: &mut TestAppContext) {
    let mut page = open("solo", 1320., cx).await;
    let lead = page.thread().lead;
    // Name and title as the adapters give them.
    let cases = [
        (
            ToolClass::Mcp,
            "find",
            "tidepool: find",
            "Tool: tidepool: find, Done",
        ),
        (
            ToolClass::Mcp,
            "mcp__tidepool__find",
            "tidepool: find",
            "Tool: tidepool: find, Done",
        ),
        (
            ToolClass::Mcp,
            "tidepool_find",
            "tidepool: find",
            "Tool: tidepool: find, Done",
        ),
        (
            ToolClass::Other,
            "Skill",
            "Skill: commit",
            "Tool: Skill: commit, Done",
        ),
        (
            ToolClass::Other,
            "Ask",
            "Which one?",
            "Tool: Ask Which one?, Done",
        ),
    ];
    for (class, name, title, label) in cases {
        let item = called(page.thread, lead, class, name, title, ToolStatus::Ok);
        let id = item.id;
        page.look_at(item);
        let shown = page.act(|window, _| {
            let row = window.find(of("tool", id));
            row.label().map(|label| label.to_string())
        });
        assert_eq!(shown.as_deref(), Some(label));
    }
}

#[gpui_kit::test]
async fn a_finished_tool_says_how_long_it_took(cx: &mut TestAppContext) {
    let mut page = open("solo", 1320., cx).await;
    let lead = page.thread().lead;
    let started = Timestamp::now();
    let cases = [
        ("quick", Some(999), ToolStatus::Ok, "Command: quick, Done"),
        (
            "slow",
            Some(125_400),
            ToolStatus::Ok,
            "Command: slow, Done, 2m 05s",
        ),
        (
            "broken",
            Some(1_000),
            ToolStatus::Failed,
            "Command: broken, Failed, 1s",
        ),
        ("unseen", None, ToolStatus::Ok, "Command: unseen, Done"),
        // It may have done nothing but wait for the user.
        (
            "stopped",
            Some(9_000),
            ToolStatus::Cancelled,
            "Command: stopped, Cancelled",
        ),
    ];
    for (title, took, status, label) in cases {
        let mut item = called(page.thread, lead, ToolClass::Command, "Bash", title, status);
        item.at = started;
        item.ended_at = took.map(|ms| started.plus(Duration::from_millis(ms)));
        page.look_at(item);
        assert_eq!(page.labelled(label), 1, "{:?}", page.labels());
    }
}

#[gpui_kit::test]
async fn going_back_to_the_latest_leaves_the_row_below_alone(cx: &mut TestAppContext) {
    let mut page = open("thread", 1320., cx).await;
    // Up from the end until the button covers the middle of a row that unfolds.
    let covered = (0..160).find_map(|_| {
        page.scroll(10.);
        page.act(|window, _| {
            let button = window.try_find(to_latest())?.bounds();
            let rows = window.elements().into_iter();
            let mut rows = rows.filter(|row| row.bounds().contains(&button.center()));
            rows.find(|row| row.expanded() == Some(false))
                .and_then(|row| row.path().last().cloned())
        })
    });
    let row = covered.expect("a row under the button");
    page.click(to_latest());
    assert!(!page.shows(to_latest()), "at the end");
    let open = page.act(|window, _| window.find(row).expanded());
    assert_eq!(open, Some(false));
}

#[gpui_kit::test]
async fn reading_on_from_the_top_skips_nothing(cx: &mut TestAppContext) {
    let mut page = open("thread", 1320., cx).await;
    let said = messages(&page.items()).into_iter();
    let mut left: Vec<ItemId> = said.map(|(id, _)| id).collect();
    page.scroll(100_000.);
    for _ in 0..80 {
        page.unfold();
        page.act(|window, _| {
            left.retain(|id| {
                !window
                    .try_find(of("message", *id))
                    .is_some_and(|m| m.visible())
            });
        });
        page.scroll(-200.);
    }
    assert!(left.is_empty(), "never on screen: {left:?}");
}

#[gpui_kit::test]
async fn a_search_hit_is_shown_even_inside_a_folded_run(cx: &mut TestAppContext) {
    let mut page = open("thread", 1320., cx).await;
    let lead = page.thread().lead;
    let items = page.items();
    let hits: Vec<ItemId> = calls(&items).map(|(id, _)| id).collect();
    let hit = |id| nav::Spot::Item(id);
    for id in [hits[0], *hits.last().unwrap()] {
        page.click(face(lead)); // which may hide it
        let thread = page.thread;
        page.act(|_, cx| nav::go_to(thread, hit(id), cx));
        assert!(page.shows(of("tool", id)));
    }
}

#[gpui_kit::test]
async fn a_message_opens_above_the_composer_in_a_narrow_window(cx: &mut TestAppContext) {
    let mut page = open("thread", 820., cx).await;
    let thread = page.thread;
    let all = messages(&page.items());
    for (id, _) in &all {
        // Each time as if nothing had been looked at yet.
        page.act(|_, cx| nav::go(Route::Fleet, cx));
        page.act(|_, cx| nav::go_to(thread, nav::Spot::Item(*id), cx));
        assert!(page.shows(of("message", *id)), "{id:?}");
        let (message, over) = page.act(|window, _| {
            // The approval stands above the composer.
            let over = window.try_find("requests").or(window.try_find("composer"));
            let message = window.find(of("message", *id)).bounds();
            (message, over.expect("a composer").bounds())
        });
        assert!(
            message.top() + px(20.) < over.top(),
            "{id:?}: {message:?} under {over:?}"
        );
    }
}

#[gpui_kit::test]
async fn a_lane_follows_the_destination_before_messages_arrive(cx: &mut TestAppContext) {
    let mut page = from_fleet("lanes", 640., cx).await;
    let thread = page.thread;
    let lead = page.thread().lead;
    let agents = page.agents();
    let last = agents.last().unwrap().id;
    page.act(|_, cx| nav::go_to(thread, nav::Spot::Agent(last), cx));
    page.happens(said(thread, lead, "First lane".into()));
    page.happens(said(thread, last, "Last lane".into()));
    let items = page.items();
    assert!(page.shows(of("message", items[1].id)));
    assert!(!page.shows(of("message", items[0].id)));
    page.send_to(last, "For this lane");

    let middle = agents[1].id;
    let Event::Item { item } = said(thread, middle, "The search result".into()) else {
        unreachable!()
    };
    let hit = item.id;
    page.act(|_, cx| nav::go_to(thread, nav::Spot::Item(hit), cx));
    page.happens(Event::Item { item });
    assert!(page.shows(of("message", hit)));
    assert!(!page.shows(of("message", items[1].id)));
    page.send_to(middle, "For the search result");
}

#[gpui_kit::test]
async fn a_search_hit_in_a_lane_brings_the_lane(cx: &mut TestAppContext) {
    let mut page = open("lanes", 820., cx).await;
    let last = page.agents().pop().unwrap().id;
    let items = page.items();
    let hit = items
        .iter()
        .find(|item| item.agent == last && matches!(item.body, ItemBody::Text { .. }));
    let (thread, hit) = (page.thread, hit.unwrap().id);
    page.act(|_, cx| nav::go_to(thread, nav::Spot::Item(hit), cx));
    assert!(page.shows(of("message", hit)));
}

#[gpui_kit::test]
async fn messages_between_agents_name_both(cx: &mut TestAppContext) {
    let mut page = open("thread", 1320., cx).await;
    let name = |id: AgentId, agents: &[Agent]| {
        let agent = agents.iter().find(|a| a.id == id).unwrap();
        agent.persona.name.clone()
    };
    let agents = page.agents();
    let messages: Vec<String> = page
        .items()
        .iter()
        .filter_map(|item| match &item.body {
            ItemBody::Prompt {
                from: Some(from), ..
            } => Some(format!(
                "{} to {}",
                name(*from, &agents),
                name(item.agent, &agents)
            )),
            _ => None,
        })
        .collect();
    assert!(!messages.is_empty());
    page.scroll(100_000.);
    let mut seen = vec![false; messages.len()];
    for _ in 0..60 {
        for (at, message) in messages.iter().enumerate() {
            seen[at] |= page.labelled(message) > 0;
        }
        page.scroll(-250.);
    }
    assert!(seen.iter().all(|seen| *seen), "{messages:?} {seen:?}");
}

#[gpui_kit::test]
async fn lanes_that_do_not_fit_come_into_view_when_chosen(cx: &mut TestAppContext) {
    let mut page = open("lanes", 820., cx).await;
    let agents = page.agents();
    let lanes: Vec<AgentId> = agents
        .iter()
        .filter(|a| a.parent.is_none())
        .map(|a| a.id)
        .collect();
    let width = |page: &mut Page, lane: AgentId| -> Pixels {
        // Lanes in view are named; the others are a face.
        page.act(|window, _| window.find(face(lane)).bounds().size.width)
    };
    let last = *lanes.last().unwrap();
    assert!(width(&mut page, lanes[0]) > px(60.));
    assert!(width(&mut page, last) < px(40.));
    page.click(face(last));
    assert!(width(&mut page, last) > px(60.));
    assert!(width(&mut page, lanes[0]) < px(40.));
}

/// The top edge of a message, if it is laid out.
fn top_of(page: &mut Page, item: ItemId) -> Option<Pixels> {
    page.act(|window, _| {
        let found = window.try_find(of("byline", item))?;
        Some(found.bounds().origin.y)
    })
}

async fn on_phones(page: &str, cx: &mut TestAppContext, check: fn(&mut Page, f32, &str)) {
    cx.update(|cx| {
        cx.set_global(Touch {
            open_url: Rc::new(|_| {}),
            text_scale: 1.,
            notifications: Rc::new(|_| Empty.into_any_element()),
        });
    });
    let mut page = open(page, 360., cx).await;
    for wide in [320., 360., 411., 480.] {
        let to = size(px(wide), px(860.));
        page.cx.simulate_window_resize(page.window, to);
        for (text, scale) in [
            (TextSize::Small, 0.85),
            (TextSize::Normal, 1.),
            (TextSize::Largest, 1.3),
            (TextSize::Largest, 2.),
        ] {
            page.act(|_, cx| {
                cx.global_mut::<Touch>().text_scale = scale;
                theme::set_text_size(text, cx);
            });
            check(&mut page, wide, &format!("{wide}, {text:?} x {scale}"));
        }
    }
}

fn busy_line(page: &mut Page) -> [Bounds<Pixels>; 3] {
    page.act(|window, _| ["busy-names", "busy-words", "typing"].map(|id| window.find(id).bounds()))
}

#[gpui_kit::test]
async fn who_is_busy_can_be_read_on_every_phone(cx: &mut TestAppContext) {
    on_phones("thread", cx, |page, wide, at| {
        page.press("secondary-alt-down");
        let label = page.act(|window, _| window.find("typing").label().unwrap().to_string());
        assert!(label.ends_with(" and 1 more are working"), "{at}: {label}");
        let [names, words, line] = busy_line(page);
        for part in [names, words] {
            assert!(
                line.left() >= px(0.)
                    && line.right() <= px(wide)
                    && part.left() >= line.left()
                    && part.right() <= line.right(),
                "{at}: {part:?} in {line:?}"
            );
            assert!(
                part.top() >= line.top() && part.bottom() <= line.bottom(),
                "{at}"
            );
        }
        assert!(
            words.top() >= names.bottom() || words.left() >= names.right(),
            "{at}"
        );
        let over = page.act(|window, _| {
            let over = window.try_find("requests").or(window.try_find("composer"));
            over.expect("a composer").bounds().top()
        });
        assert!(line.bottom() <= over, "{at}: {line:?} under {over:?}");
    })
    .await;
}

#[gpui_kit::test]
async fn who_is_busy_stands_on_one_line_on_a_desktop(cx: &mut TestAppContext) {
    let mut page = open("busy", 1320., cx).await;
    let [names, words, line] = busy_line(&mut page);
    assert_eq!(names.center().y, words.center().y);
    assert_eq!(words.left() - names.right(), px(4.));
    assert_eq!(line.size.height, px(28.));
}

#[gpui_kit::test]
async fn the_chosen_agent_is_in_sight_on_every_phone(cx: &mut TestAppContext) {
    on_phones("thread", cx, |page, _, at| {
        let thread = page.thread;
        for agent in page.agents() {
            page.act(|_, cx| nav::go_to(thread, nav::Spot::Agent(agent.id), cx));
            page.act(|window, _| {
                let strip = window.find("agents").bounds();
                let selected = window.find(face(agent.id));
                let face = selected.bounds();
                assert_eq!(selected.selected(), Some(true), "{at}");
                assert!(
                    face.left() >= strip.left() && face.right() <= strip.right(),
                    "{at}: {face:?} in {strip:?}"
                );
                let [name, status] = ["strip-name", "agent-status"].map(|id| {
                    window
                        .find_all(id)
                        .into_iter()
                        .find(|e| e.path().starts_with(selected.path()))
                        .unwrap()
                        .bounds()
                });
                assert!(
                    name.top() >= face.top()
                        && name.bottom() <= status.top()
                        && status.bottom() <= face.bottom()
                        && status.right() <= face.right(),
                    "{at}: {name:?} {status:?} in {face:?}"
                );
            });
        }
        let by = ScrollDelta::Pixels(point(px(2000.), px(0.)));
        page.act(|window, cx| window.scroll("agents", by, cx));
        let everyone = page.act(|window, _| window.find("everyone").bounds());
        assert!(everyone.left() >= px(0.), "{at}: {everyone:?}");
        page.click("everyone");
    })
    .await;
}

#[gpui_kit::test]
async fn the_reader_stays_put_while_agents_write(cx: &mut TestAppContext) {
    let mut page = open("busy", 1320., cx).await;
    page.scroll(400.);
    let named: Vec<ItemId> = page.items().iter().map(|i| i.id).collect();
    let (item, before) = named
        .iter()
        .find_map(|id| Some((*id, top_of(&mut page, *id)?)))
        .expect("someone is named on screen");
    page.cx.update(demo::play);
    for _ in 0..30 {
        page.settle();
    }
    assert_eq!(top_of(&mut page, item), Some(before));
    // Who follows the end keeps following it.
    page.press("secondary-alt-down");
    for _ in 0..30 {
        page.settle();
    }
    let last = page.items().last().unwrap().clone();
    let bottom = page.act(|window, _| window.find("transcript").bounds().bottom());
    let end = page.act(|window, _| {
        let found = window.elements();
        let id = last.id.to_string();
        let of_last = found.iter().filter(|e| {
            e.path()
                .iter()
                .any(|part| matches!(part, ElementId::NamedChild(_, name) if **name == *id))
        });
        of_last.map(|e| e.bounds().bottom()).reduce(Pixels::max)
    });
    assert!(end.is_some_and(|end| end <= bottom), "{end:?} {bottom:?}");
}

#[gpui_kit::test]
async fn nothing_repaints_while_nothing_happens(cx: &mut TestAppContext) {
    let page = open("thread", 1320., cx).await;
    let views = ["header", "strip", "transcript", "side_panel"];
    let count = |cx: &mut TestAppContext| -> Vec<usize> {
        cx.update(|cx| views.iter().map(|view| probe::renders(view, cx)).collect())
    };
    // The demo's agents stand still, but running tools count their seconds.
    let done: Vec<Event> = {
        let (thread, state) = (page.thread, &mut *page.cx);
        state.update(|cx| {
            let fleet = cx.fleet();
            let agents = fleet.thread_agents(thread);
            let agents = agents.map(|a| {
                let mut agent = a.it.clone();
                agent.status = AgentStatus::Done;
                Event::Agent { agent }
            });
            let items = &fleet.transcript(thread).unwrap().items;
            let items = items.iter().map(|item| {
                let mut item = item.clone();
                item.streaming = false;
                if let ItemBody::Tool(call) = &mut item.body
                    && call.status == ToolStatus::Running
                {
                    call.status = ToolStatus::Ok;
                }
                Event::Item { item }
            });
            agents.chain(items).collect()
        })
    };
    page.cx.update(|cx| {
        for event in done {
            demo::happen(DaemonId::LOCAL, event, cx);
        }
    });
    let run = |cx: &mut TestAppContext, seconds: u64| {
        for _ in 0..seconds * 20 {
            cx.executor().advance_clock(Duration::from_millis(50));
            cx.run_until_parked();
        }
    };
    run(page.cx, 5);
    let before = count(page.cx);
    run(page.cx, 30);
    let spent: Vec<usize> = count(page.cx)
        .iter()
        .zip(&before)
        .map(|(after, before)| after - before)
        .collect();
    // The caret of the composer blinks, which draws the window but none of these.
    assert_eq!(spent[..2], [0, 0], "header and strip");
    // Each message counts its minutes, twice at most, in 600 steps.
    assert!(spent[2] <= 60 && spent[3] <= 3, "{spent:?}");
}

fn said(thread: ThreadId, agent: AgentId, text: String) -> Event {
    let item = Item {
        id: ItemId::new(),
        agent,
        thread,
        turn: None,
        at: Timestamp::now(),
        started_at: None,
        ended_at: None,
        reactions: Vec::new(),
        reply_to: None,
        streaming: false,
        body: ItemBody::Text { text },
    };
    Event::Item { item }
}

/// The page of a real thread with `count` messages. What is returned has to stay.
async fn served<'a>(
    server: &Fixture,
    count: usize,
    cx: &'a mut TestAppContext,
) -> (Page<'a>, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let (thread, agent) = (server.thread, AgentId::new());
    let events = (0..count).map(|n| said(thread, agent, format!("Message {n}\n\nof many.")));
    server.hub.commit(events.collect());

    cx.executor().allow_parking(); // the server's threads are real
    let prefs = Prefs::load(dir.path().join("app.json"));
    let secrets = Secrets::File(dir.path().join("tokens.json"));
    cx.update(|cx| {
        hush_app::init(prefs, cx);
        fleet::connect(server.socket(), secrets, cx);
        nav::go(Route::Thread(thread), cx);
    });
    let window = show(cx, 1320., 860.).await;
    (Page { window, thread, cx }, dir)
}

/// Let the server's threads do something, and count the items that are here.
fn loaded(page: &mut Page) -> usize {
    page.settle();
    std::thread::sleep(Duration::from_millis(5));
    let thread = page.thread;
    let transcript = |cx: &mut App| cx.fleet().transcript(thread).map(|t| t.items.len());
    page.cx.update(transcript).unwrap_or_default()
}

#[gpui_kit::test]
async fn an_older_page_that_failed_is_asked_for_again(cx: &mut TestAppContext) {
    let tokio = Runtime::new().unwrap();
    let server = tokio.block_on(Fixture::new());
    const ALL: usize = 120;
    let (mut page, _dir) = served(&server, ALL, cx).await;
    let deadline = Instant::now() + Duration::from_secs(60);
    while loaded(&mut page) < 60 {
        assert!(Instant::now() < deadline, "the first pages never came");
    }
    // With an empty store the daemon does not know the thread any more.
    let empty = Store::in_memory().unwrap();
    let full = tokio.block_on(
        server
            .hub
            .run(|hub| std::mem::replace(&mut hub.store, empty)),
    );
    while !page.shows("load-again") {
        page.scroll(600.);
        loaded(&mut page);
        assert!(Instant::now() < deadline, "nothing said that it failed");
    }
    let before = loaded(&mut page);
    assert!(before < ALL);
    page.click("load-again");
    while !page.shows("load-again") {
        loaded(&mut page);
        assert!(
            Instant::now() < deadline,
            "it failed again and did not say so"
        );
    }
    tokio.block_on(server.hub.run(|hub| hub.store = full));
    assert_eq!(loaded(&mut page), before, "it waits to be asked");
    page.click("load-again");
    while loaded(&mut page) == before {
        assert!(Instant::now() < deadline, "it was not asked for again");
    }
    assert!(!page.shows("load-again"));
}

#[gpui_kit::test]
async fn older_pages_come_without_a_jump(cx: &mut TestAppContext) {
    let tokio = Runtime::new().unwrap();
    let server = tokio.block_on(Fixture::new());
    const ALL: usize = 200;
    let (mut page, _dir) = served(&server, ALL, cx).await;
    let thread = page.thread;
    let deadline = Instant::now() + Duration::from_secs(60);
    // Enough for the window comes by itself.
    while loaded(&mut page) < 60 {
        assert!(Instant::now() < deadline, "the first pages never came");
    }
    let first = loaded(&mut page);
    let mut moved = 0;
    while loaded(&mut page) < ALL {
        assert!(Instant::now() < deadline, "older pages stopped coming");
        // Until the gate is dropped the server sends nothing, so the page that this asks
        // for cannot be there before the reader's place is known.
        let (gate, shut) = std::sync::mpsc::channel::<()>();
        server.hub.post(move |_| _ = shut.recv());
        page.scroll(600.);
        // Whatever comes in above, what the reader sees stays where it is.
        let (count, seen) = page.act(|window, cx| {
            let count = cx.fleet().transcript(thread).unwrap().items.len();
            let area = window.find("transcript").bounds();
            let middle = area.center().y;
            let messages = window.elements().into_iter().filter(|e| {
                e.path().last().is_some_and(
                    |id| matches!(id, ElementId::NamedChild(part, _) if **part == ElementId::from("message")),
                )
            });
            let seen = messages
                .filter(|e| e.bounds().origin.y > middle)
                .map(|e| (e.path().last().unwrap().clone(), e.bounds().origin.y))
                .next();
            (count, seen)
        });
        drop(gate);
        let Some((id, before)) = seen else { continue };
        for _ in 0..5 {
            loaded(&mut page);
        }
        if loaded(&mut page) > count {
            moved += 1;
            let after = page.act(|window, _| window.find(id).bounds().origin.y);
            assert!(
                (after - before).abs() < px(1.),
                "{before:?} became {after:?}"
            );
        }
    }
    assert!(
        first < ALL && moved > 0,
        "{first} came at once, {moved} pages while reading"
    );
}

#[gpui_kit::test]
async fn a_message_that_has_room_is_not_covered_by_an_approval(cx: &mut TestAppContext) {
    let (wide, high) = (820., 700.);
    let mut page = open_sized("thread", wide, high, cx).await;
    let thread = page.thread;
    let all = messages(&page.items());
    let mut tight = 0;
    for new_window in [true, false] {
        for (id, _) in &all {
            page.act(|_, cx| nav::go(Route::Fleet, cx));
            if new_window {
                // Nothing has said yet how much of the thread is covered.
                let old = page.window;
                let closed = page
                    .cx
                    .update_window(old, |_, window, _| window.remove_window());
                closed.expect("the window is open");
                page.cx.run_until_parked();
                page.cx
                    .update(|cx| nav::go_to(thread, nav::Spot::Item(*id), cx));
                page.window = show(page.cx, wide, high).await;
                page.settle();
            } else {
                page.act(|_, cx| nav::go_to(thread, nav::Spot::Item(*id), cx));
            }
            let (view, message, over) = page.act(|window, _| {
                let place = |id: ElementId| window.find(id).bounds();
                (
                    place("transcript".into()),
                    place(of("message", *id)),
                    place("requests".into()),
                )
            });
            assert!(message.top() >= view.top(), "{message:?} above {view:?}");
            let free = over.top() - view.top();
            if message.size.height <= free - px(8.) {
                assert!(message.bottom() <= over.top(), "{message:?} under {over:?}");
                tight += usize::from(message.size.height > free * 0.8);
            } else {
                assert!(message.top() < view.top() + px(80.), "it begins at the top");
            }
        }
    }
    assert_eq!(tight, 2, "one of them needs almost all the room");
}

#[gpui_kit::test]
async fn a_found_message_stays_in_view_until_the_reader_moves_on(cx: &mut TestAppContext) {
    let mut page = open_sized("solo", 820., 700., cx).await;
    let (thread, agent) = (page.thread, page.agents()[0].id);
    let Event::Item { item } = said(thread, agent, "The last word".into()) else {
        unreachable!()
    };
    let id = item.id;
    page.happens(Event::Item { item });
    page.act(|_, cx| nav::go_to(thread, nav::Spot::Item(id), cx));
    let request = Request {
        id: RequestId::new(),
        agent,
        thread,
        at: Timestamp::now(),
        item: None,
        body: RequestBody::Approval {
            title: "push".into(),
            detail: None,
            always: None,
        },
    };
    let closed = Event::RequestClosed {
        request: request.id,
        thread,
    };
    let place = |window: &Window, id: ElementId| window.find(id).bounds();
    let before = page.act(|window, _| place(window, of("message", id)));
    page.happens(Event::RequestOpened { request });
    let (after, over) = page.act(|window, _| {
        let message = place(window, of("message", id));
        (message, place(window, "requests".into()))
    });
    assert!(before.bottom() > over.top(), "it would be covered");
    assert!(after.bottom() <= over.top(), "{after:?} under {over:?}");

    // All of this while it is still marked.
    page.act(|_, cx| nav::go_to(thread, nav::Spot::Item(id), cx));
    page.scroll(4000.);
    let top = page.items()[0].id;
    let before = page.act(|window, cx| {
        demo::happen(DaemonId::LOCAL, closed, cx);
        place(window, of("message", top))
    });
    let after = page.act(|window, _| {
        assert!(window.try_find("requests").is_none());
        place(window, of("message", top))
    });
    assert_eq!(before.top(), after.top(), "the reader has moved on");
}
