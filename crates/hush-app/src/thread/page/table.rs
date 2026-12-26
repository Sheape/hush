//! A table on the page. Every cell is a field of its own, and the Markdown around them is
//! written only where the user changes something.

mod copied;
mod grid;
#[cfg(all(test, feature = "shots"))]
mod tests;

use super::{
    embedded_block::{Part, PartEvent, Way},
    rich_text::{End, Key, Look, RichEvent, RichText},
};
use crate::{
    bind,
    theme::ActiveHush as _,
    ui::{FINGER, ForFingers as _, is_touch, menu_item},
};
use gpui_kit::{
    assets::IconName,
    base::{Scrollbar, input::Paste},
    component::{
        ActiveTheme as _, ElementExt as _, Icon, Sizable as _, StyledExt as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenu},
        v_flex,
    },
    prelude::*,
    *,
};
pub use grid::length;
use grid::{Align, Grid};
use std::ops::Range;

actions!(
    page_table,
    [
        RowAbove,
        RowBelow,
        ColumnBefore,
        ColumnAfter,
        DeleteRow,
        DeleteColumn,
    ]
);

const CONTEXT: &str = "PageTable";

/// Between the narrowest and the widest column, in rems.
const NARROW: f32 = 6.5;
const WIDE: f32 = 21.;
/// Where the menus of the rows are, in rems.
const GUTTER: f32 = 1.5;
/// The menu of a column, in rems. Its header leaves room for it.
const HANDLE: f32 = 1.6;
/// How far outside the window rows are drawn. The others are only as high as they were.
const BEYOND: Pixels = px(300.);
/// A field leaves this free at its right. The padding of a cell is as wide.
const BLANK: Pixels = px(10.);
/// The least a row is high, in rems.
const LOW: f32 = 2.4;

pub fn init(cx: &mut App) {
    for context in [CONTEXT, "PageTable > Input"] {
        bind("secondary-alt-shift-up", RowAbove, Some(context), cx);
        bind("secondary-alt-shift-down", RowBelow, Some(context), cx);
        bind("secondary-alt-shift-left", ColumnBefore, Some(context), cx);
        bind("secondary-alt-shift-right", ColumnAfter, Some(context), cx);
        bind("secondary-alt-backspace", DeleteRow, Some(context), cx);
        bind(
            "secondary-alt-shift-backspace",
            DeleteColumn,
            Some(context),
            cx,
        );
    }
}

/// What a new table is.
pub fn blank() -> String {
    Grid::blank(3, 3).write()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct At {
    row: usize,
    column: usize,
}

#[derive(Clone, Copy)]
enum Change {
    InsertRow(usize),
    InsertColumn(usize),
    DeleteRow(usize),
    DeleteColumn(usize),
    Align(usize, Align),
}

struct Cell {
    words: Entity<RichText>,
    /// What it was last given, or said it holds.
    known: String,
    _subscription: Subscription,
}

pub struct Table {
    /// Until the user changes something.
    source: Option<String>,
    grid: Grid,
    /// A cell has its field from when it is first near the window.
    cells: Vec<Vec<Option<Cell>>>,
    /// Where the caret is, or was last.
    here: At,
    reading: bool,
    across: ScrollHandle,
    top: Pixels,
    heights: Vec<Option<Pixels>>,
    drawn: Range<usize>,
}

impl EventEmitter<PartEvent> for Table {}

impl Focusable for Table {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        let words = self.words(self.here);
        words.expect("the caret is in a field").focus_handle(cx)
    }
}

impl Part for Table {
    fn markdown(&self, _: &App) -> String {
        self.source.clone().unwrap_or_else(|| self.grid.write())
    }

    fn set_markdown(&mut self, markdown: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(grid) = Grid::read(markdown) else {
            return;
        };
        let focused = self.is_focused(window, cx);
        self.grid = grid;
        self.source = Some(markdown.into());
        self.fit(window, cx);
        if focused && !self.is_focused(window, cx) {
            self.go(self.here, End::End, window, cx);
        }
    }

