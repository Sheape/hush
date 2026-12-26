use super::{At, End, Part as _, PartEvent, Table, Way, copied, grid::Grid, length};
use crate::prefs::Prefs;
use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, Bounds, ClipboardItem, Context, ElementId, Entity,
    IntoElement, ParentElement as _, Pixels, Point, Render, SharedString, Styled as _,
    Subscription, TestAppContext, Window, WindowBounds, WindowOptions, div, px, size,
    test::TestWindowExt as _,
};
use proptest::{
    collection::vec, prelude::*, sample::select, strategy::ValueTree as _, test_runner::TestRunner,
};

fn cell() -> impl Strategy<Value = String> {
    let part = prop_oneof![
        Just("|".to_string()),
        Just("\n".to_string()),
        Just("`".to_string()),
        Just("**é**".to_string()),
        Just("`a|b`".to_string()),
        Just("<br>".to_string()),
        Just("\\\\".to_string()),
        "[a-c<>:#> -]{0,4}",
    ];
    vec(part, 0..5).prop_map(|parts| parts.concat())
}

fn source() -> impl Strategy<Value = String> {
    let word = "[a-z é`*:-]{0,6}(\\\\\\|)?";
    let line = vec(word, 1..5).prop_map(|cells| cells.join("|"));
    let line = (line, any::<bool>()).prop_map(|(line, bars)| match bars {
        true => format!("|{line}|"),
        false => format!("x{line}|"),
    });
    let rule = vec("(:?-{1,4}:?| :?-+:? )", 1..5);
    let rule = rule.prop_map(|cells| format!("|{}|", cells.join("|")));
    let rows = vec(line.clone(), 0..5);
    let ending = prop_oneof![Just("\n"), Just("\r\n")];
    (line, rule, rows, ending, "(\n\nafter)?").prop_map(|(head, rule, rows, ending, after)| {
        let lines = [vec![head, rule], rows].concat();
        lines.join(ending) + &after
    })
}

proptest! {
    #[test]
    fn what_was_read_is_written_back_as_it_was(text in source()) {
        if let Some(length) = length(&text) {
            let table = &text[..length];
            prop_assert_eq!(Grid::read(table).expect("a table").write(), table);
        }
    }

    #[test]
    fn only_the_line_of_a_changed_cell_is_written_again(
        text in source(),
        words in cell(),
        at in any::<(prop::sample::Index, prop::sample::Index)>(),
    ) {
        let Some(end) = length(&text) else { return Ok(()) };
        let table = &text[..end];
        let mut grid = Grid::read(table).expect("a table");
        let (row, column) = (at.0.index(grid.rows()), at.1.index(grid.columns()));
        grid.set(row, column, words);
        let written = grid.write();
        let changed = row + usize::from(row > 0);
        for (at, (old, new)) in table.lines().zip(written.lines()).enumerate() {
            if at != changed {
                prop_assert_eq!(old, new);
            }
        }
        prop_assert_eq!(length(&written), Some(written.len()));
        prop_assert_eq!(Grid::read(&written).unwrap().shown().len(), grid.rows());
    }

    #[test]
    fn any_words_fit_in_a_cell(cells in vec(vec(cell(), 3), 1..5)) {
        let mut grid = Grid::blank(3, cells.len());
        grid.put(0, 0, cells.clone());
        let written = grid.write();
        prop_assert_eq!(length(&written), Some(written.len()));
        let again = Grid::read(&written).unwrap();
        prop_assert_eq!(again.shown().len(), cells.len());
        prop_assert!(again.shown().iter().all(|row| row.len() == 3));
        // Tags that were typed are line breaks from then on, and stay so.
        let mut second = again.clone();
        second.put(0, 0, again.shown());
        prop_assert_eq!(Grid::read(&second.write()).unwrap().shown(), again.shown());
    }

    #[test]
    fn a_spreadsheet_keeps_its_cells(
        cells in vec(vec("[a-c|*\"\t\n]{0,5}", 2), 1..5),
    ) {
        let quote = |cell: &String| match cell.contains(['\t', '\n', '"']) {
            true => format!("\"{}\"", cell.replace('"', "\"\"")),
            false => cell.clone(),
        };
        let lines = cells.iter().map(|row| row.iter().map(quote).collect::<Vec<_>>().join("\t"));
        let text = lines.collect::<Vec<_>>().join("\r\n") + "\r\n";
        let read = copied::cells(&text).expect("cells");
        let words = |cell: &String| super::super::inline::read(cell).text;
        let read: Vec<Vec<String>> = read.iter().map(|row| row.iter().map(words).collect()).collect();
        let trimmed = |row: &Vec<String>| row.iter().map(|cell| cell.trim().to_string()).collect();
        prop_assert_eq!(read, cells.iter().map(trimmed).collect::<Vec<Vec<String>>>());
    }
}

