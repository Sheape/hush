//! Carrying someone to where they are needed, and giving them a task. Nothing is sent
//! before the user confirms it. Import kit types by name: `use gpui_kit::*` shadows Rust's
//! `#[test]`.

use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, Bounds, ElementId, InputEvent, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, TestAppContext, Window,
    WindowBounds, WindowOptions, point, px, size, test::TestWindowExt as _,
};
use hush_app::{
    demo,
    fleet::{DaemonId, FleetExt as _},
    nav::{self, Route, Spot},
    prefs::Prefs,
    shell::Shell,
};
use hush_core::{
    agent::{Agent, AgentOrigin, AgentSpec, AgentStatus},
    event::Event,
    ids::{AgentId, ItemId, ThreadId},
    orchestration::Orchestration,
};
use hush_protocol::Request;
use std::time::Duration;

struct Page<'a> {
    window: AnyWindowHandle,
    thread: ThreadId,
    cx: &'a mut TestAppContext,
}

async fn open<'a>(page: &str, wide: f32, cx: &'a mut TestAppContext) -> Page<'a> {
    let thread = cx.update(|cx| {
        hush_app::init(Prefs::default(), cx);
        cx.set_reduce_motion(true);
        demo::install(cx);
        let route = demo::route(page, cx).expect("a demo page");
        nav::go(route, cx);
        match route {
            Route::Thread(thread) => thread,
            _ => panic!("a thread"),
        }
    });
    let opened = cx.update(|cx| {
        let bounds = Bounds::new(Point::default(), size(px(wide), px(1000.)));
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            ..Default::default()
        };
        gpui_kit::open_window(options, cx, |window, cx| {
            cx.new(|cx| Shell::new(window, cx))
        })
    });
    let window = opened.await.expect("the window opens").0;
    let mut page = Page { window, thread, cx };
    page.settle();
    page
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
        self.act(|window, cx| window.input(text, cx));
    }
    fn there(&mut self, id: impl Into<ElementId>) -> bool {
        self.act(|window, _| window.try_find(id).is_some())
    }
    fn label(&mut self, id: impl Into<ElementId>) -> String {
        self.act(|window, _| window.find(id).label().expect("a label").to_string())
    }
    fn selected(&mut self, id: impl Into<ElementId>) -> bool {
        self.act(|window, _| window.find(id).selected() == Some(true))
    }
    fn middle(&mut self, id: impl Into<ElementId>) -> Point<Pixels> {
        self.act(|window, _| window.find(id).bounds().center())
    }
    fn point(&mut self, event: impl InputEvent) {
        self.act(|window, cx| window.dispatch_event(event.to_platform_input(), cx));
    }
    /// Each event by itself, as from a real pointer: views follow in between.
    fn lift(&mut self, from: impl Into<ElementId>, to: Point<Pixels>) {
        let from = self.middle(from);
        let moved = |position, pressed_button| MouseMoveEvent {
            position,
            pressed_button,
            ..Default::default()
        };
        self.point(moved(from, None));
        self.point(MouseDownEvent {
            button: MouseButton::Left,
            position: from,
            click_count: 1,
            ..Default::default()
        });
        for position in [from + point(px(6.), px(6.)), to, to] {
            self.point(moved(position, Some(MouseButton::Left)));
        }
    }
    fn release(&mut self, position: Point<Pixels>) {
        self.point(MouseUpEvent {
            button: MouseButton::Left,
            position,
            click_count: 1,
            ..Default::default()
        });
    }
    fn drag(&mut self, from: impl Into<ElementId>, to: Point<Pixels>) {
        self.lift(from, to);
        self.release(to);
    }
    /// Whether there is a drawer, and the side talk or the task in it.
    fn beside(&mut self) -> [bool; 3] {
        ["drawer", "side-talk", "handoff"].map(|id| self.there(id))
    }
    fn agents(&mut self) -> Vec<Agent> {
        let thread = self.thread;
        self.cx.update(|cx| {
            let fleet = cx.fleet();
            fleet.thread_agents(thread).map(|a| a.it.clone()).collect()
        })
    }
    fn agent(&mut self, is: impl Fn(&Agent) -> bool) -> Agent {
        self.agents().into_iter().find(is).expect("such an agent")
    }
    fn lead(&mut self) -> Agent {
        self.agent(|a| a.parent.is_none())
    }
    fn workers(&mut self) -> Vec<AgentSpec> {
        let thread = self.thread;
        self.cx.update(
            |cx| match &cx.fleet().thread(thread).expect("there").orchestration {
                Orchestration::Orchestrator { workers, .. } => workers.clone(),
                _ => panic!("a lead with workers"),
            },
        )
    }
    fn becomes(&mut self, agent: &Agent, status: AgentStatus) {
        let mut agent = agent.clone();
        agent.status = status;
        self.act(|_, cx| demo::happen(DaemonId::LOCAL, Event::Agent { agent }, cx));
    }
    /// What would cost something, since this was last asked.
    fn sent(&mut self) -> Vec<Request> {
        let heard = demo::heard();
        let costs = |r: &Request| matches!(r, Request::StartWorker { .. } | Request::Send { .. });
        heard.into_iter().filter(costs).collect()
    }
}

