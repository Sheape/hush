//! The page of a thread, written on as a user would. Import kit types by name:
//! `use gpui_kit::*` shadows Rust's `#[test]`.

use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, Bounds, ClipboardItem, ElementId, Empty,
    IntoElement as _, Point, ScrollDelta, TestAppContext, Window, WindowBounds, WindowOptions,
    component::WindowExt as _, point, px, size, test::TestWindowExt as _,
};
use hush_app::{
    demo,
    fleet::{DaemonId, FleetExt as _},
    nav::{self, Route},
    prefs::Prefs,
    shell::Shell,
    theme::{self, TextSize},
    ui::Touch,
};
use hush_core::{agent::AgentStatus, event::Event, ids::*, time::Timestamp, transcript::*};
use hush_protocol::{Failure, Request, Response, page::Page};
use proptest::{
    collection::vec,
    prelude::*,
    sample::select,
    strategy::ValueTree as _,
    test_runner::{RngAlgorithm, TestRng, TestRunner},
};
use std::{rc::Rc, time::Duration};

const LOCAL: DaemonId = DaemonId::LOCAL;

struct Desk<'a> {
    window: AnyWindowHandle,
    thread: ThreadId,
    lead: AgentId,
    cx: &'a mut TestAppContext,
}

/// A thread with `text` on its page, opened there.
async fn open<'a>(text: &str, wide: f32, cx: &'a mut TestAppContext) -> Desk<'a> {
    open_in("solo", text, wide, cx).await
}

async fn open_in<'a>(
    demo: &'static str,
    text: &str,
    wide: f32,
    cx: &'a mut TestAppContext,
) -> Desk<'a> {
    let thread = cx.update(|cx| {
        hush_app::init(Prefs::default(), cx);
        demo::install(cx);
        cx.set_reduce_motion(true);
        let route = demo::route(demo, cx).expect("a demo page");
        nav::go(route, cx);
        match route {
            Route::Thread(thread) => thread,
            _ => panic!("a thread"),
        }
    });
    let lead = cx.update(|cx| cx.fleet().thread(thread).unwrap().lead);
    if !text.is_empty() {
        let saved = save(thread, 0, text, None, cx).await;
        saved.expect("the page is saved");
    }
    let opened = cx.update(|cx| {
        let bounds = Bounds::new(Point::default(), size(px(wide), px(860.)));
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            ..Default::default()
        };
        gpui_kit::open_window(options, cx, |window, cx| {
            cx.new(|cx| Shell::new(window, cx))
        })
    });
    let window = opened.await.expect("the window opens").0;
    let mut desk = Desk {
        window,
        thread,
        lead,
        cx,
    };
    desk.settle();
    desk.click("view-page");
    desk
}

async fn save(
    thread: ThreadId,
    base: u64,
    text: &str,
    agent: Option<AgentId>,
    cx: &mut TestAppContext,
) -> Result<Response, Failure> {
    let markdown = text.to_string();
    let save = Request::SavePage {
        thread,
        base,
        markdown,
        agent,
    };
    cx.update(|cx| cx.call(LOCAL, save)).await
}

impl Desk<'_> {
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
    fn wait(&mut self, seconds: u64) {
        let clock = self.cx.executor();
        clock.advance_clock(Duration::from_secs(seconds));
        self.settle();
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
    /// One letter at a time, as from a keyboard.
    fn tap(&mut self, text: &str) {
        for letter in text.chars() {
            self.write(&letter.to_string());
        }
    }
    fn keys(&mut self, keys: &str) {
        for key in keys.split(' ') {
            self.press(key);
        }
    }
    fn paste(&mut self, text: &str) {
        let item = ClipboardItem::new_string(text.into());
        self.cx.write_to_clipboard(item);
        self.press("secondary-v");
    }
    async fn text(&mut self) -> String {
        self.press("secondary-s");
        self.saved().await.markdown
    }
    fn shows(&mut self, id: impl Into<ElementId>) -> bool {
        self.act(|window, _| window.try_find(id).is_some_and(|found| found.visible()))
    }
    fn state(&mut self) -> String {
        self.act(|window, _| {
            let state = window.find("page-state");
            state.label().expect("a label").to_string()
        })
    }
    /// What the daemon has.
    async fn saved(&mut self) -> Page {
        self.revision(None).await
    }
    async fn revision(&mut self, revision: Option<u64>) -> Page {
        let thread = self.thread;
        let read = Request::ReadPage { thread, revision };
        match self.cx.update(|cx| cx.call(LOCAL, read)).await {
            Ok(Response::Page { page }) => page,
            other => panic!("not a page: {other:?}"),
        }
    }
    async fn save_elsewhere(&mut self, text: &str) {
        let base = self.saved().await.revision;
        let saved = save(self.thread, base, text, Some(self.lead), self.cx).await;
        saved.expect("the page is saved");
    }
    /// Select a block of the page, `up` from the end, ask about it, and get `answer`.
    fn ask(&mut self, up: usize, answer: &str) {
        self.press("secondary-down");
        for _ in 0..up {
            self.press("up");
        }
        self.press("home");
        self.press("shift-end");
        self.press("secondary-enter");
        assert!(
            self.shows(("quote", 0usize)),
            "the passage is in the composer"
        );
        self.write("Say it shorter");
        self.press("enter");
        self.answer(answer);
    }
    fn answer(&mut self, text: &str) {
        let item = Item {
            id: ItemId::new(),
            agent: self.lead,
            thread: self.thread,
            turn: None,
            at: Timestamp::now(),
            started_at: None,
            ended_at: None,
            reply_to: None,
            reactions: Vec::new(),
            streaming: false,
            body: ItemBody::Text { text: text.into() },
        };
        self.act(|_, cx| demo::happen(LOCAL, Event::Item { item }, cx));
    }
    fn focus(&mut self) {
        self.click("undo"); // gives the text the keyboard, and has nothing to undo yet
    }
}

