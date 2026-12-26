//! The blocks as they are drawn, to write in and to read.

use super::{
    Dragged, MoveIn, MoveOut, Row, ThreadPage,
    block_editor::{To, View, first_words},
    document::{BlockId, Kind},
    embedded_block::{Part, Way},
    rich_text::{End, LINE_HEIGHT, Look, heading_size},
};
use crate::{
    fleet::FleetExt as _,
    theme::ActiveHush as _,
    thread::handoff::{Carried, Who, offer},
    toast,
    ui::{ForFingers as _, copy_button, is_touch, menu_item, open_link},
};
use gpui_kit::{
    assets::IconName,
    base::{
        Scrollbar,
        actions::{SelectDown, SelectUp},
    },
    component::{
        ActiveTheme as _, Icon, Sizable as _, Size,
        button::{Button, ButtonVariants as _},
        checkbox::Checkbox,
        h_flex,
        input::{
            Delete, Enter, Escape, IndentInline, MoveDown, MoveToEnd, MoveToStart, MoveUp, Paste,
            Redo, SelectAll, SelectToEnd, SelectToStart, Undo,
        },
        menu::DropdownMenu as _,
        text::{TextView, TextViewStyle},
        tooltip::Tooltip,
        v_flex,
    },
    prelude::*,
    *,
};
use std::{ops::Range, sync::Arc};

/// As wide as lines are good to read, with room for the handles.
const SHEET: Pixels = px(800.);
const GUTTER: Pixels = px(48.);
/// How far what is in a list is moved in.
const STEP: Pixels = px(26.);
/// Between the caret and what lies over the page.
const CLEAR: Pixels = px(12.);

const LANGUAGES: [&str; 18] = [
    "bash",
    "c",
    "cpp",
    "css",
    "diff",
    "go",
    "html",
    "java",
    "javascript",
    "json",
    "markdown",
    "python",
    "ruby",
    "rust",
    "sql",
    "toml",
    "typescript",
    "yaml",
];

impl ThreadPage {
    pub(super) fn sheet(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        match self.formatted {
            true => self.read_sheet(window, cx),
            false => self.write_sheet(cx),
        }
    }