#[test]
fn a_table_ends_where_something_else_starts() {
    let table = "| a | b |\n|---|:-:|\n| 1 | 2 |";
    for after in [
        "",
        "\n",
        "\n\ntext",
        "\n> quote",
        "\n# Title",
        "\n- item",
        "\n```\n| x |",
    ] {
        let text = format!("{table}{after}");
        assert_eq!(length(&text), Some(table.len()), "{after:?}");
    }
    for other in [
        "a | b",
        "a\n---",
        "| a |\n| - | - |",
        "- a | b\n--- | ---",
        "| a |\n\n| - |",
    ] {
        assert_eq!(length(other), None, "{other:?}");
    }
}

const SMALL: &str = "| a | b |\n| --- | --- |\n| 1 | 2 |";

/// A table with nothing around it, and what it told the page.
struct Stand {
    table: Entity<Table>,
    said: Vec<&'static str>,
    _subscription: Subscription,
}

impl Render for Stand {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().p(px(20.)).child(self.table.clone())
    }
}

struct Desk<'a> {
    window: AnyWindowHandle,
    stand: Entity<Stand>,
    cx: &'a mut TestAppContext,
}

fn open<'a>(markdown: &str, wide: f32, cx: &'a mut TestAppContext) -> Desk<'a> {
    let stand = std::rc::Rc::new(std::cell::OnceCell::new());
    let opened = cx.update(|cx| {
        if !cx.has_global::<gpui_kit::component::Theme>() {
            crate::init(Prefs::default(), cx);
        }
        cx.set_reduce_motion(true);
        let bounds = Bounds::new(Point::default(), size(px(wide), px(700.)));
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            ..Default::default()
        };
        let (stand, markdown) = (stand.clone(), markdown.to_string());
        gpui_kit::open_window(options, cx, move |window, cx| {
            let view = cx.new(|cx| {
                let table = cx.new(|cx| Table::new(&markdown, window, cx));
                Stand {
                    _subscription: cx.subscribe(&table, |this: &mut Stand, _, event, _| {
                        this.said.push(match event {
                            PartEvent::Edited => "edited",
                            PartEvent::Leave(Way::Up) => "up",
                            PartEvent::Leave(Way::Down) => "down",
                            PartEvent::Below => "below",
                            PartEvent::Remove => "remove",
                            PartEvent::Field(_) => return,
                        });
                    }),
                    table,
                    said: Vec::new(),
                }
            });
            assert!(stand.set(view.clone()).is_ok());
            view
        })
    });
    cx.run_until_parked();
    let window = cx.foreground_executor().block_test(opened);
    let mut desk = Desk {
        window: window.expect("the window opens").0,
        stand: stand.get().expect("a view").clone(),
        cx,
    };
    desk.act(|window, _| window.activate_window());
    desk
}