async fn phone<'a>(text: &str, cx: &'a mut TestAppContext) -> Desk<'a> {
    cx.update(|cx| {
        cx.set_global(Touch {
            open_url: Rc::new(|_| {}),
            text_scale: 1.,
            notifications: Rc::new(|_| Empty.into_any_element()),
        });
    });
    let mut desk = open(text, 320., cx).await;
    desk.act(|window, _| window.activate_window());
    desk
}

#[gpui_kit::test]
async fn page_tools_fit_a_phone_with_large_text(cx: &mut TestAppContext) {
    let mut desk = phone("one", cx).await;
    desk.act(|_, cx| {
        cx.global_mut::<Touch>().text_scale = 2.;
        theme::set_text_size(TextSize::Largest, cx);
    });
    desk.act(|window, _| {
        let bar = window.find("page-tools").bounds();
        assert!(bar.size.height <= px(56.), "{bar:?}");
        for id in ["page-state", "read", "page-more"] {
            let button = window.find(id).bounds();
            assert!(
                button.left() >= px(0.)
                    && button.right() <= px(320.)
                    && button.size.width >= px(44.),
                "{id}: {button:?}"
            );
        }
    });
    desk.click("page-more");
    desk.click("history");
    desk.click("page-more");
    desk.press("escape");
    assert!(!desk.shows("page-popup") && desk.shows("page-history"));
    assert!(!desk.act(|window, cx| window.has_focused_input(cx)));
    desk.act(|window, _| {
        let panel = window.find("beside").bounds();
        let page = window.find("thread-page").bounds();
        assert!(
            panel.size.width >= px(300.) && panel.bottom() < page.bottom(),
            "{panel:?} {page:?}"
        );
        assert!(window.find("close-panel").bounds().size.height >= px(44.));
    });
    desk.click("close-panel");
    assert!(!desk.shows("page-history") && !desk.shows("format"));
    desk.click("read");
    assert!(desk.shows("page-formatted"));
    desk.click("read");
    desk.act(|window, _| {
        let bar = window.find("format").bounds();
        assert!(bar.size.height <= px(56.), "{bar:?}");
        let mut right = bar.left();
        for id in ["undo", "insert", "kind", "bold", "italic", "checklist"] {
            let button = window.find(id).bounds();
            assert!(
                button.left() >= right && button.right() <= bar.right(),
                "{id}: {button:?} in {bar:?}"
            );
            assert!(
                button.size.width >= px(44.) && button.size.height >= px(44.),
                "{id}: {button:?}"
            );
            right = button.right();
        }
    });
    desk.act(|window, cx| {
        window.scroll("format", ScrollDelta::Pixels(point(px(-1000.), px(0.))), cx)
    });
    assert!(desk.shows("redo"));
}

#[gpui_kit::test]
async fn touch_page_can_format_insert_and_share(cx: &mut TestAppContext) {
    let mut desk = phone("one", cx).await;
    desk.click("page-more");
    desk.click("agents");
    assert!(desk.shows("sharing"));
    desk.click("share-page");
    let thread = desk.thread;
    assert!(desk.act(|_, cx| cx.fleet().thread(thread).unwrap().page_shared));
    desk.press("escape");
    assert!(!desk.shows("sharing"));
    desk.click("input-state");
    assert!(desk.shows("format"));
    desk.keys("home shift-end");
    assert!(desk.act(|window, _| window.find("ask").bounds().size.height >= px(44.)));
    desk.press("secondary-k");
    desk.act(|window, _| {
        let card = window.find("link-card").bounds();
        assert!(
            card.left() >= px(0.) && card.right() <= px(320.),
            "{card:?}"
        );
    });
    desk.press("escape");
    assert!(!desk.shows("link-card"));
    assert!(!desk.act(|window, cx| window.has_focused_input(cx)));
    desk.click("input-state");
    desk.keys("home shift-end");
    desk.click("bold");
    assert_eq!(desk.text().await, "**one**");
    desk.click("kind");
    desk.click("Heading 1");
    assert_eq!(desk.text().await, "# **one**");
    desk.click("insert");
    assert!(desk.shows("page-menu"));
    desk.act(|window, _| {
        for (at, label) in [(0usize, "Table"), (2, "Picture"), (3, "Video")] {
            let row = window.find(("menu-item", at));
            assert_eq!(row.label().as_deref(), Some(label));
            assert!(row.bounds().size.height >= px(44.));
        }
    });
    desk.click(("menu-item", 0usize));
    assert!(desk.shows("page-table"));
    desk.write("Name");
    assert!(desk.text().await.contains("| Name |"));
}

