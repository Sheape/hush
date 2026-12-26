//! The page of a thread: Markdown the user and the agents work on. The user writes on it
//! and asks an agent about a passage; what the agent suggests is put in only when the user
//! says so. The daemon keeps the page and its revisions.

mod block_editor;
mod block_layout;
mod document;
#[cfg(test)]
mod document_tests;
mod embedded_block;
mod history;
mod inline;
mod link;
mod media;
mod menu;
mod merge;
mod notes;
mod passage;
mod rich_text;
mod save;
mod sharing;
mod source_map;
mod table;
#[cfg(test)]
mod tests;
mod transfer;
mod undo;
mod view;
mod word_diff;

use super::Focused;
use crate::{
    bind,
    composer::{Composer, Quote, RoomChanged},
    fleet::{Changed, FleetExt as _, Topic, Watching},
    nav::{self, Route},
    toast,
};
use block_editor::{Item, To};
use document::{BlockId, Doc};
use gpui_kit::{component::ActiveTheme as _, *};
use history::History;
use hush_core::ids::ThreadId;
use hush_protocol::page::Page;
use link::Link;
use media::Adding;
use menu::Menu;
use notes::Note;
use passage::Passage;
pub(super) use passage::asked;
use rich_text::RichText;
use save::{Save, SyncState, Unsaved};
use source_map::Map;
use std::{
    collections::{HashMap, HashSet, VecDeque},
    ops::Range,
};
use undo::Past;
use word_diff::Words;

actions!(
    thread_page,
    [
        SavePage,
        AskAboutPassage,
        PlainText,
        Heading,
        Subheading,
        SmallHeading,
        Bold,
        Italic,
        Strike,
        Code,
        LinkWords,
        List,
        Numbers,
        Checklist,
        MoveBlockUp,
        MoveBlockDown,
        Duplicate,
        MoveIn,
        MoveOut,
        ReadPage,
        ShowHistory,
        ClosePanel,
    ]
);

const CONTEXT: &str = "ThreadPage";

pub(super) fn init(cx: &mut App) {
    use gpui_kit::component::input::{MoveToEnd, MoveToStart, Redo, SelectToEnd, SelectToStart};

    table::init(cx);
    // The fields have keys of their own for some of these.
    for context in [CONTEXT, "ThreadPage > Input"] {
        bind("secondary-s", SavePage, Some(context), cx);
        bind("secondary-enter", AskAboutPassage, Some(context), cx);
        bind("secondary-b", Bold, Some(context), cx);
        bind("secondary-i", Italic, Some(context), cx);
        bind("secondary-shift-x", Strike, Some(context), cx);
        bind("secondary-shift-e", Code, Some(context), cx);
        bind("secondary-k", LinkWords, Some(context), cx);
        bind("secondary-shift-0", PlainText, Some(context), cx);
        bind("secondary-shift-1", Heading, Some(context), cx);
        bind("secondary-shift-2", Subheading, Some(context), cx);
        bind("secondary-shift-3", SmallHeading, Some(context), cx);
        bind("secondary-shift-7", Numbers, Some(context), cx);
        bind("secondary-shift-8", List, Some(context), cx);
        bind("secondary-shift-9", Checklist, Some(context), cx);
        bind("alt-shift-up", MoveBlockUp, Some(context), cx);
        bind("alt-shift-down", MoveBlockDown, Some(context), cx);
        bind("secondary-d", Duplicate, Some(context), cx);
        bind("secondary-shift-r", ReadPage, Some(context), cx);
        bind("secondary-shift-h", ShowHistory, Some(context), cx);
    }
    bind("escape", ClosePanel, Some(CONTEXT), cx);
    let blocks = Some("PageBlocks");
    bind("tab", MoveIn, blocks, cx);
    bind("shift-tab", MoveOut, blocks, cx);
    bind("secondary-shift-up", SelectToStart, blocks, cx);
    bind("secondary-shift-down", SelectToEnd, blocks, cx);
    if cfg!(not(target_os = "macos")) {
        let field = Some("ThreadPage > Input");
        bind("ctrl-up", MoveToStart, field, cx);
        bind("ctrl-down", MoveToEnd, field, cx);
        bind("ctrl-shift-z", Redo, field, cx);
        bind("ctrl-home", MoveToStart, blocks, cx);
        bind("ctrl-end", MoveToEnd, blocks, cx);
        bind("ctrl-shift-home", SelectToStart, blocks, cx);
        bind("ctrl-shift-end", SelectToEnd, blocks, cx);
    }
}

