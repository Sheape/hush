//! The composer where it stands: over a page, with quotes, and beside a side conversation.

use futures_util::FutureExt as _;
use gpui_kit::{
    prelude::*,
    test::{TestQueryExt as _, TestWindowExt as _},
    *,
};
use hush_app::{
    composer::{Composer, Quote, RoomChanged, drafts},
    demo,
    fleet::{DaemonId, FleetExt as _},
    nav::{self, Route},
    prefs::Prefs,
    thread::{Focused, ThreadView},
    ui::Touch,
};
use hush_core::{
    agent::Agent,
    event::Event,
    harness::HarnessKind,
    ids::*,
    request::{Request, RequestBody},
    time::Timestamp,
};
use hush_protocol::Request as Ask;
use std::{prelude::v1::test, rc::Rc, time::Duration}; // not GPUI's

const PAGE: Size<Pixels> = size(px(1000.), px(900.));

/// A page with a composer over it. Both hear clicks.
struct Page {
    composer: Entity<Composer>,
    floats: bool,
    covered: bool,
    clicks: usize,
    cover_clicks: usize,
    room: Pixels,
}

impl Page {
    fn new(composer: Entity<Composer>, floats: bool, cx: &mut Context<Self>) -> Self {
        cx.subscribe(&composer, |this, composer, _: &RoomChanged, cx| {
            this.room = composer.read(cx).room();
        })
        .detach();
        Self {
            composer,
            floats,
            covered: false,
            clicks: 0,
            cover_clicks: 0,
            room: px(0.),
        }
    }
}

impl Render for Page {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let words = div()
            .id("words")
            .absolute()
            .inset_0()
            .on_click(cx.listener(|this, _, _, _| this.clicks += 1));
        let cover = div()
            .id("cover")
            .absolute()
            .inset_0()
            .occlude()
            .on_click(cx.listener(|this, _, _, _| this.cover_clicks += 1));
        div()
            .size_full()
            .relative()
            .when(self.floats, |this| this.child(words))
            .child(self.composer.clone())
            .when(self.covered, |this| this.child(deferred(cover)))
    }
}

struct Desk {
    cx: TestAppContext,
    window: AnyWindowHandle,
    page: Option<Entity<Page>>,
    thread: ThreadId,
}

impl Drop for Desk {
    fn drop(&mut self) {
        self.cx.quit();
    }
}

impl Desk {
    fn new() -> Self {
        Self::open(false)
    }

