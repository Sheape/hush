//! A table on the page of a thread, changed as a user would. What counts is the Markdown
//! that the daemon gets. Import kit types by name: `use gpui_kit::*` shadows Rust's
//! `#[test]`.

use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, Bounds, ClipboardItem, ElementId, Pixels, Point,
    TestAppContext, Window, WindowBounds, WindowOptions, px, size, test::TestWindowExt as _,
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
use proptest::{
    collection::vec, prelude::*, sample::select, strategy::ValueTree as _, test_runner::TestRunner,
};
use std::time::Duration;

const LOCAL: DaemonId = DaemonId::LOCAL;

/// Written by hand, with a line that is too short and one that is too long.
const CREW: &str = "\
Before

| Name   | Task       |  Cost |
|:-------|------------|------:|
| Ada    | a \\| b     |     1 |
| Bo     | `x \\| y`
| Cy     | <b>bold</b><script>alert(1)</script> | 3 | lost |

After";

struct Desk<'a> {
    window: AnyWindowHandle,
    thread: ThreadId,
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
    let mut desk = Desk { window, thread, cx };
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
        for key in keys.split(' ') {
            self.act(|window, cx| window.press(key, cx));
        }
    }
    fn write(&mut self, text: &str) {
        self.act(|window, cx| window.input(text, cx));
    }
    fn cell(&mut self, row: usize, column: usize) {
        self.click(format!("cell-{row}-{column}"));
        self.press("end");
    }
    fn menu(&mut self, id: String, keys: &str) {
        self.click(id);
        self.press(keys);
    }
    fn paste(&mut self, text: &str) {
        self.cx
            .write_to_clipboard(ClipboardItem::new_string(text.into()));
        self.press("secondary-v");
    }
    fn shows(&mut self, id: impl Into<ElementId>) -> bool {
        self.act(|window, _| window.try_find(id).is_some_and(|found| found.visible()))
    }
    fn bounds(&mut self, id: impl Into<ElementId>) -> Bounds<Pixels> {
        self.act(|window, _| window.find(id).bounds())
    }
    async fn saved(&mut self) -> String {
        self.press("secondary-s");
        let thread = self.thread;
        let read = Request::ReadPage {
            thread,
            revision: None,
        };
        match self.cx.update(|cx| cx.call(LOCAL, read)).await {
            Ok(Response::Page { page }) => page.markdown,
            other => panic!("not a page: {other:?}"),
        }
    }
}

const SMALL: &str = "| a | b |\n| --- | --- |\n| 1 | 2 |";

#[gpui_kit::test]
async fn only_the_line_that_was_written_on_changes(cx: &mut TestAppContext) {
    let mut desk = open(CREW, 1320., cx).await;
    desk.cell(1, 1);
    assert_eq!(desk.saved().await, CREW, "a look changes nothing");
    desk.write(" | c");
    let ada = "| Ada    | a \\| b     |     1 |";
    let new = CREW.replace(ada, "| Ada | a \\| b \\| c | 1 |");
    assert_eq!(desk.saved().await, new);
    desk.press("secondary-z");
    assert_eq!(desk.saved().await, CREW);
}

#[gpui_kit::test]
async fn cells_that_do_not_fit_the_table_are_kept(cx: &mut TestAppContext) {
    let mut desk = open(CREW, 1320., cx).await;
    desk.cell(2, 2);
    desk.write("2");
    desk.cell(3, 0);
    desk.write("!");
    let text = desk.saved().await;
    assert!(text.contains("\n| Bo | `x \\| y` | 2 |\n"), "{text}");
    let html = "| Cy! | <b>bold</b><script>alert(1)</script> | 3 | lost |";
    assert!(text.contains(html), "{text}");
}

#[gpui_kit::test]
async fn tab_goes_through_the_cells_and_adds_a_row(cx: &mut TestAppContext) {
    let mut desk = open(SMALL, 1320., cx).await;
    desk.cell(0, 0);
    for words in ["A", "B", "C", "D"] {
        desk.write(words);
        desk.press("tab");
    }
    desk.write("new");
    desk.press("shift-tab");
    desk.write("!");
    let text = desk.saved().await;
    assert_eq!(text, "| aA | bB |\n| --- | --- |\n| 1C | 2D! |\n| new |  |");
}

