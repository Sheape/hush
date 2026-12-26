//! Files on the page of a thread, added and changed as a user would. What counts is the
//! Markdown that the daemon gets. Import kit types by name: `use gpui_kit::*` shadows
//! Rust's `#[test]`.

use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, Bounds, ClipboardItem, ElementId, ExternalPaths,
    FileDropEvent, Image, ImageFormat, PlatformInput, Point, TestAppContext, Window, WindowBounds,
    WindowOptions, px, size, test::TestWindowExt as _,
};
use hush_app::{
    demo,
    fleet::{DaemonId, FleetExt as _},
    nav::{self, Route},
    prefs::Prefs,
    shell::Shell,
};
use hush_core::ids::ThreadId;
use hush_protocol::{Request, Response};
use std::{fs, path::PathBuf, time::Duration};

const LOCAL: DaemonId = DaemonId::LOCAL;

/// A picture of 2 by 1 pixels.
const GIF: &[u8] =
    b"GIF89a\x02\0\x01\0\x80\0\0\xff\0\0\0\0\xff,\0\0\0\0\x02\0\x01\0\0\x02\x02\x44\x0a\0;";

struct Desk<'a> {
    window: AnyWindowHandle,
    thread: ThreadId,
    dir: tempfile::TempDir,
    cx: &'a mut TestAppContext,
}

async fn open<'a>(text: &str, wide: f32, cx: &'a mut TestAppContext) -> Desk<'a> {
    let thread = cx.update(|cx| {
        hush_app::init(Prefs::default(), cx);
        demo::install(cx);
        cx.set_reduce_motion(true);
        let route = demo::route("solo", cx).expect("a demo page");
        nav::go(route, cx);
        match route {
            Route::Thread(thread) => thread,
            _ => panic!("a thread"),
        }
    });
    let save = Request::SavePage {
        thread,
        base: 0,
        markdown: text.into(),
        agent: None,
    };
    let saved = cx.update(|cx| cx.call(LOCAL, save)).await;
    saved.expect("the page is saved");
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
        dir: tempfile::tempdir().unwrap(),
        cx,
    };
    // Only a window in use says what has the keyboard.
    desk.act(|window, _| window.activate_window());
    desk.click("view-page");
    desk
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
        for _ in 0..4 {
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
        for key in keys.split(' ') {
            self.act(|window, cx| window.press(key, cx));
        }
    }
    fn write(&mut self, text: &str) {
        self.act(|window, cx| window.input(text, cx));
    }
    fn shows(&mut self, id: impl Into<ElementId>) -> bool {
        self.act(|window, _| window.try_find(id).is_some_and(|found| found.visible()))
    }
    fn count(&mut self, id: &'static str) -> usize {
        self.act(|window, _| window.find_all(id).len())
    }
    fn file(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let path = self.dir.path().join(name);
        fs::write(&path, bytes).unwrap();
        path
    }
    fn paste_picture(&mut self) {
        let picture = Image::from_bytes(ImageFormat::Gif, GIF.to_vec());
        self.cx
            .write_to_clipboard(ClipboardItem::new_image(&picture));
        self.press("secondary-v");
    }
    async fn saved(&mut self) -> String {
        self.press("secondary-s");
        let read = Request::ReadPage {
            thread: self.thread,
            revision: None,
        };
        match self.cx.update(|cx| cx.call(LOCAL, read)).await {
            Ok(Response::Page { page }) => page.markdown,
            other => panic!("not a page: {other:?}"),
        }
    }
}

/// The words of each file on the page, in order.
fn files(markdown: &str) -> Vec<&str> {
    let lines = markdown
        .lines()
        .filter(|line| line.contains("](hush-media:"));
    lines
        .map(|line| {
            line.trim_start_matches('!')
                .split(']')
                .next()
                .unwrap()
                .trim_start_matches('[')
        })
        .collect()
}