fn card(agent: AgentId) -> ElementId {
    ElementId::Uuid(agent.as_uuid())
}

fn row(agent: AgentId) -> ElementId {
    (ElementId::from("tree"), agent.to_string()).into()
}

#[gpui_kit::test]
async fn a_helper_starts_only_when_the_user_confirms(cx: &mut TestAppContext) {
    let mut page = open("thread", 1500., cx).await;
    let (lead, spec, before) = (page.lead(), page.workers()[0].clone(), page.agents().len());

    page.click(("helper", 0_usize));
    assert!(page.selected(("taker", 0_usize)));
    page.click("hand-over");
    page.press("secondary-enter");
    assert_eq!(page.sent(), [], "there is no task yet");

    page.write("Measure the upload on the old laptop");
    assert_eq!(page.sent(), []);
    page.press("escape");
    assert!(!page.there("handoff"));
    page.click(("helper", 0_usize));
    page.press("secondary-enter");
    assert_eq!(
        page.sent(),
        [Request::StartWorker {
            parent: lead.id,
            worker: spec,
            task: "Measure the upload on the old laptop".into(),
        }],
        "what was written is kept, and sent once"
    );
    assert_eq!(page.agents().len(), before + 1);
    let new = page.agent(|a| a.task.as_deref() == Some("Measure the upload on the old laptop"));
    assert!(!page.there("handoff"));
    assert!(page.selected(card(new.id)), "one looks at whom one started");
}

#[gpui_kit::test]
async fn whoever_is_dropped_on_the_chat_is_written_to(cx: &mut TestAppContext) {
    let mut page = open("thread", 1500., cx).await;
    let free = page.agent(|a| a.status == AgentStatus::Done);
    let composer = page.middle("composer");

    page.drag(card(free.id), composer);
    assert!(page.selected(card(free.id)));
    assert!(!page.there("drop-on-chat"));
    page.write("Shorten the guide");
    page.press("enter");
    let sent = page.sent();
    assert!(
        matches!(&sent[..], [Request::Send { agent, text, .. }]
            if *agent == free.id && text == "Shorten the guide"),
        "{sent:?}"
    );

    page.drag(("helper", 1_usize), composer);
    assert!(page.selected(("taker", 1_usize)));
    assert_eq!(page.sent(), []);
}

#[gpui_kit::test]
async fn a_free_agent_takes_part_of_the_work_of_another(cx: &mut TestAppContext) {
    let mut page = open("thread", 1500., cx).await;
    let free = page.agent(|a| a.status == AgentStatus::Done);
    let evict = page.agent(|a| a.task.as_deref().is_some_and(|t| t.starts_with("Evict")));
    page.press("alt-2");
    let target = page.middle(card(evict.id));

    page.drag(row(free.id), target);
    let about = page.label("sent-along");
    assert!(about.contains("Evict the coldest mip levels"), "{about}");
    assert_eq!(page.sent(), []);
    page.write("Explain the eviction order");
    page.click("hand-over");
    let sent = page.sent();
    let [Request::Send { agent, text, .. }] = &sent[..] else {
        panic!("{sent:?}");
    };
    assert_eq!(*agent, free.id);
    assert!(text.starts_with("Explain the eviction order\n\n"), "{text}");
    assert!(text.contains("> Part of"), "{text}");
    assert!(page.selected(card(free.id)));
}

