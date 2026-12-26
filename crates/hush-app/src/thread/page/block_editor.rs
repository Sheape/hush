//! What the user does with blocks: write in them, split and join them, turn one into
//! another, move them, and put things from elsewhere between them.

use super::{
    Chosen, Row, ThreadPage, Waiting,
    document::{BlockId, Doc, Kind},
    embedded_block::{Part, PartEvent, Way},
    inline::{self, Mark, Rich},
    media::{self, Added, Adding, Media},
    rich_text::{End, Key, Look, RichEvent, RichText},
    source_map::Map,
    table::{self, Table},
    undo::Spot,
};
use gpui_kit::*;
use hush_protocol::page::MediaKind;
use std::ops::Range;

/// What draws a block.
#[derive(Clone)]
pub enum View {
    Words(Entity<RichText>),
    Table(Entity<Table>),
    Media(Entity<Media>),
    Divider,
}

pub struct Item {
    pub index: usize,
    pub view: View,
    _subscriptions: Vec<Subscription>,
}

/// Where the caret goes in a block.
#[derive(Debug, Clone)]
pub enum To {
    Start,
    End,
    Words(Range<usize>),
    /// On its way up or down, below or above `x`.
    Past(Way, Option<Pixels>),
}

fn look(kind: Kind) -> Look {
    match kind {
        Kind::Heading(level) => Look::Heading(level),
        Kind::Task(true) => Look::Done,
        Kind::Quote => Look::Quote,
        Kind::Code | Kind::Raw => Look::Code,
        _ => Look::Text,
    }
}

/// Views that are kept, so that scrolling back and forth does not make them again.
pub(super) const KEPT: usize = 120;

impl ThreadPage {
    /// Fields, tables and pictures far from what is on screen give up their memory.
    pub(super) fn let_go(&mut self) {
        if self.items.len() > KEPT.max(self.drawn.len() * 2) {
            self.items
                .retain(|id, _| self.active == Some(*id) || self.drawn.contains(id));
        }
    }

    pub(super) fn blocks(&self) -> usize {
        self.doc.blocks().len()
    }

    pub(super) fn id(&self, ix: usize) -> BlockId {
        self.doc.blocks()[ix].id
    }

    pub(super) fn kind(&self, ix: usize) -> Kind {
        self.doc.blocks()[ix].kind
    }

    /// The block with the caret, or that had it last.
    pub(super) fn here(&self) -> Option<usize> {
        self.block_index(self.active?)
    }

    pub(super) fn block_index(&self, id: BlockId) -> Option<usize> {
        self.items
            .get(&id)
            .map(|item| item.index)
            .or_else(|| self.doc.find(id))
    }

    pub(super) fn view(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) -> View {
        let block = &self.doc.blocks()[ix];
        let (id, kind) = (block.id, block.kind);
        if let Some(item) = self.items.get(&id) {
            return item.view.clone();
        }
        let body = block.body().text;
        let reading = self.formatted;
        let thread = self.thread;
        let (view, subscriptions) = match kind {
            Kind::Divider => (View::Divider, Vec::new()),
            Kind::Table => {
                let table = cx.new(|cx| Table::new(&body, window, cx));
                let events = self.follow_part(id, &table, reading, window, cx);
                (View::Table(table), vec![events])
            }
            Kind::Media => {
                let media = cx.new(|cx| Media::new(thread, &body, window, cx));
                let events = self.follow_part(id, &media, reading, window, cx);
                (View::Media(media), vec![events])
            }
            _ => {
                let words = cx.new(|cx| RichText::new(&body, look(kind), window, cx));
                let events =
                    cx.subscribe_in(&words, window, move |this, words, event, window, cx| {
                        this.words_event(id, words, event, window, cx);
                    });
                let looks = cx.observe_in(&words, window, move |this, words, window, cx| {
                    if this.active == Some(id) {
                        this.looked(&words, window, cx);
                    }
                });
                (View::Words(words), vec![events, looks])
            }
        };
        self.items.insert(
            id,
            Item {
                index: ix,
                view: view.clone(),
                _subscriptions: subscriptions,
            },
        );
        if let View::Words(words) = &view {
            self.mark_block(ix, words, cx);
        }
        view
    }