#[gpui_kit::test]
async fn a_picture_is_pasted_named_removed_and_brought_back(cx: &mut TestAppContext) {
    let mut desk = open("Before", 1320., cx).await;
    desk.click("undo"); // gives the text the keyboard, and has nothing to undo yet
    desk.press("secondary-down enter");
    desk.paste_picture();
    assert!(desk.shows("picture"));
    let pasted = desk.saved().await;
    assert!(
        pasted.starts_with("Before\n") && pasted.contains("!["),
        "{pasted}"
    );
    assert_eq!(files(&pasted).len(), 1);

    desk.click("picture");
    desk.click("caption");
    desk.write("Two [pixels]");
    let named = desk.saved().await;
    assert!(named.contains(r"![Two \[pixels\]](hush-media:"), "{named}");

    // They have to be about the picture, and not about the words that had the caret before.
    desk.press("escape backspace");
    assert!(!desk.shows("picture"));
    let removed = desk.saved().await;
    assert_eq!(removed.trim_end(), "Before");
    desk.press("secondary-z");
    assert!(desk.shows("picture"));
    assert_eq!(desk.saved().await, named);
}

#[gpui_kit::test]
async fn dropped_files_stay_in_order_and_are_there_again(cx: &mut TestAppContext) {
    let mut desk = open("Before\n\nAfter", 1320., cx).await;
    let paths = [
        desk.file("plan.html", b"<!doctype html><h1>Plan</h1>"),
        desk.file("a.gif", GIF),
        desk.file("notes.txt", b"notes"),
    ];
    desk.act(|window, cx| {
        let position = window.find("page-blocks").bounds().center();
        let paths = ExternalPaths(paths.into_iter().collect());
        for event in [
            FileDropEvent::Entered { position, paths },
            FileDropEvent::Pending { position },
            FileDropEvent::Submit { position },
        ] {
            window.dispatch_event(PlatformInput::FileDrop(event), cx);
        }
    });
    let saved = desk.saved().await;
    assert_eq!(
        files(&saved),
        ["plan.html", "a.gif", "notes.txt"],
        "{saved}"
    );
    assert!(saved.contains("Before") && saved.contains("After"));
    desk.click("view-chat");
    assert!(!desk.shows("picture"));
    desk.click("view-page");
    assert!(desk.shows("picture"));
    assert_eq!(desk.count("media"), 3);
    assert_eq!(desk.saved().await, saved, "looking at it changes nothing");
}

#[gpui_kit::test]
async fn a_file_selection_outlives_the_thread_cache(cx: &mut TestAppContext) {
    let mut desk = open("", 1320., cx).await;
    let file = desk.file("plan.html", b"<h1>Plan</h1>");
    desk.click("undo");
    desk.write("/");
    desk.write("web page");
    desk.press("enter");
    let home = desk.thread;
    let others: Vec<_> = desk.cx.update(|cx| {
        cx.fleet()
            .threads()
            .map(|t| t.id)
            .filter(|id| *id != home)
            .take(10)
            .collect()
    });
    assert!(others.len() > 8);
    for thread in others {
        desk.act(|_, cx| nav::go(Route::Thread(thread), cx));
    }
    desk.cx.simulate_path_prompt_response(|_| Some(vec![file]));
    desk.settle();
    desk.act(|_, cx| nav::go(Route::Thread(home), cx));
    if !desk.shows("page-state") {
        desk.click("view-page");
    }
    assert_eq!(files(&desk.saved().await), ["plan.html"]);
}

#[gpui_kit::test]
async fn the_menu_asks_for_a_file(cx: &mut TestAppContext) {
    let mut desk = open("", 1320., cx).await;
    let page = desk.file("plan.html", b"<h1>Plan</h1><script>alert(1)</script>");
    desk.click("undo");
    desk.write("/");
    desk.write("web page");
    desk.press("enter");
    desk.cx.simulate_path_prompt_response(|_| Some(vec![page]));
    desk.settle();
    let saved = desk.saved().await;
    assert_eq!(files(&saved), ["plan.html"], "{saved}");
    assert!(
        !saved.contains('/'),
        "what opened the menu is gone: {saved}"
    );
    desk.click("main");
    assert!(desk.shows("page-words"));
}

#[gpui_kit::test]
async fn an_agents_page_loads_nothing_from_the_web_in_a_narrow_window(cx: &mut TestAppContext) {
    let text = "![Chart](https://example.com/chart.png)\n\n![](https://example.com/a.gif)\n\nEnd";
    let mut desk = open(text, 520., cx).await;
    assert_eq!(desk.count("media"), 2);
    assert!(!desk.shows("picture"));
    let wide = desk.act(|window, _| {
        let media = window.find_all("media");
        media.iter().all(|media| media.bounds().right() <= px(520.))
    });
    assert!(wide, "the cards fit");
    assert_eq!(desk.saved().await, text);
    assert!(desk.cx.opened_url().is_none() && desk.cx.opened_path().is_none());
}