#[gpui_kit::test]
async fn enter_goes_down_and_an_empty_row_ends_the_table(cx: &mut TestAppContext) {
    let mut desk = open(&format!("{SMALL}\n\nAfter"), 1320., cx).await;
    desk.cell(0, 1);
    desk.press("enter");
    desk.write("x");
    desk.press("enter");
    desk.write("y");
    desk.press("enter enter");
    desk.write("Below");
    let text = desk.saved().await;
    let table = "| a | b |\n| --- | --- |\n| 1 | 2x |\n|  | y |";
    assert_eq!(text, format!("{table}\n\nBelow\n\nAfter"));
}

#[gpui_kit::test]
async fn arrows_go_through_the_table_and_out_of_it(cx: &mut TestAppContext) {
    let mut desk = open(&format!("Before\n\n{SMALL}\n\nAfter"), 1320., cx).await;
    desk.cell(0, 0);
    desk.press("right");
    desk.write("B");
    desk.press("down");
    desk.press("home");
    desk.press("left");
    desk.write("!");
    desk.press("down");
    desk.press("end");
    desk.write("?");
    desk.press("up");
    desk.press("up");
    desk.press("up");
    desk.press("end");
    desk.write("...");
    let text = desk.saved().await;
    let table = "| a | Bb |\n| --- | --- |\n| 1! | 2 |";
    assert_eq!(text, format!("Before...\n\n{table}\n\nAfter?"));
}

#[gpui_kit::test]
async fn rows_and_columns_come_and_go(cx: &mut TestAppContext) {
    let mut desk = open(SMALL, 1320., cx).await;
    desk.click("add-row");
    desk.write("last");
    desk.click("add-column");
    desk.write("c");
    let text = desk.saved().await;
    let grown = "| a | b |  |\n| --- | --- | --- |\n| 1 | 2 |  |\n| last |  | c |";
    assert_eq!(text, grown);
    desk.cell(1, 0);
    desk.press("secondary-alt-shift-up");
    desk.press("secondary-alt-backspace");
    desk.press("secondary-alt-shift-left");
    desk.press("secondary-alt-shift-backspace");
    assert_eq!(desk.saved().await, text, "each took back the one before");
    desk.cell(0, 0);
    desk.press("secondary-alt-backspace");
    assert_eq!(desk.saved().await, text, "the header stays");
}

#[gpui_kit::test]
async fn the_menus_do_what_they_say(cx: &mut TestAppContext) {
    let mut desk = open(SMALL, 1320., cx).await;
    desk.cell(0, 1);
    desk.menu("column-menu-1".into(), "down down down enter");
    assert!(desk.saved().await.contains("| --- | ---: |"));
    desk.menu("column-menu-1".into(), "down down enter");
    assert!(desk.saved().await.contains("| --- | :---: |"));
    desk.menu("column-menu-1".into(), "up enter");
    assert_eq!(desk.saved().await, "| a |\n| --- |\n| 1 |");
    desk.cell(1, 0);
    desk.menu("row-menu-1".into(), "down enter");
    desk.write("0");
    assert_eq!(desk.saved().await, "| a |\n| --- |\n| 0 |\n| 1 |");
    desk.cell(2, 0);
    desk.menu("row-menu-2".into(), "up enter");
    assert_eq!(desk.saved().await, "| a |\n| --- |\n| 0 |");
    desk.press("shift-f10");
    desk.press("up enter");
    assert!(!desk.shows("page-table"), "its only column is gone");
}

