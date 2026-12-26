//! What the agents of a thread said and did. Only the rows in view are laid out, and
//! growing text is appended to its parser rather than parsed again.

mod draw;
mod message_selection;
mod rows;
mod social;
mod tool;

pub use draw::copy;
pub use message_selection::init;

use super::{Focused, View, people::Busy};
use crate::{
    fleet::{self, Fleet, FleetExt as _, Topic, Watching},
    nav::{self, Route},
    probe,
    shell::chrome::{Glass as _, pressable},
    theme::ActiveHush as _,
    ui::{Empty, ForFingers as _, MascotKind, Mood, is_touch},
};
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Icon, Sizable as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        message_scroller::{MessageScroller, MessageScrollerState},
        text::TextViewState,
    },
    prelude::*,
    *,
};
use hush_core::{
    ids::{AgentId, ItemId, ThreadId},
    transcript::{Item, ItemBody},
};
use message_selection::Picked;
use rows::{Change, Key, Row, Unfolded, What};
use social::Replies;
use std::{collections::HashMap, time::Duration};
use tool::Details;

/// Texts longer than this take a moment to parse, so the result is kept.
const LONG_TEXT: usize = 4 << 10;
/// Finished texts whose parsed form is kept.
const TEXTS_KEPT: usize = 32;
/// Older items are fetched when the reader is this many rows from the oldest.
const NEAR_START: usize = 12;
/// How long something that was looked for stays marked.
const MARKED: Duration = Duration::from_secs(3);
/// How far what was looked for may reach into the gap above the composer.
const REACH: Pixels = px(10.);
/// Enough rows to fill any window.
const FULL: usize = 60;

/// The line below the last row, which says who is busy.
const END: f32 = 46.;

/// The reader asked to see one agent.
pub struct GoTo(pub AgentId);

pub struct Transcript {
    thread: ThreadId,
    focused: Entity<Focused>,
    /// Show only what concerns this agent.
    only: Option<AgentId>,
    participants: Vec<AgentId>,
    /// Leave out faces and names, for a lane that says above who it is.
    plain: bool,
    /// Show only the side conversation below this message.
    head: Option<ItemId>,
    /// Side conversations stand among the rest, where nothing can stand beside it.
    mixed: bool,
    /// By the message they are below.
    replies: HashMap<ItemId, Replies>,
    rows: Vec<Row>,
    unfolded: Unfolded,
    texts: HashMap<ItemId, Text>,
    /// Of unfolded tool calls.
    details: HashMap<ItemId, Details>,
    clock: u64,
    scroller: Entity<MessageScrollerState>,
    older: Older,
    /// The oldest item when the last page was asked for.
    nothing_before: Option<ItemId>,
    /// What was found, marked for a moment.
    found: Option<Found>,
    /// Where the rows were drawn last.
    area: Bounds<Pixels>,
    /// Chosen with the keys, to be copied.
    picked: Option<Picked>,
    /// Room kept for the composer when the end was last measured.
    covered: Pixels,
    /// Changed while it was not on screen.
    stale: bool,
    _watch: Watching,
    _subscriptions: [Subscription; 4],
}

impl EventEmitter<GoTo> for Transcript {}

/// Text with a parser of its own: still being written, or long.
struct Text {
    parsed: Entity<TextViewState>,
    /// Bytes handed to the parser.
    fed: usize,
    streaming: bool,
    /// When it was last on screen, by [`Transcript::clock`].
    seen: u64,
    _observe: Subscription,
}

struct Found {
    item: ItemId,
    /// Kept in view until the reader moves on.
    held: bool,
    _fade: Task<()>,
}

enum Older {
    Idle,
    Loading { _task: Task<()> },
    Failed(String),
}

impl Transcript {
    pub fn new(
        thread: ThreadId,
        focused: Entity<Focused>,
        lane: Option<AgentId>,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::build(thread, focused, lane, None, cx)
    }

    /// The side conversation below `head`.
    pub fn beside(
        thread: ThreadId,
        focused: Entity<Focused>,
        head: ItemId,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::build(thread, focused, None, Some(head), cx)
    }

