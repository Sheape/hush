//! Writing to agents, answering them and starting threads, on made-up daemons and
//! without a window on screen.

use futures_util::FutureExt as _;
use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, Bounds, ClipboardItem, ElementId, Image, ImageFormat,
    MouseButton, MouseDownEvent, MouseUpEvent, PlatformInput, Point, TestAppContext, Window,
    WindowBounds, WindowOptions, px, size, test::TestWindowExt as _,
};
use hush_app::{
    composer::drafts,
    demo,
    fleet::{DaemonId, FleetExt as _},
    nav::{self, Route},
    new_thread::{
        self,
        setup::{Mode, Setup},
    },
    prefs::Prefs,
    probe,
    shell::Shell,
    ui::{changed_lines, is_only_diff},
};
use hush_core::{
    agent::{Agent, AgentOrigin, AgentSpec, AgentStatus, Message, MessageKind},
    event::Event,
    fleet::Machine,
    harness::{AuthState, Effort, HarnessKind, HarnessStatus, Permission},
    ids::*,
    orchestration::Orchestration,
    project::{Project, Thread},
    request::*,
    time::Timestamp,
};
use hush_protocol::{Request as Ask, Setting, harness_install_hint};
use proptest::prelude::*;
use std::{collections::BTreeMap, time::Duration};