#[gpui_kit::test]
async fn touch_page_shows_notes_and_asks_without_replacing_text(cx: &mut TestAppContext) {
    let mut desk = phone("one", cx).await;
    desk.click("input-state");
    desk.keys("home shift-end");
    desk.click("ask");
    assert!(desk.shows(("quote", 0usize)));
    desk.write("Say it shorter");
    desk.click("send");
    desk.answer("```passage\nshorter\n```");
    desk.click("page-more");
    desk.click("notes");
    assert!(desk.shows("use"));
    desk.act(|window, _| {
        let panel = window.find("beside").bounds();
        assert!(panel.size.width >= px(300.), "{panel:?}");
    });
    desk.click("dismiss");
    assert!(!desk.shows("beside"));
    assert!(!desk.act(|window, cx| window.has_focused_input(cx)));
    assert_eq!(desk.saved().await.markdown, "one");
}

#[gpui_kit::test]
async fn touch_page_warns_while_editing(cx: &mut TestAppContext) {
    let mut desk = phone("one", cx).await;
    desk.click("input-state");
    desk.press("end");
    desk.write(" mine");
    desk.act(|_, cx| demo::lose(LOCAL, Some("gone"), cx));
    assert!(desk.shows("format") && desk.state().contains("kept here"));
    desk.act(|_, cx| demo::lose(LOCAL, None, cx));
    desk.wait(11);
    desk.write(" again");
    desk.save_elsewhere("one mine theirs").await;
    desk.press("secondary-s");
    assert!(desk.shows("conflict"));
    desk.click("compare");
    assert!(desk.shows("difference"));
    desk.click("theirs");
    assert_eq!(desk.saved().await.markdown, "one mine theirs");
}

const PLAN: &str = "# Plan\n\nThe büild runs on the machine 🦀 that is idle.\n\nThe end.";

#[gpui_kit::test]
async fn what_is_written_is_saved_after_a_pause(cx: &mut TestAppContext) {
    let mut desk = open("", 1320., cx).await;
    assert_eq!(desk.state(), "Nothing here yet");
    desk.focus();
    desk.write("# Plän 🦀");
    assert_eq!(desk.state(), "Not saved yet");
    assert_eq!(desk.saved().await.revision, 0);
    desk.wait(11);
    assert_eq!(desk.state(), "Saved");
    let page = desk.saved().await;
    assert_eq!((page.revision, page.markdown.as_str()), (1, "# Plän 🦀"));
    assert_eq!(page.agent, None);

    desk.write("!");
    desk.press("secondary-s");
    assert_eq!(desk.saved().await.markdown, "# Plän 🦀!");
    // Nothing changed, so there is no revision of it.
    desk.press("secondary-s");
    desk.wait(11);
    assert_eq!(desk.saved().await.revision, 2);
}

#[gpui_kit::test]
async fn formats_by_key_and_button_and_goes_on_with_lists(cx: &mut TestAppContext) {
    let mut desk = open("", 1320., cx).await;
    desk.focus();
    desk.write("milk");
    desk.click("checklist");
    desk.press("enter");
    desk.write("bread");
    desk.press("enter");
    desk.press("enter");
    desk.write("done");
    desk.press("shift-home");
    desk.press("secondary-b");
    desk.press("secondary-s");
    let text = desk.saved().await.markdown;
    assert_eq!(text, "- [ ] milk\n- [ ] bread\n\n**done**");
    desk.press("secondary-b");
    desk.press("secondary-s");
    let text = desk.saved().await.markdown;
    assert_eq!(text, "- [ ] milk\n- [ ] bread\n\ndone");
    desk.click("undo");
    desk.press("secondary-s");
    assert!(desk.saved().await.markdown.ends_with("**done**"));
}

#[gpui_kit::test]
async fn returning_from_reading_quotes_the_block_at_the_selection_head(cx: &mut TestAppContext) {
    let mut desk = open("# a🦀zzzzz\n\n# abcdef", 1320., cx).await;
    desk.focus();
    desk.keys("down home shift-up");
    desk.act(|window, cx| {
        window.press("secondary-shift-r", cx);
        window.press("secondary-shift-r", cx);
    });
    desk.write("12");
    desk.keys("shift-end secondary-enter");
    assert!(desk.shows(("quote", 0usize)));
    demo::heard();
    desk.write("Check this.");
    desk.press("enter");
    let sent = demo::heard().into_iter().find_map(|request| match request {
        Request::Send { text, .. } => Some(text),
        _ => None,
    });
    let sent = sent.expect("a message was sent");
    assert!(sent.contains("a🦀zzzzz") && !sent.contains("abcdef"));
    assert_eq!(desk.saved().await.markdown, "# 12a🦀zzzzz\n\n# abcdef");
}

#[gpui_kit::test]
async fn an_agent_gets_only_the_passage(cx: &mut TestAppContext) {
    let mut desk = open(PLAN, 1320., cx).await;
    desk.focus();
    demo::heard();
    desk.ask(1, "It is fine as it is.");
    let sent = demo::heard().into_iter().find_map(|request| match request {
        Request::Send { text, .. } => Some(text),
        _ => None,
    });
    let sent = sent.expect("a message was sent");
    assert!(sent.contains("line 3, column 1") && sent.contains("🦀 that is idle."));
    assert!(sent.contains("Say it shorter"));
    assert!(!sent.contains("# Plan") && !sent.contains("The end."));
    assert_eq!(desk.saved().await.markdown, PLAN);
}