    fn follow_part<P: Part>(
        &self,
        id: BlockId,
        part: &Entity<P>,
        reading: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Subscription {
        part.update(cx, |part, cx| part.set_reading(reading, cx));
        cx.subscribe_in(part, window, move |this, part, event, window, cx| {
            let Some(ix) = this.block_index(id) else {
                return;
            };
            match event {
                PartEvent::Edited => {
                    let source = part.read(cx).markdown(cx);
                    if this.doc.blocks()[ix].body().text != source {
                        this.hold_typing(id, true, this.spot(cx), cx);
                        this.doc.set_source(ix, &source);
                        this.edited(window, cx);
                    }
                }
                PartEvent::Leave(way) => this.leave(ix, *way, None, window, cx),
                PartEvent::Below => this.write_below(ix, window, cx),
                PartEvent::Remove => this.remove(ix..ix + 1, window, cx),
                PartEvent::Field(field) => {
                    this.take_field(id, field.clone(), cx);
                }
            }
        })
    }

    /// Bring what is drawn in line with the page.
    pub(super) fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for waiting in &mut self.adding {
            waiting.after = waiting.after.filter(|id| self.doc.find(*id).is_some());
        }
        for (index, block) in self.doc.blocks().iter().enumerate() {
            if let Some(item) = self.items.get_mut(&block.id) {
                item.index = index;
            }
        }
        self.items.retain(|id, item| {
            let Some(block) = self
                .doc
                .blocks()
                .get(item.index)
                .filter(|block| block.id == *id)
            else {
                return false;
            };
            let body = || block.body().text;
            match &item.view {
                View::Words(words) if block.kind.has_words() => {
                    words.update(cx, |words, cx| {
                        if words.look() != look(block.kind) {
                            words.set_look(look(block.kind), cx);
                        }
                        words.set_markdown(&body(), window, cx);
                    });
                }
                View::Table(table) if block.kind == Kind::Table => {
                    update(table, &body(), window, cx)
                }
                View::Media(media) if block.kind == Kind::Media => {
                    update(media, &body(), window, cx)
                }
                View::Divider if block.kind == Kind::Divider => {}
                _ => return false,
            }
            true
        });
        if self.chosen_range().is_none() {
            self.chosen = None;
        }
        self.relist();
    }

    /// Tell the list which rows are other ones.
    pub(super) fn relist(&mut self) {
        let mut rows = Vec::with_capacity(self.blocks() + self.adding.len() + 1);
        let waiting = |after: Option<BlockId>| {
            let here = self
                .adding
                .iter()
                .filter(move |waiting| waiting.after == after);
            here.map(|waiting| Row::Adding(waiting.adding.entity_id()))
        };
        for block in self.doc.blocks() {
            rows.push(Row::Block(block.id));
            rows.extend(waiting(Some(block.id)));
        }
        rows.extend(waiting(None));
        rows.push(Row::End);
        let same = rows
            .iter()
            .zip(&self.rows)
            .take_while(|(a, b)| a == b)
            .count();
        let left = rows.len().min(self.rows.len()) - same;
        let ends = rows.iter().rev().zip(self.rows.iter().rev()).take(left);
        let ends = ends.take_while(|(a, b)| a == b).count();
        let new = &rows[same..rows.len() - ends];
        if !new.is_empty() || self.rows.len() != rows.len() {
            let handles = new.iter().map(|row| {
                matches!(row, Row::Block(id) if self.pinned == Some(*id)).then(|| self.hand.clone())
            });
            self.list
                .splice_focusable(same..self.rows.len() - ends, handles);
        }
        self.rows = rows;
    }

    pub(super) fn pin_caret(&mut self) {
        if self.pinned == self.active {
            return;
        }
        let top = self.list.logical_scroll_top();
        if let Some(row) = self.pinned.and_then(|id| self.row_of(id)) {
            self.list.splice(row..row + 1, 1);
        }
        self.pinned = self.active;
        if let Some(row) = self.active.and_then(|id| self.row_of(id)) {
            self.list
                .splice_focusable(row..row + 1, [Some(self.hand.clone())]);
        }
        if self.list.logical_scroll_top() != top {
            self.list.scroll_to(top);
        }
    }

    pub(super) fn row_of(&self, id: BlockId) -> Option<usize> {
        if self.adding.is_empty() {
            return self.block_index(id);
        }
        self.rows.iter().position(|row| *row == Row::Block(id))
    }