/// The app on a tall window, so that nothing has to be scrolled to.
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
        Self::with(Prefs::default(), demo::install)
    }

    fn with(prefs: Prefs, install: impl FnOnce(&mut App)) -> Self {
        Self::sized([1320., 1800.], prefs, install)
    }

    fn sized([width, height]: [f32; 2], prefs: Prefs, install: impl FnOnce(&mut App)) -> Self {
        let cx = TestAppContext::single();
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

    fn wait(&mut self, time: Duration) {
        self.cx.executor().advance_clock(time);
        self.draw();
    }

    fn press(&mut self, key: &str) {
        self.act(|window, cx| window.press(key, cx));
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

    fn page(&mut self, name: &str) -> Route {
        let route = self.read(|cx| demo::route(name, cx).expect("a demo page"));
        self.go(route);
        route
    }

    fn thread(&mut self, name: &str) -> ThreadId {
        match self.page(name) {
            Route::Thread(thread) => thread,
            other => panic!("{other:?} is not a thread"),
        }
    }

    fn lead(&mut self, thread: ThreadId) -> AgentId {
        self.read(|cx| cx.fleet().thread(thread).unwrap().lead)
    }

    fn waiting(&mut self, thread: ThreadId) -> Vec<RequestId> {
        self.read(|cx| {
            let fleet = cx.fleet();
            fleet.thread_requests(thread).map(|r| r.id).collect()
        })
    }

    fn draft(&mut self, key: impl ToString) -> String {
        self.read(|cx| drafts::get(&key.to_string(), cx).text)
    }

    /// The lead of `thread` waits for an answer.
    fn ask(&mut self, thread: ThreadId, body: RequestBody) -> RequestId {
        let request = Request {
            id: RequestId::new(),
            agent: self.lead(thread),
            thread,
            at: Timestamp::now(),
            item: None,
            body,
        };
        let id = request.id;
        self.read(|cx| demo::happen(DaemonId::LOCAL, Event::RequestOpened { request }, cx));
        self.draw();
        id
    }

    fn settle(&mut self) {
        self.wait(Duration::from_millis(600));
    }

    /// The daemon says something new, and nothing is drawn yet.
    fn happen(&mut self, event: Event) {
        self.read(|cx| demo::happen(DaemonId::LOCAL, event, cx));
    }

    fn agent(&mut self, id: AgentId) -> Agent {
        self.read(|cx| cx.fleet().agent(id).unwrap().it.clone())
    }

    /// These wait for the lead of `thread` to have time.
    fn queue(&mut self, thread: ThreadId, queued: Vec<Message>) {
        let lead = self.lead(thread);
        let agent = Agent {
            queued,
            ..self.agent(lead)
        };
        self.happen(Event::Agent { agent });
        self.draw();
    }

    /// Whether the folder of the page for a new thread is a git repository.
    fn repository(&mut self, is_git: bool) {
        let projects: Vec<Project> = self.read(|cx| {
            let fleet = cx.fleet();
            fleet.projects().map(|p| p.it.clone()).collect()
        });
        for project in projects {
            let project = Project { is_git, ..project };
            self.happen(Event::Project { project });
        }
        self.draw();
    }

    /// No machine of the local daemon has these harnesses.
    fn without(&mut self, missing: &[HarnessKind]) {
        let machines: Vec<Machine> = self.read(|cx| {
            let fleet = cx.fleet();
            let machines = fleet.machines();
            let local = machines.iter().filter(|m| m.daemon == DaemonId::LOCAL);
            local.map(|m| m.it.clone()).collect()
        });
        for mut machine in machines {
            for harness in &mut machine.harnesses {
                if missing.contains(&harness.kind) {
                    harness.path = None;
                }
            }
            self.happen(Event::Machine { machine });
        }
        self.draw();
    }
}

const COVERS: &str = "Commands that start with `make`, in this session.";

fn run(command: &str, always: bool) -> RequestBody {
    RequestBody::Approval {
        title: command.into(),
        detail: None,
        always: always.then(|| COVERS.into()),
    }
}

/// The answers among what the daemons were asked.
fn answers() -> Vec<(RequestId, Answer)> {
    let heard = demo::heard().into_iter();
    heard
        .filter_map(|ask| match ask {
            Ask::Answer { request, answer } => Some((request, answer)),
            _ => None,
        })
        .collect()
}

fn sent() -> Vec<(AgentId, String, usize)> {
    let heard = demo::heard().into_iter();
    heard
        .filter_map(|ask| match ask {
            Ask::Send {
                agent,
                text,
                images,
            } => Some((agent, text, images.len())),
            _ => None,
        })
        .collect()
}

#[test]
fn enter_sends_and_shift_enter_breaks_the_line() {
    let mut desk = Desk::new();
    let thread = desk.thread("solo");
    desk.write("first"); // the field has the focus already
    desk.press("shift-enter");
    desk.write("second");
    assert!(sent().is_empty());
    desk.press("enter");
    let lead = desk.lead(thread);
    assert_eq!(sent(), [(lead, "first\nsecond".into(), 0)]);
    assert_eq!(desk.draft(thread), "");
    desk.press("enter");
    assert!(sent().is_empty(), "nothing to send");
}

#[test]
fn typing_never_answers_and_a_card_takes_no_focus() {
    let mut desk = Desk::new();
    let thread = desk.thread("solo");
    assert!(desk.waiting(thread).is_empty());
    desk.write("yes ");
    let id = desk.ask(thread, run("rm -rf target", true));
    assert!(desk.shows("request"));
    desk.settle();
    desk.write("yan any ray");
    assert!(answers().is_empty());
    assert_eq!(desk.waiting(thread), [id]);
    assert_eq!(desk.draft(thread), "yes yan any ray");
}

#[test]
fn a_card_shows_its_letters_only_while_they_answer() {
    let mut desk = Desk::new();
    let thread = desk.thread("solo");
    let id = desk.ask(thread, run("make", true));
    desk.settle();
    let letters = ["y", "a", "n", "r"];
    let buttons = |desk: &mut Desk| {
        let ids = ["allow", "always-allow", "deny", "deny-with-reason"];
        desk.act(|window, _| ids.map(|id| window.find(id).bounds()))
    };
    let before = buttons(&mut desk);
    assert!(desk.shows("way-here") && !letters.iter().any(|key| desk.shows(*key)));
    desk.press("y");
    assert!(answers().is_empty());
    assert_eq!(desk.draft(thread), "y");

    desk.press("secondary-j");
    assert!(!desk.shows("way-here") && letters.iter().all(|key| desk.shows(*key)));
    // A click brings the focus too, and must still hit what it was aimed at.
    assert_eq!(buttons(&mut desk), before);
    desk.press("secondary-l");
    assert!(desk.shows("way-here") && !letters.iter().any(|key| desk.shows(*key)));
    desk.press("secondary-j");
    desk.press("n");
    assert_eq!(answers(), [(id, Answer::Deny { reason: None })]);
    assert_eq!(desk.draft(thread), "y");
}

#[test]
fn a_small_window_shows_the_buttons_of_the_open_card() {
    let mut desk = Desk::sized([820., 520.], Prefs::default(), demo::install);
    let thread = desk.thread("solo");
    let command = ["make"; 6].join("\n"); // as tall as the dock, with nothing above it
    for at in 0..5 {
        desk.ask(thread, run(&command, true));
        let cut = desk.act(|window, _| {
            let dock = window.find("requests").bounds();
            window.find("allow").bounds().bottom() - dock.bottom()
        });
        assert!(cut < px(0.), "{cut} are cut off with {at} more");
    }
}

#[test]
fn a_small_window_hides_nothing_of_a_request_without_saying_so() {
    let command = ["make"; 12].join("\n");
    let note = "Runs for about two minutes.";
    let long = ["It writes to the build folder."; 12].join("\n");
    for (detail, fits) in [(note, true), (long.as_str(), false)] {
        let mut desk = Desk::sized([820., 520.], Prefs::default(), demo::install);
        let thread = desk.thread("solo");
        for _ in 0..3 {
            let body = RequestBody::Approval {
                title: command.clone(),
                detail: Some(detail.into()),
                always: Some(COVERS.into()),
            };
            desk.ask(thread, body);
        }
        desk.settle();
        assert_eq!(desk.shows("more-details"), !fits, "{detail}");
        for lines in 0..4 {
            desk.settle();
            desk.act(|window, _| {
                let place = |id: &'static str| window.find(id).bounds();
                let (dock, card) = (place("requests"), place("request"));
                assert!(card.top() >= dock.top() - px(1.), "{lines} lines: {card:?}");
                assert!(card.bottom() <= dock.bottom() + px(1.), "{lines} lines");
                assert!(place("always-covers").top() > card.top());
                assert!(place("allow").bottom() < card.bottom(), "{lines} lines");
                assert!(dock.bottom() < place("composer").top());
                assert!(place("composer").bottom() < px(520.));
            });
            desk.press("secondary-l");
            desk.write("a line");
            desk.press("shift-enter");
        }
        assert!(desk.shows("more-details"), "the field took its room");
    }
}

#[test]
fn a_side_talk_has_room_for_the_model() {
    for wide in [820., 1000., 1440.] {
        let mut desk = Desk::sized([wide, 700.], Prefs::default(), |cx| {
            demo::install(cx);
            demo::showcase(cx); // nobody waits for an answer over the words
        });
        let thread = desk.thread("thread");
        let head = desk.read(|cx| {
            let fleet = cx.fleet();
            let items = &fleet.transcript(thread).unwrap().items;
            items.iter().find_map(|item| item.reply_to).unwrap()
        });
        desk.read(|cx| nav::go_to(thread, nav::Spot::Item(head), cx));
        desk.draw();
        desk.click((ElementId::from("replies"), head.to_string()));
        desk.act(|window, _| {
            let talk = window.find("side-talk").bounds();
            let model = window
                .find_all((ElementId::from("spec"), "button"))
                .into_iter();
            let model: Vec<_> = model
                .map(|e| e.bounds())
                .filter(|bounds| talk.contains(&bounds.center()))
                .collect();
            let [model] = model[..] else {
                panic!("{model:?}")
            };
            assert!(model.size.width >= px(80.), "{wide}: {model:?}");
            assert!(talk.contains(&model.origin) && talk.contains(&model.bottom_right()));
        });
    }
}

#[test]
fn a_focused_card_takes_one_key() {
    for (key, answer) in [
        ("y", Answer::Allow { always: false }),
        ("a", Answer::Allow { always: true }),
        ("n", Answer::Deny { reason: None }),
    ] {
        let mut desk = Desk::new();
        let thread = desk.thread("solo");
        let id = desk.ask(thread, run("make", true));
        desk.settle();
        desk.press("secondary-j");
        desk.press(key);
        assert_eq!(answers(), [(id, answer)]);
        assert!(!desk.shows("request"));
        desk.write("on we go"); // the keyboard went back to the message
        assert_eq!(desk.draft(thread), "on we go");
    }
}

#[test]
fn always_is_only_there_if_the_harness_offers_it() {
    let mut desk = Desk::new();
    let thread = desk.thread("solo");
    desk.ask(thread, run("make", false));
    desk.settle();
    assert!(desk.shows("allow") && !desk.shows("always-allow") && !desk.shows("always-covers"));
    desk.press("secondary-j");
    desk.press("a");
    assert!(answers().is_empty());
}

#[test]
fn what_always_covers_can_be_read_and_heard_before_the_click() {
    let mut desk = Desk::new();
    let thread = desk.thread("solo");
    desk.ask(thread, run("make", true));
    desk.settle();
    let [note, button] = desk.act(|window, _| {
        let [note, button] = ["always-covers", "always-allow"].map(|id| window.find(id));
        assert!(note.visible() && note.bounds().bottom() <= button.bounds().top());
        [note, button].map(|found| found.label().map(str::to_string))
    });
    let covers = format!("Always allow: {COVERS}");
    assert_eq!(note.as_deref(), Some(covers.as_str()));
    assert_eq!(button.as_deref(), Some(covers.as_str()));
}

#[test]
fn a_long_note_on_what_always_covers_wraps_in_a_narrow_window() {
    let path = "/Users/robin/code/lanternfish/assets/textures/".repeat(8);
    let mut heights = Vec::new();
    for covers in [
        COVERS.to_string(),
        format!("{COVERS}, and writing to {path}"),
    ] {
        let mut desk = Desk::sized([820., 1800.], Prefs::default(), demo::install);
        let thread = desk.thread("solo");
        let body = RequestBody::Approval {
            title: "make".into(),
            detail: None,
            always: Some(covers),
        };
        desk.ask(thread, body);
        desk.settle();
        desk.act(|window, _| {
            let [card, note, button] =
                ["request", "always-covers", "always-allow"].map(|id| window.find(id).bounds());
            assert!(note.right() <= card.right() && note.bottom() <= button.top());
            heights.push(f32::from(note.size.height));
        });
    }
    assert!(heights[1] > heights[0] * 3.5, "one line each: {heights:?}");
}

#[test]
fn a_denial_can_say_why() {
    let mut desk = Desk::new();
    let thread = desk.thread("solo");
    let id = desk.ask(thread, run("npm install left-pad", true));
    desk.settle();
    desk.press("secondary-j");
    desk.press("r");
    desk.write("any package but yarn"); // y, a, n and r are only letters here
    desk.press("enter");
    let reason = Some("any package but yarn".into());
    assert_eq!(answers(), [(id, Answer::Deny { reason })]);
}

#[test]
fn visiting_a_request_opens_that_card_without_answering_it() {
    let mut desk = Desk::new();
    let thread = desk.thread("solo");
    let first = desk.ask(thread, run("first", true));
    let second = desk.ask(thread, run("second", true));
    desk.settle();
    desk.read(|cx| nav::go_to(thread, nav::Spot::Request(second), cx));
    desk.draw();
    assert!(answers().is_empty());
    desk.settle();
    desk.click("allow");
    assert_eq!(answers(), [(second, Answer::Allow { always: false })]);
    desk.settle();
    desk.click("allow");
    assert_eq!(answers(), [(first, Answer::Allow { always: false })]);
}

#[test]
fn a_new_card_moves_no_button_and_a_changed_one_waits() {
    let mut desk = Desk::new();
    let thread = desk.thread("solo");
    let first = desk.ask(thread, run("first", true));
    desk.settle();
    let place = |desk: &mut Desk| desk.act(|window, _| window.find("allow").bounds());
    let before = place(&mut desk);
    let second = desk.ask(thread, run("second", true));
    assert_eq!(place(&mut desk), before);

    // The second click of a double click hits the card that took its place.
    desk.click("allow");
    desk.click("allow");
    assert_eq!(answers(), [(first, Answer::Allow { always: false })]);
    desk.settle();
    desk.click("allow");
    assert_eq!(answers(), [(second, Answer::Allow { always: false })]);
}

/// A diff of one file: for each hunk whether its lines stay, go or are new.
fn a_diff() -> impl Strategy<Value = Vec<String>> {
    let line = (prop::sample::select(vec![' ', '-', '+']), "[-+@ a-z]{0,8}");
    let hunk = prop::collection::vec(line, 1..6);
    prop::collection::vec(hunk, 1..4).prop_map(|hunks| {
        let mut lines = vec!["--- a/x".to_string(), "+++ b/x".into()];
        for hunk in hunks {
            let count = |other: char| hunk.iter().filter(|(kind, _)| *kind != other).count();
            lines.push(format!("@@ -1,{} +1,{} @@", count('+'), count('-')));
            lines.extend(hunk.iter().map(|(kind, text)| format!("{kind}{text}")));
        }
        lines
    })
}

proptest! {
    /// What draws a diff skips the rest of the text, so nothing else may pass for one.
    #[test]
    fn nothing_can_hide_beside_a_diff(
        diff in a_diff(),
        place in any::<prop::sample::Index>(),
        other in "(|[-+ ]|--- |\\+\\+\\+ |diff --git |index |@@ -1,0 \\+1,0 @@ |\\\\ No newline; )rm -rf [a-z]{1,8}",
    ) {
        prop_assert!(is_only_diff(&diff.join("\n")));
        let count = |sign| diff[2..].iter().filter(|l| l.starts_with(sign)).count();
        prop_assert_eq!(changed_lines(&diff.join("\n")), (count('+'), count('-')));
        let mut mixed = diff;
        mixed.insert(place.index(mixed.len() + 1), other);
        prop_assert!(!is_only_diff(&mixed.join("\n")));
    }
}

#[test]
fn a_command_that_contains_a_patch_is_shown_as_a_command() {
    let patch = "--- a/x\n+++ b/x\n@@ -1 +1 @@\n-old\n+new";
    for (detail, drawn) in [
        (patch.to_string(), true),
        (format!("git apply <<'EOF'\n{patch}\nEOF\nrm -rf ~"), false),
        (format!("{patch}\nEOF\nrm -rf ~"), false),
        (patch.replace("new", "new\u{202e}"), false),
        (patch.replace("b/x", "b/y"), true),
        (patch.replace("b/x", "b/x\trm -rf ~"), false),
        (
            patch.replace("b/x", &format!("b/{}", "x".repeat(90))),
            false,
        ),
    ] {
        let mut desk = Desk::new();
        let thread = desk.thread("solo");
        let body = RequestBody::Approval {
            title: "x".into(),
            detail: Some(detail.clone()),
            always: Some(COVERS.into()),
        };
        desk.ask(thread, body);
        desk.settle();
        assert_eq!(desk.shows("patch"), drawn, "{detail}");
    }
}

fn question(key: &str, options: &[&str], multi: bool, free_text: bool, secret: bool) -> Question {
    let options = options.iter().map(|label| Choice {
        label: (*label).into(),
        detail: None,
    });
    Question {
        key: key.into(),
        header: None,
        text: format!("What about {key}?"),
        options: options.collect(),
        multi,
        free_text,
        secret,
    }
}

#[test]
fn questions_are_answered_together_and_secrets_are_kept_nowhere() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("app.json");
    let mut desk = Desk::with(Prefs::load(file.clone()), demo::install);
    let thread = desk.thread("solo");
    let questions = vec![
        question("one", &["red", "green"], false, false, false),
        question("many", &["a", "b", "c"], true, false, false),
        question("words", &["this"], false, true, false),
        question("token", &[], false, true, true),
    ];
    let id = desk.ask(thread, RequestBody::Question { questions });
    desk.settle();
    desk.click(("option-0", 1_usize));
    desk.click(("option-1", 0_usize));
    desk.click(("option-1", 2_usize));
    desk.click("answer-2");
    desk.write("something else");
    desk.click("send-answer");
    assert!(answers().is_empty(), "one is still open");
    desk.click("answer-3");
    desk.write("hunter2");
    desk.press("enter");
    let answer = |key: &str, words: &[&str]| {
        let words = words.iter().map(|w| w.to_string()).collect();
        (key.to_string(), words)
    };
    let expected = vec![
        answer("one", &["green"]),
        answer("many", &["a", "c"]),
        answer("words", &["something else"]),
        answer("token", &["hunter2"]),
    ];
    assert_eq!(answers(), [(id, Answer::Answers { answers: expected })]);
    desk.write("next");
    desk.wait(Duration::from_secs(1));
    let saved = std::fs::read_to_string(file).unwrap();
    assert!(saved.contains("next") && !saved.contains("hunter2"));
}