    fn build(
        thread: ThreadId,
        focused: Entity<Focused>,
        lane: Option<AgentId>,
        head: Option<ItemId>,
        cx: &mut Context<Self>,
    ) -> Self {
        let scroller = cx.new(|cx| {
            // Rows count as this tall until they are measured.
            MessageScrollerState::new(0, cx).with_uniform_item_height(px(60.))
        });
        let mut this = Self {
            thread,
            only: match head {
                Some(_) => None,
                None => lane.or(focused.read(cx).agent),
            },
            participants: Vec::new(),
            plain: lane.is_some(),
            head,
            mixed: is_touch(cx),
            replies: HashMap::new(),
            rows: Vec::new(),
            unfolded: Unfolded::default(),
            texts: HashMap::new(),
            details: HashMap::new(),
            clock: 0,
            older: Older::Idle,
            nothing_before: None,
            found: None,
            area: Bounds::default(),
            picked: None,
            covered: focused.read(cx).room,
            stale: false,
            _watch: cx.watch_thread(thread),
            _subscriptions: [
                fleet::on_change([Topic::Transcript(thread)], cx, |this, _, cx| {
                    // Threads the user left keep running behind the one on screen.
                    let shown = this.focused.read(cx).view == View::Chat;
                    if shown && nav::current(cx) == Route::Thread(this.thread) {
                        this.sync(cx);
                    } else {
                        this.stale = true;
                    }
                }),
                // Names, faces, what delegated agents are doing, and calls that wait.
                fleet::on_change(
                    [Topic::Agents, Topic::Requests, Topic::Status],
                    cx,
                    |this, update, cx| {
                        if update.changes.touches(Topic::Agents)
                            || update.changes.touches(Topic::Status)
                        {
                            this.update_participants(cx);
                        }
                        cx.notify();
                    },
                ),
                cx.observe(&scroller, |_, _, cx| cx.notify()),
                cx.observe(&focused, |this, focused, cx| {
                    if !this.plain && this.head.is_none() {
                        let agent = focused.read(cx).agent;
                        this.show_only(agent, cx);
                    }
                    if this.covered != focused.read(cx).room {
                        this.covered = focused.read(cx).room;
                        this.measure_end(cx);
                        if let Some(found) = this.found.as_ref().filter(|found| found.held) {
                            this.bring(found.item, cx);
                        }
                    }
                    cx.notify();
                }),
            ],
            focused,
            scroller,
        };
        this.update_participants(cx);
        this.sync(cx);
        this
    }

    fn margin(&self) -> f32 {
        match (self.plain, self.head) {
            (true, _) => 24.,
            (_, Some(_)) => 14.,
            _ => 32.,
        }
    }

    /// Kept free below the last row, which the composer covers.
    fn room(&self, cx: &App) -> Pixels {
        match self.head {
            Some(_) => px(0.), // its composer stands below it
            None => self.focused.read(cx).room,
        }
    }

    fn measure_end(&self, cx: &mut Context<Self>) {
        let end = self.rows.len();
        if end > 0 {
            self.scroller.update(cx, |scroller, cx| {
                scroller.remeasure_items(end..end + 1, cx)
            });
        }
    }

    fn update_participants(&mut self, cx: &App) {
        if self.plain || self.head.is_some() {
            return;
        }
        self.participants.clear();
        self.participants
            .extend(cx.fleet().thread_agents(self.thread).map(|a| a.id));
    }

