//! The chat, the map and the page of a thread, and what goes on beside them, driven as a
//! user would. Import kit types by name: `use gpui_kit::*` shadows Rust's `#[test]`.

use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, Bounds, ElementId, Pixels, Point, ScrollDelta,
    TestAppContext, Window, WindowBounds, WindowOptions, point, px, size,
    test::{TestQueryExt as _, TestWindowExt as _},
};
use hush_app::{
    demo,
    fleet::{DaemonId, FleetExt as _},
    nav::{self, Route},
    prefs::Prefs,
    probe,
    shell::Shell,
};
use hush_core::{
    agent::{Agent, AgentStatus},
    event::Event,
    ids::*,
    project::Thread,
    time::Timestamp,
    transcript::*,
    watch::{Watch, WatchKind, WatchSpec},
};
use hush_protocol::Request;
use std::time::Duration;

struct Page<'a> {
    window: AnyWindowHandle,
    thread: ThreadId,
    cx: &'a mut TestAppContext,
}

async fn open<'a>(page: &str, wide: f32, cx: &'a mut TestAppContext) -> Page<'a> {
    open_sized(page, wide, 860., cx).await
}

async fn open_sized<'a>(page: &str, wide: f32, high: f32, cx: &'a mut TestAppContext) -> Page<'a> {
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
        let bounds = Bounds::new(Point::default(), size(px(wide), px(high)));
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
    fn place(&mut self, id: impl Into<ElementId>) -> Bounds<Pixels> {
        self.act(|window, _| window.find(id).bounds())
    }
    fn happens(&mut self, event: Event) {
        self.act(|_, cx| demo::happen(DaemonId::LOCAL, event, cx));
    }
    fn thread(&mut self) -> Thread {
        let thread = self.thread;
        self.cx
            .update(|cx| cx.fleet().thread(thread).expect("there").it.clone())
    }
    fn agents(&mut self) -> Vec<Agent> {
        let thread = self.thread;
        self.cx.update(|cx| {
            let fleet = cx.fleet();
            fleet.thread_agents(thread).map(|a| a.it.clone()).collect()
        })
    }
    fn items(&mut self) -> Vec<Item> {
        let thread = self.thread;
        self.cx
            .update(|cx| cx.fleet().transcript(thread).expect("loaded").items.clone())
    }
    fn words(&self, agent: AgentId, text: &str, streaming: bool) -> Item {
        Item {
            id: ItemId::new(),
            agent,
            thread: self.thread,
            turn: None,
            at: Timestamp::now(),
            started_at: None,
            ended_at: None,
            streaming,
            reactions: Vec::new(),
            reply_to: None,
            body: ItemBody::Text { text: text.into() },
        }
    }
    /// An agent says something, or goes on saying it.
    fn says(&mut self, agent: AgentId, text: &str, streaming: bool) -> ItemId {
        let item = self.words(agent, text, streaming);
        let id = item.id;
        self.happens(Event::Item { item });
        id
    }
    fn becomes(&mut self, agent: &Agent, status: AgentStatus) {
        let mut agent = agent.clone();
        agent.status = status;
        self.happens(Event::Agent { agent });
    }
}

fn of(part: &'static str, id: ItemId) -> ElementId {
    (ElementId::from(part), id.to_string()).into()
}

fn card(agent: AgentId) -> ElementId {
    ElementId::Uuid(agent.as_uuid())
}

#[gpui_kit::test]
async fn the_views_change_and_nothing_is_lost(cx: &mut TestAppContext) {
    let mut page = open("thread", 1440., cx).await;
    page.click("composer");
    page.write("Half a thought");
    let up = ScrollDelta::Pixels(point(px(0.), px(900.)));
    page.act(|window, cx| window.scroll("transcript", up, cx));
    let shown = |page: &mut Page| {
        page.act(|window, _| {
            let rows = window.elements().into_iter();
            let rows = rows.filter(|e| {
                matches!(e.path().last(), Some(ElementId::NamedChild(part, _))
                    if **part == ElementId::from("message"))
            });
            rows.map(|e| (e.label().map(|l| l.to_string()), e.bounds()))
                .collect::<Vec<_>>()
        })
    };
    let before = shown(&mut page);

    // The keys work while the user writes, and write nothing.
    page.press("alt-2");
    assert!(page.there("map") && !page.there("transcript"));
    assert!(page.selected("view-map") && !page.selected("view-chat"));
    page.write(", continued");
    page.click("view-page");
    assert!(!page.there("map"));
    assert!(page.selected("view-page"));
    page.press("alt-1");
    assert!(page.there("transcript") && !page.there("echo"));
    assert_eq!(
        shown(&mut page),
        before,
        "the same moment of the conversation"
    );

    page.click("composer");
    page.press("enter");
    let last = page.items().pop().unwrap();
    assert!(
        matches!(&last.body, ItemBody::Prompt { text, .. } if text == "Half a thought, continued"),
        "{last:?}"
    );
}