fn said(text: &str, from: Option<AgentId>) -> Message {
    match from {
        Some(id) => Message::from_agent(id, MessageKind::Said, text.into()),
        None => Message::user(text, vec![]),
    }
}

fn taken_back() -> Vec<(AgentId, MessageId)> {
    let heard = demo::heard().into_iter();
    heard
        .filter_map(|ask| match ask {
            Ask::RemoveQueued { agent, message } => Some((agent, message)),
            _ => None,
        })
        .collect()
}

#[test]
fn a_waiting_message_goes_back_to_the_field_from_the_keyboard() {
    let mut desk = Desk::new();
    let thread = desk.thread("solo");
    let lead = desk.lead(thread);
    let mine = said("first\nsecond", None);
    let id = mine.id;
    desk.queue(
        thread,
        vec![said("from a worker", Some(AgentId::new())), mine],
    );
    assert!(desk.shows(("take-back", 0_usize)));
    assert!(
        !desk.shows(("take-back", 1_usize)),
        "only what the user wrote"
    );
    desk.press("shift-tab"); // up from the field
    desk.press("enter");
    assert_eq!(taken_back(), [(lead, id)]);
    assert_eq!(desk.agent(lead).queued.len(), 1);
    assert!(!desk.shows("queued") && !desk.shows("prompt-problem"));
    desk.write(", third"); // the keyboard is in the field again
    assert_eq!(desk.draft(thread), "first\nsecond, third");
}