#[gpui_kit::test]
async fn a_suggestion_replaces_its_passage_only_when_told_to(cx: &mut TestAppContext) {
    let mut desk = open(PLAN, 1760., cx).await;
    desk.focus();
    desk.ask(1, "Here:\n\n```passage\nIdle machines büild 🦀.\n```");
    assert_eq!(desk.saved().await.markdown, PLAN);
    // The passage moves down before it is replaced, and the user's own words are kept.
    desk.focus();
    desk.press("secondary-up");
    desk.write("New top");
    desk.press("enter");
    desk.click("use");
    let page = desk.saved().await;
    let written = PLAN.replace("# Plan", "# New top\n\nPlan");
    let new = "# New top\n\nPlan\n\nIdle machines büild 🦀.\n\nThe end.";
    assert_eq!(page.markdown, new);
    assert_eq!((page.revision, page.agent), (3, Some(desk.lead)));
    let own = desk.revision(Some(2)).await;
    assert_eq!((own.markdown, own.agent), (written.clone(), None));
    assert!(!desk.shows("use"));

    desk.press("secondary-z");
    desk.press("secondary-s");
    assert_eq!(desk.saved().await.markdown, written);
}

#[gpui_kit::test]
async fn a_suggestion_for_words_that_changed_replaces_nothing(cx: &mut TestAppContext) {
    let mut desk = open(PLAN, 1320., cx).await;
    desk.focus();
    desk.ask(1, "```passage\nShorter.\n```");
    desk.click("notes"); // there is no room for them beside the text
    assert!(desk.shows("use"));
    desk.focus();
    desk.press("secondary-down");
    desk.press("up");
    desk.press("home");
    desk.write("Now "); // moves the passage and leaves its words alone
    assert!(desk.shows("use"));
    desk.press("right");
    desk.press("right");
    desk.write("x");
    assert!(!desk.shows("use"));
    assert!(desk.shows("change"), "what it said can still be read");
    desk.click("dismiss");
    assert!(!desk.shows("change"));
    desk.press("secondary-s");
    let text = desk.saved().await.markdown;
    assert_eq!(text, PLAN.replace("The büild", "Now Thxe büild"));
}

#[gpui_kit::test]
async fn mine_is_saved_over_a_newer_version(cx: &mut TestAppContext) {
    two_versions("mine", ["one mine", "one theirs"], cx).await;
}

#[gpui_kit::test]
async fn mine_is_kept_below_a_newer_version(cx: &mut TestAppContext) {
    two_versions("theirs", ["one theirs", "one mine"], cx).await;
}

/// `latest` first the text on top afterwards, then the one below it.
async fn two_versions(choice: &'static str, latest: [&str; 2], cx: &mut TestAppContext) {
    let mut desk = open("one", 1320., cx).await;
    desk.focus();
    desk.press("secondary-down");
    desk.write(" mine");
    desk.save_elsewhere("one theirs").await;
    desk.press("secondary-s");
    assert!(desk.shows("conflict"));
    desk.wait(20);
    assert_eq!(desk.saved().await.markdown, "one theirs");
    desk.click("compare");
    assert!(desk.shows("difference"));

    desk.click(choice);
    assert!(!desk.shows("conflict"));
    assert_eq!(desk.state(), "Saved");
    let top = desk.saved().await;
    let below = desk.revision(Some(top.revision - 1)).await;
    assert_eq!([top.markdown, below.markdown], latest);
}

#[gpui_kit::test]
async fn a_page_nobody_writes_on_follows_what_is_saved_elsewhere(cx: &mut TestAppContext) {
    let mut desk = open("one", 1320., cx).await;
    desk.save_elsewhere("two").await;
    desk.act(|_, cx| nav::go(Route::Settings, cx));
    let thread = desk.thread;
    desk.act(|_, cx| nav::go(Route::Thread(thread), cx));
    assert!(!desk.shows("conflict"));
    desk.focus();
    desk.press("secondary-down");
    desk.write("!");
    desk.press("secondary-s");
    assert_eq!(desk.saved().await.markdown, "two!");
}

#[gpui_kit::test]
async fn an_older_revision_comes_back_on_top(cx: &mut TestAppContext) {
    let mut desk = open("one", 1320., cx).await;
    desk.save_elsewhere("one two").await;
    desk.focus();
    desk.act(|_, cx| nav::go(Route::Settings, cx));
    let thread = desk.thread;
    desk.act(|_, cx| nav::go(Route::Thread(thread), cx));
    desk.focus();
    desk.press("secondary-down");
    desk.write(" three");
    desk.click("history");
    assert!(desk.shows("page-history"));
    desk.click(("revision", 1usize));
    desk.click("restore");
    let page = desk.saved().await;
    assert_eq!((page.revision, page.markdown.as_str()), (4, "one"));
    // What was not saved yet became a revision first.
    assert_eq!(desk.revision(Some(3)).await.markdown, "one two three");
    desk.press("escape");
    assert!(!desk.shows("page-history"));
}

#[gpui_kit::test]
async fn text_outlives_a_lost_machine(cx: &mut TestAppContext) {
    let mut desk = open("one", 1320., cx).await;
    desk.focus();
    desk.press("secondary-down");
    desk.act(|_, cx| demo::lose(LOCAL, Some("gone"), cx));
    desk.write(" two");
    desk.press("secondary-s");
    assert!(desk.state().contains("Your text is kept here"));
    desk.act(|_, cx| demo::lose(LOCAL, None, cx));
    assert_eq!(desk.state(), "Saved");
    assert_eq!(desk.saved().await.markdown, "one two");
}