/// What the list draws.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Row {
    Block(BlockId),
    Adding(EntityId),
    /// What can be scrolled out from under the composer, to go on writing in.
    End,
}

/// Files on their way, below the block they were added to.
struct Waiting {
    adding: Entity<Adding>,
    after: Option<BlockId>,
    _events: Subscription,
}

/// Whole blocks that are selected, from the one it began with.
#[derive(Debug, Clone, Copy)]
struct Chosen {
    from: BlockId,
    to: BlockId,
}

#[derive(Debug, Clone, Copy)]
struct Dragged {
    from: BlockId,
    to: BlockId,
}

pub(super) struct ThreadPage {
    thread: ThreadId,
    focused: Entity<Focused>,
    composer: Entity<Composer>,
    focus: FocusHandle,
    stage: Stage,

    doc: Doc,
    /// The page as Markdown.
    text: SharedString,
    items: HashMap<BlockId, Item>,
    /// Since the last frame began.
    drawn: HashSet<BlockId>,
    adding: Vec<Waiting>,
    rows: Vec<Row>,
    list: ListState,
    pinned: Option<BlockId>,
    past: Past,

    /// The block with the caret, or that had it last, and the field in it.
    active: Option<BlockId>,
    field: Option<WeakEntity<RichText>>,
    caret: usize,
    composing: bool,
    chosen: Option<Chosen>,
    /// Has the keyboard while whole blocks are selected.
    hand: FocusHandle,
    /// Where the pointer went down.
    pressed: Option<BlockId>,
    /// Before which block something would be dropped.
    aim: Option<usize>,
    /// Bring the caret into view once it is known where it is.
    follow: bool,
    reveals: usize,
    menu: Option<Menu>,
    link: Option<Link>,
    touch_menu: Option<TouchMenu>,

    /// The revision the text started from, or was last saved as.
    page: Page,
    /// A newer one, saved elsewhere while there was unsaved text here.
    theirs: Option<Page>,
    /// The two beside each other, while the user looks at them.
    difference: Option<Vec<Words>>,
    comparing: Option<Task<()>>,
    unsaved: bool,
    /// The next text shown is one the user asked for, and can undo.
    asked_for: bool,
    /// To be saved in this order. The first is on its way while `saving`.
    queue: VecDeque<Save>,
    saving: Option<Task<()>>,
    reading: Option<Task<()>>,
    pause: Option<Task<()>>,
    sync: SyncState,
    problem: Option<SharedString>,
    /// Asks about the selection as soon as the text it is from is saved.
    asking: bool,
    notes: Vec<Note>,
    history: Option<History>,
    sharing: Option<Task<()>>,
    /// Shown to read, and not to write in.
    formatted: bool,
    /// The notes, in a window without room for them beside the text.
    notes_open: bool,
    area: Bounds<Pixels>,
    _watch: Watching,
    _subscriptions: Vec<Subscription>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TouchMenu {
    More,
    Sharing,
    Kind,
}

enum Stage {
    Loading,
    Failed(SharedString),
    Ready,
}

/// What has to outlive a view: threads are dropped once enough others were opened.
#[derive(Default)]
struct Held {
    unsaved: HashMap<ThreadId, Unsaved>,
    dismissed: HashSet<notes::Id>,
}
impl Global for Held {}

impl ThreadPage {
    pub(super) fn touch_back(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.menu.take().is_none()
            && self.dismiss_link(cx).is_none()
            && self.touch_menu.take().is_none()
            && self.history.take().is_none()
            && !std::mem::take(&mut self.notes_open)
        {
            return false;
        }
        window.focus(&self.focus, cx);
        cx.notify();
        true
    }

    pub(super) fn has_pending_files(&self) -> bool {
        !self.adding.is_empty()
    }