#[test]
fn a_waiting_message_never_replaces_what_is_being_written() {
    let mut desk = Desk::new();
    let thread = desk.thread("solo");
    desk.queue(thread, vec![said("old", None)]);
    desk.write("new");
    desk.click(("take-back", 0_usize));
    assert_eq!(taken_back().len(), 1);
    assert!(!desk.shows("queued"));
    assert_eq!(desk.draft(thread), "new");
}

#[test]
fn a_message_that_was_delivered_meanwhile_cannot_be_taken_back() {
    let mut desk = Desk::new();
    let thread = desk.thread("solo");
    let lead = desk.lead(thread);
    desk.queue(thread, vec![said("too late", None)]);
    let agent = Agent {
        queued: Vec::new(),
        ..desk.agent(lead)
    };
    let at = desk.act(|window, _| window.find(("take-back", 0_usize)).bounds().center());
    desk.act(|window, cx| {
        demo::happen(DaemonId::LOCAL, Event::Agent { agent }, cx);
        // Not `Window::click`, which draws first: the button is still on screen.
        let (position, button) = (at, MouseButton::Left);
        for event in [
            PlatformInput::MouseDown(MouseDownEvent {
                position,
                button,
                click_count: 1,
                ..Default::default()
            }),
            PlatformInput::MouseUp(MouseUpEvent {
                position,
                button,
                click_count: 1,
                ..Default::default()
            }),
        ] {
            window.dispatch_event(event, cx);
        }
    });
    assert_eq!(taken_back().len(), 1);
    assert!(desk.shows("prompt-problem"));
    assert_eq!(desk.draft(thread), "", "it was read, so it is not lost");
}

#[test]
fn what_starts_a_pipeline_comes_back_as_it_was_written() {
    let mut desk = Desk::new();
    let thread = desk.thread("pipeline");
    let it: Thread = desk.read(|cx| cx.fleet().thread(thread).unwrap().it.clone());
    let lead = it.lead;
    let step = Message::first_step(
        "Make tea\nwith milk".into(),
        vec!["/data/images/cup.png".into()],
        Some("Instructions for the harness".into()),
    );
    let id = step.id;
    desk.queue(thread, vec![step]);
    desk.happen(Event::Thread {
        thread: Thread { run: None, ..it },
    });
    desk.draw();
    desk.click(("take-back", 0_usize));
    assert_eq!(taken_back(), [(lead, id)]);
    assert_eq!(desk.draft(thread), "Make tea\nwith milk");
    assert!(desk.shows("prompt-problem"), "its picture is gone");
    desk.write(" and sugar");
    desk.press("enter");
    assert_eq!(sent(), [(lead, "Make tea\nwith milk and sugar".into(), 0)]);
}

#[test]
fn a_message_that_cannot_be_sent_comes_back() {
    let mut desk = Desk::new();
    let thread = desk.thread("solo");
    let lead = desk.lead(thread);
    let mut agent = desk.read(|cx| cx.fleet().agent(lead).unwrap().it.clone());
    agent.spec.harness = HarnessKind::Pi; // signed out in the demo
    desk.read(|cx| demo::happen(DaemonId::LOCAL, Event::Agent { agent }, cx));
    desk.draw();
    desk.write("Do not lose this");
    desk.press("enter");
    assert_eq!(sent().len(), 1);
    assert_eq!(desk.draft(thread), "Do not lose this");
    assert!(desk.shows("prompt-problem"));
    desk.write("!");
    assert_eq!(desk.draft(thread), "Do not lose this!");
}

#[test]
fn drafts_survive_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("app.json");
    let mut desk = Desk::with(Prefs::load(file.clone()), demo::install);
    let solo = desk.thread("solo");
    desk.write("half a thought");
    desk.thread("team");
    desk.wait(Duration::from_secs(1));
    drop(desk);
    let mut desk = Desk::with(Prefs::load(file), demo::install);
    desk.thread("solo");
    desk.write(", finished");
    assert_eq!(desk.draft(solo), "half a thought, finished");
}

#[test]
fn escape_interrupts_only_an_agent_at_work() {
    let mut desk = Desk::new();
    let thread = desk.thread("busy");
    let lead = desk.lead(thread);
    let status = |desk: &mut Desk| desk.read(|cx| cx.fleet().agent(lead).unwrap().status);
    assert!(status(&mut desk).is_active());
    demo::heard();
    desk.press("escape");
    assert_eq!(status(&mut desk), AgentStatus::Interrupted);
    demo::heard();
    desk.press("escape");
    let again = demo::heard();
    assert!(!again.iter().any(|ask| matches!(ask, Ask::Interrupt { .. })));
}