    fn open(touch: bool) -> Self {
        let cx = TestAppContext::single();
        let (opened, thread) = cx.update(|cx| {
            if touch {
                cx.set_global(Touch {
                    open_url: Rc::new(|_| {}),
                    text_scale: 2.,
                    notifications: Rc::new(|_| Empty.into_any_element()),
                });
            }
            hush_app::init(Prefs::default(), cx);
            demo::install(cx);
            let route = demo::route("solo", cx).expect("a demo thread");
            let Route::Thread(thread) = route else {
                panic!("{route:?} is not a thread")
            };
            nav::go(route, cx);
            let screen = if touch {
                size(px(320.), px(490.))
            } else {
                PAGE
            };
            let bounds = Bounds::new(Point::default(), screen);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            };
            let opened = gpui_kit::open_window(options, cx, |_, cx| cx.new(|_| Empty));
            (opened, thread)
        });
        cx.run_until_parked();
        let opened = opened.now_or_never().expect("no waiting for a window");
        let mut desk = Self {
            window: opened.expect("the window opens").0,
            cx,
            page: None,
            thread,
        };
        if touch {
            desk.act(|window, cx| {
                let focused = cx.new(|_| Focused::default());
                let composer = cx.new(|cx| Composer::new(thread, focused.clone(), window, cx));
                let view = cx.new(|cx| ThreadView::new(thread, focused, composer, window, cx));
                window.replace_root(cx, |window, cx| component::Root::new(view, window, cx));
            });
            demo::heard();
        } else {
            desk.open_composer();
        }
        desk
    }

    fn show(
        &mut self,
        floats: bool,
        make: impl FnOnce(&mut Window, &mut Context<Composer>) -> Composer,
    ) {
        let page = self.act(|window, cx| {
            let composer = cx.new(|cx| make(window, cx));
            let page = cx.new(|cx| Page::new(composer, floats, cx));
            let root = page.clone();
            window.replace_root(cx, move |window, cx| component::Root::new(root, window, cx));
            page
        });
        self.page = Some(page);
        self.draw();
    }

    fn open_composer(&mut self) {
        let thread = self.thread;
        self.show(true, |window, cx| {
            let focused = cx.new(|_| Focused::default());
            Composer::new(thread, focused, window, cx)
        });
        demo::heard();
    }

    fn edit_page(&mut self) {
        self.click("view-page");
        self.click("page-end");
    }

    fn open_reply(&mut self, head: ItemId) {
        let (thread, lead) = (self.thread, self.lead());
        self.show(false, |window, cx| {
            Composer::reply(thread, head, lead, window, cx)
        });
        self.composer(|composer, window, cx| composer.write(window, cx));
    }

    fn act<R>(&mut self, act: impl FnOnce(&mut Window, &mut App) -> R) -> R {
        let done = self
            .cx
            .update_window(self.window, |_, window, cx| act(window, cx));
        self.draw();
        done.expect("the window is open")
    }

    fn draw(&mut self) {
        for _ in 0..2 {
            self.cx.run_until_parked();
            self.cx
                .update_window(self.window, |_, window, cx| window.render_frame(cx))
                .expect("the window is open");
        }
        self.cx.run_until_parked();
    }

    fn page<R>(&mut self, act: impl FnOnce(&mut Page, &mut Context<Page>) -> R) -> R {
        let page = self.page.clone().expect("a page");
        self.act(|_, cx| {
            page.update(cx, |page, cx| {
                cx.notify();
                act(page, cx)
            })
        })
    }

    fn composer<R>(
        &mut self,
        act: impl FnOnce(&mut Composer, &mut Window, &mut Context<Composer>) -> R,
    ) -> R {
        let composer = self.page(|page, _| page.composer.clone());
        self.act(|window, cx| composer.update(cx, |composer, cx| act(composer, window, cx)))
    }

    fn quote(&mut self, quote: Quote) {
        self.composer(|composer, window, cx| composer.quote(quote, window, cx));
    }

    fn write(&mut self, text: &str) {
        self.act(|window, cx| window.input(text, cx));
    }

    fn press(&mut self, key: &str) {
        self.act(|window, cx| window.press(key, cx));
    }

    fn click(&mut self, id: impl Into<ElementId>) {
        self.act(|window, cx| window.click(id, cx));
    }

    fn click_at(&mut self, position: Point<Pixels>) {
        let button = MouseButton::Left;
        self.act(|window, cx| {
            let down = MouseDownEvent {
                position,
                button,
                click_count: 1,
                ..Default::default()
            };
            window.dispatch_event(PlatformInput::MouseDown(down), cx);
            let up = MouseUpEvent {
                position,
                button,
                click_count: 1,
                ..Default::default()
            };
            window.dispatch_event(PlatformInput::MouseUp(up), cx);
        });
    }

    fn shows(&mut self, id: impl Into<ElementId>) -> bool {
        self.act(|window, _| window.try_find(id).is_some())
    }

    fn field(&mut self) -> Bounds<Pixels> {
        self.act(|window, _| window.find("composer").bounds())
    }

    fn lead(&mut self) -> AgentId {
        let thread = self.thread;
        self.cx.update(|cx| cx.fleet().thread(thread).unwrap().lead)
    }

    /// Nothing can be sent to the lead any more: this harness is signed out in the demo.
    fn break_lead(&mut self) {
        let lead = self.lead();
        self.cx.update(|cx| {
            let mut agent: Agent = cx.fleet().agent(lead).unwrap().it.clone();
            agent.spec.harness = HarnessKind::Pi;
            demo::happen(DaemonId::LOCAL, Event::Agent { agent }, cx);
        });
        self.draw();
    }

    fn draft(&mut self, key: impl ToString) -> drafts::Draft {
        let key = key.to_string();
        self.cx.update(|cx| drafts::get(&key, cx))
    }
}

fn page_quote() -> Quote {
    Quote {
        source: "Release plan".into(),
        text: "Ship on Friday".into(),
        prompt: "About the page \"Release plan\", the line \"Ship on Friday\":".into(),
    }
}

fn sent() -> Vec<String> {
    let heard = demo::heard().into_iter();
    heard
        .filter_map(|ask| match ask {
            Ask::Send { text, .. } => Some(text),
            _ => None,
        })
        .collect()
}