impl Desk<'_> {
    fn act<R>(&mut self, act: impl FnOnce(&mut Window, &mut App) -> R) -> R {
        let window = self.window;
        let result = self
            .cx
            .update_window(window, |_, window, cx| act(window, cx));
        self.settle();
        result.expect("the window is open")
    }
    fn settle(&mut self) {
        for _ in 0..2 {
            self.cx.run_until_parked();
            self.cx
                .update_window(self.window, |_, window, cx| window.render_frame(cx))
                .expect("the window is open");
        }
    }
    fn press(&mut self, keys: &str) {
        for key in keys.split(' ') {
            self.act(|window, cx| window.press(key, cx));
        }
    }
    fn write(&mut self, words: &str) {
        self.act(|window, cx| window.input(words, cx));
    }
    fn click(&mut self, id: impl Into<ElementId>) {
        self.act(|window, cx| window.click(id, cx));
    }
    fn go(&mut self, row: usize, column: usize) {
        let table = self
            .stand
            .read_with(self.cx, |stand, _| stand.table.clone());
        self.act(|window, cx| {
            table.update(cx, |table, cx| {
                table.go(At { row, column }, End::End, window, cx)
            });
        });
    }
    fn table<R>(
        &mut self,
        act: impl FnOnce(&mut Table, &mut Window, &mut Context<Table>) -> R,
    ) -> R {
        let table = self
            .stand
            .read_with(self.cx, |stand, _| stand.table.clone());
        self.act(|window, cx| table.update(cx, |table, cx| act(table, window, cx)))
    }
    fn markdown(&mut self) -> String {
        self.table(|table, _, cx| table.markdown(cx))
    }
    fn here(&mut self) -> (usize, usize) {
        self.table(|table, window, cx| {
            assert!(table.is_focused(window, cx), "the caret is in the table");
            (table.here.row, table.here.column)
        })
    }
    fn paste(&mut self, words: &str) {
        let copied = ClipboardItem::new_string(words.into());
        self.cx.write_to_clipboard(copied);
        self.press("secondary-v");
    }
    fn said(&mut self) -> Vec<&'static str> {
        self.stand
            .update(self.cx, |stand, _| std::mem::take(&mut stand.said))
    }
    fn shows(&mut self, id: impl Into<ElementId>) -> bool {
        self.act(|window, _| window.try_find(id).is_some_and(|found| found.visible()))
    }
    fn bounds(&mut self, id: impl Into<ElementId>) -> Bounds<Pixels> {
        self.act(|window, _| window.find(id).bounds())
    }
}

#[gpui_kit::test]
fn keys_go_from_cell_to_cell(cx: &mut TestAppContext) {
    let mut desk = open(SMALL, 900., cx);
    desk.go(0, 0);
    desk.press("tab");
    assert_eq!(desk.here(), (0, 1));
    desk.press("tab shift-tab down");
    assert_eq!(desk.here(), (1, 1));
    desk.press("home left up right");
    assert_eq!(desk.here(), (0, 1));
    assert_eq!(desk.said(), Vec::<&str>::new());
    desk.press("up");
    assert_eq!(desk.said(), ["up"]);
    desk.press("down down");
    assert_eq!(desk.said(), ["down"]);
    desk.go(0, 0);
    desk.press("shift-tab");
    assert_eq!(desk.said(), ["up"]);
    assert_eq!(desk.markdown(), SMALL);
    desk.go(1, 1);
    desk.press("tab");
    assert_eq!(desk.here(), (2, 0));
    assert_eq!(desk.markdown(), format!("{SMALL}\n|  |  |"));
}

#[gpui_kit::test]
fn enter_goes_down_until_a_row_is_left_empty(cx: &mut TestAppContext) {
    let mut desk = open(SMALL, 900., cx);
    desk.go(0, 1);
    desk.press("enter enter");
    assert_eq!(desk.here(), (2, 1));
    assert_eq!(desk.said(), ["edited"]);
    desk.write("x");
    desk.press("shift-enter");
    desk.write("y");
    desk.press("enter enter");
    assert_eq!(desk.said().last(), Some(&"below"));
    assert_eq!(desk.markdown(), format!("{SMALL}\n|  | x<br>y |"));
}

#[gpui_kit::test]
fn formats_and_bars_are_written_as_markdown(cx: &mut TestAppContext) {
    let mut desk = open(SMALL, 900., cx);
    desk.go(1, 1);
    for words in [" | ", "`a|b", "`", " **c", "**"] {
        desk.write(words);
    }
    assert_eq!(
        desk.markdown(),
        SMALL.replace("| 2 |", "| 2 \\| `a\\|b` **c** |")
    );
    let now = desk.markdown();
    desk.table(|table, window, cx| table.set_markdown(SMALL, window, cx));
    assert_eq!(desk.markdown(), SMALL);
    assert_eq!(desk.here(), (1, 1));
    desk.said();
    desk.table(|table, window, cx| table.set_markdown(&now, window, cx));
    assert_eq!((desk.markdown(), desk.said().len()), (now, 0));
}