    fn enter(&mut self, from: Way, window: &mut Window, cx: &mut Context<Self>) {
        let (at, end) = match from {
            Way::Down => (At { row: 0, column: 0 }, End::Start),
            Way::Up => (self.last(), End::End),
        };
        self.go(at, end, window, cx);
    }

    fn set_reading(&mut self, reading: bool, cx: &mut Context<Self>) {
        self.reading = reading;
        for cell in self.cells.iter().flatten().flatten() {
            cell.words
                .update(cx, |words, cx| words.set_reading(reading, cx));
        }
        cx.notify();
    }
}

impl Table {
    pub fn new(markdown: &str, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            source: Some(markdown.into()),
            grid: Grid::read(markdown).unwrap_or_else(|| Grid::blank(3, 3)),
            cells: Vec::new(),
            here: At { row: 0, column: 0 },
            reading: false,
            across: ScrollHandle::new(),
            top: px(0.),
            heights: Vec::new(),
            drawn: 0..0,
        };
        this.fit(window, cx);
        this
    }

    fn words(&self, at: At) -> Option<&Entity<RichText>> {
        let cell = self.cells[at.row][at.column].as_ref();
        cell.map(|cell| &cell.words)
    }

    fn last(&self) -> At {
        At {
            row: self.grid.rows() - 1,
            column: self.grid.columns() - 1,
        }
    }

    fn is_focused(&self, window: &Window, cx: &App) -> bool {
        self.focus_handle(cx).contains_focused(window, cx)
    }

    /// Give the fields the words of the grid. A field stays where it is, so the caret does
    /// too.
    fn fit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (rows, columns) = (self.grid.rows(), self.grid.columns());
        self.heights.resize(rows, None);
        self.cells.resize_with(rows, Vec::new);
        for (row, cells) in self.cells.iter_mut().enumerate() {
            cells.resize_with(columns, || None);
            for (column, cell) in cells.iter_mut().enumerate() {
                let words = self.grid.cell(row, column);
                // A space at the end is not in the Markdown, but may be just written.
                if let Some(cell) = cell
                    && cell.known.trim() != words.trim()
                {
                    cell.known = words.into();
                    cell.words
                        .update(cx, |field, cx| field.set_markdown(words, window, cx));
                }
            }
        }
        let last = self.last();
        self.here.row = self.here.row.min(last.row);
        self.here.column = self.here.column.min(last.column);
        self.field(self.here, window, cx);
        self.name(cx);
        cx.notify();
    }

    /// Say which cell a field is.
    fn name(&self, cx: &mut Context<Self>) {
        for (row, cells) in self.cells.iter().enumerate() {
            for (column, cell) in cells.iter().enumerate() {
                let Some(cell) = cell else { continue };
                let label = self.label(At { row, column });
                cell.words.update(cx, |words, _| words.set_label(label));
            }
        }
    }

    fn label(&self, At { row, column }: At) -> String {
        match (row, self.grid.cell(0, column).trim()) {
            (0, _) => format!("Header of column {}", column + 1),
            (_, "") => format!("Column {}, row {row}", column + 1),
            (_, head) => format!("{head}, row {row}"),
        }
    }

    fn field(&mut self, at: At, window: &mut Window, cx: &mut Context<Self>) -> Entity<RichText> {
        if let Some(words) = self.words(at) {
            return words.clone();
        }
        let cell = self.new_cell(at, window, cx);
        let words = cell.words.clone();
        self.cells[at.row][at.column] = Some(cell);
        words
    }

    fn new_cell(&self, at: At, window: &mut Window, cx: &mut Context<Self>) -> Cell {
        let known = self.grid.cell(at.row, at.column).to_string();
        let words = cx.new(|cx| {
            let mut words = RichText::new(&known, Look::Cell, window, cx);
            words.set_reading(self.reading, cx);
            words.set_label(self.label(at));
            words
        });
        let _subscription = cx.subscribe_in(
            &words,
            window,
            move |this, words, event, window, cx| match event {
                RichEvent::Edited => {
                    let now = words.read(cx).markdown(cx);
                    this.grid.set(at.row, at.column, now.clone());
                    if let Some(cell) = &mut this.cells[at.row][at.column] {
                        cell.known = now;
                    }
                    if at.row == 0 {
                        this.name(cx);
                    }
                    this.edited(cx);
                }
                RichEvent::Focus => {
                    this.here = at;
                    this.reveal(window, cx);
                    cx.emit(PartEvent::Field(words.downgrade()));
                    cx.notify();
                }
                RichEvent::Key(key) => this.key(at, *key, window, cx),
            },
        );
        Cell {
            words,
            known,
            _subscription,
        }
    }

    fn edited(&mut self, cx: &mut Context<Self>) {
        self.source = None;
        cx.emit(PartEvent::Edited);
        cx.notify();
    }

    fn go(&mut self, at: At, end: End, window: &mut Window, cx: &mut Context<Self>) {
        let words = self.field(at, window, cx);
        self.here = at;
        words.update(cx, |words, cx| words.focus_at(end, window, cx));
        cx.notify();
    }

    /// Up or down, to the letter above or below the caret.
    fn pass(&mut self, from: At, to: At, end: End, window: &mut Window, cx: &mut Context<Self>) {
        let words = self.field(from, window, cx).read(cx);
        let caret = words.caret(cx);
        let Some(caret) = words.bounds(&(caret..caret), cx) else {
            return self.go(to, end, window, cx);
        };
        let words = self.field(to, window, cx);
        self.here = to;
        words.update(cx, |words, cx| {
            words.focus_below(caret.left(), end, window, cx)
        });
    }

    fn key(&mut self, at: At, key: Key, window: &mut Window, cx: &mut Context<Self>) {
        let At { row, column } = at;
        let last = self.last();
        let next = match column < last.column {
            true => At {
                row,
                column: column + 1,
            },
            false => At {
                row: row + 1,
                column: 0,
            },
        };
        let previous = match (row, column) {
            (0, 0) => None,
            (row, 0) => Some(At {
                row: row - 1,
                column: last.column,
            }),
            (row, column) => Some(At {
                row,
                column: column - 1,
            }),
        };
        let below = At {
            row: row + 1,
            column,
        };
        match key {
            Key::Tab if at == last && self.reading => cx.emit(PartEvent::Leave(Way::Down)),
            Key::Tab if at == last => {
                self.here.column = 0;
                self.change(Change::InsertRow(row + 1), window, cx);
            }
            Key::Tab => self.go(next, End::End, window, cx),
            Key::BackTab | Key::Left => match previous {
                Some(previous) => self.go(previous, End::End, window, cx),
                None => cx.emit(PartEvent::Leave(Way::Up)),
            },
            Key::Right if at == last => cx.emit(PartEvent::Leave(Way::Down)),
            Key::Right => self.go(next, End::Start, window, cx),
            Key::Up if row == 0 => cx.emit(PartEvent::Leave(Way::Up)),
            Key::Up => self.pass(
                at,
                At {
                    row: row - 1,
                    column,
                },
                End::End,
                window,
                cx,
            ),
            Key::Down if row == last.row => cx.emit(PartEvent::Leave(Way::Down)),
            Key::Down => self.pass(at, below, End::Start, window, cx),
            Key::Enter if row < last.row => self.go(below, End::End, window, cx),
            // As in a list: one more, until one is left empty.
            Key::Enter if row > 0 && self.grid.is_empty(row) => {
                if row > 1 {
                    self.grid.remove_row(row);
                    self.fit(window, cx);
                    self.edited(cx);
                }
                cx.emit(PartEvent::Below);
            }
            Key::Enter => self.change(Change::InsertRow(row + 1), window, cx),
            Key::Backspace => {
                if (0..=last.row).all(|row| self.grid.is_empty(row)) {
                    cx.emit(PartEvent::Remove);
                }
            }
        }
    }

    fn change(&mut self, change: Change, window: &mut Window, cx: &mut Context<Self>) {
        if self.reading {
            return;
        }
        match change {
            Change::InsertRow(at) => {
                self.grid.insert_row(at);
                self.here.row = at;
            }
            Change::InsertColumn(at) => {
                self.grid.insert_column(at);
                self.here.column = at;
            }
            Change::DeleteRow(0) => return, // Markdown has no table without a header
            Change::DeleteRow(at) => self.grid.remove_row(at),
            Change::DeleteColumn(_) if self.grid.columns() == 1 => {
                return cx.emit(PartEvent::Remove);
            }
            Change::DeleteColumn(at) => self.grid.remove_column(at),
            Change::Align(column, align) => self.grid.set_align(column, align),
        }
        self.fit(window, cx);
        self.go(self.here, End::End, window, cx);
        self.edited(cx);
    }

    fn paste(&mut self, _: &Paste, window: &mut Window, cx: &mut Context<Self>) {
        let text = cx.read_from_clipboard().and_then(|copied| copied.text());
        let Some(cells) = text.as_deref().and_then(copied::cells) else {
            return;
        };
        cx.stop_propagation();
        if self.reading {
            return;
        }
        let At { row, column } = self.here;
        self.here = At {
            row: row + cells.len() - 1,
            column: column + cells.last().map_or(0, |row| row.len().saturating_sub(1)),
        };
        self.grid.put(row, column, cells);
        self.fit(window, cx);
        self.go(self.here, End::End, window, cx);
        self.edited(cx);
    }

    /// In rems, by the longest line in it.
    fn widths(&self, window: &Window, cx: &App) -> Vec<f32> {
        let handle = match is_touch(cx) {
            true => FINGER / window.rem_size(),
            false => HANDLE,
        };
        let width = |column| {
            let longest = |row| {
                let lines = self.grid.cell(row, column).lines();
                lines.map(|line| line.chars().count()).max().unwrap_or(0) as f32
            };
            let words = (1..self.grid.rows()).map(longest).fold(0., f32::max) * 0.52;
            let head = longest(0) * 0.6 + handle;
            (words.max(head) + 2.2).clamp(NARROW, WIDE)
        };
        (0..self.grid.columns()).map(width).collect()
    }

    /// The rows near the window, by where the table was when it was last drawn.
    fn near(&self, window: &Window, cx: &App) -> Range<usize> {
        let end = window.viewport_size().height + BEYOND;
        let mut bottom = self.top;
        let mut near = 0..0;
        for row in 0..self.grid.rows() {
            let top = bottom;
            bottom += self.height(row, window, cx);
            if bottom < -BEYOND {
                near.start = row + 1;
            }
            if top < end {
                near.end = row + 1;
            }
        }
        near.start.min(near.end)..near.end
    }

    fn height(&self, row: usize, window: &Window, cx: &App) -> Pixels {
        self.heights[row].unwrap_or(match is_touch(cx) {
            true => FINGER,
            false => window.rem_size() * LOW,
        })
    }

    /// How wide the words are if they do not wrap. The kit cannot align a field of several
    /// lines, so the table makes the field as wide as its words and moves that.
    fn extent(&self, at: At, window: &Window, cx: &App) -> Pixels {
        let Some(words) = self.words(at) else {
            return px(0.);
        };
        let rich = words.read(cx).rich();
        let mut font = font(cx.theme().font_family.clone());
        if at.row == 0 || !rich.marks.is_empty() {
            font.weight = FontWeight::BOLD;
        }
        let size = window.rem_size() * Look::Cell.size();
        let width = |line: &str| {
            let run = TextRun {
                len: line.len(),
                font: font.clone(),
                color: cx.theme().foreground,
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            let line = SharedString::from(line.to_string());
            window
                .text_system()
                .shape_line(line, size, &[run], None)
                .width
        };
        let widest = rich.text.lines().map(width).fold(px(0.), Pixels::max);
        widest + px(10.) + BLANK
    }

    fn gutter(&self) -> f32 {
        if self.reading { 0. } else { GUTTER }
    }

    /// Scroll to the column with the caret.
    fn reveal(&self, window: &Window, cx: &App) {
        let rem = window.rem_size();
        let widths = self.widths(window, cx);
        let before: f32 = widths[..self.here.column].iter().sum();
        let start = match self.here.column {
            0 => px(0.),
            _ => rem * (self.gutter() + before),
        };
        let end = rem * (self.gutter() + before + widths[self.here.column]);
        let room = self.across.bounds().size.width;
        let mut offset = self.across.offset();
        offset.x = offset.x.min(room - end).max(-start).min(px(0.));
        self.across.set_offset(offset);
    }

    fn menu(
        &self,
        what: What,
        cx: &mut Context<Self>,
    ) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static {
        let table = cx.weak_entity();
        move |menu, _, cx| {
            let Some(this) = table.upgrade() else {
                return menu;
            };
            let At { row, column } = match what {
                What::Row(row) => At { row, column: 0 },
                What::Column(column) => At { row: 0, column },
                What::Here => this.read(cx).here,
            };
            let align = this.read(cx).grid.align(column);
            let item = |label: &'static str, icon, change: Change, key: Option<Box<dyn Action>>| {
                let table = table.clone();
                let item = menu_item(label, cx).icon(icon);
                let item = match key {
                    Some(key) => item.action(key),
                    None => item,
                };
                item.on_click(move |_, window, cx| {
                    let _ = table.update(cx, |table, cx| table.change(change, window, cx));
                })
            };
            let rows = |menu: PopupMenu| {
                menu.when(row > 0, |menu| {
                    let change = Change::InsertRow(row);
                    let key = Box::new(RowAbove);
                    menu.item(item(
                        "Insert row above",
                        IconName::ArrowUp,
                        change,
                        Some(key),
                    ))
                })
                .item(item(
                    "Insert row below",
                    IconName::ArrowDown,
                    Change::InsertRow(row + 1),
                    Some(Box::new(RowBelow)),
                ))
                .when(row > 0, |menu| {
                    let change = Change::DeleteRow(row);
                    let key = Box::new(DeleteRow);
                    menu.item(item("Delete row", IconName::Trash, change, Some(key)).danger())
                })
            };
            let columns = |menu: PopupMenu| {
                let side = |label, icon, to| {
                    // Chosen again, it is as before.
                    let to_set = if align == to { Align::None } else { to };
                    item(label, icon, Change::Align(column, to_set), None).checked(align == to)
                };
                menu.item(side("Align left", IconName::TextAlignStart, Align::Left))
                    .item(side(
                        "Align center",
                        IconName::TextAlignCenter,
                        Align::Center,
                    ))
                    .item(side("Align right", IconName::TextAlignEnd, Align::Right))
                    .separator()
                    .item(item(
                        "Insert column before",
                        IconName::ArrowLeft,
                        Change::InsertColumn(column),
                        Some(Box::new(ColumnBefore)),
                    ))
                    .item(item(
                        "Insert column after",
                        IconName::ArrowRight,
                        Change::InsertColumn(column + 1),
                        Some(Box::new(ColumnAfter)),
                    ))
                    .item(
                        item(
                            "Delete column",
                            IconName::Trash,
                            Change::DeleteColumn(column),
                            Some(Box::new(DeleteColumn)),
                        )
                        .danger(),
                    )
            };
            match what {
                What::Row(_) => rows(menu),
                What::Column(_) => columns(menu),
                What::Here => columns(rows(menu).separator()),
            }
        }
    }

    /// Shown under the pointer, and where the caret is.
    fn handle(
        &self,
        what: What,
        group: SharedString,
        shown: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let (id, label, icon) = match what {
            What::Row(row) => (format!("row-menu-{row}"), "Row", IconName::GripVertical),
            What::Column(column) => (
                format!("column-menu-{column}"),
                "Column",
                IconName::ChevronDown,
            ),
            What::Here => unreachable!("the menu of a cell has no button"),
        };
        div()
            .flex_none()
            .when(!shown, |this| {
                this.invisible().group_hover(group, |this| this.visible())
            })
            .child(
                Button::new(SharedString::from(id))
                    .ghost()
                    .xsmall()
                    .for_fingers(cx)
                    .tab_stop(false)
                    .icon(Icon::new(icon).text_color(cx.hush().faint))
                    .accessibility_label(label)
                    .tooltip(label)
                    .dropdown_menu(self.menu(what, cx)),
            )
    }

    fn cell(
        &mut self,
        at: At,
        width: f32,
        focused: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let words = self.field(at, window, cx);
        let At { row, column } = at;
        let align = self.grid.align(column);
        let aside = matches!(align, Align::Center | Align::Right);
        let extent = aside.then(|| self.extent(at, window, cx));
        let last = self.last();
        let (header, line) = (row == 0, cx.hush().rim);
        let radius = px(10.);
        let group = SharedString::from(format!("column-{column}"));
        let menu = (header && !self.reading).then(|| {
            let shown = focused && self.here.column == column;
            let handle = self.handle(What::Column(column), group.clone(), shown, cx);
            // Out of the way of words in the middle.
            div()
                .flex_none()
                .when(align == Align::Center, |this| this.absolute().right(px(4.)))
                .child(handle)
        });
        div()
            .id(SharedString::from(format!("cell-{row}-{column}")))
            .test_support()
            .role(if header {
                Role::ColumnHeader
            } else {
                Role::Cell
            })
            .aria_row_index(row + 1)
            .aria_column_index(column + 1)
            .when(header, |this| this.group(group))
            .relative()
            .flex()
            .when(align == Align::Right, |this| this.flex_row_reverse())
            .items_start()
            .flex_basis(rems(width))
            .flex_grow(width)
            .flex_shrink_0()
            .min_w_0()
            .min_h(rems(LOW))
            .for_fingers(cx)
            .px(BLANK)
            .py(px(6.))
            .cursor_text()
            .border_color(line)
            .border_r_1()
            .border_b_1()
            .when(column == 0, |this| this.border_l_1())
            .when(header, |this| {
                this.border_t_1().bg(cx.hush().wash).font_semibold()
            })
            .when(header && column == 0, |this| this.rounded_tl(radius))
            .when(header && column == last.column, |this| {
                this.rounded_tr(radius)
            })
            .when(row == last.row && column == 0, |this| {
                this.rounded_bl(radius)
            })
            .when(at == last, |this| this.rounded_br(radius))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, window, cx| {
                    let field = this.field(at, window, cx).focus_handle(cx);
                    if !this.reading && !field.contains_focused(window, cx) {
                        this.go(at, End::End, window, cx);
                        window.prevent_default(); // or the page behind takes the focus
                    }
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, _, _, _| this.here = at),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .when(align == Align::Center, |this| this.justify_center())
                    .when(align == Align::Right, |this| this.justify_end())
                    .child(
                        div()
                            .map(|this| match extent {
                                Some(extent) => this.w(extent).max_w_full().mr(-BLANK),
                                None => this.w_full(),
                            })
                            // The words have the system's menu, with what can be pasted.
                            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                            .child(words),
                    ),
            )
            .children(menu)
            .when(focused && self.here == at, |this| {
                this.child(
                    div()
                        .absolute()
                        .inset(px(-1.))
                        .border_2()
                        .border_color(cx.theme().ring),
                )
            })
    }

    fn row(
        &mut self,
        row: usize,
        widths: &[f32],
        focused: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let group = SharedString::from(format!("row-{row}"));
        let gutter = (!self.reading).then(|| {
            let shown = focused && self.here.row == row;
            h_flex()
                .flex_none()
                .w(rems(GUTTER))
                .justify_center()
                .child(self.handle(What::Row(row), group.clone(), shown, cx))
        });
        let cells: Vec<_> = widths
            .iter()
            .enumerate()
            .map(|(column, width)| self.cell(At { row, column }, *width, focused, window, cx))
            .collect();
        let table = cx.weak_entity();
        div()
            .on_prepaint(move |bounds, _, cx| {
                let _ = table.update(cx, |table, _| {
                    if let Some(height) = table.heights.get_mut(row) {
                        *height = Some(bounds.size.height);
                    }
                });
            })
            .id(group.clone())
            .role(Role::Row)
            .aria_row_index(row + 1)
            .group(group)
            .flex()
            .items_stretch()
            .children(gutter)
            .children(cells)
    }

    fn add(
        &self,
        id: &'static str,
        label: &'static str,
        action: &dyn Action,
        cx: &mut Context<Self>,
    ) -> Button {
        let row = id == "add-row";
        Button::new(id)
            .ghost()
            .xsmall()
            .for_fingers(cx)
            .tab_stop(false)
            .icon(Icon::new(IconName::Plus).text_color(cx.hush().faint))
            .accessibility_label(label)
            .tooltip_with_action(label, action, Some(CONTEXT))
            .on_click(cx.listener(move |this, _, window, cx| {
                let change = match row {
                    true => Change::InsertRow(this.grid.rows()),
                    false => Change::InsertColumn(this.grid.columns()),
                };
                this.change(change, window, cx);
            }))
    }
}