#[test]
fn it_floats_over_the_page_and_says_how_much_it_covers() {
    let mut desk = Desk::new();
    let before = desk.field();
    assert_eq!(before.size.width, px(704.));
    assert_eq!(before.center().x, PAGE.width / 2.);
    assert_eq!(PAGE.height - before.bottom(), px(22.));

    for _ in 0..4 {
        desk.write("a line");
        desk.press("shift-enter");
    }
    let after = desk.field();
    assert!(after.top() < before.top(), "it grows upwards");
    assert_eq!(after.bottom(), before.bottom());
    let room = desk.page(|page, _| page.room);
    assert!(PAGE.height - room < after.top(), "{room} leave no gap");
    assert!(
        PAGE.height - room > after.top() - px(40.),
        "{room} waste space"
    );
}

#[test]
fn a_click_reaches_only_what_is_in_front() {
    let mut desk = Desk::new();
    let field = desk.field();
    let inside = field.origin + point(px(300.), px(6.));
    desk.click_at(inside);
    assert_eq!(desk.page(|page, _| page.clicks), 0);
    desk.click_at(point(field.left() - px(20.), field.center().y));
    desk.click_at(point(field.center().x, field.bottom() + px(10.)));
    assert_eq!(desk.page(|page, _| page.clicks), 2, "beside and below it");

    desk.page(|page, _| page.covered = true);
    desk.click_at(inside);
    assert_eq!(
        desk.page(|page, _| (page.clicks, page.cover_clicks)),
        (2, 1)
    );
}

#[test]
fn a_quote_waits_in_its_thread_and_leads_the_message() {
    let mut desk = Desk::new();
    desk.quote(page_quote());
    assert!(desk.shows(("quote", 0_usize)));
    desk.press("enter");
    assert!(sent().is_empty(), "a quote alone asks for nothing");
    desk.open_composer(); // as after a visit to another page
    assert!(desk.shows(("quote", 0_usize)));
    desk.composer(|composer, window, cx| composer.write(window, cx));
    desk.write("Make it Monday");
    desk.press("enter");
    let expected = format!("{}\n\nMake it Monday", page_quote().prompt);
    assert_eq!(sent(), [expected]);
    assert!(!desk.shows(("quote", 0_usize)));
    desk.write("Thanks");
    desk.press("enter");
    assert_eq!(sent(), ["Thanks"]);
}

#[test]
fn a_removed_quote_is_not_sent() {
    let mut desk = Desk::new();
    desk.quote(page_quote());
    desk.write("Hello");
    desk.click(("remove-quote", 0_usize));
    desk.press("secondary-l");
    desk.press("enter");
    assert_eq!(sent(), ["Hello"]);
}

#[test]
fn a_quote_comes_back_with_the_message_that_was_not_sent() {
    let mut desk = Desk::new();
    desk.break_lead();
    desk.quote(page_quote());
    desk.write("Make it Monday");
    desk.press("enter");
    assert_eq!(sent().len(), 1);
    let draft = desk.draft(desk.thread);
    assert_eq!(draft.text, "Make it Monday");
    assert_eq!(draft.quotes, [page_quote()]);
    assert!(desk.shows(("quote", 0_usize)) && desk.shows("prompt-problem"));
}

#[test]
fn a_reply_goes_to_its_conversation_and_has_its_own_draft() {
    let mut desk = Desk::new();
    desk.write("for everyone");
    let head = ItemId::new();
    let key = format!("{}/{head}", desk.thread);
    desk.open_reply(head);
    assert!(desk.field().top() < px(1.), "it stands in the flow");
    desk.write("only here");
    assert_eq!(desk.draft(desk.thread).text, "for everyone");
    assert_eq!(desk.draft(&key).text, "only here");
    demo::heard();
    desk.press("enter");
    let lead = desk.lead();
    let heard = demo::heard();
    let [
        Ask::ReplyTo {
            agent,
            head: to,
            text,
            images,
        },
    ] = &heard[..]
    else {
        panic!("{heard:?}")
    };
    assert_eq!((*agent, *to, text.as_str()), (lead, head, "only here"));
    assert!(images.is_empty());
    assert_eq!(desk.draft(desk.thread).text, "for everyone");
}