    fn busy<'a>(&self, fleet: &'a Fleet) -> Option<Busy<'a>> {
        let Some(head) = self.head else {
            let ids = if self.only.is_some() {
                self.only.as_slice()
            } else {
                &self.participants
            };
            return Busy::of(fleet, self.thread, ids);
        };
        let last = fleet.transcript(self.thread)?.items.last()?;
        (last.reply_to == Some(head))
            .then(|| Busy::of(fleet, self.thread, &[last.agent]))
            .flatten()
    }

    /// Show one agent, or everyone. Stays at the same moment of the conversation.
    fn show_only(&mut self, agent: Option<AgentId>, cx: &mut Context<Self>) {
        if self.only == agent {
            return;
        }
        self.only = agent;
        let top = {
            let scroller = self.scroller.read(cx);
            let top = scroller.logical_scroll_top().item_ix;
            scroller.is_scrolled_up().then_some(top)
        };
        let reading = top.and_then(|at| self.rows.get(at)).map(|row| row.key);
        self.rows.clear();
        self.sync(cx);
        if let Some(key) = reading {
            let at = self.rows.partition_point(|row| row.key < key);
            self.scroller
                .update(cx, |scroller, cx| scroller.scroll_to_item(at, cx));
        }
    }

    fn seek(&mut self, cx: &mut Context<Self>) {
        let Some(wanted) = self
            .focused
            .read(cx)
            .pending_item
            .filter(|_| self.head.is_none())
        else {
            return;
        };
        let (owner, head) = {
            let fleet = cx.fleet();
            let items = fleet.transcript(self.thread).map(|t| &t.items[..]);
            let Some(item) = items.and_then(|items| find(items, wanted)) else {
                return;
            };
            (item.agent, item.reply_to.filter(|_| !self.mixed))
        };
        if let Some(head) = head {
            let (thread, focused) = (self.thread, self.focused.clone());
            // Nobody hears of a change made while the window is drawn.
            cx.defer(move |cx| {
                let here = nav::current(cx) == Route::Thread(thread);
                focused.update(cx, |focused, cx| {
                    if here && focused.view == View::Chat && focused.pending_item == Some(wanted) {
                        focused.reveal_reply(head, cx);
                    }
                });
            });
            return;
        }
        let here = self
            .focused
            .update(cx, |focus, cx| focus.resolve(self.only, owner, cx));
        if !here {
            return;
        }
        // Folded away, it stands behind the line of its run.
        if let Some(at) = self.row_of(wanted)
            && matches!(&self.rows[at].what, What::Run(run) if !run.open)
        {
            self.unfolded.runs.insert(self.rows[at].key.item);
            self.sync(cx);
        }
        if !self.bring(wanted, cx) {
            return;
        }
        let fade = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(MARKED).await;
            let _ = this.update(cx, |this, cx| {
                this.found = None;
                cx.notify();
            });
        });
        self.found = Some(Found {
            item: wanted,
            held: true,
            _fade: fade,
        });
        cx.notify();
    }

    fn row_of(&self, item: ItemId) -> Option<usize> {
        let after = self.rows.partition_point(|row| row.key.item <= item);
        after.checked_sub(1)
    }

    /// Scroll to an item, if there is a row for it.
    fn bring(&self, item: ItemId, cx: &mut Context<Self>) -> bool {
        self.row_of(item).is_some_and(|at| {
            self.scroller
                .update(cx, |scroller, cx| scroller.scroll_to_item(at, cx))
        })
    }

    /// Scroll on if the end of what was found is covered though all of it has room. The
    /// row begins with a name, which matters less.
    fn fit(&self, message: Bounds<Pixels>, cx: &mut Context<Self>) {
        let Some(found) = self.found.as_ref().filter(|found| found.held) else {
            return;
        };
        let lowest = self.area.bottom() - self.room(cx) + REACH;
        let hidden = message.bottom() - lowest;
        if hidden <= px(0.) || message.size.height > lowest - self.area.top() {
            return;
        }
        let at = self.row_of(found.item);
        let scroller = self.scroller.clone();
        // The rows are being laid out.
        cx.defer(move |cx| {
            scroller.update(cx, |scroller, cx| {
                let mut top = scroller.logical_scroll_top();
                if Some(top.item_ix) == at {
                    top.offset_in_item += hidden;
                    scroller.scroll_to_offset(top, cx);
                }
            });
        });
    }

    /// The reader goes elsewhere.
    fn let_go(&mut self) {
        if let Some(found) = &mut self.found {
            found.held = false;
        }
    }

    pub fn jump_to_latest(&mut self, cx: &mut Context<Self>) {
        self.let_go();
        self.scroller
            .update(cx, |scroller, cx| scroller.scroll_to_end(cx));
    }

    /// The last thing an agent said, among what is shown.
    pub fn last_said(&self, cx: &App) -> Option<String> {
        let fleet = cx.fleet();
        let items = &fleet.transcript(self.thread)?.items;
        items
            .iter()
            .rev()
            .filter(|item| self.concerns(item))
            .find_map(|item| match &item.body {
                ItemBody::Text { text } => Some(text.clone()),
                _ => None,
            })
    }

    /// Bring rows and parsers in line with the state.
    fn sync(&mut self, cx: &mut Context<Self>) {
        self.stale = false;
        let mut texts: Vec<Fed> = Vec::new();
        let (new, sent) = {
            let fleet = cx.fleet();
            let items = fleet
                .transcript(self.thread)
                .map_or(&[][..], |t| &t.items[..]);
            self.replies.clear();
            let separate = self.head.is_none() && !self.mixed;
            for item in items {
                if separate && let Some(head) = item.reply_to {
                    self.replies.entry(head).or_default().add(item);
                }
                let ItemBody::Text { text } = &item.body else {
                    continue;
                };
                let known = self.texts.get(&item.id);
                // A text that has just ended may differ from what was streamed.
                let ended = !item.streaming && known.is_some_and(|known| known.streaming);
                let fed = known.map_or(0, |known| known.fed);
                if ended || (item.streaming && self.concerns(item) && fed < text.len().max(1)) {
                    texts.push(match text.get(fed..).filter(|_| !ended) {
                        Some(more) => Fed::More(item.id, more.into()),
                        None => Fed::All(item.id, text.clone(), item.streaming),
                    });
                }
            }
            self.replies.retain(|_, replies| replies.count > 0);
            let shown = items.iter().filter(|item| self.concerns(item));
            let new = rows::rows(shown, &self.unfolded, &self.replies, self.rows.len());
            for (id, details) in &mut self.details {
                if let Some(ItemBody::Tool(call)) = find(items, *id).map(|item| &item.body) {
                    details.update(call);
                }
            }
            let last = items.last().map(|item| &item.body);
            let sent = matches!(last, Some(ItemBody::Prompt { from: None, .. }));
            (new, sent)
        };
        for text in texts {
            self.feed(text, cx);
        }
        self.show(new, sent, cx);
        if self.focused.read(cx).pending_item.is_some() {
            cx.notify();
        }
    }

    /// What copying an item gives: the words as written, or all a tool printed.
    fn text_of(&self, id: ItemId, cx: &App) -> Option<String> {
        let fleet = cx.fleet();
        match &find(&fleet.transcript(self.thread)?.items, id)?.body {
            ItemBody::Prompt { text, .. } | ItemBody::Text { text } => Some(text.clone()),
            ItemBody::Tool(call) => Some(call.output.clone()),
            _ => None,
        }
    }

    fn concerns(&self, item: &Item) -> bool {
        if self.head.is_some() {
            return Some(item.id) == self.head || item.reply_to == self.head;
        }
        let here = self.mixed || item.reply_to.is_none();
        here && self.only.is_none_or(|agent| rows::concerns(item, agent))
    }

    /// `sent`: the last item is the user's own.
    fn show(&mut self, new: Vec<Row>, sent: bool, cx: &mut Context<Self>) {
        let changes = rows::changes(&self.rows, &new);
        if changes.is_empty() {
            return;
        }
        let last = self.rows.last().map(|row| row.key);
        self.rows = new;
        // What the user just sent is worth seeing, wherever they were reading.
        let sent = sent && self.rows.last().map(|row| row.key) > last;
        if sent {
            self.let_go();
        }
        let count = self.rows.len() + 1; // and the end
        self.scroller.update(cx, |scroller, cx| {
            if last.is_none() {
                return scroller.reset(count, cx);
            }
            for change in changes {
                match change {
                    Change::Replace { rows, with } => scroller.splice(rows, with, cx),
                    Change::Redraw(at) => scroller.remeasure_items(at..at + 1, cx),
                };
            }
            if sent {
                scroller.scroll_to_end(cx);
            }
        });
        cx.notify();
    }

    fn feed(&mut self, text: Fed, cx: &mut Context<Self>) {
        self.clock += 1;
        let id = match &text {
            Fed::More(id, _) | Fed::All(id, ..) => *id,
        };
        let known = self.texts.entry(id).or_insert_with(|| {
            let parsed = cx.new(|cx| TextViewState::markdown("", cx));
            // It parses in the background and says when the new layout is there.
            let _observe = cx.observe(&parsed, move |this, _, cx| this.redraw(id, cx));
            Text {
                parsed,
                fed: 0,
                streaming: true,
                seen: 0,
                _observe,
            }
        });
        known.seen = self.clock;
        known.parsed.update(cx, |parsed, cx| match text {
            Fed::More(_, more) => {
                known.fed += more.len();
                parsed.push_str(&more, cx);
            }
            Fed::All(_, all, streaming) => {
                known.fed = all.len();
                known.streaming = streaming;
                parsed.set_text(&all, cx);
            }
        });
        let finished = self.texts.iter().filter(|(_, text)| !text.streaming);
        if finished.clone().count() > TEXTS_KEPT
            && let Some(oldest) = finished.min_by_key(|(_, text)| text.seen)
        {
            let oldest = *oldest.0;
            self.texts.remove(&oldest);
        }
    }

    /// Before a row is drawn: have a long text parsed only once.
    fn prepare(&mut self, at: usize, cx: &mut Context<Self>) {
        let Some(id) = self.rows.get(at).map(|row| row.key.item) else {
            return;
        };
        if let Some(text) = self.texts.get_mut(&id) {
            self.clock += 1;
            text.seen = self.clock;
            return;
        }
        let long = {
            let fleet = cx.fleet();
            let items = fleet.transcript(self.thread).map(|t| &t.items[..]);
            match items.and_then(|items| find(items, id)).map(|i| &i.body) {
                Some(ItemBody::Text { text }) if text.len() > LONG_TEXT => Some(text.clone()),
                _ => None,
            }
        };
        if let Some(text) = long {
            self.feed(Fed::All(id, text, false), cx);
        }
    }

    fn redraw(&mut self, id: ItemId, cx: &mut Context<Self>) {
        let key = Key {
            item: id,
            inside: false, // texts never are
        };
        if let Ok(at) = self.rows.binary_search_by_key(&key, |row| row.key) {
            self.scroller
                .update(cx, |scroller, cx| scroller.remeasure_items(at..at + 1, cx));
            cx.notify();
        }
    }

    /// Show a row in full, or fold it again.
    fn toggle(&mut self, at: usize, cx: &mut Context<Self>) {
        let Some(row) = self.rows.get(at) else {
            return;
        };
        let id = row.key.item;
        let Unfolded {
            runs,
            items,
            touched,
        } = &mut self.unfolded;
        if let What::Run(run) = &row.what {
            if run.open {
                // It may be known by any of its items.
                let until = self.rows[at + 1..].iter().take_while(|r| r.key.inside);
                until.for_each(|row| {
                    runs.remove(&row.key.item);
                });
            } else {
                runs.insert(id);
            }
        } else if items.remove(&id) {
            self.details.remove(&id);
        } else {
            items.insert(id);
            if !row.key.inside {
                touched.insert(id);
            }
            let fleet = cx.fleet();
            let transcript = fleet.transcript(self.thread);
            if let Some(ItemBody::Tool(call)) = transcript
                .and_then(|t| find(&t.items, id))
                .map(|item| &item.body)
            {
                self.details.insert(id, Details::new(call));
            }
        }
        // While it follows the end, a row that grows would push itself out of view.
        self.scroller.update(cx, |scroller, cx| {
            let top = scroller.logical_scroll_top();
            scroller.scroll_to_offset(top, cx);
        });
        self.sync(cx);
    }

    /// Fetch the page before the oldest item once the reader gets near it.
    fn load_older(&mut self, cx: &mut Context<Self>) {
        let Older::Idle = self.older else { return };
        // Replies are all newer than what they are below.
        if self.head.is_some() {
            return;
        }
        let (known, complete) = {
            let fleet = cx.fleet();
            let known = fleet.transcript(self.thread).is_some();
            (known, fleet.transcript_is_complete(self.thread))
        };
        let top = self.scroller.read(cx).logical_scroll_top().item_ix;
        let near = top < NEAR_START
            || self.rows.len() < FULL
            || self.focused.read(cx).pending_item.is_some();
        if !known || complete || !near {
            return;
        }
        let oldest = |cx: &App| {
            let fleet = cx.fleet();
            fleet.transcript(self.thread)?.items.first().map(|i| i.id)
        };
        let before = oldest(cx);
        if before.is_some() && self.nothing_before == before {
            return;
        }
        let page = cx.load_older(self.thread);
        self.older = Older::Loading {
            _task: cx.spawn(async move |this, cx| {
                let page = page.await;
                let _ = this.update(cx, |this, cx| {
                    this.older = match page {
                        Ok(_) => {
                            // An empty page must not be asked for again and again.
                            this.nothing_before = before;
                            Older::Idle
                        }
                        Err(failure) => Older::Failed(failure.message),
                    };
                    cx.notify();
                });
            }),
        };
    }

    /// Floats above the rows: a row of its own would push them down.
    fn older(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let pill = || {
            h_flex()
                .h(px(24.))
                .px_3()
                .gap_2()
                .rounded_full()
                .border_1()
                .border_color(cx.hush().hairline)
                .bg(cx.theme().popover)
                .text_xs()
                .text_color(cx.theme().muted_foreground)
        };
        let pill = match &self.older {
            Older::Idle => return None,
            Older::Loading { .. } => pill().child("Loading earlier messages"),
            Older::Failed(why) => pill()
                .child(format!("Earlier messages did not load: {why}"))
                .child(
                    Button::new("load-again")
                        .for_fingers(cx)
                        .ghost()
                        .xsmall()
                        .label("Try again")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.older = Older::Idle;
                            cx.notify();
                        })),
                ),
        };
        let bar = h_flex().absolute().top_2().left_0().right_0();
        Some(bar.justify_center().child(pill).into_any_element())
    }

    /// Says that not everyone is shown, and shows them again.
    fn lens(&self, cx: &App) -> Option<AnyElement> {
        let agent = self.only.filter(|_| !self.plain && !self.mixed)?;
        let name = cx.fleet().agent(agent)?.persona.name.clone();
        let focused = self.focused.clone();
        Some(
            h_flex()
                .absolute()
                .top_2()
                .left_0()
                .right_0()
                .justify_center()
                .child(
                    pressable("only", format!("Only {name}. Show everyone"), cx)
                        .h(px(28.))
                        .pl(px(13.))
                        .pr(px(9.))
                        .gap(px(6.))
                        .glass_bar(cx)
                        .bg(cx.theme().popover)
                        .text_size(rems(0.8125))
                        .child(format!("Only {name}’s part"))
                        .child(Icon::new(IconName::X).size(px(14.)))
                        .on_click(move |_, _, cx| {
                            focused.update(cx, |focused, cx| focused.select(None, cx))
                        }),
                )
                .into_any_element(),
        )
    }

    fn empty(&self, cx: &App) -> AnyElement {
        let fleet = cx.fleet();
        if fleet.transcript(self.thread).is_none() {
            let online = fleet.thread(self.thread).is_some_and(|t| t.online);
            return if online {
                Empty::new("Loading the conversation").mascot(MascotKind::HermitCrab, Mood::Working)
            } else {
                Empty::new("Not loaded")
                    .mascot(MascotKind::HermitCrab, Mood::Asleep)
                    .detail("Its machine is not connected. It shows here as soon as it is back.")
            }
            .into_any_element();
        }
        let who = self.only.and_then(|agent| fleet.agent(agent));
        let title = match who {
            Some(agent) => format!("{} has not said anything yet", agent.persona.name),
            None => "Nothing said yet".into(),
        };
        Empty::new(title)
            .mascot(MascotKind::HermitCrab, Mood::Asleep)
            .into_any_element()
    }
}