#[gpui_kit::test]
async fn the_end_of_a_long_page_is_not_under_the_composer(cx: &mut TestAppContext) {
    let mut desk = open(&"a line\n\n".repeat(80), 1320., cx).await;
    desk.focus();
    desk.press("secondary-down");
    desk.write("the last");
    desk.press("shift-home");
    let (ask, composer) = desk.act(|window, _| {
        let bounds = |id: &'static str| window.find(id).bounds();
        (bounds("ask"), bounds("composer"))
    });
    assert!(ask.bottom() <= composer.top(), "{ask:?} {composer:?}");
    // A new line does not make the page jump.
    desk.press("end");
    let top = |desk: &mut Desk| desk.act(|window, _| window.find("page-end").bounds().top());
    let before = top(&mut desk);
    desk.press("enter");
    let moved = top(&mut desk) - before;
    assert!(moved >= px(0.) && moved < px(60.), "{moved:?}");
    desk.press("backspace");
    desk.press("secondary-up");
    desk.write("the first ");
    desk.press("secondary-s");
    let text = desk.saved().await.markdown;
    let ends = (&text[..20], &text[text.len() - 20..]);
    assert_eq!(ends, ("the first a line\n\na ", "ne\n\na line\n\nthe last"));
}

#[gpui_kit::test]
async fn a_box_is_ticked_where_the_page_is_read(cx: &mut TestAppContext) {
    let mut desk = open("é\n\n- [ ] one\n- [x] two", 700., cx).await;
    desk.click("read");
    assert!(desk.shows("page-formatted"));
    // The kit does not say where it draws the box.
    let mut down = 20.;
    while desk.state() == "Saved" {
        assert!(down < 200., "a box to tick");
        let at = point(px(20.), px(down));
        desk.act(|window, cx| window.click_at("page-formatted", at, cx));
        down += 6.;
    }
    desk.press("secondary-s");
    let text = desk.saved().await.markdown;
    assert_eq!(text, "é\n\n- [x] one\n- [x] two");
}

#[gpui_kit::test]
async fn unsaved_text_outlives_its_view(cx: &mut TestAppContext) {
    let mut desk = open("one", 1320., cx).await;
    desk.focus();
    desk.press("secondary-down");
    desk.act(|_, cx| demo::lose(LOCAL, Some("gone"), cx));
    desk.write(" two");
    // Only so many threads are kept open.
    let others: Vec<ThreadId> = desk
        .cx
        .update(|cx| cx.fleet().threads().map(|thread| thread.id).collect());
    let thread = desk.thread;
    for other in others.into_iter().filter(|other| *other != thread) {
        desk.act(|_, cx| nav::go(Route::Thread(other), cx));
    }
    desk.act(|_, cx| nav::go(Route::Thread(thread), cx));
    assert!(!desk.shows("page-state"), "the thread was opened again");
    desk.act(|_, cx| demo::lose(LOCAL, None, cx));
    desk.click("view-page");
    desk.press("secondary-s");
    desk.wait(11);
    assert_eq!(desk.state(), "Saved");
    assert_eq!(desk.saved().await.markdown, "one two");
}

#[gpui_kit::test]
async fn signs_at_the_start_of_a_line_say_what_it_is(cx: &mut TestAppContext) {
    let mut desk = open("", 1320., cx).await;
    desk.focus();
    for (typed, _) in SIGNS {
        desk.tap(typed);
        desk.press("enter");
        if typed.starts_with(['-', '1', '[', '>']) {
            desk.press("enter"); // an empty item ends the list
        }
    }
    desk.tap("---");
    desk.tap("```let x = \"é\";");
    desk.press("enter");
    desk.tap("# not a heading");
    let text = desk.text().await;
    let lines: Vec<_> = SIGNS.iter().map(|(_, written)| *written).collect();
    let end = "---\n\n```\nlet x = \"é\";\n# not a heading\n```";
    assert_eq!(text, format!("{}\n\n{end}", lines.join("\n\n")));
}

const SIGNS: [(&str, &str); 8] = [
    ("# Tïtle", "# Tïtle"),
    ("## Part 🦀", "## Part 🦀"),
    ("### Small", "### Small"),
    ("- milk", "- milk"),
    ("1. first", "1. first"),
    ("[] do it", "- [ ] do it"),
    ("> said", "> said"),
    ("plain 2 * 3 * 4", "plain 2 * 3 * 4"),
];

#[gpui_kit::test]
async fn markdown_in_a_line_becomes_its_look(cx: &mut TestAppContext) {
    let mut desk = open("", 1320., cx).await;
    desk.focus();
    desk.tap("a **bold** and *slanted* `code` ~~gone~~ 日本 end");
    let text = desk.text().await;
    assert_eq!(text, "a **bold** and *slanted* `code` ~~gone~~ 日本 end");
    // It is a look and not letters: a step over it takes one key for each letter.
    desk.keys("home right right right right right right");
    desk.write("er");
    assert!(desk.text().await.starts_with("a **bolder** and"));
}

#[gpui_kit::test]
async fn the_menu_is_searched_and_adds_blocks(cx: &mut TestAppContext) {
    let mut desk = open("", 1320., cx).await;
    desk.focus();
    desk.tap("/");
    assert!(desk.shows("page-menu"));
    desk.tap("subh");
    desk.press("enter");
    assert!(!desk.shows("page-menu"));
    desk.write("Crew");
    desk.press("enter");
    desk.tap("/table");
    desk.press("enter");
    assert!(desk.shows("page-table"));
    desk.write("Name");
    desk.press("secondary-down");
    desk.tap("either /");
    desk.press("escape");
    desk.tap("or");
    assert!(!desk.shows("page-menu"));
    let text = desk.text().await;
    assert!(text.starts_with("## Crew\n\n| Name |"), "{text}");
    assert!(text.ends_with("|\n\neither /or"), "{text}");
    // By the pointer.
    desk.press("enter");
    desk.click("insert");
    desk.click(("menu-item", 7usize));
    desk.write("said");
    assert!(desk.text().await.ends_with("either /or\n\n> said"));
}