    fn write_sheet(&mut self, cx: &mut Context<Self>) -> AnyElement {
        self.pin_caret();
        self.drawn.clear();
        let rows = list(
            self.list.clone(),
            cx.processor(|this, ix: usize, window, cx| this.row(ix, window, cx)),
        );
        // Only once it is drawn is it known where the caret is.
        let page = cx.weak_entity();
        let follow = canvas(
            |_, _, _| {},
            move |_, (), window, cx| {
                window.defer(cx, move |_, cx| {
                    let _ = page.update(cx, |page, cx| {
                        page.uncover_caret(cx);
                        page.let_go();
                    });
                });
            },
        );
        div()
            .id("page-blocks")
            .test_support()
            .role(Role::Document)
            .aria_label("The page")
            .size_full()
            .relative()
            .key_context("PageBlocks")
            .track_focus(&self.hand)
            .on_action(cx.listener(|this, _: &MoveIn, window, cx| {
                this.shift_chosen(true, window, cx);
            }))
            .on_action(cx.listener(|this, _: &MoveOut, window, cx| {
                this.shift_chosen(false, window, cx);
            }))
            .on_key_down(cx.listener(Self::blocks_key))
            .map(|this| self.keys(this, cx))
            .on_mouse_move(cx.listener(Self::select_across))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, _| this.pressed = None),
            )
            .on_drag_move(cx.listener(|this, event: &DragMoveEvent<Dragged>, _, cx| {
                this.aim(event.event.position, cx);
            }))
            .on_drag_move(
                cx.listener(|this, event: &DragMoveEvent<ExternalPaths>, _, cx| {
                    this.aim(event.event.position, cx);
                }),
            )
            .on_drop(cx.listener(|this, dragged: &Dragged, window, cx| {
                this.drop_blocks(*dragged, window, cx);
            }))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                this.drop_files(paths, window, cx);
            }))
            .child(rows.size_full().pt(px(6.)))
            .child(Scrollbar::vertical(&self.list))
            .child(follow.absolute())
            .into_any_element()
    }

    /// What the page does with keys before the field with the caret gets them.
    fn keys<E: InteractiveElement>(&self, this: E, cx: &mut Context<Self>) -> E {
        fn on<A: Action, E: InteractiveElement>(
            this: E,
            cx: &mut Context<ThreadPage>,
            does: impl Fn(&mut ThreadPage, &A, &mut Window, &mut Context<ThreadPage>) -> bool + 'static,
        ) -> E {
            this.capture_action(cx.listener(move |this, action: &A, window, cx| {
                if this.is_ready() && !this.formatted && does(this, action, window, cx) {
                    cx.stop_propagation();
                }
            }))
        }
        let this = on(this, cx, |this, _: &MoveUp, window, cx| {
            this.menu_key("up", window, cx)
        });
        let this = on(this, cx, |this, _: &MoveDown, window, cx| {
            this.menu_key("down", window, cx)
        });
        let this = on(this, cx, |this, _: &Enter, window, cx| {
            this.menu_key("enter", window, cx)
        });
        let this = on(this, cx, |this, _: &IndentInline, window, cx| {
            this.menu_key("tab", window, cx)
        });
        let this = on(this, cx, |this, _: &Escape, window, cx| {
            if this.menu_key("escape", window, cx) {
                return true;
            }
            let open = this.history.is_some() || this.notes_open || this.touch_menu.is_some();
            let Some(ix) = this.here().filter(|_| !open && this.is_writing(cx)) else {
                return false;
            };
            this.choose(ix, ix, window, cx);
            true
        });
        let this = on(this, cx, |this, _: &Undo, window, cx| {
            this.undo(true, window, cx);
            true
        });
        let this = on(this, cx, |this, _: &Redo, window, cx| {
            this.undo(false, window, cx);
            true
        });
        let this = on(this, cx, |this, _: &Paste, window, cx| {
            this.paste(window, cx)
        });
        let this = on(this, cx, |this, _: &Delete, window, cx| {
            this.delete_ahead(window, cx)
        });
        let this = on(this, cx, |this, _: &MoveToStart, window, cx| {
            this.go_to_end(End::Start, window, cx);
            true
        });
        let this = on(this, cx, |this, _: &MoveToEnd, window, cx| {
            this.go_to_end(End::End, window, cx);
            true
        });
        let this = on(this, cx, |this, _: &SelectToStart, window, cx| {
            this.extend(0, window, cx)
        });
        let this = on(this, cx, |this, _: &SelectToEnd, window, cx| {
            this.extend(this.blocks() - 1, window, cx)
        });
        let this = on(this, cx, |this, _: &SelectUp, window, cx| {
            this.extend_past(End::Start, window, cx)
        });
        let this = on(this, cx, |this, _: &SelectDown, window, cx| {
            this.extend_past(End::End, window, cx)
        });
        on(this, cx, |this, _: &SelectAll, window, cx| {
            let Some(field) = this.field() else {
                return false;
            };
            let field = field.read(cx);
            if field.selection(cx) != (0..field.rich().text.len()) {
                return false; // first all of the block, then all of the page
            }
            let last = this.blocks() - 1;
            this.choose(0, last, window, cx);
            true
        })
    }

    /// From the block with the caret to another one.
    fn extend(&mut self, to: usize, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let from = match self.chosen {
            Some(chosen) => self.block_index(chosen.from),
            None => self.here(),
        };
        let Some(from) = from.filter(|_| self.is_writing(cx)) else {
            return false;
        };
        self.choose(from, to, window, cx);
        true
    }

    fn extend_past(&mut self, end: End, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let (Some(here), Some(field)) = (self.here(), self.field()) else {
            return false;
        };
        if !self.is_writing(cx) || !field.read(cx).is_on_edge(end, cx) {
            return false;
        }
        let to = match end {
            End::Start => here.saturating_sub(1),
            End::End => (here + 1).min(self.blocks() - 1),
        };
        to != here && self.extend(to, window, cx)
    }

    /// Keys while whole blocks are selected.
    fn blocks_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let stroke = &event.keystroke;
        let keys = stroke.modifiers;
        let key = stroke.key.as_str();
        if cfg!(target_os = "linux")
            && keys == (Modifiers::control() | Modifiers::alt())
            && stroke.key_char.as_deref().is_none_or(|text| text == key)
            && !event.prefer_character_input
        {
            let kind = match key {
                "0" => Kind::Text,
                "1" => Kind::Heading(1),
                "2" => Kind::Heading(2),
                "3" => Kind::Heading(3),
                "7" => Kind::Number,
                "8" => Kind::Bullet,
                "9" => Kind::Task(false),
                _ => return,
            };
            self.turn(kind, window, cx);
            cx.stop_propagation();
            return;
        }
        let Some(Range { start, end }) = self.chosen_range() else {
            return;
        };
        if !self.hand.is_focused(window) || !self.is_ready() {
            return;
        }
        let (first, last) = (0, self.blocks() - 1);
        let chosen = self.chosen.map(|chosen| (chosen.from, chosen.to));
        let head = chosen
            .and_then(|(_, to)| self.block_index(to))
            .unwrap_or(start);
        let from = chosen
            .and_then(|(from, _)| self.block_index(from))
            .unwrap_or(start);
        cx.stop_propagation();
        if self.menu.is_some() {
            if self.menu_key(key, window, cx) {
                return;
            }
            match (key, &stroke.key_char) {
                ("backspace", _) => self.menu_letters(None, cx),
                (_, Some(letters)) if !keys.secondary(cx) => self.menu_letters(Some(letters), cx),
                _ => {}
            }
            return;
        }
        if keys.secondary(cx) {
            match key {
                "c" => self.copy_blocks(cx),
                "x" => {
                    self.copy_blocks(cx);
                    self.remove(start..end, window, cx);
                }
                "v" => {
                    self.paste(window, cx);
                }
                "a" => self.choose(first, last, window, cx),
                "z" => self.undo(!keys.shift, window, cx),
                "y" => self.undo(false, window, cx),
                "up" => self.go(first, To::Start, window, cx),
                "down" => self.go(last, To::End, window, cx),
                _ => cx.propagate(),
            }
            return;
        }
        match key {
            "backspace" | "delete" => self.remove(start..end, window, cx),
            "escape" => self.go(head, To::End, window, cx),
            "enter" if end - start == 1 && self.kind(start) != Kind::Divider => {
                self.go(start, To::End, window, cx);
            }
            "enter" => self.write_below(end - 1, window, cx),
            "up" if keys.shift => self.choose(from, head.saturating_sub(1), window, cx),
            "down" if keys.shift => self.choose(from, (head + 1).min(last), window, cx),
            "up" if start > 0 => self.go(start - 1, To::Past(Way::Up, None), window, cx),
            "down" if end <= last => self.go(end, To::Past(Way::Down, None), window, cx),
            "left" => self.go(start, To::Start, window, cx),
            "right" => self.go(end - 1, To::End, window, cx),
            _ => cx.propagate(),
        }
    }

    // The pointer.

    /// A selection that leaves its block takes whole blocks.
    fn select_across(
        &mut self,
        event: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(from) = self.pressed.and_then(|id| self.block_index(id)) else {
            return;
        };
        if !event.dragging() || cx.has_active_drag() {
            self.pressed = None;
            return;
        }
        let Some(to) = self.block_at(event.position) else {
            return;
        };
        if to != from || self.chosen.is_some() {
            let same = self.chosen_range() == Some(from.min(to)..from.max(to) + 1);
            if !same {
                self.choose(from, to, window, cx);
                self.follow = false;
            }
        }
    }

    fn block_at(&self, position: Point<Pixels>) -> Option<usize> {
        let mut blocks = self
            .rows
            .iter()
            .enumerate()
            .filter_map(|(row, what)| match what {
                Row::Block(id) => Some((self.list.bounds_for_item(row)?, *id)),
                _ => None,
            });
        let (_, id) = blocks.find(|(bounds, _)| position.y < bounds.bottom())?;
        self.block_index(id)
    }

    /// Between which blocks something would be dropped.
    fn aim(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let inside = self.area.contains(&position);
        let aim = inside.then(|| {
            let Some(ix) = self.block_at(position) else {
                return self.blocks();
            };
            let bounds = self
                .row_of(self.id(ix))
                .and_then(|row| self.list.bounds_for_item(row));
            ix + usize::from(bounds.is_some_and(|bounds| position.y > bounds.center().y))
        });
        let edge = px(36.);
        let end = self.area.bottom() - self.composer.read(cx).room();
        if inside && position.y < self.area.top() + edge {
            self.list.scroll_by(px(-14.));
        } else if inside && position.y > end - edge {
            self.list.scroll_by(px(14.));
        }
        if self.aim != aim {
            self.aim = aim;
        }
        cx.notify();
    }

    fn drop_blocks(&mut self, dragged: Dragged, window: &mut Window, cx: &mut Context<Self>) {
        let Some(to) = self.aim.take() else {
            return;
        };
        cx.notify();
        let (Some(from), Some(last)) =
            (self.block_index(dragged.from), self.block_index(dragged.to))
        else {
            return;
        };
        let blocks = self.doc.blocks();
        let depth = blocks.get(to).map_or(0, |block| block.depth);
        let end = self.doc.family(last).end.max(last + 1);
        self.relocate(from..end, to, Some(depth), window, cx);
    }

    /// Say what a drop of an agent on a line does.
    fn invite(&self, carried: &Carried, blank: bool, cx: &mut Context<Self>) {
        let words = match (&carried.who, blank) {
            (_, true) => SharedString::default(),
            (Who::Agent(id), _) => format!("Ask {} about this", self.who(Some(*id), cx)).into(),
            (Who::New(_), _) => "Give it a task about this".into(),
        };
        carried.says(words, cx);
    }

    /// An agent was dropped on a line. Nothing is sent before the user says so.
    fn hand_over(
        &mut self,
        id: BlockId,
        carried: &Carried,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(ix) = self.block_index(id).filter(|_| self.is_ready()) else {
            return;
        };
        let chosen = self.chosen_range().filter(|range| range.contains(&ix));
        let range = chosen.unwrap_or(ix..ix + 1);
        let lines = self.doc.part(range.clone());
        if lines.trim().is_empty() {
            return;
        }
        match &carried.who {
            Who::Agent(agent) => {
                let agent = Some(*agent);
                self.focused
                    .update(cx, |focused, cx| focused.select(agent, cx));
                self.choose(range.start, range.end - 1, window, cx);
                self.ask(window, cx);
            }
            Who::New(_) => {
                let handoff = {
                    let fleet = cx.fleet();
                    let Some(lead) = fleet.thread(self.thread).map(|thread| thread.lead) else {
                        return;
                    };
                    offer(&fleet, lead, &carried.who)
                };
                match handoff {
                    Ok(mut handoff) => {
                        handoff.about = Some(lines.trim().into());
                        let handoff = Some(handoff);
                        self.focused
                            .update(cx, |focused, cx| focused.hand_off(handoff, cx));
                    }
                    Err(why) => toast::failed(why, cx),
                }
            }
        }
    }

    fn drop_files(&mut self, paths: &ExternalPaths, window: &mut Window, cx: &mut Context<Self>) {
        let to = self.aim.take().unwrap_or(self.blocks());
        if !self.is_writing(cx) {
            return;
        }
        let ix = to.saturating_sub(1);
        let adding = super::media::from_files(paths.paths(), self.thread, cx);
        self.wait_for(adding, ix, window, cx);
    }

    /// Scroll the caret out from under what lies over the page.
    fn uncover_caret(&mut self, cx: &mut Context<Self>) {
        if !std::mem::take(&mut self.follow) {
            return;
        }
        let Some(row) = self.active.and_then(|id| self.row_of(id)) else {
            return;
        };
        let viewport = self.list.viewport_bounds();
        let Some(block) = self
            .list
            .bounds_for_item(row)
            .filter(|block| block.top() < viewport.bottom() && block.bottom() > viewport.top())
        else {
            self.list.scroll_to_reveal_item(row);
            if self.reveals < 3 {
                self.reveals += 1;
                self.follow = true;
            } else {
                self.reveals = 0;
            }
            return cx.notify();
        };
        self.reveals = 0;
        let caret = match self.chosen {
            Some(_) => Some(block),
            None => self.field().and_then(|field| {
                let field = field.read(cx);
                let at = field.caret(cx);
                field.bounds(&(at..at), cx)
            }),
        };
        let caret = caret.unwrap_or(block);
        let end = self.area.bottom() - self.composer.read(cx).room() - CLEAR;
        let (below, above) = (caret.bottom() - end, self.area.top() + px(4.) - caret.top());
        if below > px(0.) && caret.top() > self.area.top() + px(4.) {
            self.list.scroll_by(below);
            cx.notify();
        } else if above > px(0.) && self.chosen.is_none() {
            self.list.scroll_by(-above);
            cx.notify();
        }
    }

    // Blocks.

    fn row(&mut self, row: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let sheet = |child: AnyElement| {
            let column = div().w_full().max_w(SHEET).child(child);
            h_flex()
                .w_full()
                .items_start()
                .justify_center()
                .child(column)
                .into_any_element()
        };
        match self.rows.get(row).copied() {
            Some(Row::Block(id))
                if self
                    .doc
                    .blocks()
                    .get(row)
                    .is_some_and(|block| block.id == id) =>
            {
                sheet(self.block(row, window, cx))
            }
            Some(Row::Block(id)) => match self.block_index(id) {
                Some(ix) => sheet(self.block(ix, window, cx)),
                None => div().into_any_element(),
            },
            Some(Row::Adding(id)) => {
                let adding = self.adding.iter().find(|w| w.adding.entity_id() == id);
                let adding = adding.map(|waiting| waiting.adding.clone());
                sheet(
                    div()
                        .pl(self.gutter(cx))
                        .pr_3()
                        .py_2()
                        .children(adding)
                        .into_any_element(),
                )
            }
            Some(Row::End) => {
                let room = self.composer.read(cx).room() + px(24.);
                let drop = (self.aim == Some(self.blocks())).then(|| line_here(cx));
                div()
                    .id("page-end")
                    .test_support()
                    .relative()
                    .w_full()
                    .h(room.max(self.area.size.height * 0.4))
                    .children(drop)
                    .on_click(cx.listener(|this, _, window, cx| this.write_at_end(window, cx)))
                    .into_any_element()
            }
            None => div().into_any_element(),
        }
    }

    fn write_at_end(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let last = self.blocks() - 1;
        let block = &self.doc.blocks()[last];
        match block.kind == Kind::Text && block.source().is_empty() || !self.is_writing(cx) {
            true => self.go(last, To::End, window, cx),
            false => self.write_below(last, window, cx),
        }
    }

    fn gutter(&self, cx: &App) -> Pixels {
        if is_touch(cx) { px(44.) } else { GUTTER }
    }

    fn block(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let view = self.view(ix, window, cx);
        self.drawn.insert(self.id(ix));
        let block = &self.doc.blocks()[ix];
        let (id, kind, depth) = (block.id, block.kind, block.depth);
        let empty = block.source().is_empty();
        let blank = block.source().trim().is_empty();
        let active = self.active == Some(id) && self.focus.contains_focused(window, cx);
        let chosen = self.chosen_range().is_some_and(|range| range.contains(&ix));
        if let View::Words(words) = &view {
            let hint = match kind {
                Kind::Text if is_touch(cx) && (self.blocks() == 1 || active) => "Write here",
                Kind::Text if self.blocks() == 1 && !active => {
                    "Write here, or press / for headings, lists, tables and files"
                }
                Kind::Text if active => "Write, or press / to add something",
                Kind::Heading(1) => "Heading 1",
                Kind::Heading(2) => "Heading 2",
                Kind::Heading(_) => "Heading 3",
                Kind::Bullet | Kind::Number => "List",
                Kind::Task(_) => "To-do",
                Kind::Quote => "Quote",
                Kind::Code | Kind::Raw => "Code",
                _ => "",
            };
            let name = match kind {
                Kind::Heading(level) => SharedString::from(format!("Heading {level}")),
                Kind::Bullet => "List item".into(),
                Kind::Number => format!("Item {}", self.doc.number(ix)).into(),
                Kind::Task(true) => "To-do, done".into(),
                Kind::Task(false) => "To-do".into(),
                Kind::Quote => "Quote".into(),
                Kind::Code | Kind::Raw => "Code".into(),
                _ => "Text".into(),
            };
            words.update(cx, |words, cx| {
                words.set_placeholder(hint, window, cx);
                words.set_label(name);
            });
        }
        let (top, bottom) = match kind {
            Kind::Heading(_) if ix == 0 => (2., 4.),
            Kind::Heading(1) => (26., 5.),
            Kind::Heading(2) => (20., 4.),
            Kind::Heading(_) => (14., 3.),
            Kind::Bullet | Kind::Number | Kind::Task(_) => (2.5, 2.5),
            Kind::Code | Kind::Raw | Kind::Table | Kind::Media => (8., 8.),
            Kind::Divider => (4., 4.),
            Kind::Text | Kind::Quote => (5., 5.),
        };
        let content = match view {
            View::Words(words) => match kind {
                Kind::Code | Kind::Raw => self.code(ix, words.into_any_element(), cx),
                Kind::Quote => div()
                    .pl(px(12.))
                    .border_l_3()
                    .border_color(cx.theme().primary.opacity(0.55))
                    .child(words)
                    .into_any_element(),
                _ => words.into_any_element(),
            },
            View::Table(table) => table.into_any_element(),
            View::Media(media) => media.into_any_element(),
            View::Divider => div()
                .id("divider")
                .test_support()
                .role(Role::Splitter)
                .aria_label("Divider")
                .px_1()
                .py(px(12.))
                .child(div().w_full().h(px(1.)).bg(cx.theme().border))
                .on_click(cx.listener(move |this, _, window, cx| {
                    if let Some(ix) = this.block_index(id) {
                        this.choose(ix, ix, window, cx);
                    }
                }))
                .into_any_element(),
        };
        let look = match kind {
            Kind::Heading(level) => Look::Heading(level),
            _ => Look::Text,
        };
        // As high as the first line, so that signs and handles stand beside it.
        let line = window.rem_size() * look.size() * look.leading();
        let marker = self.marker(ix, line, cx);
        let handles = self.handles(ix, active, line, cx);
        let drop = (self.aim == Some(ix)).then(|| line_here(cx));
        let ring = cx.theme().primary.opacity(0.14);
        div()
            .id(("block", id as usize))
            .test_support()
            .rounded(px(10.))
            .when(!blank, |this| {
                this.drag_over::<Carried>(move |style, _, _, _| style.bg(ring))
            })
            .on_drag_move(
                cx.listener(move |this, event: &DragMoveEvent<Carried>, _, cx| {
                    if event.bounds.contains(&event.event.position) {
                        let carried = event.drag(cx).clone();
                        this.invite(&carried, blank, cx);
                    }
                }),
            )
            .on_drop(cx.listener(move |this, carried: &Carried, window, cx| {
                this.hand_over(id, carried, window, cx);
            }))
            .group("block")
            .relative()
            .w_full()
            .pt(px(top))
            .pb(px(bottom))
            .pl(self.gutter(cx) + STEP * depth as f32)
            .pr_3()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _, cx| {
                    this.pressed = Some(id);
                    if this.chosen.take().is_some() {
                        cx.notify();
                    }
                }),
            )
            .child(
                div()
                    .relative()
                    .flex()
                    .items_start()
                    .children(marker)
                    .child(div().flex_1().min_w_0().child(content))
                    .when(chosen, |this| {
                        let tint = cx.theme().primary.opacity(0.16);
                        let over = div().absolute().inset(px(-2.)).rounded(px(7.)).bg(tint);
                        this.child(over)
                    }),
            )
            .child(div().absolute().top(px(top)).left_0().child(handles))
            .children(drop)
            .when(empty, |this| this.aria_label("Empty line"))
            .into_any_element()
    }

    /// The sign of a list item.
    fn marker(&self, ix: usize, line: Pixels, cx: &mut Context<Self>) -> Option<AnyElement> {
        let block = &self.doc.blocks()[ix];
        let id = block.id;
        let quiet = cx.theme().muted_foreground;
        let place = h_flex()
            .flex_none()
            .w(STEP)
            .h(line)
            .justify_center()
            .text_color(quiet);
        Some(match block.kind {
            Kind::Bullet => {
                let dot = div().size(px(5.5)).rounded_full();
                let dot = match block.depth % 3 {
                    0 => dot.bg(quiet),
                    1 => dot.border_1().border_color(quiet),
                    _ => dot.rounded(px(1.)).bg(quiet),
                };
                place.child(dot).into_any_element()
            }
            Kind::Number => place
                .min_w(STEP)
                .w_auto()
                .px(px(3.))
                .child(format!("{}.", self.doc.number(ix)))
                .into_any_element(),
            Kind::Task(done) => {
                place
                    .for_fingers(cx)
                    .child(
                        Checkbox::new(("task", id as usize))
                            .checked(done)
                            .tab_stop(false)
                            .accessibility_label(first_words(&self.doc, ix))
                            .on_change(cx.listener(move |this, on: &bool, window, cx| {
                                if is_touch(cx) {
                                    cx.stop_propagation();
                                }
                                this.tick(id, *on, window, cx);
                            })),
                    )
                    .map(|place| match is_touch(cx) {
                        true => place
                            .id(("tick", id as usize))
                            .test_support()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.tick(id, !done, window, cx)
                            }))
                            .into_any_element(),
                        false => place.into_any_element(),
                    })
            }
            _ => return None,
        })
    }

    fn tick(&mut self, id: u64, done: bool, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(ix) = self.block_index(id).filter(|_| self.is_ready()) {
            self.change(window, cx, |doc| doc.set_done(ix, done));
        }
    }

    /// Beside the block under the pointer: add one below it, and take hold of it.
    fn handles(
        &self,
        ix: usize,
        active: bool,
        line: Pixels,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let id = self.id(ix);
        let touch = is_touch(cx);
        let wash = cx.hush().wash;
        let faint = cx.hush().faint;
        let part = |name: &'static str, icon: IconName, label: &'static str| {
            h_flex()
                .id((name, id as usize))
                .test_support()
                .role(Role::Button)
                .aria_label(label)
                .flex_none()
                .justify_center()
                .w(px(20.))
                .h(px(24.))
                .for_fingers(cx)
                .rounded(px(7.))
                .hover(move |this| this.bg(wash))
                .child(Icon::new(icon).size(px(15.)).text_color(faint))
                .tooltip(move |window, cx| Tooltip::new(label).build(window, cx))
        };
        let dragged = match self.chosen_range() {
            Some(range) if range.contains(&ix) => Dragged {
                from: self.id(range.start),
                to: self.id(range.end - 1),
            },
            _ => Dragged { from: id, to: id },
        };
        let name = first_words(&self.doc, ix);
        let grip = part(
            "grip",
            IconName::GripVertical,
            "Drag to move, click for more",
        )
        .cursor_grab()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_drag(dragged, move |_, _, _, cx| {
            let name = name.clone();
            cx.new(|_| Ghost { name })
        })
        .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
            let Some(ix) = this.block_index(id).filter(|_| this.is_writing(cx)) else {
                return;
            };
            let chosen = this.chosen_range().is_some_and(|range| range.contains(&ix));
            if !chosen {
                this.choose(ix, ix, window, cx);
            }
            this.open_block_menu(event.position() + point(px(8.), px(8.)), cx);
        }));
        let add = (!touch).then(|| {
            part("add", IconName::Plus, "Add something below")
                .cursor_pointer()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, _, window, cx| {
                    if let Some(ix) = this.block_index(id) {
                        this.add_below(ix, window, cx);
                    }
                }))
        });
        h_flex()
            .h(line)
            .w(if touch {
                self.gutter(cx)
            } else {
                self.gutter(cx) - px(4.)
            })
            .justify_end()
            .when(touch && !active, |this| this.invisible())
            .when(!touch, |this| {
                this.invisible().group_hover("block", |this| this.visible())
            })
            .children(add)
            .child(grip)
    }

    fn code(&self, ix: usize, words: AnyElement, cx: &mut Context<Self>) -> AnyElement {
        let block = &self.doc.blocks()[ix];
        let id = block.id;
        let raw = block.kind == Kind::Raw;
        let language = SharedString::from(block.language().to_string());
        let quiet = cx.theme().muted_foreground;
        let page = cx.weak_entity();
        let shown = match language.is_empty() {
            true => "Plain text".into(),
            false => language.clone(),
        };
        let name = match raw {
            true => div()
                .px_1()
                .child("Shown as it is written")
                .into_any_element(),
            false => Button::new("language")
                .ghost()
                .xsmall()
                .for_fingers(cx)
                .tab_stop(false)
                .label(shown)
                .dropdown_caret(true)
                .accessibility_label("Language")
                .dropdown_menu(move |menu, _, cx| {
                    let known = LANGUAGES.into_iter().map(SharedString::from);
                    let own = Some(language.clone());
                    let own =
                        own.filter(|own| !own.is_empty() && !LANGUAGES.contains(&own.as_ref()));
                    let all = [SharedString::default()]
                        .into_iter()
                        .chain(own)
                        .chain(known);
                    all.fold(menu.scrollable(true).max_h(px(320.)), |menu, name| {
                        let page = page.clone();
                        let label = match name.is_empty() {
                            true => "Plain text".into(),
                            false => name.clone(),
                        };
                        let item = menu_item(label, cx).checked(name == language);
                        menu.item(item.on_click(move |_, window, cx| {
                            let _ = page.update(cx, |page, cx| {
                                if let Some(ix) = page.doc.find(id) {
                                    page.change(window, cx, |doc| doc.set_language(ix, &name));
                                }
                            });
                        }))
                    })
                })
                .into_any_element(),
        };
        let words_in = block.body().text;
        v_flex()
            .w_full()
            .rounded(px(12.))
            .bg(cx.hush().wash)
            .child(
                h_flex()
                    .justify_between()
                    .px_2()
                    .pt(px(5.))
                    .text_xs()
                    .text_color(quiet)
                    .child(name)
                    .child(copy_button(("copy", id as usize), Size::XSmall, cx).value(words_in)),
            )
            .child(div().px_2().pb(px(9.)).child(words))
            .into_any_element()
    }

    // Reading.

    fn read_sheet(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        enum Section {
            Markdown(Range<usize>),
            Embed(usize),
        }
        let room = self.composer.read(cx).room();
        let mut sections = Vec::new();
        for (ix, source) in self.doc.positions().enumerate() {
            if matches!(self.kind(ix), Kind::Table | Kind::Media) {
                sections.push(Section::Embed(ix));
            } else if let Some(Section::Markdown(previous)) = sections.last_mut() {
                previous.end = source.end;
            } else {
                sections.push(Section::Markdown(source));
            }
        }
        let mut parts = Vec::with_capacity(sections.len());
        for section in sections {
            match section {
                Section::Markdown(source) => {
                    if !self.text[source.clone()].trim().is_empty() {
                        parts.push(self.passage_to_read(
                            parts.len(),
                            source,
                            window.rem_size(),
                            cx,
                        ));
                    }
                }
                Section::Embed(ix) => {
                    let part = match self.view(ix, window, cx) {
                        View::Table(table) => table.into_any_element(),
                        View::Media(media) => media.into_any_element(),
                        _ => div().into_any_element(),
                    };
                    let depth = self.doc.blocks()[ix].depth as f32;
                    let id = self.id(ix) as usize;
                    parts.push(
                        div()
                            .id(("part", id))
                            .pt_2()
                            .pb_5()
                            .pl(STEP * depth)
                            .child(part)
                            .into_any_element(),
                    );
                }
            }
        }
        div()
            .id("page-formatted")
            .test_support()
            .role(Role::Document)
            .aria_label("The page")
            .size_full()
            .overflow_y_scroll()
            .pb(room + px(24.))
            .child(
                h_flex().w_full().items_start().justify_center().child(
                    div()
                        .w_full()
                        .max_w(SHEET - GUTTER)
                        .px_3()
                        .text_size(rems(1.))
                        .line_height(relative(LINE_HEIGHT))
                        .map(|this| match parts.is_empty() {
                            true => this
                                .text_color(cx.theme().muted_foreground)
                                .child("Nothing is written here yet."),
                            false => this.children(parts),
                        }),
                ),
            )
            .into_any_element()
    }

    fn passage_to_read(
        &self,
        ix: usize,
        source: Range<usize>,
        rem: Pixels,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let style =
            TextViewStyle::default().heading_font_size(move |level, _| rem * heading_size(level));
        let page = cx.weak_entity();
        let start = source.start;
        let text = SharedString::from(self.text[source].to_string());
        TextView::markdown(("page-text", ix), text)
            .style(style)
            .selectable(true)
            // Agents write here too: nothing on the page may make the app fetch something.
            .image_source(|_| ImageSource::Custom(Arc::new(|_, _| None)))
            .on_link_click(|url, _, _, cx| open_link(url, cx))
            .link_tooltip(|url, window, cx| Tooltip::new(url.clone()).build(window, cx))
            .code_block_actions(|block, _, cx| {
                copy_button("copy", Size::XSmall, cx).value(block.code())
            })
            .on_task_toggle(move |task, window, cx| {
                let (marker, checked) = (task.marker_range(), task.checked());
                let _ = page.update(cx, |page, cx| {
                    page.tick_at(start + marker.start, checked, window, cx);
                });
            })
            .into_any_element()
    }

    fn tick_at(&mut self, at: usize, done: bool, window: &mut Window, cx: &mut Context<Self>) {
        let ix = self.doc.positions().position(|source| source.contains(&at));
        if let Some(ix) = ix.filter(|ix| matches!(self.kind(*ix), Kind::Task(_))) {
            self.tick(self.id(ix), done, window, cx);
        }
    }

    pub(super) fn set_reading(&mut self, reading: bool, cx: &mut Context<Self>) {
        for item in self.items.values() {
            match &item.view {
                View::Table(table) => table.update(cx, |it, cx| it.set_reading(reading, cx)),
                View::Media(media) => media.update(cx, |it, cx| it.set_reading(reading, cx)),
                _ => {}
            }
        }
    }
}

/// Where something would be dropped.
fn line_here(cx: &App) -> Div {
    div()
        .absolute()
        .top(px(-1.))
        .left(GUTTER)
        .right_3()
        .h(px(3.))
        .rounded_full()
        .bg(cx.theme().primary)
}

/// What the pointer drags along.
struct Ghost {
    name: SharedString,
}

impl Render for Ghost {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .max_w(px(280.))
            .px_3()
            .py(px(6.))
            .rounded(px(10.))
            .bg(cx.hush().card)
            .shadow_lg()
            .text_sm()
            .truncate()
            .child(self.name.clone())
    }
}