#[gpui_kit::test]
async fn the_chat_scrolls_below_what_floats_over_it(cx: &mut TestAppContext) {
    // An approval waits above the composer here.
    let mut page = open("thread", 1440., cx).await;
    let to_latest = || ElementId::from((ElementId::from("rows"), "jump-to-latest"));
    let by = |y: f32| ScrollDelta::Pixels(point(px(0.), px(y)));
    for part in ["composer", "requests"] {
        assert!(!page.there(to_latest()), "at the end");
        page.act(|window, cx| window.scroll(part, by(600.), cx));
        assert!(page.there(to_latest()), "nothing moved below {part}");
        page.press("secondary-alt-down");
    }
}

#[gpui_kit::test]
async fn the_arrow_keys_move_between_the_views(cx: &mut TestAppContext) {
    let mut page = open("solo", 1440., cx).await;
    page.click("view-map");
    page.press("left");
    assert!(page.there("transcript"));
    page.press("left");
    assert!(page.selected("view-page"));
    page.press("left");
    assert!(page.there("map"));
}

#[gpui_kit::test]
async fn the_map_has_a_card_for_everyone_and_chooses_whom_one_talks_to(cx: &mut TestAppContext) {
    let mut page = open("thread", 1440., cx).await;
    page.click("view-map");
    let agents = page.agents();
    let lead = page.thread().lead;
    for agent in &agents {
        let label = page.label(card(agent.id));
        assert!(label.starts_with(&agent.persona.name), "{label}");
    }
    // Whoever was started stands to the right of who started them.
    for agent in &agents {
        if let Some(parent) = agent.parent {
            let (from, to) = (page.place(card(parent)), page.place(card(agent.id)));
            assert!(to.left() > from.right(), "{from:?} {to:?}");
        }
    }
    assert!(page.selected("you-asked"));

    page.click(card(lead));
    assert!(page.selected(card(lead)) && !page.selected("you-asked"));
    assert!(page.there("card"), "the side panel says more about it");
    let name = agents
        .iter()
        .find(|a| a.id == lead)
        .unwrap()
        .persona
        .name
        .clone();
    assert!(page.label("card").starts_with(&name));

    // The arrows go along the lines, and Enter chooses.
    let child = agents.iter().find(|a| a.parent == Some(lead)).unwrap().id;
    page.press("right");
    page.press("enter");
    assert!(page.selected(card(child)));
    page.press("left");
    page.press("enter");
    assert!(page.selected(card(lead)));

    // The choice holds in the chat.
    page.press("alt-1");
    assert!(page.there("only"));
    page.click("only");
    page.press("alt-2");
    assert!(page.selected("you-asked"));
}

#[gpui_kit::test]
async fn a_branch_of_the_map_folds(cx: &mut TestAppContext) {
    let mut page = open("thread", 1440., cx).await;
    page.click("view-map");
    let (agents, lead) = (page.agents(), page.thread().lead);
    let below: Vec<_> = agents
        .iter()
        .filter(|a| a.id != lead)
        .map(|a| a.id)
        .collect();
    let fold = || ElementId::from((ElementId::from("fold"), lead.to_string()));
    page.click(fold());
    assert!(below.iter().all(|id| !page.there(card(*id))));
    assert!(page.there(card(lead)));
    assert!(
        !page.selected(card(lead)),
        "that was not a click on the card"
    );
    page.click(fold());
    assert!(below.iter().all(|id| page.there(card(*id))));
}

#[gpui_kit::test]
async fn who_is_busy_stands_below_the_last_message(cx: &mut TestAppContext) {
    let mut page = open("solo", 1440., cx).await;
    let agent = page.agents().remove(0);
    let name = agent.persona.name.clone();
    page.becomes(&agent, AgentStatus::Working);
    assert_eq!(page.label("typing"), format!("{name} is working"));
    page.says(agent.id, "Let me", true);
    assert_eq!(page.label("typing"), format!("{name} is typing"));
    let (typing, composer) = (page.place("typing"), page.place("composer"));
    assert!(typing.bottom() <= composer.top(), "{typing:?} {composer:?}");
    page.becomes(&agent, AgentStatus::Idle);
    assert!(!page.there("typing"));
}