#[gpui_kit::test]
async fn words_get_a_link_and_lose_it(cx: &mut TestAppContext) {
    let mut desk = open("see the page", 1320., cx).await;
    desk.focus();
    desk.press("secondary-down");
    desk.keys("shift-left shift-left shift-left shift-left secondary-k");
    assert!(desk.shows("link-card"));
    desk.write("example.org/a b");
    desk.press("enter");
    assert!(!desk.shows("link-card"));
    let linked = "see the [page](https://example.org/a%20b)";
    assert_eq!(desk.text().await, linked);
    desk.keys("left secondary-k");
    desk.press("escape");
    assert_eq!(desk.text().await, linked);
    desk.press("secondary-k");
    desk.click("link-remove");
    assert_eq!(desk.text().await, "see the page");
}

#[gpui_kit::test]
async fn whole_blocks_are_selected_moved_and_deleted(cx: &mut TestAppContext) {
    let before = "# One\n\ntwo\n\n- three\n- four";
    let mut desk = open(before, 1320., cx).await;
    desk.focus();
    desk.keys("secondary-up escape shift-down secondary-c");
    let copied = desk
        .act(|_, cx| cx.read_from_clipboard())
        .and_then(|item| item.text());
    assert_eq!(copied.as_deref(), Some("# One\n\ntwo"));
    desk.press("backspace");
    assert_eq!(desk.text().await, "- three\n- four");
    desk.press("secondary-z");
    assert_eq!(desk.text().await, before);
    desk.press("alt-shift-down");
    assert_eq!(desk.text().await, "- three\n\n# One\n\ntwo\n\n- four");
    desk.press("secondary-z");
    desk.keys("secondary-down secondary-d");
    assert_eq!(desk.text().await, format!("{before}\n- four"));
    desk.press("tab");
    assert_eq!(desk.text().await, format!("{before}\n  - four"));
    desk.press("shift-tab");
    assert_eq!(desk.text().await, format!("{before}\n- four"));
    // All of the block, then all of the page.
    desk.keys("enter secondary-a secondary-a");
    desk.press("backspace");
    assert_eq!(desk.text().await, "");
    desk.write("new");
    assert_eq!(desk.text().await, "new");
}

#[gpui_kit::test]
async fn the_keys_of_the_platform_reach_the_ends_of_the_page(cx: &mut TestAppContext) {
    let mac = cfg!(target_os = "macos");
    let before = "one\n\ntwo\n\nthree";
    let mut desk = open(before, 1320., cx).await;
    desk.focus();
    let ends = [
        ("secondary-up", "secondary-down"),
        ("ctrl-home", "ctrl-end"),
    ];
    for (start, end) in ends.into_iter().take(if mac { 1 } else { 2 }) {
        for blocks in [false, true] {
            for (key, written) in [(end, format!("{before}!")), (start, format!("!{before}"))] {
                desk.keys("secondary-up down end");
                if blocks {
                    desk.press("escape");
                }
                desk.press(key);
                desk.write("!");
                assert_eq!(desk.text().await, written, "{key}, whole blocks: {blocks}");
                desk.press("secondary-z");
                assert_eq!(desk.text().await, before);
            }
        }
    }

    let selects = [
        ("secondary-shift-up", "secondary-shift-down"),
        ("ctrl-shift-home", "ctrl-shift-end"),
    ];
    for (start, end) in selects.into_iter().take(if mac { 1 } else { 2 }) {
        for (key, opposite, left) in [(start, "shift-down", "three"), (end, "shift-up", "one")] {
            for blocks in [false, true] {
                desk.keys("secondary-up down end");
                if blocks {
                    desk.press("escape");
                    desk.press(opposite);
                }
                desk.press(key);
                desk.press("backspace");
                assert_eq!(desk.text().await, left, "{key}, whole blocks: {blocks}");
                desk.press("secondary-z");
                assert_eq!(desk.text().await, before);
            }
        }
    }

    let redo = ["secondary-shift-z", "ctrl-y"];
    for key in redo.into_iter().take(if mac { 1 } else { 2 }) {
        desk.press("secondary-down");
        desk.write("!");
        desk.press("secondary-z");
        assert_eq!(desk.text().await, before);
        desk.press(key);
        assert_eq!(desk.text().await, format!("{before}!"), "{key}");
        desk.press("secondary-z");
    }
}

#[gpui_kit::test]
async fn number_keys_say_what_a_line_is(cx: &mut TestAppContext) {
    let mut desk = open("a", 1320., cx).await;
    desk.focus();
    let linux = cfg!(target_os = "linux");
    let modifiers = ["secondary-shift", "ctrl-alt"];
    for held in modifiers.into_iter().take(if linux { 2 } else { 1 }) {
        for (number, written) in [
            (1, "# a"),
            (2, "## a"),
            (3, "### a"),
            (7, "1. a"),
            (8, "- a"),
            (9, "- [ ] a"),
            (0, "a"),
        ] {
            desk.press(&format!("{held}-{number}"));
            assert_eq!(desk.text().await, written, "{held}-{number}");
        }
    }
    desk.keys("end 2->@ ctrl-alt-7->{ 8->[ 9->] ctrl-alt-0->}");
    assert_eq!(desk.text().await, "a@{[]}");
}