#[gpui_kit::test]
async fn a_spreadsheet_is_pasted_over_the_cells(cx: &mut TestAppContext) {
    let mut desk = open(SMALL, 1320., cx).await;
    desk.cell(1, 1);
    desk.paste("x|y\t*3*\r\n\"two\nlines\"\t\"say \"\"hi\"\"\"\r\n");
    let text = desk.saved().await;
    let lines: Vec<_> = text.lines().collect();
    assert_eq!(lines[0], "| a | b |  |");
    assert_eq!(lines[2], "| 1 | x\\|y | \\*3\\* |");
    assert_eq!(lines[3], "|  | two<br>lines | say \"hi\" |");
    desk.press("secondary-z");
    assert_eq!(desk.saved().await, SMALL);
    // Words alone go where the caret is.
    desk.cell(0, 0);
    desk.paste("bc");
    assert_eq!(desk.saved().await, SMALL.replace("| a |", "| abc |"));
}

#[gpui_kit::test]
async fn a_wide_table_scrolls_on_a_narrow_page(cx: &mut TestAppContext) {
    let row = |words: &str| format!("|{}", format!(" {words} |").repeat(12));
    let text = [row("a heading"), row("---"), row("some words")].join("\n");
    let mut desk = open(&text, 520., cx).await;
    let (page, table) = (desk.bounds("thread-page"), desk.bounds("page-table"));
    assert!(table.left() >= page.left() && table.right() <= page.right());
    assert!(desk.bounds("cell-0-11").left() > page.right());
    desk.cell(0, 0);
    for column in 1..12 {
        desk.press("tab");
        let across = desk.bounds("table-across");
        let cell = desk.bounds(format!("cell-0-{column}"));
        let fits = cell.left() >= across.left() - px(1.) && cell.right() <= across.right() + px(1.);
        assert!(fits, "{column}: {cell:?} in {across:?}");
    }
    desk.press("tab");
    let across = desk.bounds("table-across");
    assert!(
        desk.bounds("cell-1-0").left() >= across.left(),
        "back to the start"
    );
}

#[gpui_kit::test]
async fn a_table_that_is_read_cannot_be_changed(cx: &mut TestAppContext) {
    let mut desk = open(CREW, 1320., cx).await;
    desk.cell(1, 0);
    desk.click("read");
    assert!(desk.shows("cell-1-0"));
    assert!(!desk.shows("add-row") && !desk.shows("row-menu-1"));
    desk.click("cell-1-0");
    desk.press("x");
    desk.press("secondary-alt-shift-down");
    assert_eq!(desk.saved().await, CREW);
}

/// Whatever is done to it, every line keeps as many cells as there are columns.
#[gpui_kit::test]
async fn it_stays_a_table(cx: &mut TestAppContext) {
    let keys = vec![
        "tab",
        "shift-tab",
        "enter",
        "up",
        "down",
        "left",
        "right",
        "secondary-alt-shift-up",
        "secondary-alt-shift-down",
        "secondary-alt-shift-left",
        "secondary-alt-shift-right",
        "secondary-alt-backspace",
        "secondary-alt-shift-backspace",
        "secondary-z",
    ];
    let words = Just("a|`b\\");
    let step = prop_oneof![3 => select(keys).prop_map(Ok), 1 => words.prop_map(Err)];
    let steps = vec(step, 150).new_tree(&mut TestRunner::deterministic());
    let mut desk = open(SMALL, 1320., cx).await;
    desk.cell(0, 0);
    for step in steps.expect("steps").current() {
        if !desk.shows("page-table") {
            desk.press("secondary-z");
            desk.cell(0, 0);
        }
        match step {
            Ok(key) => desk.press(key),
            Err(words) => desk.write(words),
        }
        let text = desk.saved().await;
        let lines: Vec<_> = text.lines().collect();
        let Some(rule) = lines.iter().position(|line| line.starts_with("| ---")) else {
            continue;
        };
        let cells = |line: &&str| {
            line.replace("\\\\", "")
                .replace("\\|", "")
                .matches('|')
                .count()
        };
        let table = lines[rule - 1..].iter().take_while(|line| !line.is_empty());
        let table: Vec<_> = table.map(cells).collect();
        assert!(
            table.iter().all(|count| *count == table[0]),
            "{step:?}: {text}"
        );
    }
}