#[gpui_kit::test]
async fn an_answer_is_announced_on_the_map(cx: &mut TestAppContext) {
    let mut page = open("solo", 1440., cx).await;
    let agent = page.agents().remove(0).id;
    page.press("alt-2");
    assert!(!page.there("echo"), "what was already there is not news");
    page.says(agent, "Still at i", true);
    assert!(!page.there("echo"), "not before it is finished");
    page.says(agent, "It was the cache.", false);
    assert!(page.label("echo").ends_with("It was the cache."));
    assert_eq!(page.label("view-chat"), "Chat, 1 new");
    page.click("close-echo");
    assert!(!page.there("echo"));

    let said = page.says(agent, "And the clock.", false);
    page.click("open-in-chat");
    assert!(page.there(of("message", said)));
    assert_eq!(page.label("view-chat"), "Chat");
}

#[gpui_kit::test]
async fn a_message_gets_a_reaction_and_loses_it(cx: &mut TestAppContext) {
    let mut page = open("solo", 1440., cx).await;
    let agent = page.agents().remove(0).id;
    let said = page.says(agent, "All tests pass.", false);
    let given = |page: &mut Page| {
        let items = page.items();
        items.into_iter().find(|i| i.id == said).unwrap().reactions
    };
    page.click(of("add-reaction", said));
    page.click(("reaction", 1_usize));
    assert_eq!(given(&mut page), [Reaction::Love]);
    // From then on the rest stands beside it, for the keys too.
    page.click(of("add-reaction", said));
    page.click(("reaction", 0_usize));
    assert_eq!(given(&mut page).len(), 2);

    let love = || {
        let part = ElementId::from(("reaction", Reaction::Love as usize));
        ElementId::from((part, said.to_string()))
    };
    page.click(love());
    assert_eq!(given(&mut page), [Reaction::Like]);
    assert!(!page.there(love()));
    page.click(of("reply", said));
    assert!(page.there("side-talk"));
}

#[gpui_kit::test]
async fn beside_the_chat_one_pauses_a_machine_and_opens_a_watch(cx: &mut TestAppContext) {
    let mut page = open_sized("thread", 1440., 2600., cx).await;
    assert!(page.there("helpers"), "whom the lead can bring in");
    let (own, other) = page.cx.update(|cx| {
        let fleet = cx.fleet();
        let own = fleet.machine_of(DaemonId::LOCAL).expect("a machine").id;
        let mut others = fleet
            .machines()
            .into_iter()
            .filter(|m| m.daemon == DaemonId::LOCAL);
        (own, others.find(|m| m.id != own).expect("another").id)
    });
    let mut moved = page.agents().pop().unwrap();
    moved.machine = other;
    page.happens(Event::Agent { agent: moved });
    let pause = |id: MachineId| ElementId::from((ElementId::from("pause-machine"), id.to_string()));
    assert!(!page.there(pause(own)), "agents there run commands anyway");
    let accepts = |page: &mut Page| {
        let read = |cx: &mut App| cx.fleet().machine(other).unwrap().accepts_jobs;
        page.cx.update(read)
    };
    let before = accepts(&mut page);
    page.click(pause(other));
    assert_eq!(accepts(&mut page), !before);
    page.click(pause(other));
    assert_eq!(accepts(&mut page), before);

    let mut thread = page.thread();
    thread.id = ThreadId::new();
    let spec = WatchSpec {
        name: "Flaky tests".into(),
        instruction: "Look at the last runs".into(),
        every_minutes: 60,
        kind: WatchKind::Change,
    };
    thread.watch = Some(Watch::configure(spec, None, Timestamp::now()));
    let watch = thread.id;
    page.happens(Event::Thread { thread });
    page.click((ElementId::from("watch"), watch.to_string()));
    let route = page.cx.update(|cx| nav::current(cx));
    assert_eq!(route, Route::Watchlists);
    assert!(page.there("check-watch"), "that watch is open");

    let thread = page.thread;
    page.act(|_, cx| nav::go(Route::Thread(thread), cx));
    page.click("new-watch");
    assert_eq!(page.cx.update(|cx| nav::current(cx)), Route::Watchlists);
    assert!(page.there("watch-name"), "the form for a new one");
}