#[gpui_kit::test]
async fn blocks_are_split_and_joined(cx: &mut TestAppContext) {
    let mut desk = open("one **two** three\n\n- four", 1320., cx).await;
    desk.focus();
    desk.keys("secondary-up right right right right right right enter");
    assert_eq!(desk.text().await, "one **tw**\n\n**o** three\n\n- four");
    desk.press("backspace");
    assert_eq!(desk.text().await, "one **two** three\n\n- four");
    desk.keys("end delete");
    assert_eq!(desk.text().await, "one **two** threefour");
    for _ in 0..3 {
        desk.press("secondary-z");
    }
    assert_eq!(desk.text().await, "one **two** three\n\n- four");
    for _ in 0..3 {
        desk.press("secondary-shift-z");
    }
    assert_eq!(desk.text().await, "one **two** threefour");
}

#[gpui_kit::test]
async fn markdown_is_pasted_as_blocks(cx: &mut TestAppContext) {
    let mut desk = open("start end", 1320., cx).await;
    desk.focus();
    desk.keys("home right right right right right");
    desk.paste("**A** 🦀\r\n\r\n| a | b |\r\n| --- | --- |\r\n| 1 | 2 |\r\n\r\n- é");
    let table = "| a | b |\n| --- | --- |\n| 1 | 2 |";
    let text = desk.text().await;
    assert_eq!(text, format!("start**A** 🦀\n\n{table}\n\n- é end"));
    desk.press("secondary-z");
    assert_eq!(desk.text().await, "start end");
}

#[gpui_kit::test]
async fn the_caret_stays_when_someone_else_writes(cx: &mut TestAppContext) {
    let mut desk = open("one\n\ntwo\n\nthree", 1320., cx).await;
    desk.focus();
    desk.keys("secondary-up down end");
    desk.write(" mine");
    desk.save_elsewhere("# Zero\n\none\n\ntwo\n\nthree theirs")
        .await;
    desk.press("secondary-s");
    desk.write("!");
    let both = "# Zero\n\none\n\ntwo mine!\n\nthree theirs";
    assert_eq!(desk.text().await, both);
    // Undo takes back only what was written here.
    for _ in 0..3 {
        desk.press("secondary-z");
    }
    assert_eq!(desk.text().await, both.replace(" mine!", ""));
}

#[gpui_kit::test]
async fn agents_change_the_page_only_when_allowed(cx: &mut TestAppContext) {
    let mut desk = open("one", 1320., cx).await;
    let thread = desk.thread;
    let shared =
        move |desk: &mut Desk| desk.act(|_, cx| cx.fleet().thread(thread).unwrap().page_shared);
    assert!(!shared(&mut desk));
    desk.click("agents");
    assert!(desk.shows("sharing"));
    assert!(!shared(&mut desk), "a look allows nothing");
    desk.click("share-page");
    assert!(shared(&mut desk));
    desk.click("share-page");
    assert!(!shared(&mut desk));
}

#[gpui_kit::test]
async fn a_page_that_is_read_is_not_changed(cx: &mut TestAppContext) {
    let text = "# Plan\n\n| a |\n| --- |\n| 1 |\n\n![x](https://example.org/x.png)";
    let mut desk = open(text, 1320., cx).await;
    desk.focus();
    desk.press("secondary-shift-r");
    assert!(desk.shows("page-formatted") && desk.shows("page-table"));
    desk.write("lost");
    desk.keys("enter backspace secondary-b secondary-shift-1 secondary-d alt-shift-down");
    assert_eq!(desk.text().await, text);
    desk.press("secondary-shift-r");
    assert!(desk.shows("page-blocks"));
}

#[gpui_kit::test]
async fn the_pointer_moves_and_selects_blocks(cx: &mut TestAppContext) {
    let mut desk = open("one\n\ntwo\n\nthree\n\nfour", 1320., cx).await;
    let page = desk.act(|window, _| window.find("page-blocks").bounds());
    let left = page.center().x - px(400.).min(page.size.width / 2.);
    // Lines of one row each, from the top.
    let at =
        move |x: f32, line: usize| point(left + px(x), page.top() + px(26. + 36. * line as f32));
    desk.act(|window, cx| window.drag(at(34., 2), at(34., 0) - point(px(0.), px(12.)), cx));
    assert_eq!(desk.text().await, "three\n\none\n\ntwo\n\nfour");
    desk.press("secondary-z");
    assert_eq!(desk.text().await, "one\n\ntwo\n\nthree\n\nfour");
    desk.act(|window, cx| window.drag(at(60., 1), at(60., 2), cx));
    desk.press("backspace");
    assert_eq!(desk.text().await, "one\n\nfour");
}

/// Drop someone from the side panel on the middle of the `at`-th block.
fn drop_on_line(desk: &mut Desk, who: impl Into<ElementId>, at: usize) {
    desk.act(|window, cx| {
        window.render_frame(cx);
        let to = window.find("page-blocks").bounds();
        let from = window.find(who).bounds().center();
        // Lines of one row each, from the top.
        let to = point(to.center().x, to.top() + px(26. + 36. * at as f32));
        window.drag(from, to, cx);
    });
}