    pub(super) fn new(
        thread: ThreadId,
        focused: Entity<Focused>,
        composer: Entity<Composer>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let _subscriptions = vec![
            cx.subscribe(&composer, |this, _, _: &RoomChanged, cx| {
                this.follow = true;
                cx.notify();
            }),
            cx.observe(&focused, |_, _, cx| cx.notify()),
            cx.subscribe_in(&cx.daemons(), window, Self::changed),
            cx.observe_in(&nav::navigator(cx), window, |this, _, window, cx| {
                if nav::current(cx) == Route::Thread(this.thread) {
                    this.read(window, cx);
                }
            }),
            cx.observe_window_activation(window, |this, window, cx| {
                if window.is_window_active() {
                    this.read(window, cx);
                }
            }),
            cx.on_release(|this, cx| this.keep(false, cx).detach()),
            cx.on_app_quit(|this, cx| this.keep(true, cx)),
        ];
        let mut this = Self {
            thread,
            focused,
            composer,
            focus: cx.focus_handle(),
            stage: Stage::Loading,
            doc: Doc::read(""),
            text: SharedString::default(),
            items: HashMap::new(),
            drawn: HashSet::new(),
            adding: Vec::new(),
            rows: Vec::new(),
            list: ListState::new(0, ListAlignment::Top, px(400.)),
            pinned: None,
            past: Past::default(),
            active: None,
            field: None,
            caret: 0,
            composing: false,
            chosen: None,
            hand: cx.focus_handle(),
            pressed: None,
            aim: None,
            follow: false,
            reveals: 0,
            menu: None,
            link: None,
            touch_menu: None,
            page: Page::default(),
            theirs: None,
            difference: None,
            comparing: None,
            unsaved: false,
            asked_for: false,
            queue: VecDeque::new(),
            saving: None,
            reading: None,
            pause: None,
            sync: SyncState::default(),
            problem: None,
            asking: false,
            notes: Vec::new(),
            history: None,
            sharing: None,
            formatted: false,
            notes_open: false,
            area: Bounds::default(),
            _watch: cx.watch_thread(thread),
            _subscriptions,
        };
        if crate::ui::is_touch(cx) {
            this._subscriptions
                .push(cx.on_focus_out(&this.hand, window, |_, _, _, cx| cx.notify()));
        }
        this.refresh(window, cx);
        this.read(window, cx);
        this
    }

    fn is_ready(&self) -> bool {
        matches!(self.stage, Stage::Ready)
    }

    fn text(&self, _: &App) -> SharedString {
        self.text.clone()
    }

    /// An input method has not finished its word yet.
    fn is_composing(&self, cx: &App) -> bool {
        self.field()
            .is_some_and(|field| field.read(cx).is_composing(cx))
    }

    fn changed(
        &mut self,
        _: &Entity<crate::fleet::Daemons>,
        changed: &Changed,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let touches = |topic| changed.changes.touches(topic);
        if touches(Topic::Status) || (!self.is_ready() && touches(Topic::Threads)) {
            self.read(window, cx);
            self.save_next(window, cx);
            cx.notify();
        }
        if touches(Topic::Page(self.thread)) {
            self.read(window, cx);
        }
        if touches(Topic::Threads) {
            cx.notify(); // whether agents may edit
        }
        if touches(Topic::Transcript(self.thread)) || touches(Topic::Agents) {
            self.take_notes(cx);
        }
    }

    /// Everything that follows from the page being another.
    fn edited(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.text = self.doc.source().into();
        self.text_changed(window, cx);
    }

    fn text_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.unsaved = self.theirs.is_some() || self.text != self.page.markdown;
        self.difference = None;
        self.save_soon(window, cx);
        if self.refresh_notes(cx) || !self.notes.is_empty() || self.link.is_some() {
            self.mark(cx);
        }
        cx.notify();
    }

    /// Show another text. The caret and what is in view stay as well as they can.
    fn show(&mut self, text: impl Into<SharedString>, window: &mut Window, cx: &mut Context<Self>) {
        let text = text.into();
        if text != self.text {
            match std::mem::take(&mut self.asked_for) {
                true => self.hold(self.spot(cx)),
                false => self.heard(text.clone()),
            }
            let here = self.here();
            let writes = self.focus.contains_focused(window, cx) && !self.formatted;
            self.menu = None;
            self.dismiss_link(cx);
            self.doc.adopt(&text);
            self.text = text;
            self.refresh(window, cx);
            if writes && self.here().is_none() {
                let ix = here.unwrap_or(0).min(self.blocks() - 1);
                self.go(ix, To::End, window, cx);
            }
        }
        self.text_changed(window, cx);
    }

    /// Put other Markdown in the place of a part of the page.
    fn replace(
        &mut self,
        range: Range<usize>,
        new: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut text = self.text.to_string();
        text.replace_range(range, new);
        self.asked_for = true;
        self.show(text, window, cx);
        self.asked_for = false;
    }

    /// Give the page the keyboard, where it had it last.
    fn write(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.chosen_range().is_some() {
            return window.focus(&self.hand, cx);
        }
        if let Some(field) = self.field() {
            return field.update(cx, |field, cx| field.focus(window, cx));
        }
        let ix = self.here().unwrap_or(0);
        self.go(ix, To::Start, window, cx);
    }