#[test]
fn the_chosen_agent_gets_the_message() {
    let mut desk = Desk::new();
    let thread = desk.thread("team");
    let lead = desk.lead(thread);
    desk.click("target");
    desk.press("down");
    desk.press("down");
    desk.press("enter");
    desk.press("secondary-l");
    desk.write("Only you");
    desk.press("enter");
    let sent = sent();
    assert_eq!(sent.len(), 1);
    assert_ne!(sent[0].0, lead);
}

#[test]
fn an_agent_inside_another_harness_cannot_be_written_to() {
    let mut desk = Desk::new();
    desk.thread("thread");
    let native = desk.read(|cx| {
        let fleet = cx.fleet();
        let mut agents = fleet.agents();
        let inside = agents.find(|a| a.origin == AgentOrigin::Native);
        inside.expect("the demo has one").id
    });
    desk.click(ElementId::Uuid(native.as_uuid()));
    assert!(desk.shows("read-only") && !desk.shows("composer"));
    desk.click("to-host");
    assert!(desk.shows("composer") && !desk.shows("read-only"));
}

#[test]
fn an_agent_gets_another_permission_and_nothing_else() {
    let mut desk = Desk::new();
    let thread = desk.thread("solo");
    let lead = desk.lead(thread);
    let before = desk.read(|cx| cx.fleet().agent(lead).unwrap().spec.clone());
    demo::heard();
    desk.click((ElementId::from("spec"), "button"));
    desk.click(("permission", Permission::Plan as usize));
    let changed = demo::heard().into_iter().find_map(|ask| match ask {
        Ask::SetAgent {
            agent, permission, ..
        } => Some((agent, permission)),
        _ => None,
    });
    assert_eq!(changed, Some((lead, Some(Permission::Plan))));
    let after = desk.read(|cx| cx.fleet().agent(lead).unwrap().spec.clone());
    assert_eq!((after.model, after.effort), (before.model, before.effort));
}

#[test]
fn a_model_and_effort_go_back_to_the_default() {
    let mut desk = Desk::new();
    let thread = desk.thread("team");
    let lead = desk.lead(thread);
    let before = desk.agent(lead).spec;
    assert!(before.model.is_some() && before.effort.is_some());
    desk.click((ElementId::from("spec"), "button"));
    let mut choose = |id: (&'static str, usize)| {
        demo::heard();
        desk.click(id);
        let mut heard = demo::heard().into_iter();
        heard.find_map(|ask| match ask {
            Ask::SetAgent { model, effort, .. } => Some((model, effort)),
            _ => None,
        })
    };
    // The default comes first, and nothing else changes with it.
    let model = choose(("model", 0));
    assert_eq!(model, Some((Setting::Default, Setting::Keep)));
    let effort = choose(("effort", 0));
    assert_eq!(effort, Some((Setting::Keep, Setting::Default)));
    assert_eq!(choose(("effort", 0)), None, "it is that already");
    let after = desk.agent(lead).spec;
    let defaults = AgentSpec {
        model: None,
        effort: None,
        ..before
    };
    assert_eq!(after, defaults);
}

#[test]
fn a_missing_harness_says_how_to_install_it() {
    let mut desk = Desk::new();
    let codex = HarnessKind::Codex;
    let copied = |desk: &mut Desk, button: ElementId| {
        desk.cx
            .write_to_clipboard(ClipboardItem::new_string(String::new()));
        desk.click(button);
        desk.cx.read_from_clipboard().and_then(|item| item.text())
    };
    let hint = Some(harness_install_hint(codex).to_string());
    desk.without(&[codex]);
    desk.page("new-thread");
    // Slots get new ids when the suggestion changes with what is installed.
    let slot = |at: usize| (ElementId::from(("slot-spec", at)), "button");
    let first = (0..9).find(|at| desk.shows(slot(*at)));
    desk.click(slot(first.expect("one agent")));
    assert!(!desk.shows(("harness", codex as usize)));
    assert_eq!(copied(&mut desk, ("copy", codex as usize).into()), hint);
    desk.press("escape");

    desk.go(Route::Settings);
    desk.act(|window, cx| window.within("settings-tabs").click(1_usize, cx));
    let mut buttons = (0..4).map(|at| ElementId::from(format!("command-{at}-{codex:?}")));
    let button = buttons.find(|button| desk.shows(button.clone()));
    assert_eq!(
        copied(&mut desk, button.expect("one machine lacks it")),
        hint
    );

    // Nothing at all to work with.
    let mut desk = Desk::with(Prefs::default(), |cx| {
        let mut views = demo::views();
        views.truncate(1);
        views[0].state.projects.clear();
        views[0].state.threads.clear();
        demo::install_views(views, cx);
    });
    desk.without(&HarnessKind::ALL);
    desk.go(Route::NewThread);
    assert!(desk.shows("first-run"));
    assert_eq!(copied(&mut desk, ("copy", codex as usize).into()), hint);
}

#[test]
fn a_signed_out_harness_says_so_and_cannot_be_chosen() {
    let mut desk = Desk::new();
    desk.page("new-thread");
    desk.write("Work");
    desk.click((ElementId::from(("slot-spec", 0_usize)), "button"));
    assert!(desk.shows(("harness-blocked", HarnessKind::Pi as usize)));
    desk.click(("harness", HarnessKind::Codex as usize));
    desk.click(("harness-blocked", HarnessKind::Pi as usize));
    desk.press("escape");
    desk.click("start");
    let Orchestration::Solo { agent } = created().expect("a thread").1 else {
        panic!("one agent")
    };
    assert_eq!(agent.harness, HarnessKind::Codex);
}

/// A one-pixel PNG.
const PIXEL: &[u8] = &[
    0x89, 0x50, 0x4e, 0x47, 0xd, 0xa, 0x1a, 0xa, 0, 0, 0, 0xd, 0x49, 0x48, 0x44, 0x52, 0, 0, 0, 1,
    0, 0, 0, 1, 8, 0, 0, 0, 0, 0x3a, 0x7e, 0x9b, 0x55, 0, 0, 0, 0xa, 0x49, 0x44, 0x41, 0x54, 0x78,
    0x9c, 0x63, 0x68, 0, 0, 0, 0x82, 0, 0x81, 0x77, 0xcd, 0x72, 0xb6, 0, 0, 0, 0, 0x49, 0x45, 0x4e,
    0x44, 0xae, 0x42, 0x60, 0x82,
];

#[test]
fn pictures_are_pasted_removed_and_sent() {
    let mut desk = Desk::new();
    desk.thread("solo");
    let image = Image::from_bytes(ImageFormat::Png, PIXEL.to_vec());
    desk.cx.write_to_clipboard(ClipboardItem::new_image(&image));
    desk.press("secondary-v");
    desk.press("secondary-v");
    assert!(desk.shows(("picture", 1_usize)));
    desk.click(("remove-picture", 0_usize));
    assert!(!desk.shows(("picture", 1_usize)));
    desk.press("enter");
    let sent = sent();
    assert_eq!((sent.len(), sent[0].2), (1, 1), "{sent:?}");
    assert!(!desk.shows(("picture", 0_usize)));
}

