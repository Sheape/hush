//! What the agents of a thread said and did. Only the rows in view are laid out, and
//! growing text is appended to its parser rather than parsed again.

mod draw;
mod pick;
mod rows;
mod tool;

pub use draw::copy;
pub use pick::init;

use crate::{
    fleet::{self, FleetExt as _, Topic, Watching},
    nav::{self, Route},
    probe,
    theme::ActiveHush as _,
    ui::{Empty, ForFingers as _, MascotKind, Mood},
};
use gpui_kit::{
    component::{
        ActiveTheme as _, Sizable as _,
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
use pick::Picked;
use rows::{Change, Key, Row, Unfolded, What};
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
/// Enough rows to fill any window.
const FULL: usize = 60;

/// The reader asked to see one agent.
pub struct GoTo(pub AgentId);

/// The item looked for belongs to an agent that is not shown here.
pub struct Elsewhere {
    pub item: ItemId,
    pub agent: AgentId,
}

pub struct Transcript {
    thread: ThreadId,
    /// Show only what concerns this agent.
    only: Option<AgentId>,
    /// Leave out faces and names, for a lane that says above who it is.
    plain: bool,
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
    /// To be shown as soon as it is loaded, such as a search hit.
    wanted: Option<ItemId>,
    /// What was found, marked for a moment.
    found: Option<(ItemId, Task<()>)>,
    /// Chosen with the keys, to be copied.
    picked: Option<Picked>,
    /// Changed while it was not on screen.
    stale: bool,
    _watch: Watching,
    _subscriptions: [Subscription; 3],
}

impl EventEmitter<GoTo> for Transcript {}
impl EventEmitter<Elsewhere> for Transcript {}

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

enum Older {
    Idle,
    Loading { _task: Task<()> },
    Failed(String),
}

impl Transcript {
    pub fn new(thread: ThreadId, cx: &mut Context<Self>) -> Self {
        let scroller = cx.new(|cx| {
            // Rows count as this tall until they are measured.
            MessageScrollerState::new(0, cx).with_uniform_item_height(px(60.))
        });
        let mut this = Self {
            thread,
            only: None,
            plain: false,
            rows: Vec::new(),
            unfolded: Unfolded::default(),
            texts: HashMap::new(),
            details: HashMap::new(),
            clock: 0,
            older: Older::Idle,
            nothing_before: None,
            wanted: None,
            found: None,
            picked: None,
            stale: false,
            _watch: cx.watch_thread(thread),
            _subscriptions: [
                fleet::on_change([Topic::Transcript(thread)], cx, |this, _, cx| {
                    // Threads the user left keep running behind the one on screen.
                    if nav::current(cx) == Route::Thread(this.thread) {
                        this.sync(cx);
                    } else {
                        this.stale = true;
                    }
                }),
                // Names, faces, what delegated agents are doing, and calls that wait.
                fleet::repaint_on([Topic::Agents, Topic::Requests, Topic::Status], cx),
                cx.observe(&scroller, |_, _, cx| cx.notify()),
            ],
            scroller,
        };
        this.sync(cx);
        this
    }

    /// One lane of several: only `agent`, whose name is shown above.
    pub fn lane(thread: ThreadId, agent: AgentId, cx: &mut Context<Self>) -> Self {
        let mut this = Self::new(thread, cx);
        this.plain = true;
        this.show_only(Some(agent), cx);
        this
    }

    /// Show one agent, or everyone. Stays at the same moment of the conversation.
    pub fn show_only(&mut self, agent: Option<AgentId>, cx: &mut Context<Self>) {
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

    /// Scroll to an item and mark it, once it is loaded.
    pub fn look_for(&mut self, item: ItemId, cx: &mut Context<Self>) {
        self.wanted = Some(item);
        self.seek(cx);
        cx.notify(); // older pages are asked for when it draws
    }

    fn seek(&mut self, cx: &mut Context<Self>) {
        let Some(wanted) = self.wanted else { return };
        let here = {
            let fleet = cx.fleet();
            let items = fleet.transcript(self.thread).map(|t| &t.items[..]);
            let Some(item) = items.and_then(|items| find(items, wanted)) else {
                return;
            };
            self.concerns(item).then_some(()).ok_or(item.agent)
        };
        self.wanted = None;
        if let Err(agent) = here {
            return cx.emit(Elsewhere {
                item: wanted,
                agent,
            });
        }
        let row = |this: &Self| {
            let after = this.rows.partition_point(|row| row.key.item <= wanted);
            let at = after.checked_sub(1)?;
            Some((at, this.rows[at].key.item))
        };
        // Folded away, it stands behind the line of its run.
        if let Some((at, item)) = row(self)
            && matches!(&self.rows[at].what, What::Run(run) if !run.open)
        {
            self.unfolded.runs.insert(item);
            self.sync(cx);
        }
        let Some((at, _)) = row(self) else { return };
        self.scroller
            .update(cx, |scroller, cx| scroller.scroll_to_item(at, cx));
        let fade = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(MARKED).await;
            let _ = this.update(cx, |this, cx| {
                this.found = None;
                cx.notify();
            });
        });
        self.found = Some((wanted, fade));
        cx.notify();
    }

    pub fn jump_to_latest(&mut self, cx: &mut Context<Self>) {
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
            .filter(|item| self.only.is_none_or(|agent| rows::concerns(item, agent)))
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
            let shown = items.iter().filter(|item| self.concerns(item));
            let new = rows::rows(shown, &self.unfolded);
            for item in items {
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
        self.seek(cx);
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
        self.only.is_none_or(|agent| rows::concerns(item, agent))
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
        let count = self.rows.len();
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
        let (known, complete) = {
            let fleet = cx.fleet();
            let known = fleet.transcript(self.thread).is_some();
            (known, fleet.transcript_is_complete(self.thread))
        };
        let top = self.scroller.read(cx).logical_scroll_top().item_ix;
        let near = top < NEAR_START || self.rows.len() < FULL || self.wanted.is_some();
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
        self.load_older(cx);
        if self.rows.is_empty() {
            return self.empty(cx);
        }
        // Rows are built during layout, after this view's own borrow has ended.
        let this = cx.entity();
        div()
            .id("transcript")
            .test_support()
            .relative()
            .size_full()
            .child(
                MessageScroller::new("rows", self.scroller.clone(), move |at, _, cx| {
                    this.update(cx, |this, cx| this.prepare(at, cx));
                    draw::row(&this, at, cx)
                })
                .size_full()
                .with_jump_button_label("Back to the latest")
                // Or a click would also open the row below it.
                .with_jump_button_renderer(|button| button.block_mouse_except_scroll())
                .with_row_style(StyleRefinement::default().px_0().pb_0())
                .with_list_style(StyleRefinement::default().pt_4().pb_5()),
            )
            .children(self.picking(cx).or_else(|| self.older(cx)))
            .into_any_element()
    }
}