#[gpui_kit::test]
async fn nobody_is_handed_what_they_cannot_take(cx: &mut TestAppContext) {
    let mut page = open("thread", 1500., cx).await;
    let lead = page.lead();
    let free = page.agent(|a| a.status == AgentStatus::Done);
    let busy =
        page.agent(|a| a.origin == AgentOrigin::Delegated && a.status == AgentStatus::Working);
    let inner = page.agent(|a| a.origin == AgentOrigin::Native);
    page.press("alt-2");

    let (on_free, on_lead) = (page.middle(card(free.id)), page.middle(card(lead.id)));
    page.drag(row(busy.id), on_free);
    page.drag(row(lead.id), on_free);
    page.drag(row(inner.id), on_lead);
    page.drag(row(free.id), on_free);
    page.drag(("helper", 0_usize), on_free);
    assert!(!page.there("handoff"), "a worker starts nobody either");

    page.drag(row(free.id), on_lead);
    assert!(page.there("handoff"));
    page.write("Check the guide again");
    page.becomes(&free, AgentStatus::Working);
    page.press("secondary-enter");
    assert_eq!(page.sent(), [], "it has become busy");
    assert!(page.label("handoff-problem").contains("still busy"));
    page.becomes(&free, AgentStatus::Done);
    page.press("secondary-enter");
    assert_eq!(page.sent().len(), 1, "and the text was not lost");
}

#[gpui_kit::test]
async fn all_of_it_works_without_dragging(cx: &mut TestAppContext) {
    let mut page = open("thread", 1500., cx).await;
    let lead = page.lead();
    page.press("alt-2");
    page.click(card(lead.id));
    page.click("hand-off");
    assert!(page.there("handoff"));
    page.write("Look for more callers");
    page.press("secondary-enter");
    assert_eq!(page.sent(), [], "nobody was chosen");
    page.click(("taker", 2_usize));
    page.click("hand-over");
    let sent = page.sent();
    assert!(
        matches!(&sent[..], [Request::StartWorker { parent, .. }] if *parent == lead.id),
        "{sent:?}"
    );
}

#[gpui_kit::test]
async fn a_small_window_shows_where_to_drop_and_what_was_dropped(cx: &mut TestAppContext) {
    let mut page = open("thread", 820., cx).await;
    page.press("secondary-alt-b");
    assert!(page.there("drawer"));
    page.lift(("helper", 0_usize), point(px(300.), px(500.)));
    assert!(!page.there("drawer"), "it would cover the chat");
    assert!(page.there("drop-on-chat"));
    page.release(point(px(300.), px(500.)));
    assert!(page.there("handoff"));
    page.write("Try it on the phone");
    page.press("secondary-enter");
    assert_eq!(page.sent().len(), 1);
    assert!(!page.there("drawer"));

    page.press("secondary-alt-b");
    page.click(("helper", 0_usize));
    assert!(page.there("handoff"), "{}", page.there("drawer"));
    page.write("And on the tablet");
    assert!(page.there("handoff"));
}

#[gpui_kit::test]
async fn one_can_write_at_once_after_closing_it_in_a_small_window(cx: &mut TestAppContext) {
    let mut page = open("thread", 820., cx).await;
    let free = page.agent(|a| a.status == AgentStatus::Done);
    let evict = page.agent(|a| a.task.as_deref().is_some_and(|t| t.starts_with("Evict")));
    page.press("alt-2");
    let target = page.middle(card(evict.id));

    page.drag(card(free.id), target);
    assert!(page.there("drawer") && page.there("handoff"));
    page.press("secondary-alt-b");
    assert!(!page.there("drawer"));

    page.drag(card(free.id), target);
    assert!(page.there("handoff"));
    page.write("Explain the eviction order");
    page.press("secondary-enter");
    let sent = page.sent();
    assert!(
        matches!(&sent[..], [Request::Send { agent, text, .. }]
            if *agent == free.id && text.starts_with("Explain the eviction order")),
        "{sent:?}"
    );
}

/// A narrow window with a task being handed over, and a reply one may have a link to.
async fn handing_over<'a>(cx: &'a mut TestAppContext) -> (Page<'a>, Spot) {
    let mut page = open("thread", 820., cx).await;
    let thread = page.thread;
    let reply = page.act(|_, cx| {
        let fleet = cx.fleet();
        let mut items = fleet.transcript(thread).expect("loaded").items.iter();
        items
            .find(|item| item.reply_to.is_some())
            .expect("a reply")
            .id
    });
    let free = page.agent(|a| a.status == AgentStatus::Done);
    let evict = page.agent(|a| a.task.as_deref().is_some_and(|t| t.starts_with("Evict")));
    page.press("alt-2");
    let target = page.middle(card(evict.id));
    page.drag(card(free.id), target);
    assert_eq!(page.beside(), [true, false, true]);
    (page, Spot::Item(reply))
}