#[test]
fn a_blinking_caret_and_other_threads_repaint_nothing_else() {
    let mut desk = Desk::new();
    desk.thread("solo"); // nobody works there
    let seconds = |desk: &mut Desk, seconds| {
        for _ in 0..seconds * 20 {
            desk.cx.executor().advance_clock(Duration::from_millis(50));
            desk.cx.run_until_parked();
        }
    };
    let count = |desk: &mut Desk| {
        let views = ["composer", "transcript"];
        desk.read(|cx| views.map(|view| probe::renders(view, cx)))
    };
    seconds(&mut desk, 2);
    let before = count(&mut desk);
    seconds(&mut desk, 5);
    let after = count(&mut desk);
    assert!(
        after[0] - before[0] <= 11,
        "only the caret: {before:?} {after:?}"
    );
    assert_eq!(after[1], before[1]);

    // Ten agents write, but not here.
    desk.page("fleet");
    desk.read(demo::play);
    seconds(&mut desk, 2);
    let before = count(&mut desk)[0];
    seconds(&mut desk, 5);
    assert_eq!(count(&mut desk)[0], before);
}

fn created() -> Option<(ProjectId, Orchestration, String, bool)> {
    demo::heard().into_iter().find_map(|ask| match ask {
        Ask::CreateThread {
            project,
            orchestration,
            prompt,
            worktree,
            ..
        } => Some((project, orchestration, prompt, worktree)),
        _ => None,
    })
}

#[test]
fn blank_project_forms_are_released_and_unfinished_setups_survive_navigation() {
    use std::{cell::RefCell, rc::Rc};

    let mut desk = Desk::new();
    let project = desk.read(|cx| {
        cx.fleet()
            .projects()
            .find(|p| p.name == "lanternfish")
            .unwrap()
            .id
    });
    let forms = Rc::new(RefCell::new(Vec::new()));
    let _watch = desk.read(|cx| {
        let forms = forms.clone();
        cx.observe_new::<new_thread::NewThreadView>(move |_, _, cx| {
            forms.borrow_mut().push(cx.weak_entity());
        })
    });
    let route = Route::NewThreadIn(project);
    desk.go(route);
    desk.go(Route::Settings);
    assert!(forms.borrow()[0].upgrade().is_none());

    desk.go(route);
    desk.click(("mode", Mode::Review as usize));
    desk.click("fewer-rounds");
    desk.go(Route::Settings);
    desk.go(route);
    desk.write("Check the release");
    desk.click("start");
    let (target, mode, prompt, _) = created().unwrap();
    assert_eq!(target, project);
    assert!(matches!(
        mode,
        Orchestration::ReviewLoop { max_rounds: 2, .. }
    ));
    assert_eq!(prompt, "Check the release");
}

#[test]
fn a_thread_starts_and_its_setup_is_remembered() {
    let mut desk = Desk::new();
    desk.page("new-thread");
    desk.write("Make it faster");
    desk.click(("mode", Mode::Review as usize));
    desk.click("fewer-rounds");
    desk.click("worktree");
    desk.click("start");
    let (_, orchestration, prompt, worktree) = created().expect("a thread");
    let Orchestration::ReviewLoop { max_rounds, .. } = orchestration else {
        panic!("{orchestration:?}");
    };
    assert_eq!(
        (max_rounds, prompt.as_str(), worktree),
        (2, "Make it faster", true)
    );
    assert!(matches!(desk.read(|cx| nav::current(cx)), Route::Thread(_)));

    desk.page("new-thread");
    assert_eq!(desk.draft("new"), "");
    desk.write("And again");
    desk.press("enter");
    let again = created().expect("the same setup");
    assert!(matches!(again.1, Orchestration::ReviewLoop { max_rounds: 2, .. }) && again.3);
}

#[test]
fn a_folder_without_git_gets_no_worktree() {
    let mut desk = Desk::new();
    desk.page("new-thread");
    desk.write("Work");
    desk.click("worktree");
    assert!(!desk.shows("no-git"));
    desk.repository(false);
    assert!(desk.shows("no-git") && desk.shows("ready"));
    desk.click("worktree"); // off, and stays off
    desk.click(("mode", Mode::Lanes as usize));
    assert!(desk.shows("missing"));
    desk.click("start");
    desk.click("new-prompt");
    desk.press("enter");
    assert!(created().is_none(), "lanes need worktrees");
    desk.click(("mode", Mode::Solo as usize));
    desk.click("start");
    assert!(!created().expect("a thread").3);

    // What was chosen before still holds once the folder is a repository.
    desk.page("new-thread");
    desk.write("Work");
    desk.click("look-again");
    assert!(!desk.shows("no-git"));
    desk.click("start");
    assert!(created().expect("a thread").3);
}

#[test]
fn an_incomplete_thread_does_not_start_and_says_why() {
    let mut desk = Desk::new();
    desk.page("new-thread");
    assert!(desk.shows("missing"));
    desk.press("enter");
    assert!(created().is_none());
    desk.write("Now there is a task");
    assert!(desk.shows("ready"));
}

#[test]
fn enter_adds_the_folder_one_has_gone_to_but_never_the_home_folder() {
    let mut desk = Desk::new();
    let added = || {
        let mut heard = demo::heard().into_iter();
        heard.find_map(|ask| match ask {
            Ask::AddProject { path, .. } => Some(path),
            _ => None,
        })
    };
    desk.act(new_thread::add_project);
    desk.wait(Duration::from_secs(1));
    desk.press("enter");
    assert_eq!(added(), None, "nobody chose the home folder");
    desk.write("/Users/robin/code");
    desk.press("enter");
    desk.press("secondary-up");
    desk.press("enter");
    assert_eq!(added(), None, "back in the home folder");
    desk.write("/Users/robin/code/kelp-notes");
    desk.press("enter");
    assert_eq!(added(), None, "the first Enter opens it");
    desk.press("enter");
    assert_eq!(added().as_deref(), Some("/Users/robin/code/kelp-notes"));
    desk.wait(Duration::from_secs(1));
    assert!(desk.shows("trust"), "its page asks the next question");
}

#[test]
fn a_project_is_found_added_and_trusted_first() {
    let mut desk = Desk::with(Prefs::default(), |cx| {
        let mut views = demo::views();
        for view in &mut views {
            view.state.projects.clear();
            view.state.threads.clear();
        }
        demo::install_views(views, cx);
    });
    desk.act(new_thread::add_project);
    desk.wait(Duration::from_secs(1));
    desk.write("code");
    desk.press("enter"); // the only match, and not a repository: look inside
    desk.write("lantern");
    desk.press("enter");
    desk.wait(Duration::from_secs(1));
    let project = desk.read(|cx| {
        let fleet = cx.fleet();
        let project = fleet.projects().next().expect("it was added");
        assert_eq!(project.path, "/Users/robin/code/lanternfish");
        assert!(!project.trusted);
        project.id
    });
    assert!(desk.shows("trust"));
    desk.write("Start");
    desk.press("enter");
    assert!(created().is_none(), "not before it is trusted");
    desk.click("trust-project");
    assert!(!desk.shows("trust"));
    desk.click("new-prompt");
    desk.press("enter");
    assert_eq!(created().expect("a thread").0, project);
}