#[gpui_kit::test]
fn the_menus_do_what_they_say(cx: &mut TestAppContext) {
    let mut desk = open(SMALL, 900., cx);
    desk.go(0, 1);
    desk.click("column-menu-1");
    desk.press("down down down enter");
    assert!(desk.markdown().contains("| --- | ---: |"));
    desk.click("column-menu-1");
    desk.press("down down enter");
    assert!(desk.markdown().contains("| --- | :---: |"));
    desk.click("column-menu-1");
    desk.press("down down enter");
    assert_eq!(desk.markdown(), SMALL, "chosen again, it is as before");
    desk.click("column-menu-1");
    desk.press("up enter");
    assert_eq!(desk.markdown(), "| a |\n| --- |\n| 1 |");
    desk.go(1, 0);
    desk.click("row-menu-1");
    desk.press("down enter");
    assert_eq!(desk.here(), (1, 0));
    desk.press("shift-f10");
    desk.press("down down down enter");
    assert_eq!(desk.markdown(), "| a |\n| --- |\n| 1 |");
    desk.said();
    desk.press("secondary-alt-shift-backspace");
    assert_eq!(desk.said(), ["remove"], "a table without columns is none");
}

#[gpui_kit::test]
fn rows_and_columns_come_and_go(cx: &mut TestAppContext) {
    let mut desk = open(SMALL, 900., cx);
    desk.click("add-row");
    desk.write("last");
    desk.click("add-column");
    desk.write("c");
    let grown = "| a | b |  |\n| --- | --- | --- |\n| 1 | 2 |  |\n| last |  | c |";
    assert_eq!(desk.markdown(), grown);
    desk.go(1, 0);
    desk.press("secondary-alt-shift-up secondary-alt-backspace");
    desk.press("secondary-alt-shift-left secondary-alt-shift-backspace");
    assert_eq!(desk.markdown(), grown);
    desk.go(0, 0);
    desk.press("secondary-alt-backspace");
    assert_eq!(desk.markdown(), grown, "the header stays");
}

#[gpui_kit::test]
fn copied_cells_are_put_over_the_ones_here(cx: &mut TestAppContext) {
    let mut desk = open(SMALL, 900., cx);
    desk.go(1, 1);
    desk.paste("x|y\t*3*\r\n\"two\nlines\"\t\"say \"\"hi\"\"\"\r\n");
    let text = desk.markdown();
    let lines: Vec<_> = text.lines().collect();
    assert_eq!(lines[0], "| a | b |  |");
    assert_eq!(lines[2], "| 1 | x\\|y | \\*3\\* |");
    assert_eq!(lines[3], "|  | two<br>lines | say \"hi\" |");
    assert_eq!((desk.here(), desk.said()), ((2, 2), vec!["edited"]));
    desk.table(|table, window, cx| table.set_markdown(SMALL, window, cx));
    desk.go(0, 0);
    desk.paste("bc");
    assert_eq!(desk.markdown(), SMALL.replace("| a |", "| abc |"));
    desk.go(0, 0);
    desk.paste("| **x** | y |\n|---|---|\n| 3 | 4 |\n");
    assert_eq!(desk.markdown(), "| **x** | y |\n| --- | --- |\n| 3 | 4 |");
}