    /// What is selected, in the Markdown of the page.
    fn selected(&self, cx: &App) -> Option<Range<usize>> {
        let range = if let Some(range) = self.chosen_range() {
            self.doc.place(range.start).start..self.doc.place(range.end - 1).end
        } else {
            let ix = self.here()?;
            let field = self.field()?;
            let field = field.read(cx);
            let words = field.selection(cx);
            if words.is_empty() {
                return None;
            }
            match Map::new(&self.doc, ix) {
                Some(map) => map.source(&field.rich().text, words)?,
                None => self.doc.place(ix),
            }
        };
        (!self.text.get(range.clone())?.trim().is_empty()).then_some(range)
    }

    /// The selection goes to the composer, which sends it with what the user asks.
    fn ask(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.asking = false;
        if !self.is_ready() {
            return;
        }
        if self.formatted {
            return toast::failed("Go back to writing to select a passage.", cx);
        }
        let Some(range) = self.selected(cx) else {
            return toast::failed("Select some text on the page first.", cx);
        };
        if self.theirs.is_some() {
            return toast::failed("Choose one of the two versions first.", cx);
        }
        if self.unsaved || !self.queue.is_empty() {
            self.save(window, cx);
            self.asking = !self.queue.is_empty() && self.problem.is_none();
            return;
        }
        let Some(passage) = Passage::new(self.page.revision, &self.text, range) else {
            return;
        };
        let quote = Quote {
            source: format!("The page, {}", passage.place()).into(),
            text: passage.text.trim().to_string().into(),
            prompt: passage.prompt(),
        };
        self.composer
            .update(cx, |composer, cx| composer.quote(quote, window, cx));
    }

    /// Bring a passage into view and select it.
    fn reveal(&mut self, range: Range<usize>, window: &mut Window, cx: &mut Context<Self>) {
        if self.formatted {
            self.turn_page(window, cx);
        }
        self.notes_open = false;
        let (first, last) = {
            let mut blocks = self
                .doc
                .positions()
                .enumerate()
                .take_while(|(_, place)| place.start < range.end)
                .filter_map(|(ix, place)| (place.end > range.start).then_some(ix));
            let Some(first) = blocks.next() else {
                return;
            };
            (first, blocks.last().unwrap_or(first))
        };
        let map = Map::new(&self.doc, first).filter(|_| first == last);
        match map.and_then(|map| map.words(&range)) {
            Some(words) => self.go(first, To::Words(words), window, cx),
            None => self.choose(first, last, window, cx),
        }
    }

    fn close_panel(&mut self, _: &ClosePanel, window: &mut Window, cx: &mut Context<Self>) {
        if crate::ui::is_touch(cx) && self.touch_back(window, cx) {
            return;
        }
        if self.history.take().is_none() && !std::mem::take(&mut self.notes_open) {
            return cx.propagate();
        }
        self.take_focus(window, cx);
        cx.notify();
    }

    /// After something that had the focus went away.
    fn take_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.formatted {
            true => window.focus(&self.focus, cx),
            false => self.write(window, cx),
        }
    }

    /// From writing to reading, and back.
    fn turn_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_composing(cx) {
            return;
        }
        self.formatted = !self.formatted;
        self.menu = None;
        self.dismiss_link(cx);
        self.chosen = None;
        self.set_reading(self.formatted, cx);
        self.follow = true;
        self.take_focus(window, cx);
        cx.notify();
    }

    /// Colour the passages that agents were asked about.
    fn mark(&mut self, cx: &mut Context<Self>) {
        for item in self.items.values() {
            if let block_editor::View::Words(words) = &item.view {
                self.mark_block(item.index, words, cx);
            }
        }
    }

    fn mark_block(&self, ix: usize, words: &Entity<RichText>, cx: &mut Context<Self>) {
        let mut marks = Vec::new();
        if !self.notes.is_empty() {
            let place = self.doc.place(ix);
            let mut map = None;
            for note in &self.notes {
                let Some(range) = &note.range else { continue };
                if range.start >= place.end {
                    break;
                }
                if range.end > place.start {
                    let map = map.get_or_insert_with(|| Map::new(&self.doc, ix));
                    if let Some(words) = map.as_ref().and_then(|m| m.words(range)) {
                        marks.push((words, note.color(cx)));
                    }
                }
            }
        }
        if let Some(link) = self.link.as_ref().filter(|link| link.is_for(words)) {
            marks.push((link.words(), cx.theme().primary));
        }
        words.update(cx, |words, cx| words.set_notes(marks, cx));
    }
}