#[derive(Clone, Copy)]
enum What {
    Row(usize),
    Column(usize),
    Here,
}

impl Render for Table {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focused = !self.reading && self.is_focused(window, cx);
        let widths = self.widths(window, cx);
        let (rows, columns) = (self.grid.rows(), self.grid.columns());
        self.drawn = self.near(window, cx);
        let mut lines = Vec::new();
        let mut skipped = px(0.);
        for row in 0..rows {
            // The caret needs its field wherever it is.
            if self.drawn.contains(&row) || self.here.row == row {
                let gap = std::mem::take(&mut skipped);
                lines.push(div().flex_none().h(gap).into_any_element());
                lines.push(
                    self.row(row, &widths, focused, window, cx)
                        .into_any_element(),
                );
            } else {
                skipped += self.height(row, window, cx);
            }
        }
        lines.push(div().flex_none().h(skipped).into_any_element());
        let table = cx.weak_entity();
        let total = widths.iter().sum::<f32>() + self.gutter();
        let mut across = div()
            .id("table-across")
            .test_support()
            .flex_1()
            .min_w_0()
            .overflow_x_scroll()
            .track_scroll(&self.across)
            .child(v_flex().min_w_full().w(rems(total)).children(lines));
        // The page scrolls up and down.
        across.style().restrict_scroll_to_axis = Some(true);
        let table = div()
            .id("page-table")
            .test_support()
            .role(Role::Table)
            .aria_label(format!("Table, {columns} by {rows}"))
            .aria_row_count(rows)
            .aria_column_count(columns)
            .key_context(CONTEXT)
            .on_prepaint(move |bounds, window, cx| {
                let moved = table.update(cx, |table, cx| {
                    table.top = bounds.top();
                    table.near(window, cx) != table.drawn
                });
                if moved.unwrap_or(false) {
                    let table = table.clone();
                    // What is notified while drawing is not drawn again.
                    window.defer(cx, move |_, cx| {
                        let _ = table.update(cx, |_, cx| cx.notify());
                    });
                }
            })
            .relative()
            .w_full()
            .child(
                div()
                    .flex()
                    .items_stretch()
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .child(across)
                            .child(Scrollbar::horizontal(&self.across)),
                    )
                    .when(!self.reading, |this| {
                        let add = self.add("add-column", "Add a column", &ColumnAfter, cx);
                        this.child(add.h_full())
                    }),
            );
        if self.reading {
            return table.into_any_element();
        }
        table
            .capture_action(cx.listener(Self::paste))
            .on_action(cx.listener(|this, _: &RowAbove, window, cx| {
                // Nothing goes above the header.
                this.change(Change::InsertRow(this.here.row.max(1)), window, cx);
            }))
            .on_action(cx.listener(|this, _: &RowBelow, window, cx| {
                this.change(Change::InsertRow(this.here.row + 1), window, cx);
            }))
            .on_action(cx.listener(|this, _: &ColumnBefore, window, cx| {
                this.change(Change::InsertColumn(this.here.column), window, cx);
            }))
            .on_action(cx.listener(|this, _: &ColumnAfter, window, cx| {
                this.change(Change::InsertColumn(this.here.column + 1), window, cx);
            }))
            .on_action(cx.listener(|this, _: &DeleteRow, window, cx| {
                this.change(Change::DeleteRow(this.here.row), window, cx);
            }))
            .on_action(cx.listener(|this, _: &DeleteColumn, window, cx| {
                this.change(Change::DeleteColumn(this.here.column), window, cx);
            }))
            .child(
                div()
                    .pl(rems(GUTTER))
                    .child(self.add("add-row", "Add a row", &RowBelow, cx).w_full()),
            )
            .context_menu(self.menu(What::Here, cx))
            .into_any_element()
    }
}