/// Text on its way to a parser.
enum Fed {
    More(ItemId, String),
    /// The whole text, and whether more follows.
    All(ItemId, String, bool),
}

/// Notes where the rows are, and when the reader takes over from what was found.
fn watch(view: Entity<Transcript>) -> impl IntoElement {
    let measured = view.clone();
    canvas(
        move |area, _, cx| measured.update(cx, |this, _| this.area = area),
        move |area, (), window, _| {
            let scrolled = view.clone();
            window.on_mouse_event(move |event: &ScrollEvent, phase, _, cx| {
                if phase.capture() && area.contains(&event.position) {
                    scrolled.update(cx, |this, _| this.let_go());
                }
            });
            window.on_mouse_event(move |event: &MouseDownEvent, phase, _, cx| {
                if phase.capture() && area.contains(&event.position) {
                    view.update(cx, |this, _| this.let_go());
                }
            });
        },
    )
    .absolute()
    .inset_0()
}

fn find(items: &[Item], id: ItemId) -> Option<&Item> {
    let at = items.binary_search_by_key(&id, |item| item.id).ok()?;
    Some(&items[at])
}

impl Render for Transcript {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        probe::rendered("transcript", cx);
        if self.stale {
            self.sync(cx);
        }
        self.seek(cx);
        self.load_older(cx);
        if self.rows.is_empty() {
            return self.empty(cx);
        }
        let room = self.room(cx);
        // Rows are built during layout, after this view's own borrow has ended.
        let this = cx.entity();
        div()
            .id("transcript")
            .test_support()
            .relative()
            .size_full()
            .when(self.found.is_some(), |div| div.child(watch(this.clone())))
            .child(
                MessageScroller::new("rows", self.scroller.clone(), move |at, _, cx| {
                    this.update(cx, |this, cx| this.prepare(at, cx));
                    draw::row(&this, at, cx)
                })
                .size_full()
                .with_jump_button_label("Back to the latest")
                // Or a click would also open the row below it.
                .with_jump_button_renderer(move |button| {
                    button.block_mouse_except_scroll().mb(room)
                })
                .with_row_style(StyleRefinement::default().px_0().pb_0())
                .with_list_style(StyleRefinement::default().pt_4().pb_0()),
            )
            .children(
                self.picking(cx)
                    .or_else(|| self.older(cx))
                    .or_else(|| self.lens(cx)),
            )
            .into_any_element()
    }
}