#[gpui_kit::test]
fn a_wide_table_scrolls_to_the_caret(cx: &mut TestAppContext) {
    let row = |words: &str| format!("|{}", format!(" {words} |").repeat(12));
    let text = [row("a heading"), row("---"), row("some words")].join("\n");
    let mut desk = open(&text, 380., cx);
    let table = desk.bounds("page-table");
    assert_eq!((table.left(), table.right()), (px(20.), px(360.)));
    desk.go(0, 0);
    for column in 1..12 {
        desk.press("tab");
        let across = desk.bounds("table-across");
        let cell = desk.bounds(SharedString::from(format!("cell-0-{column}")));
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
fn a_table_that_is_read_stays_as_it_is(cx: &mut TestAppContext) {
    let mut desk = open(SMALL, 900., cx);
    desk.go(1, 1);
    desk.table(|table, _, cx| table.set_reading(true, cx));
    assert!(!desk.shows("add-row") && !desk.shows("row-menu-1"));
    desk.write("x");
    desk.press("backspace enter tab secondary-alt-shift-down");
    desk.paste("1\t2");
    assert_eq!(desk.markdown(), SMALL);
    assert_eq!(desk.said(), ["down"]);
}

#[gpui_kit::test]
fn words_stand_where_their_column_says(cx: &mut TestAppContext) {
    let table = "| Name | State | Cost |\n|---|:-:|--:|\n| Cirrus | *Waiting* | 1,204 |";
    let mut desk = open(table, 900., cx);
    for row in 0..2 {
        for column in 0..3 {
            let cell = desk.bounds(SharedString::from(format!("cell-{row}-{column}")));
            let words = desk.table(|table, _, cx| {
                let words = table.words(At { row, column }).expect("a field").read(cx);
                let end = words.rich().text.len();
                let [first, last] = [0..1, end - 1..end].map(|letter| words.bounds(&letter, cx));
                first
                    .expect("it is drawn")
                    .union(&last.expect("it is drawn"))
            });
            let (before, after) = (words.left() - cell.left(), cell.right() - words.right());
            let stands = match column {
                0 => before < px(18.) && after > px(40.),
                1 => (before - after).abs() < px(8.),
                _ => after < px(18.) && before > px(40.),
            };
            assert!(stands, "{row}, {column}: {before:?} and {after:?}");
            assert!(words.size.height < px(30.), "{row}, {column}: on one line");
        }
    }
}

#[gpui_kit::test]
fn only_rows_near_the_window_are_drawn(cx: &mut TestAppContext) {
    let text = format!("| a |\n| --- |{}", "\n| x |".repeat(400));
    let mut desk = open(&text, 900., cx);
    let fields = |table: &mut Table| table.cells.iter().flatten().flatten().count();
    assert!((10..60).contains(&desk.table(|table, _, _| fields(table))));
    assert!(
        desk.bounds("page-table").size.height > px(400. * 30.),
        "room for all"
    );
    desk.go(400, 0);
    desk.write("last");
    assert_eq!(desk.here(), (400, 0));
    assert!(desk.markdown().ends_with("| x |\n| xlast |"));
    assert!(desk.table(|table, _, _| fields(table)) < 60);
}

/// Whatever is done to it, every line keeps as many cells as there are columns.
#[gpui_kit::test]
fn it_stays_a_table(cx: &mut TestAppContext) {
    let keys = vec![
        "tab",
        "shift-tab",
        "enter",
        "up",
        "down",
        "home left",
        "right",
        "secondary-alt-shift-up",
        "secondary-alt-shift-down",
        "secondary-alt-shift-left",
        "secondary-alt-shift-right",
        "secondary-alt-backspace",
        "secondary-alt-shift-backspace",
        "backspace",
    ];
    let words = Just("a|`b\\");
    let step = prop_oneof![3 => select(keys).prop_map(Ok), 1 => words.prop_map(Err)];
    let steps = vec(step, 120).new_tree(&mut TestRunner::deterministic());
    let mut desk = open(SMALL, 900., cx);
    desk.go(0, 0);
    for step in steps.expect("steps").current() {
        match step {
            Ok(keys) => desk.press(keys),
            Err(words) => desk.write(words),
        }
        if desk.said().contains(&"below") {
            desk.go(0, 0); // the page has the caret now
        }
        desk.here();
        let text = desk.markdown();
        assert_eq!(length(&text), Some(text.len()), "{step:?}: {text}");
        let grid = Grid::read(&text).expect("a table");
        let table = desk.table(|table, _, _| table.grid.shown());
        let trimmed = |cells: Vec<Vec<String>>| -> Vec<Vec<String>> {
            let row = |row: Vec<String>| row.iter().map(|cell| cell.trim().into()).collect();
            cells.into_iter().map(row).collect()
        };
        assert_eq!(trimmed(grid.shown()), trimmed(table), "{step:?}: {text}");
    }
}