#[test]
fn terms_are_shown_once_per_harness() {
    let mut desk = Desk::new();
    desk.page("new-thread");
    let claude = ("terms", HarnessKind::ClaudeCode as usize);
    let codex = ("terms", HarnessKind::Codex as usize);
    assert!(desk.shows(claude) && !desk.shows(codex));
    desk.click(("terms-seen", HarnessKind::ClaudeCode as usize));
    assert!(!desk.shows(claude));
    desk.click(("mode", Mode::Lanes as usize));
    assert!(!desk.shows(claude) && desk.shows(codex));
    desk.write("Go"); // the note blocks nothing
    desk.click("new-prompt");
    desk.write("Go");
    desk.press("enter");
    assert!(created().is_some());
    desk.page("new-thread");
    assert!(!desk.shows(claude) && !desk.shows(codex));
}

// Properties

/// What a user can do in the mode editor.
#[derive(Debug, Clone)]
enum Edit {
    Mode(Mode),
    Add,
    Remove(usize),
    Name(usize, String),
    Brief(usize, String),
    Spec(usize, AgentSpec),
    Rounds(u8),
    Worktree(bool),
}

fn harness_kind() -> impl Strategy<Value = HarnessKind> {
    proptest::sample::select(HarnessKind::ALL.to_vec())
}

fn agent_spec() -> impl Strategy<Value = AgentSpec> {
    let permission = [
        Permission::Plan,
        Permission::Ask,
        Permission::AcceptEdits,
        Permission::Full,
    ];
    let model = proptest::option::of("[a-z]{0,3}");
    let effort = proptest::option::of(proptest::sample::select(vec![
        Effort::Low,
        Effort::High,
        Effort::Max,
    ]));
    let permission = proptest::sample::select(permission.to_vec());
    (harness_kind(), model, effort, permission).prop_map(|(harness, model, effort, permission)| {
        AgentSpec {
            harness,
            model,
            effort,
            permission,
        }
    })
}

fn edit() -> impl Strategy<Value = Edit> {
    prop_oneof![
        2 => proptest::sample::select(Mode::ALL.to_vec()).prop_map(Edit::Mode),
        3 => Just(Edit::Add),
        3 => (0..8_usize).prop_map(Edit::Remove),
        2 => (0..5_usize, "\\PC{0,4}").prop_map(|(at, name)| Edit::Name(at, name)),
        1 => (0..5_usize, "\\PC{0,4}").prop_map(|(at, brief)| Edit::Brief(at, brief)),
        2 => (0..5_usize, agent_spec()).prop_map(|(at, spec)| Edit::Spec(at, spec)),
        1 => (1..=9_u8).prop_map(Edit::Rounds),
        1 => any::<bool>().prop_map(Edit::Worktree),
    ]
}

/// What a machine may know: nothing yet, or each harness signed in, out or missing.
fn known() -> impl Strategy<Value = Vec<HarnessStatus>> {
    let demo = || {
        let state = &demo::views()[0].state;
        state
            .machines
            .values()
            .find(|m| m.harnesses.len() == HarnessKind::ALL.len())
            .expect("the Mac has all of them")
            .harnesses
            .clone()
    };
    proptest::collection::vec(0..4_u8, HarnessKind::ALL.len()).prop_map(move |states| {
        let all = demo().into_iter().zip(states);
        all.filter(|(_, state)| *state != 3)
            .map(|(mut harness, state)| {
                harness.auth = AuthState::SignedIn { method: None };
                harness.problem = None;
                match state {
                    0 => {}
                    1 => harness.auth = AuthState::SignedOut,
                    _ => harness.path = None,
                }
                harness
            })
            .collect()
    })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(400))]

    #[test]
    fn every_setup_is_valid_or_says_why_not(
        known in known(),
        edits in proptest::collection::vec(edit(), 0..25),
        is_git in any::<bool>(),
    ) {
        let mut setup = Setup::suggest(&known);
        for edit in edits {
            match edit {
                Edit::Mode(mode) => setup.mode = mode,
                Edit::Add => setup.add(),
                Edit::Remove(at) => setup.remove(at),
                Edit::Name(at, name) => {
                    if let Some(slot) = setup.slot(at) { slot.name = name }
                }
                Edit::Brief(at, brief) => {
                    if let Some(slot) = setup.slot(at) { slot.brief = brief }
                }
                Edit::Spec(at, spec) => {
                    if let Some(slot) = setup.slot(at) { slot.spec = spec }
                }
                Edit::Rounds(rounds) => setup.rounds = rounds,
                Edit::Worktree(on) => setup.worktree = on,
            }
            prop_assert!(setup.slots().len() >= setup.mode.fewest());
            let lanes = setup.mode == Mode::Lanes;
            prop_assert_eq!(setup.in_worktree(is_git), is_git && (lanes || setup.worktree));
            let valid = setup.build().validate().is_ok();
            let usable = |kind| known.iter().any(|h| h.kind == kind && h.usable());
            let usable = setup.harnesses().into_iter().all(usable);
            match setup.problem(&known, is_git) {
                None => prop_assert!(valid && usable && (is_git || !lanes)),
                Some(why) => {
                    prop_assert!(why.len() > 5 && why.ends_with('.'), "{why}");
                }
            }
            // Remembering it changes nothing.
            let saved = serde_json::to_string(&setup).unwrap();
            let loaded: Setup = serde_json::from_str(&saved).unwrap();
            prop_assert_eq!(&loaded.repaired(&known), &setup);
        }
    }
}

#[derive(Debug, Clone)]
enum Click {
    Mode(usize),
    Add,
    Remove(usize),
    Rounds(bool),
    Name(usize, String),
    Worktree,
}

fn click() -> impl Strategy<Value = Click> {
    prop_oneof![
        3 => (0..6_usize).prop_map(Click::Mode),
        3 => Just(Click::Add),
        2 => (0..5_usize).prop_map(Click::Remove),
        1 => any::<bool>().prop_map(Click::Rounds),
        2 => (0..3_usize, "[a-z ]{1,3}").prop_map(|(at, name)| Click::Name(at, name)),
        1 => Just(Click::Worktree),
    ]
}