    /// Do something to the page that can be undone.
    pub(super) fn change<R>(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut Doc) -> R,
    ) -> R {
        self.hold(self.spot(cx));
        let result = change(&mut self.doc);
        self.refresh(window, cx);
        self.edited(window, cx);
        result
    }

    pub(super) fn is_writing(&self, cx: &App) -> bool {
        self.is_ready() && !self.formatted && !self.is_composing(cx)
    }

    // Where the user is.

    fn take_field(&mut self, id: BlockId, field: WeakEntity<RichText>, cx: &mut Context<Self>) {
        let last = self.field.replace(field.clone());
        if let Some(last) = last
            .filter(|last| *last != field)
            .and_then(|last| last.upgrade())
        {
            last.update(cx, |last, cx| {
                let caret = last.caret(cx);
                last.select(caret..caret, cx);
            });
        }
        if self.active != Some(id) {
            self.menu = None;
        }
        self.active = Some(id);
        self.chosen = None;
        self.follow = true;
        cx.notify();
    }

    /// The caret or what is selected is another.
    fn looked(&mut self, words: &Entity<RichText>, window: &mut Window, cx: &mut Context<Self>) {
        let composing = words.read(cx).is_composing(cx);
        if std::mem::replace(&mut self.composing, composing) && !composing {
            self.save_soon(window, cx);
        }
        let caret = words.read(cx).caret(cx);
        if self.caret != caret {
            self.caret = caret;
            self.follow = true;
        }
        self.search(cx);
        cx.notify();
    }

    pub(super) fn field(&self) -> Option<Entity<RichText>> {
        self.field.as_ref()?.upgrade()
    }

    /// The words of the block with the caret, if it is not a part that edits itself.
    fn words(&self, ix: usize) -> Option<Entity<RichText>> {
        match &self.items.get(&self.id(ix))?.view {
            View::Words(words) => Some(words.clone()),
            _ => None,
        }
    }

    pub(super) fn spot(&self, cx: &App) -> Spot {
        if let Some(range) = self.chosen_range() {
            return Spot::Blocks(range.start, range.end);
        }
        let Some(ix) = self.here() else {
            return Spot::Nowhere;
        };
        match self.words(ix) {
            Some(words) => Spot::Words(ix, words.read(cx).selection(cx)),
            None => Spot::Words(ix, 0..0),
        }
    }

    pub(super) fn go_to(&mut self, spot: Spot, window: &mut Window, cx: &mut Context<Self>) {
        let last = self.blocks() - 1;
        match spot {
            Spot::Nowhere if self.here().is_none() => self.go(0, To::Start, window, cx),
            Spot::Nowhere => {}
            Spot::Blocks(start, end) => {
                self.choose(start.min(last), (end - 1).min(last), window, cx);
            }
            Spot::Words(ix, range) => self.go(ix.min(last), To::Words(range), window, cx),
        }
    }

    /// What is not drawn in the next frame does not get the keyboard.
    fn bring_near(&self, id: BlockId) {
        let Some(row) = self.row_of(id) else {
            return;
        };
        let window = self.list.viewport_bounds();
        let is_in = |bounds: Bounds<Pixels>| {
            bounds.top() < window.bottom() && bounds.bottom() > window.top()
        };
        let above = || self.list.bounds_for_item(row.checked_sub(1)?);
        match self.list.bounds_for_item(row) {
            Some(bounds) if is_in(bounds) => {}
            Some(_) => self.list.scroll_to_reveal_item(row),
            // A new one comes right below the one that is there.
            None if above().is_some_and(|it| is_in(it) && it.bottom() < window.bottom()) => {}
            None => self.list.scroll_to(ListOffset {
                item_ix: row,
                offset_in_item: px(0.),
            }),
        }
    }

    /// Put the caret in a block. One without words is selected as a whole.
    pub(super) fn go(&mut self, ix: usize, to: To, window: &mut Window, cx: &mut Context<Self>) {
        let id = self.id(ix);
        let view = self.view(ix, window, cx);
        self.bring_near(id);
        self.chosen = None;
        self.active = Some(id);
        self.follow = true;
        let way = match to {
            To::Start | To::Past(Way::Down, _) => Way::Down,
            _ => Way::Up,
        };
        match view {
            View::Words(words) => {
                self.take_field(id, words.downgrade(), cx);
                words.update(cx, |words, cx| match to {
                    To::Start => words.focus_at(End::Start, window, cx),
                    To::End => words.focus_at(End::End, window, cx),
                    To::Words(range) => {
                        let text = &words.rich().text;
                        let at = |at: usize| text.floor_char_boundary(at);
                        let range = at(range.start)..at(range.end);
                        words.select(range, cx);
                        words.focus(window, cx);
                    }
                    To::Past(way, x) => {
                        let end = match way {
                            Way::Up => End::End,
                            Way::Down => End::Start,
                        };
                        match x {
                            Some(x) => words.focus_below(x, end, window, cx),
                            None => words.focus_at(end, window, cx),
                        }
                    }
                });
            }
            View::Table(table) => table.update(cx, |table, cx| table.enter(way, window, cx)),
            View::Media(media) => media.update(cx, |media, cx| media.enter(way, window, cx)),
            View::Divider => self.choose(ix, ix, window, cx),
        }
        cx.notify();
    }

    /// The caret goes on above or below a block.
    fn leave(
        &mut self,
        ix: usize,
        way: Way,
        x: Option<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut next = ix;
        loop {
            next = match way {
                Way::Up if next == 0 => return,
                Way::Up => next - 1,
                Way::Down => next + 1,
            };
            if next == self.blocks() {
                // There is always a way out of what is not plain text.
                if self.kind(ix) != Kind::Text {
                    self.write_below(next - 1, window, cx);
                }
                return;
            }
            if self.kind(next) != Kind::Divider {
                return self.go(next, To::Past(way, x), window, cx);
            }
        }
    }

    pub(super) fn write_below(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.change(window, cx, |doc| doc.insert(ix + 1, Kind::Text, 0, ""));
        self.go(ix + 1, To::Start, window, cx);
    }

    pub(super) fn go_to_end(&mut self, end: End, window: &mut Window, cx: &mut Context<Self>) {
        match end {
            End::Start => self.go(0, To::Start, window, cx),
            End::End => self.go(self.blocks() - 1, To::End, window, cx),
        }
    }

    // Writing.

    fn words_event(
        &mut self,
        id: BlockId,
        words: &Entity<RichText>,
        event: &RichEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(ix) = self.block_index(id) else {
            return;
        };
        match event {
            RichEvent::Focus => self.take_field(id, words.downgrade(), cx),
            RichEvent::Edited => {
                let field = words.read(cx);
                let typed = field.typed().map(str::to_string);
                let before = Spot::Words(ix, field.before());
                let markdown = field.markdown(cx);
                self.hold_typing(id, typed.is_some(), before, cx);
                self.doc.set_body(ix, &markdown);
                self.follow = true;
                self.edited(window, cx);
                if let Some(typed) = typed {
                    self.typed(ix, words, &typed, window, cx);
                }
            }
            RichEvent::Key(key) => self.key(ix, words, *key, window, cx),
        }
    }

    /// Signs at the start of a line that say what it is to be, as in Markdown.
    fn typed(
        &mut self,
        ix: usize,
        words: &Entity<RichText>,
        typed: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let kind = self.kind(ix);
        let caret = words.read(cx).caret(cx);
        let text = words.read(cx).rich().text.clone();
        if typed == "/" && kind.is_rich() {
            let before = text[..caret - 1].chars().last();
            if before.is_none_or(char::is_whitespace) {
                self.open_menu(self.id(ix), caret - 1, false, cx);
            }
            return;
        }
        self.search(cx);
        if kind == Kind::Text && typed == text && typed.chars().count() > 3 {
            return self.take_in(ix, &text, window, cx);
        }
        let start = &text[..caret];
        let turned = match (typed, start) {
            (" ", "# ") => Kind::Heading(1),
            (" ", "## ") => Kind::Heading(2),
            (" ", "### ") => Kind::Heading(3),
            (" ", "- " | "* " | "+ ") => Kind::Bullet,
            (" ", "1. " | "1) ") => Kind::Number,
            (" ", "[] " | "[ ] ") => Kind::Task(false),
            (" ", "[x] ") => Kind::Task(true),
            (" ", "> ") => Kind::Quote,
            ("`", "```") => Kind::Code,
            ("-", "---") if text == "---" => Kind::Divider,
            _ => return,
        };
        let from_list = kind.is_list() && matches!(turned, Kind::Task(_));
        if !(kind == Kind::Text || from_list || matches!(kind, Kind::Heading(_))) {
            return;
        }
        let rich = words.read(cx).rich();
        let rest = rich.part(caret..text.len());
        let body = body(&rest, turned);
        let depth = self.doc.blocks()[ix].depth;
        let last = ix + 1 == self.blocks();
        self.change(window, cx, |doc| {
            if turned != Kind::Divider {
                return doc.set_kind(ix, turned, &body);
            }
            doc.insert(ix, Kind::Divider, depth, "");
            match last {
                true => doc.set_body(ix + 1, ""),
                false => doc.remove(ix + 1..ix + 2),
            }
        });
        match turned {
            Kind::Divider => self.go(ix + 1, To::Start, window, cx),
            _ => self.go(ix, To::Start, window, cx),
        }
    }

    /// A line that came all at once, as from dictation, is read as Markdown.
    fn take_in(&mut self, ix: usize, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let line = Doc::read(text);
        let [block] = line.blocks() else {
            return;
        };
        if !block.kind.is_rich() || block.kind == Kind::Text {
            return;
        }
        let (kind, body) = (block.kind, block.body().text);
        self.change(window, cx, |doc| doc.set_kind(ix, kind, &body));
        self.go(ix, To::End, window, cx);
    }

    fn key(
        &mut self,
        ix: usize,
        words: &Entity<RichText>,
        key: Key,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let kind = self.kind(ix);
        let caret = |words: &RichText, cx: &App| {
            let at = words.caret(cx);
            words.bounds(&(at..at), cx).map(|caret| caret.left())
        };
        match key {
            Key::Enter => self.enter(ix, words, window, cx),
            Key::Up => {
                let x = caret(words.read(cx), cx);
                self.leave(ix, Way::Up, x, window, cx);
            }
            Key::Down => {
                let x = caret(words.read(cx), cx);
                self.leave(ix, Way::Down, x, window, cx);
            }
            Key::Left => self.leave(ix, Way::Up, None, window, cx),
            Key::Right if ix + 1 < self.blocks() => self.leave(ix, Way::Down, None, window, cx),
            Key::Right => {}
            Key::Tab | Key::BackTab => self.shift(ix..ix + 1, key == Key::Tab, window, cx),
            Key::Backspace if kind != Kind::Text && !(kind == Kind::Raw) => {
                self.turn(Kind::Text, window, cx)
            }
            Key::Backspace if self.doc.blocks()[ix].depth > 0 => {
                self.shift(ix..ix + 1, false, window, cx);
            }
            Key::Backspace if ix > 0 => self.join(ix - 1, window, cx),
            Key::Backspace => {}
        }
    }

    fn enter(
        &mut self,
        ix: usize,
        words: &Entity<RichText>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (kind, depth) = (self.kind(ix), self.doc.blocks()[ix].depth);
        let (text, selected) = {
            let words = words.read(cx);
            (words.rich().text.clone(), words.selection(cx))
        };
        if kind.is_verbatim() {
            return self.leave(ix, Way::Down, None, window, cx);
        }
        if text.is_empty() && kind != Kind::Text {
            return match depth {
                0 => self.turn(Kind::Text, window, cx),
                _ => self.shift(ix..ix + 1, false, window, cx),
            };
        }
        if kind == Kind::Quote {
            let end = selected == (text.len()..text.len());
            if !(end && text.ends_with('\n')) {
                let line = Rich::plain("\n");
                return words.update(cx, |words, cx| words.insert(line, window, cx));
            }
            let body = words.read(cx).rich().part(0..text.len() - 1).write();
            self.change(window, cx, |doc| {
                doc.set_body(ix, &body);
                doc.insert(ix + 1, Kind::Text, depth, "");
            });
            return self.go(ix + 1, To::Start, window, cx);
        }
        let next = match kind {
            Kind::Task(_) => Kind::Task(false),
            Kind::Heading(_) => Kind::Text,
            kind => kind,
        };
        if selected == (0..0) && !text.is_empty() {
            let above = if kind.is_list() { next } else { Kind::Text };
            self.change(window, cx, |doc| doc.insert(ix, above, depth, ""));
            return self.go(ix + 1, To::Start, window, cx);
        }
        let rich = words.read(cx).rich();
        let mine = rich.part(0..selected.start).write();
        let rest = rich.part(selected.end..text.len()).write();
        // What is in an item stays in it.
        let inner = self.doc.blocks().get(ix + 1).filter(|_| rest.is_empty());
        let inner = inner.filter(|b| b.depth > depth && b.kind.is_list());
        let inner = inner.map(|b| match b.kind {
            Kind::Task(_) => Kind::Task(false),
            kind => kind,
        });
        let (next, depth) = match inner {
            Some(kind) => (kind, depth + 1),
            None => (next, depth),
        };
        self.change(window, cx, |doc| {
            doc.set_body(ix, &mine);
            doc.insert(ix + 1, next, depth, &rest);
        });
        self.go(ix + 1, To::Start, window, cx);
    }

    /// Put the words of the next block at the end of this one.
    fn join(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(first), Some(second)) = (Map::new(&self.doc, ix), Map::new(&self.doc, ix + 1))
        else {
            // A picture is not deleted by one key too many.
            let part = match self.kind(ix).has_words() {
                true => ix + 1,
                false => ix,
            };
            let empty = self.doc.blocks()[ix + 1].source().is_empty();
            if part == ix && empty && ix + 2 < self.blocks() {
                self.change(window, cx, |doc| doc.remove(ix + 1..ix + 2));
            }
            return self.choose(part, part, window, cx);
        };
        let at = first.rich.text.len();
        if self.kind(ix) == Kind::Text && at == 0 {
            // The block that has the words stays what it is.
            self.change(window, cx, |doc| doc.remove(ix..ix + 1));
            return self.go(ix, To::Start, window, cx);
        }
        let (kind, from) = (self.kind(ix), self.kind(ix + 1));
        if kind.is_verbatim() != from.is_verbatim() && !second.rich.text.is_empty() {
            return self.go(ix, To::End, window, cx);
        }
        let mut rich = first.rich;
        rich.push(second.rich);
        let body = body(&rich, kind);
        self.change(window, cx, |doc| {
            doc.set_body(ix, &body);
            doc.remove(ix + 1..ix + 2);
        });
        self.go(ix, To::Words(at..at), window, cx);
    }

    /// Delete at the end of a block takes in the next one.
    pub(super) fn delete_ahead(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(ix) = self.here().filter(|ix| ix + 1 < self.blocks()) else {
            return false;
        };
        let Some(words) = self.words(ix).filter(|_| self.is_writing(cx)) else {
            return false;
        };
        let (end, selected) = {
            let words = words.read(cx);
            (words.rich().text.len(), words.selection(cx))
        };
        if selected != (end..end) || !words.focus_handle(cx).is_focused(window) {
            return false;
        }
        self.join(ix, window, cx);
        true
    }

    // Whole blocks.

    pub(super) fn chosen_range(&self) -> Option<Range<usize>> {
        let Chosen { from, to } = self.chosen?;
        let (from, to) = (self.block_index(from)?, self.block_index(to)?);
        Some(from.min(to)..from.max(to) + 1)
    }

    pub(super) fn choose(
        &mut self,
        from: usize,
        to: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(field) = self.field.take().and_then(|field| field.upgrade()) {
            field.update(cx, |field, cx| {
                let caret = field.caret(cx);
                field.select(caret..caret, cx);
            });
        }
        self.chosen = Some(Chosen {
            from: self.id(from),
            to: self.id(to),
        });
        self.active = Some(self.id(to));
        self.follow = true;
        window.focus(&self.hand, cx);
        cx.notify();
    }

    /// What is selected, or the block with the caret.
    fn meant(&self) -> Option<Range<usize>> {
        let here = self.here().map(|ix| ix..ix + 1);
        self.chosen_range().or(here)
    }

    pub(super) fn remove(
        &mut self,
        range: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.change(window, cx, |doc| doc.remove(range.clone()));
        let ix = range.start.min(self.blocks() - 1);
        let to = if ix < range.start { To::End } else { To::Start };
        self.go(ix, to, window, cx);
    }

    /// Turn blocks into others, or back into text if they are that already.
    pub(super) fn turn(&mut self, kind: Kind, window: &mut Window, cx: &mut Context<Self>) {
        let Some(range) = self.meant().filter(|_| self.is_writing(cx)) else {
            return;
        };
        let words: Vec<usize> = range.filter(|ix| self.kind(*ix).has_words()).collect();
        let same = |ix: &usize| match (self.kind(*ix), kind) {
            (Kind::Task(_), Kind::Task(_)) => true,
            (now, then) => now == then,
        };
        let kind = match !words.is_empty() && words.iter().all(same) {
            true => Kind::Text,
            false => kind,
        };
        let spot = self.spot(cx);
        self.change(window, cx, |doc| {
            for ix in words {
                if let Some(map) = Map::new(doc, ix) {
                    doc.set_kind(ix, kind, &body(&map.rich, kind));
                }
            }
        });
        self.go_to(spot, window, cx);
    }

    pub(super) fn shift(
        &mut self,
        range: Range<usize>,
        inwards: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut doc = self.doc.clone();
        if !doc.shift(range, inwards) {
            return;
        }
        let spot = self.spot(cx);
        self.change(window, cx, |now| *now = doc);
        self.go_to(spot, window, cx);
    }

    pub(super) fn shift_chosen(
        &mut self,
        inwards: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.chosen_range().filter(|_| self.is_writing(cx)) {
            Some(range) => self.shift(range, inwards, window, cx),
            None => cx.propagate(),
        }
    }

    /// Move what is selected over its neighbour.
    pub(super) fn nudge(&mut self, way: Way, window: &mut Window, cx: &mut Context<Self>) {
        let Some(range) = self.meant().filter(|_| self.is_writing(cx)) else {
            return;
        };
        let range = range.start..self.doc.family(range.end - 1).end.max(range.end);
        let depth = self.doc.blocks()[range.start].depth;
        let to = match way {
            Way::Up if range.start == 0 => return,
            Way::Up => {
                let above = (0..range.start).rev();
                let mut above = above.skip_while(|ix| self.doc.blocks()[*ix].depth > depth);
                above.next().unwrap_or(0)
            }
            Way::Down if range.end == self.blocks() => return,
            Way::Down => self.doc.family(range.end).end,
        };
        self.relocate(range, to, None, window, cx);
    }

    /// Move blocks between two others, as deep in a list as those are.
    pub(super) fn relocate(
        &mut self,
        range: Range<usize>,
        to: usize,
        depth: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if range.contains(&to) || to == range.end {
            return;
        }
        let spot = self.spot(cx);
        let start = range.start;
        let moved = self.change(window, cx, |doc| {
            let moved = doc.relocate(range, to);
            if let Some(depth) = depth {
                doc.set_depth(moved.clone(), depth);
            }
            moved
        });
        let spot = match spot {
            Spot::Words(_, words) => Spot::Words(moved.start, words),
            Spot::Blocks(from, to) => {
                let from = from + moved.start - start.min(from);
                Spot::Blocks(from.min(moved.start), (from + to - start).min(moved.end))
            }
            Spot::Nowhere => Spot::Nowhere,
        };
        let spot = match spot {
            Spot::Blocks(..) => Spot::Blocks(moved.start, moved.end),
            spot => spot,
        };
        self.go_to(spot, window, cx);
    }

    pub(super) fn duplicate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(range) = self.meant().filter(|_| self.is_writing(cx)) else {
            return;
        };
        let range = range.start..self.doc.family(range.end - 1).end.max(range.end);
        let blocks: Vec<_> = self.doc.blocks()[range.clone()].to_vec();
        let end = range.end;
        let count = blocks.len();
        self.change(window, cx, |doc| doc.insert_blocks(end, blocks));
        self.choose(end, end + count - 1, window, cx);
    }

    pub(super) fn copy_blocks(&mut self, cx: &mut Context<Self>) {
        if let Some(range) = self.meant() {
            let markdown = self.doc.part(range);
            cx.write_to_clipboard(ClipboardItem::new_string(markdown));
        }
    }

    // From elsewhere.

    /// Returns whether it was for the page and not only for the field with the caret.
    pub(super) fn paste(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(item) = cx.read_from_clipboard().filter(|_| self.is_writing(cx)) else {
            return false;
        };
        let Some(range) = self.meant() else {
            return false;
        };
        let chosen = self.chosen_range();
        let ix = range.end - 1;
        let words = self.words(ix).filter(|_| chosen.is_none());
        let in_words = words
            .as_ref()
            .is_some_and(|words| words.focus_handle(cx).is_focused(window));
        if chosen.is_none() && !in_words {
            return false; // a cell, or what a picture is called
        }
        if let Some(adding) = media::from_clipboard(&item, self.thread, cx) {
            self.wait_for(adding, ix, window, cx);
            return true;
        }
        let Some(text) = item.text() else {
            return false;
        };
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        if in_words && self.kind(ix).is_verbatim() {
            return false;
        }
        let pasted = Doc::read(text.trim_matches('\n'));
        let blocks = pasted.blocks();
        let plain = blocks.len() == 1 && blocks[0].kind == Kind::Text;
        if text.trim().is_empty() || (plain && chosen.is_none()) {
            return false;
        }
        let blocks = blocks.to_vec();
        let count = blocks.len();
        let Some(words) = words else {
            self.change(window, cx, |doc| {
                doc.insert_blocks(range.end, blocks);
                doc.remove(range.clone());
            });
            self.choose(range.start, range.start + count - 1, window, cx);
            return true;
        };
        let (mine, rest) = {
            let words = words.read(cx);
            let (rich, selected) = (words.rich(), words.selection(cx));
            let end = rich.text.len();
            (rich.part(0..selected.start), rich.part(selected.end..end))
        };
        let depth = self.doc.blocks()[ix].depth;
        // Its first words go on where the caret is, and what was after it goes on at the end.
        let (last, at) = self.change(window, cx, |doc| {
            doc.insert_blocks(ix + 1, blocks);
            let mut first = ix + 1;
            let mut last = ix + count;
            if mine.text.trim().is_empty() {
                doc.remove(ix..ix + 1);
                (first, last) = (first - 1, last - 1);
                doc.set_depth(first..last + 1, depth);
            } else if let Some(map) =
                Map::new(doc, first).filter(|_| doc.blocks()[first].kind == Kind::Text)
            {
                let mut joined = mine.clone();
                joined.push(map.rich);
                doc.set_body(ix, &joined.write());
                doc.remove(first..first + 1);
                last -= 1;
            } else {
                doc.set_body(ix, &mine.write());
            }
            let map = Map::new(doc, last).filter(|_| doc.blocks()[last].kind.is_rich());
            let at = map.as_ref().map_or(0, |map| map.rich.text.len());
            if !rest.text.is_empty() {
                match map {
                    Some(map) => {
                        let mut joined = map.rich;
                        joined.push(rest.clone());
                        doc.set_body(last, &joined.write());
                    }
                    None => {
                        doc.insert(last + 1, Kind::Text, 0, &rest.write());
                    }
                }
            }
            (last, at)
        });
        match self.kind(last).is_rich() {
            true => self.go(last, To::Words(at..at), window, cx),
            false => self.go(last, To::End, window, cx),
        }
        true
    }

    /// Files are put below this block once the machine has them.
    pub(super) fn wait_for(
        &mut self,
        adding: Entity<Adding>,
        ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = self.id(ix);
        let _events = cx.subscribe_in(&adding, window, |this, adding, event, window, cx| {
            let key = adding.entity_id();
            match event {
                Added::Lines(lines) => this.added(key, lines, window, cx),
                Added::Gone => {
                    this.adding
                        .retain(|waiting| waiting.adding.entity_id() != key);
                    this.relist();
                    cx.notify();
                }
            }
        });
        self.adding.push(Waiting {
            adding,
            after: Some(id),
            _events,
        });
        self.relist();
        cx.notify();
    }

    fn added(
        &mut self,
        key: EntityId,
        lines: &[String],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(at) = self.adding.iter().position(|w| w.adding.entity_id() == key) else {
            return;
        };
        let after = self.adding[at].after.and_then(|id| self.block_index(id));
        let after = after.unwrap_or(self.blocks() - 1);
        let source = lines.join("\n\n");
        let writes = self.focus.contains_focused(window, cx) && self.here() == Some(after);
        // An empty line the user added it from is what it was for.
        let empty = self.doc.blocks()[after].source().is_empty();
        let count = self.change(window, cx, |doc| {
            let count = doc.insert_source(after + 1, &source);
            if empty {
                doc.remove(after..after + 1);
            }
            count
        });
        let last = after + count - usize::from(empty);
        self.adding[at].after = Some(self.id(last));
        self.relist();
        if writes && empty {
            if last + 1 == self.blocks() {
                self.write_below(last, window, cx);
            } else {
                self.go(last + 1, To::Start, window, cx);
            }
        }
    }

    /// Put a new block where the menu was opened.
    pub(super) fn put_block(
        &mut self,
        ix: usize,
        kind: Kind,
        rest: Rich,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let depth = self.doc.blocks()[ix].depth;
        let empty = rest.text.trim().is_empty();
        let table = table::blank();
        let last = ix + 1 == self.blocks();
        let at = self.change(window, cx, |doc| {
            if empty && kind.has_words() {
                doc.set_kind(ix, kind, "");
                return ix;
            }
            doc.set_body(ix, &rest.write());
            let body = if kind == Kind::Table {
                table.as_str()
            } else {
                ""
            };
            doc.insert(ix + 1, kind, depth, body);
            // The caret has somewhere to go on.
            if !kind.has_words() && last {
                doc.insert(ix + 2, Kind::Text, 0, "");
            }
            if empty {
                doc.remove(ix..ix + 1);
            }
            ix + usize::from(!empty)
        });
        match kind {
            Kind::Divider => self.go(at + 1, To::Start, window, cx),
            _ => self.go(at, To::Start, window, cx),
        }
    }

    pub(super) fn put_files(
        &mut self,
        ix: usize,
        kind: Option<MediaKind>,
        rest: Rich,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.change(window, cx, |doc| doc.set_body(ix, &rest.write()));
        let adding = media::choose(kind, self.thread, window, cx);
        self.wait_for(adding, ix, window, cx);
        self.go(ix, To::End, window, cx);
    }

    // Looks.

    pub(super) fn format(&mut self, mark: Mark, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_writing(cx) {
            return;
        }
        let Some(range) = self.chosen_range() else {
            if let Some(field) = self.field() {
                field.update(cx, |field, cx| {
                    field.toggle(mark, window, cx);
                    field.focus(window, cx);
                });
            }
            return;
        };
        let maps = range.filter(|ix| self.kind(*ix).is_rich());
        let maps = maps.filter_map(|ix| Some((ix, Map::new(&self.doc, ix)?.rich)));
        let words: Vec<_> = maps.filter(|(_, rich)| !rich.text.is_empty()).collect();
        let on = !words
            .iter()
            .all(|(_, rich)| rich.has(&(0..rich.text.len()), &mark));
        self.change(window, cx, |doc| {
            for (ix, mut rich) in words {
                rich.set(0..rich.text.len(), mark.clone(), on);
                doc.set_body(ix, &rich.write());
            }
        });
    }
}

fn update<P: Part>(part: &Entity<P>, body: &str, window: &mut Window, cx: &mut App) {
    part.update(cx, |part, cx| {
        if part.markdown(cx) != body {
            part.set_markdown(body, window, cx);
        }
    });
}

/// Words as the Markdown of a block. In code they are only letters.
fn body(rich: &Rich, kind: Kind) -> String {
    match kind.is_verbatim() {
        true => rich.text.clone(),
        false => rich.write(),
    }
}

/// Words of a block that is not on screen, for a name of it.
pub(super) fn first_words(doc: &Doc, ix: usize) -> SharedString {
    let block = &doc.blocks()[ix];
    let text = match block.kind {
        Kind::Table => "Table".into(),
        Kind::Media => "File".into(),
        Kind::Divider => "Divider".into(),
        kind if kind.is_rich() => inline::read(&block.body().text).text,
        _ => block.body().text,
    };
    let text: String = text.chars().take(48).collect();
    match text.trim().is_empty() {
        true => "Empty line".into(),
        false => text.replace('\n', " ").into(),
    }
}