#[gpui_kit::test]
async fn a_link_to_a_reply_shows_it_instead_of_the_task(cx: &mut TestAppContext) {
    let (mut page, reply) = handing_over(cx).await;
    let thread = page.thread;
    page.act(|_, cx| nav::go_to(thread, reply, cx));
    assert_eq!(page.beside(), [true, true, false]);
    page.press("secondary-alt-b");
    assert_eq!(page.beside(), [false; 3]);
    page.act(|_, cx| nav::go_to(thread, reply, cx));
    assert_eq!(page.beside(), [true, true, false], "again");
}

#[gpui_kit::test]
async fn a_link_from_elsewhere_shows_a_reply_instead_of_the_task(cx: &mut TestAppContext) {
    let (mut page, reply) = handing_over(cx).await;
    let thread = page.thread;
    page.act(|_, cx| nav::go(Route::Fleet, cx));
    page.act(|_, cx| nav::go_to(thread, reply, cx));
    assert_eq!(page.beside(), [true, true, false]);
}

/// It is found while the page is drawn, and opened just after that.
#[gpui_kit::test]
async fn a_reply_stays_closed_when_the_user_went_on_before_it_opened(cx: &mut TestAppContext) {
    let (mut page, reply) = handing_over(cx).await;
    let (thread, lead) = (page.thread, page.lead().id);
    let arrives_then = |page: &mut Page, next: &dyn Fn(&mut App)| {
        let mut item = page.act(|_, cx| {
            let fleet = cx.fleet();
            let mut items = fleet.transcript(thread).expect("loaded").items.iter();
            let known = items.find(|item| Spot::Item(item.id) == reply);
            known.expect("the reply").clone()
        });
        item.id = ItemId::new();
        page.act(|_, cx| nav::go_to(thread, Spot::Item(item.id), cx));
        assert_eq!(page.beside(), [false; 3], "it is not there yet");
        page.act(|window, cx| {
            demo::happen(DaemonId::LOCAL, Event::Item { item }, cx);
            window.render_frame(cx);
            next(cx);
        });
    };

    arrives_then(&mut page, &|_| {});
    assert_eq!(page.beside(), [true, true, false]);
    arrives_then(&mut page, &|cx| {
        nav::go_to(thread, Spot::Agent(lead), cx);
    });
    assert_eq!(page.beside(), [false; 3], "another place in the thread");
    arrives_then(&mut page, &|cx| nav::go(Route::Fleet, cx));
    assert_eq!(page.beside(), [false; 3], "another page");
    page.act(|_, cx| nav::go(Route::Thread(thread), cx));
    assert_eq!(page.beside(), [true, true, false], "it was never shown");
}

#[gpui_kit::test]
async fn lanes_hand_nothing_to_each_other(cx: &mut TestAppContext) {
    let mut page = open("lanes", 1500., cx).await;
    let agents = page.agents();
    page.press("alt-2");
    let target = page.middle(card(agents[1].id));
    page.drag(row(agents[0].id), target);
    assert!(!page.there("handoff"));
    page.click(card(agents[1].id));
    assert!(!page.there("hand-off"));
    assert!(!page.there("helpers"));
}

#[gpui_kit::test]
async fn a_teammate_can_take_work_or_get_company(cx: &mut TestAppContext) {
    let mut page = open("team", 1500., cx).await;
    let agents = page.agents();
    let (backend, tester) = (agents[1].clone(), agents[3].clone());
    page.press("alt-2");
    let target = page.middle(card(backend.id));
    page.drag(row(tester.id), target);
    page.write("Try the login twice");
    page.click("hand-over");
    let sent = page.sent();
    assert!(
        matches!(&sent[..], [Request::Send { agent, .. }] if *agent == tester.id),
        "{sent:?}"
    );

    page.click("everyone");
    page.click(row(backend.id));
    page.click("hand-off");
    page.click(("taker", 0_usize));
    page.write("Port the other half");
    page.click("hand-over");
    let sent = page.sent();
    assert!(
        matches!(&sent[..], [Request::StartWorker { parent, worker, .. }]
            if *parent == backend.id && *worker == backend.spec),
        "{sent:?}"
    );
}