#[gpui_kit::test]
async fn an_agent_dropped_on_a_line_is_asked_about_it(cx: &mut TestAppContext) {
    let mut desk = open_in("thread", "one\n\ntwo 🦀\n\n\n\nend", 1500., cx).await;
    let thread = desk.thread;
    let free = desk.act(|_, cx| {
        let fleet = cx.fleet();
        let mut agents = fleet.thread_agents(thread);
        let free = agents.find(|a| a.status == AgentStatus::Done);
        free.expect("someone is free").id
    });
    let card = ElementId::Uuid(free.as_uuid());
    demo::heard();
    drop_on_line(&mut desk, card.clone(), 2);
    assert!(!desk.shows(("quote", 0usize)), "the line is empty");
    drop_on_line(&mut desk, card, 1);
    assert!(desk.shows(("quote", 0usize)));
    desk.write("Shorter");
    desk.press("enter");
    let sent = demo::heard().into_iter().find_map(|request| match request {
        Request::Send { agent, text, .. } => Some((agent, text)),
        _ => None,
    });
    let (agent, text) = sent.expect("only now it is sent");
    assert_eq!(agent, free);
    assert!(text.contains("two 🦀") && !text.contains("one"), "{text}");
}

#[gpui_kit::test]
async fn a_helper_dropped_on_a_line_gets_it_with_its_task(cx: &mut TestAppContext) {
    let mut desk = open_in("thread", "one\n\ntwo 🦀\n\n\n\nend", 1500., cx).await;
    demo::heard();
    drop_on_line(&mut desk, ("helper", 0usize), 2);
    assert!(!desk.shows("handoff"), "the line is empty");
    drop_on_line(&mut desk, ("helper", 0usize), 1);
    assert!(desk.shows("handoff"));
    let about = desk.act(|window, _| window.find("sent-along").label().map(|it| it.to_string()));
    assert!(about.is_some_and(|about| about.contains("two 🦀") && !about.contains("one")));
    let started = |request: &Request| matches!(request, Request::StartWorker { .. });
    assert!(!demo::heard().iter().any(started));
    assert_eq!(desk.text().await, "one\n\ntwo 🦀\n\n\n\nend");
}

#[gpui_kit::test]
async fn keyboard_edits_keep_focus_and_save_seed_1(cx: &mut TestAppContext) {
    press_anything(1, cx).await;
}

#[gpui_kit::test]
async fn keyboard_edits_keep_focus_and_save_seed_2(cx: &mut TestAppContext) {
    press_anything(2, cx).await;
}

#[gpui_kit::test]
async fn keyboard_edits_keep_focus_and_save_seed_3(cx: &mut TestAppContext) {
    press_anything(3, cx).await;
}

#[gpui_kit::test]
async fn keyboard_edits_keep_focus_and_save_seed_12(cx: &mut TestAppContext) {
    press_anything(12, cx).await;
}

/// The page keeps the keyboard, and what is saved is what is shown.
async fn press_anything(seed: u8, cx: &mut TestAppContext) {
    let keys = vec![
        "enter",
        "enter",
        "backspace",
        "backspace",
        "delete",
        "tab",
        "shift-tab",
        "up",
        "down",
        "left",
        "right",
        "home",
        "end",
        "shift-left",
        "shift-end",
        "shift-up",
        "shift-down",
        "escape",
        "secondary-a",
        "secondary-c",
        "secondary-x",
        "secondary-v",
        "secondary-z",
        "secondary-shift-z",
        "secondary-b",
        "secondary-i",
        "secondary-shift-e",
        "secondary-d",
        "secondary-shift-0",
        "secondary-shift-1",
        "secondary-shift-7",
        "secondary-shift-8",
        "secondary-shift-9",
        "alt-shift-up",
        "alt-shift-down",
        "secondary-up",
        "secondary-down",
        "secondary-shift-r",
    ];
    let words = vec![
        "é", "🦀 ", "**b** ", "*", "`", "- ", "1. ", "# ", "> ", "/", "/table", "```", "---", "|",
        "[] ", "\\", "日本", " x ",
    ];
    let step = prop_oneof![
        2 => select(keys).prop_map(|key| (true, key)),
        1 => select(words).prop_map(|words| (false, words)),
    ];
    let random = TestRng::from_seed(RngAlgorithm::ChaCha, &[seed; 32]);
    let mut runner = TestRunner::new_with_rng(Default::default(), random);
    let steps = vec(step, 250).new_tree(&mut runner).expect("steps");
    let start = "# Plan\n\nThe **büild** 🦀.\n\n- a\n  1. b\n- [x] c\n\n> d\n\n| a |\n| --- |\n| 1 |\n\n```rs\nx\n```\n\n---\n\nend";
    let mut desk = open(start, 1320., cx).await;
    desk.focus();
    for (at, (key, what)) in steps.current().into_iter().enumerate() {
        // This fails if the keyboard is no longer on the page.
        desk.act(|window, cx| {
            match key {
                true => window.within("page-blocks").press(what, cx),
                false => window.within("page-blocks").input(what, cx),
            }
            if window.try_find("page-formatted").is_some() {
                window.press("secondary-shift-r", cx);
            }
        });
        if at % 25 == 24 {
            let text = desk.text().await;
            let state = if text.is_empty() {
                "Nothing here yet"
            } else {
                "Saved"
            };
            assert_eq!(
                desk.state(),
                state,
                "seed {seed}, step {at}, input {what:?}"
            );
        }
    }
}