#[test]
fn touch_reading_keeps_the_field_small_until_the_user_writes() {
    let mut desk = Desk::open(true);
    for view in ["view-map", "view-page"] {
        desk.click(view);
        let lead = desk.lead();
        desk.act(|window, cx| {
            let field = window.find("compose-message");
            let fleet = cx.fleet();
            let name = &fleet.agent(lead).unwrap().persona.name;
            assert_eq!(field.label().unwrap(), format!("Message {name}"));
            assert_eq!(field.bounds().size, size(px(300.), px(52.)));
        });
        desk.click("compose-message");
        assert!(desk.shows("send"));
        desk.act(|window, cx| window.blur(cx));
        assert!(desk.shows("compose-message"));
        desk.click("compose-message");
        desk.write("Check this");
        desk.act(|window, cx| window.blur(cx));
        assert!(desk.shows("send"));
        desk.click("view-chat");
        desk.click(view);
        desk.click("send");
        assert_eq!(sent(), ["Check this"]);
        assert!(desk.shows("compose-message"));
        desk.click("view-chat");
        assert!(desk.shows("composer"));
        assert!(!desk.shows("compose-message"));
    }
}

#[test]
fn the_page_has_the_keyboard_until_a_passage_is_quoted() {
    let mut desk = Desk::open(true);
    desk.edit_page();
    assert!(!desk.shows("compose-message"));
    desk.act(|window, cx| window.blur(cx));
    assert!(desk.shows("compose-message"));
    desk.click("page-end");
    desk.write("Passage");
    desk.press("home");
    desk.press("shift-end");
    desk.press("secondary-enter");
    desk.write("Check");
    assert!(desk.shows(("quote", 0_usize)));
    desk.cx
        .simulate_window_resize(desk.window, size(px(320.), px(320.)));
    desk.draw();
    let field = desk.field();
    assert!(
        field.top() >= px(44.) && field.bottom() <= px(320.),
        "{field:?}"
    );
    assert_eq!(desk.draft(desk.thread).text, "Check");
    desk.act(|window, cx| window.blur(cx));
    assert!(desk.shows(("quote", 0_usize)));
    desk.click("send");
    let messages = sent();
    assert!(messages[0].contains("Passage") && messages[0].ends_with("Check"));
}

#[test]
fn a_request_is_reachable_while_editing_the_page() {
    let mut desk = Desk::open(true);
    desk.edit_page();
    let request = Request {
        id: RequestId::new(),
        agent: desk.lead(),
        thread: desk.thread,
        at: Timestamp::now(),
        item: None,
        body: RequestBody::Approval {
            title: "make".into(),
            detail: None,
            always: None,
        },
    };
    desk.cx
        .update(|cx| demo::happen(DaemonId::LOCAL, Event::RequestOpened { request }, cx));
    desk.cx.executor().advance_clock(Duration::from_millis(600));
    desk.draw();
    desk.write("Still on the page");
    desk.act(|window, _| {
        assert!(
            window
                .context_stack()
                .iter()
                .any(|c| c.contains("PageBlocks"))
        );
        let card = window.find("request-details").bounds();
        assert!(
            card.top() >= px(0.) && card.size.height >= px(102.),
            "{card:?}"
        );
        assert!(card.bottom() < window.find("composer").bounds().top());
    });
    desk.cx
        .simulate_window_resize(desk.window, size(px(320.), px(320.)));
    desk.draw();
    desk.act(|window, cx| {
        window.scroll(
            "request-details",
            ScrollDelta::Pixels(point(px(0.), px(-3000.))),
            cx,
        );
    });
    desk.act(|window, _| {
        let card = window.find("request-details").bounds();
        let button = window.find("deny-with-reason").bounds();
        assert!(
            card.top() <= button.top() && button.bottom() <= card.bottom(),
            "{card:?}, {button:?}"
        );
    });
    desk.click("deny-with-reason");
    desk.write("Wait");
    desk.press("enter");
    assert!(!desk.shows("request"));
}

#[test]
fn the_model_can_be_changed_before_writing() {
    let mut desk = Desk::open(true);
    desk.click("view-map");
    desk.click("compose-message");
    let at = desk.act(|window, _| {
        window
            .elements()
            .into_iter()
            .find(|e| e.role() == Some(Role::Button) && e.path().contains(&"spec".into()))
            .unwrap()
            .bounds()
            .center()
    });
    desk.click_at(at);
    assert!(
        desk.cx
            .update(|cx| gpui_kit::base::GlobalState::is_in_deferred_context(cx))
    );
    assert!(desk.shows("send"));
}