#[gpui_kit::test]
async fn a_reply_goes_on_beside_the_conversation(cx: &mut TestAppContext) {
    let mut page = open("solo", 1440., cx).await;
    let agent = page.agents().remove(0).id;
    let said = page.says(agent, "I left the old name in place.", false);
    demo::heard();
    page.click(of("reply", said));
    assert!(page.there("side-talk"));
    page.write("Why?");
    page.press("enter");
    let asked = page.cx.update(|_| demo::heard());
    assert!(
        asked.iter().any(|request| matches!(request,
            Request::ReplyTo { head, text, agent: to, .. }
                if *head == said && text == "Why?" && *to == agent)),
        "{asked:?}"
    );
    let reply = page.items().into_iter().find(|i| i.reply_to == Some(said));
    let reply = reply.expect("it is in the transcript").id;
    let copies = page.act(|window, _| {
        let id = of("message", reply);
        let all = window.elements().into_iter();
        all.filter(|e| e.path().last() == Some(&id)).count()
    });
    assert_eq!(copies, 1, "beside the conversation, not in it");
    let replies = page.label(of("replies", said));
    assert!(replies.starts_with("Show "), "{replies}");

    page.click("close-talk");
    assert!(!page.there("side-talk") && page.there("side-panel"));
    page.click(of("replies", said));
    assert!(page.there("side-talk"));
}

#[gpui_kit::test]
async fn a_question_about_the_page_reads_as_the_user_asked_it(cx: &mut TestAppContext) {
    let mut page = open("solo", 1440., cx).await;
    let agent = page.agents().remove(0).id;
    let mut item = page.words(agent, "", false);
    item.body = ItemBody::Prompt {
        text:
            "About this thread's page, revision 2, line 3, column 1:\n\n> The build waits.\n\nIf \
               you suggest other words, answer with the whole new passage in a block that starts \
               with ```passage and ends with ```.\n\nHow long?"
                .into(),
        from: None,
        images: Vec::new(),
    };
    page.happens(Event::Item { item });
    let shown: String = page.act(|window, _| {
        let texts = gpui_kit::base::test_support::texts(window).into_iter();
        texts.map(|text| text.text().to_string() + "\n").collect()
    });
    assert!(shown.contains("How long?"), "{shown}");
    assert!(!shown.contains("If you suggest"), "{shown}");
}

#[gpui_kit::test]
async fn a_found_reply_opens_beside_the_conversation(cx: &mut TestAppContext) {
    let mut page = open("solo", 1440., cx).await;
    let agent = page.agents().remove(0).id;
    let head = page.says(agent, "Renamed it.", false);
    let reply = page.says(agent, "Because two crates used it.", false);
    let mut item = page.items().into_iter().find(|i| i.id == reply).unwrap();
    item.reply_to = Some(head);
    page.happens(Event::Item { item });
    let thread = page.thread;
    page.act(|_, cx| nav::go_to(thread, nav::Spot::Item(reply), cx));
    assert!(page.there("side-talk"));
}

#[gpui_kit::test]
async fn every_view_fits_a_small_window(cx: &mut TestAppContext) {
    let mut page = open("thread", 640., cx).await;
    for (tab, view) in [("view-map", "map"), ("view-chat", "transcript")] {
        page.click(tab);
        let place = page.place(view);
        assert!(
            place.left() >= px(0.) && place.right() <= px(640.),
            "{view}: {place:?}"
        );
        for part in ["views", "composer", "thread-title"] {
            let place = page.place(part);
            assert!(
                place.right() <= px(640.) && place.size.width > px(0.),
                "{part}: {place:?}"
            );
        }
    }
    page.click("view-map");
    let map = page.place("map");
    for agent in page.agents() {
        let place = page.place(card(agent.id));
        assert!(
            place.left() >= map.left() && place.right() <= map.right(),
            "{place:?}"
        );
    }
}

#[gpui_kit::test]
async fn lanes_have_the_other_views_too(cx: &mut TestAppContext) {
    let mut page = open("lanes", 1440., cx).await;
    assert!(!page.there("everyone"), "each lane says who it is");
    let agents = page.agents();
    page.click("view-map");
    assert!(agents.iter().all(|agent| page.there(card(agent.id))));
    page.press("alt-1");
    assert!(!page.there("map"));
    let named = page.act(|window, _| window.find_all("transcript").len());
    assert!(named > 1, "a transcript for each lane that fits");
}

#[gpui_kit::test]
async fn only_what_is_looked_at_is_drawn(cx: &mut TestAppContext) {
    let mut page = open("solo", 1440., cx).await;
    let agent = page.agents().remove(0);
    page.press("alt-2");
    page.settle();
    let drawn = |page: &mut Page| {
        let views = ["transcript", "map"];
        page.cx
            .update(|cx| views.map(|view| probe::renders(view, cx)))
    };
    let before = drawn(&mut page);
    // Without `settle`, which draws the whole window.
    for word in ["One", "One two", "One two three"] {
        let item = page.words(agent.id, word, true);
        page.cx
            .update(|cx| demo::happen(DaemonId::LOCAL, Event::Item { item }, cx));
        page.cx.executor().advance_clock(Duration::from_millis(100));
        page.cx.run_until_parked();
    }
    assert_eq!(drawn(&mut page), before, "words change neither");
}