#[derive(Debug, Clone)]
enum Step {
    /// Look at one of the threads.
    Go(usize),
    Write(String),
    Send,
    /// An agent of any thread asks.
    Ask(usize),
    /// Another client answers the open request of a thread.
    Gone(usize),
    /// Press y or n on the open card, at once or after a look at it.
    Answer(bool, bool),
    /// Something the user said to the lead of a thread waits.
    Queue(usize, String),
    /// Take back the first or last of what waits in the thread on screen.
    TakeBack(bool),
}

fn step() -> impl Strategy<Value = Step> {
    prop_oneof![
        4 => (0..4_usize).prop_map(Step::Go),
        4 => "[yanr ]{1,4}".prop_map(Step::Write),
        2 => Just(Step::Send),
        3 => (0..4_usize).prop_map(Step::Ask),
        1 => (0..4_usize).prop_map(Step::Gone),
        4 => any::<(bool, bool)>().prop_map(|(yes, looked)| Step::Answer(yes, looked)),
        2 => (0..4_usize, "[yanr]{1,4}").prop_map(|(at, text)| Step::Queue(at, text)),
        3 => any::<bool>().prop_map(Step::TakeBack),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig {
        cases: 24,
        max_shrink_iters: 200,
        ..ProptestConfig::default()
    })]

    /// The same through the page: whatever is clicked, Start either starts something
    /// valid or the page says what is missing.
    #[test]
    fn the_page_starts_only_what_is_valid(
        clicks in proptest::collection::vec(click(), 0..10),
        is_git in any::<bool>(),
    ) {
        let mut desk = Desk::new();
        desk.repository(is_git);
        desk.page("new-thread");
        desk.write("Work");
        for click in clicks {
            let id: ElementId = match &click {
                Click::Mode(at) => ("mode", *at).into(),
                Click::Add => "add-slot".into(),
                Click::Remove(at) => ("slot-remove", *at).into(),
                Click::Rounds(true) => "more-rounds".into(),
                Click::Rounds(false) => "fewer-rounds".into(),
                Click::Name(at, _) => ("slot-name", *at).into(),
                Click::Worktree => "worktree".into(),
            };
            if !desk.shows(id.clone()) {
                continue;
            }
            desk.click(id);
            if let Click::Name(_, name) = click {
                desk.write(&name);
            }
        }
        let ready = desk.shows("ready");
        prop_assert!(ready != desk.shows("missing"));
        desk.click("start");
        let created = created();
        prop_assert_eq!(created.is_some(), ready);
        if let Some((_, orchestration, prompt, worktree)) = created {
            prop_assert!(orchestration.validate().is_ok());
            prop_assert!(is_git || !worktree);
            let lanes = matches!(orchestration, Orchestration::Lanes { .. });
            prop_assert!(worktree || !lanes);
            prop_assert_eq!(prompt, "Work");
        }
    }

    #[test]
    fn drafts_and_answers_reach_whom_they_were_meant_for(
        steps in proptest::collection::vec(step(), 1..40),
    ) {
        let mut desk = Desk::new();
        let threads = ["solo", "team", "lanes", "review"].map(|name| desk.thread(name));
        let leads = threads.map(|thread| desk.lead(thread));
        let mut waiting: BTreeMap<usize, Vec<RequestId>> = BTreeMap::new();
        for (at, thread) in threads.into_iter().enumerate() {
            waiting.insert(at, desk.waiting(thread));
        }
        let mut drafts = [const { String::new() }; 4];
        let mut queued = [const { Vec::<Message>::new() }; 4];
        let mut now = 3;
        demo::heard();
        for step in steps {
            match step {
                Step::Go(at) => {
                    now = at;
                    desk.go(Route::Thread(threads[at]));
                }
                Step::Write(text) => {
                    desk.press("secondary-l");
                    desk.write(&text);
                    drafts[now].push_str(&text);
                    prop_assert!(answers().is_empty(), "typing answered");
                }
                Step::Send => {
                    desk.press("secondary-l");
                    desk.press("enter");
                    let text = std::mem::take(&mut drafts[now]);
                    if text.trim().is_empty() {
                        drafts[now] = text;
                        prop_assert!(sent().is_empty());
                    } else {
                        let sent = sent();
                        prop_assert_eq!(sent, vec![(leads[now], text.trim().to_string(), 0)]);
                    }
                }
                Step::Queue(at, text) => {
                    queued[at].push(said(&text, None));
                    desk.queue(threads[at], queued[at].clone());
                }
                Step::TakeBack(first) => {
                    let mine = &mut queued[now];
                    if mine.is_empty() {
                        continue;
                    }
                    let at = if first { 0 } else { mine.len() - 1 };
                    let message = mine.remove(at);
                    demo::heard();
                    desk.click(("take-back", at));
                    prop_assert_eq!(taken_back(), vec![(leads[now], message.id)]);
                    if drafts[now].trim().is_empty() {
                        drafts[now] = message.text;
                    }
                }
                Step::Ask(at) => {
                    let id = desk.ask(threads[at], run("make", true));
                    waiting.get_mut(&at).unwrap().push(id);
                }
                Step::Gone(at) => {
                    let mine = waiting.get_mut(&at).unwrap();
                    if !mine.is_empty() {
                        let (request, thread) = (mine.remove(0), threads[at]);
                        let closed = Event::RequestClosed { request, thread };
                        desk.read(|cx| demo::happen(DaemonId::LOCAL, closed, cx));
                        desk.draw();
                    }
                }
                Step::Answer(yes, looked) => {
                    if looked {
                        desk.settle();
                    }
                    // Questions have fields of their own; only approvals take keys.
                    let approval = |desk: &mut Desk, id| desk.read(|cx| {
                        let fleet = cx.fleet();
                        let request = fleet.requests().find(|r| r.id == id).unwrap();
                        matches!(request.body, RequestBody::Approval { .. })
                    });
                    let open = waiting[&now].first().copied();
                    let open = open.filter(|id| approval(&mut desk, *id));
                    let Some(open) = open else { continue };
                    desk.press("secondary-j");
                    desk.press(if yes { "y" } else { "n" });
                    let answer = if yes {
                        Answer::Allow { always: false }
                    } else {
                        Answer::Deny { reason: None }
                    };
                    let given = answers();
                    if looked || !given.is_empty() {
                        prop_assert_eq!(given, vec![(open, answer)]);
                        waiting.get_mut(&now).unwrap().remove(0);
                    }
                }
            }
            for (at, thread) in threads.into_iter().enumerate() {
                // Spaces alone are no draft.
                let kept = if drafts[at].trim().is_empty() { "" } else { &drafts[at] };
                prop_assert_eq!(&desk.draft(thread), kept);
                prop_assert_eq!(&desk.waiting(thread), &waiting[&at]);
                prop_assert_eq!(&desk.agent(leads[at]).queued, &queued[at]);
            }
        }
    }
}
