//! One thread: its header, its agents, what they said, and its side panel. See
//! "Thread" in `docs/design/app.md`.

mod agent_strip;
mod echo;
mod forms;
mod handoff;
mod header;
mod lanes;
mod machines;
mod map;
mod page;
mod people;
mod side_panel;
mod spent;
mod transcript;

pub use header::Header;
pub use side_panel::SidePanel;

use crate::{
    bind,
    command_palette::{self, Command},
    composer::{Composer, RoomChanged},
    fleet::{self, Fleet, FleetExt as _, Of, Topic},
    nav::{self, Route, Spot},
    probe,
    shell::cached,
    toast,
    ui::{
        Answers as _, Empty, is_touch,
        status::{self, Tone},
    },
};
use agent_strip::Strip;
use echo::Echo;
use gpui_kit::{
    assets::IconName,
    component::{ActiveTheme as _, StyledExt as _, WindowExt as _, button::ButtonVariant, v_flex},
    prelude::*,
    *,
};
use handoff::{Carried, Ghost, Handoff, Who};
use hush_core::{
    agent::{Agent, AgentStatus},
    ids::{AgentId, ItemId, ThreadId},
    orchestration::Orchestration,
};
use hush_protocol::Request;
use lanes::Lanes;
use map::Map;
use page::ThreadPage;
use std::collections::HashMap;
use transcript::{GoTo, Transcript};

actions!(
    thread,
    [
        StopEverything,
        RenameThread,
        AddLink,
        EditAgent,
        NextAgent,
        PreviousAgent,
        ShowEveryone,
        JumpToLatest,
        CopyLastAnswer,
        PickMessage,
        ShowChat,
        ShowMap,
        ShowPage,
    ]
);

pub(crate) fn init(cx: &mut App) {
    cx.set_global(Views::default());
    act_on::<StopEverything>(cx, |this, window, cx| {
        stop_everything(this.thread, window, cx);
    });
    act_on::<RenameThread>(cx, |this, window, cx| {
        this.header.update(cx, |header, cx| header.edit(window, cx));
    });
    act_on::<AddLink>(cx, |this, window, cx| {
        forms::link(this.thread, None, window, cx);
    });
    act_on::<EditAgent>(cx, |this, window, cx| {
        let lead = cx.fleet().thread(this.thread).map(|t| t.lead);
        if let Some(lead) = lead {
            let agent = this.focused.read(cx).recipient(lead);
            forms::persona(agent, window, cx);
        }
    });
    act_on::<NextAgent>(cx, |this, _, cx| this.step(1, cx));
    act_on::<PreviousAgent>(cx, |this, _, cx| this.step(-1, cx));
    act_on::<ShowEveryone>(cx, |this, _, cx| {
        this.focused
            .update(cx, |focused, cx| focused.select(None, cx));
    });
    act_on::<ShowChat>(cx, |this, _, cx| this.show(View::Chat, cx));
    act_on::<ShowMap>(cx, |this, _, cx| this.show(View::Map, cx));
    act_on::<ShowPage>(cx, |this, _, cx| this.show(View::Page, cx));
    act_on::<JumpToLatest>(cx, |this, _, cx| {
        this.show(View::Chat, cx);
        for transcript in this.transcripts(cx) {
            transcript.update(cx, |transcript, cx| transcript.jump_to_latest(cx));
        }
    });
    act_on::<CopyLastAnswer>(cx, |this, _, cx| {
        let transcripts = this.transcripts(cx);
        match transcripts.iter().find_map(|t| t.read(cx).last_said(cx)) {
            Some(text) => transcript::copy(text, cx),
            None => toast::failed("Nobody has answered yet.", cx),
        }
    });
    act_on::<PickMessage>(cx, |this, window, cx| {
        this.show(View::Chat, cx);
        if let Some(transcript) = this.transcripts(cx).first() {
            transcript.update(cx, |transcript, cx| transcript.pick(window, cx));
        }
    });
    transcript::init(cx);
    handoff::init(cx);
    page::init(cx);
    bind("alt-1", ShowChat, None, cx);
    bind("alt-2", ShowMap, None, cx);
    bind("alt-3", ShowPage, None, cx);
    bind("secondary-.", StopEverything, None, cx);
    bind("secondary-alt-l", AddLink, None, cx);
    bind("secondary-alt-r", RenameThread, None, cx);
    bind("secondary-alt-right", NextAgent, None, cx);
    bind("secondary-alt-left", PreviousAgent, None, cx);
    bind("secondary-alt-up", ShowEveryone, None, cx);
    bind("secondary-alt-down", JumpToLatest, None, cx);
    bind("secondary-alt-c", PickMessage, None, cx);
    command_palette::register(cx, |cx| {
        if !matches!(nav::current(cx), Route::Thread(_)) {
            return Vec::new();
        }
        vec![
            Command::action("Show the chat", IconName::MessageSquare, ShowChat)
                .keywords(["conversation", "transcript"]),
            Command::action("Show the map", IconName::Waypoints, ShowMap).keywords([
                "agents",
                "delegation",
                "graph",
            ]),
            Command::action("Show the page", IconName::FileText, ShowPage)
                .keywords(["document", "notes", "plan"]),
            Command::action(
                "Stop everything in this thread",
                IconName::CircleStop,
                StopEverything,
            )
            .keywords(["interrupt", "cancel"]),
            Command::action("Rename this thread", IconName::Pencil, RenameThread)
                .keywords(["title"]),
            Command::action(
                "Link an issue or pull request",
                IconName::GitPullRequest,
                AddLink,
            ),
            Command::action(
                "Rename the agent or change its face",
                IconName::Dices,
                EditAgent,
            )
            .keywords(["avatar", "persona", "name"]),
            Command::action("Show everyone", IconName::Users, ShowEveryone),
            Command::action("Next agent", IconName::ArrowRight, NextAgent),
            Command::action("Previous agent", IconName::ArrowLeft, PreviousAgent),
            Command::action("Go to the latest", IconName::ArrowDown, JumpToLatest),
            Command::action("Choose a message to copy", IconName::Copy, PickMessage)
                .keywords(["clipboard"]),
            Command::action("Copy the last answer", IconName::Copy, CopyLastAnswer),
        ]
    });
}

/// The open threads, for actions that come from anywhere: the focus may be in the
/// sidebar or nowhere.
#[derive(Default)]
struct Views(HashMap<ThreadId, (WeakEntity<ThreadView>, AnyWindowHandle)>);
impl Global for Views {}

/// Do something in the thread on screen.
fn act_on<A: Action>(
    cx: &mut App,
    act: impl Fn(&mut ThreadView, &mut Window, &mut Context<ThreadView>) + Clone + 'static,
) {
    cx.on_action(move |_: &A, cx| {
        let Route::Thread(thread) = nav::current(cx) else {
            return cx.propagate();
        };
        let Some((view, window)) = cx.global::<Views>().0.get(&thread).cloned() else {
            return;
        };
        let act = act.clone();
        // The window is busy handling the action until this returns.
        cx.defer(move |cx| {
            let _ = window.update(cx, |_, window, cx| {
                view.update(cx, |this, cx| act(this, window, cx))
            });
        });
    });
}

/// Go to the thread of an agent and look at that agent.
pub fn open_agent(agent: AgentId, cx: &mut App) {
    let thread = cx.fleet().agent(agent).map(|a| a.thread);
    if let Some(thread) = thread {
        nav::go_to(thread, Spot::Agent(agent), cx);
    }
}

/// How the user looks at a thread.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum View {
    #[default]
    Chat,
    Map,
    Page,
}

/// What of a thread the user is looking at, and whom they talk to. The thread view, its
/// composer and its side panel share one: observe it, and change it with its methods.
#[derive(Default)]
pub struct Focused {
    /// `None` is everyone; the composer then talks to the thread's lead.
    pub agent: Option<AgentId>,
    pub view: View,
    /// The message whose side conversation is open beside the chat.
    pub talk: Option<ItemId>,
    /// The task that is being handed to someone, in the side panel.
    pub(crate) hand: Option<Handoff>,
    carried: Option<WeakEntity<Ghost>>,
    /// What the composer covers of the lower end of every view.
    pub room: Pixels,
    item: Option<ItemId>,
    /// The latest item when the user left the chat.
    read_to: Option<ItemId>,
}

impl Focused {
    pub(crate) fn new(thread: ThreadId, cx: &mut Context<Self>) -> Self {
        let mut this = Self::default();
        this.show_spot(thread, cx);
        this
    }

    pub(crate) fn show_spot(&mut self, thread: ThreadId, cx: &mut Context<Self>) {
        match nav::take_spot(thread, cx) {
            Some(Spot::Agent(agent)) => self.select(Some(agent), cx),
            Some(Spot::Item(item)) => {
                self.agent = None;
                self.open_item(item, cx);
            }
            None => {}
        }
    }

    /// Go to something that was said or done.
    fn open_item(&mut self, item: ItemId, cx: &mut Context<Self>) {
        self.view = View::Chat;
        self.item = Some(item);
        cx.notify();
    }

    fn show(&mut self, view: View, thread: ThreadId, cx: &mut Context<Self>) {
        if self.view == view {
            return;
        }
        if self.view == View::Chat {
            let fleet = cx.fleet();
            let items = fleet.transcript(thread).map(|t| &t.items[..]);
            self.read_to = items.and_then(<[_]>::last).map(|item| item.id);
        }
        self.view = view;
        cx.notify();
    }

    pub(crate) fn talk_about(&mut self, head: Option<ItemId>, cx: &mut Context<Self>) {
        if self.talk != head {
            self.talk = head;
            self.hand = None;
            cx.notify();
        }
    }

    fn resolve(&mut self, lane: Option<AgentId>, owner: AgentId, cx: &mut Context<Self>) -> bool {
        if lane.is_some() && self.agent != Some(owner) {
            self.agent = Some(owner);
            cx.notify();
        }
        if lane != self.agent {
            return false;
        }
        self.item = None;
        true
    }

    pub(crate) fn recipient(&self, lead: AgentId) -> AgentId {
        self.agent.unwrap_or(lead)
    }

    pub fn select(&mut self, agent: Option<AgentId>, cx: &mut Context<Self>) {
        if self.agent != agent || self.item.is_some() || self.hand.is_some() {
            self.item = None;
            self.hand = None;
            self.agent = agent;
            cx.notify();
        }
    }
}

pub struct ThreadView {
    thread: ThreadId,
    focused: Entity<Focused>,
    header: Entity<Header>,
    strip: Entity<Strip>,
    /// Made once the thread is known, which can be after the view.
    talk: Option<Talk>,
    /// Made when they are first looked at, and kept as they were left.
    map: Option<Entity<Map>>,
    page: Option<Entity<ThreadPage>>,
    echo: Entity<Echo>,
    composer: Entity<Composer>,
    /// The view that was drawn last, and whether someone was carried over it.
    shown: View,
    carrying: bool,
    _subscriptions: Vec<Subscription>,
}

enum Talk {
    Together(Entity<Transcript>),
    Lanes(Entity<Lanes>),
}

impl ThreadView {
    pub(crate) fn has_pending_files(&self, cx: &App) -> bool {
        self.page
            .as_ref()
            .is_some_and(|page| page.read(cx).has_pending_files())
    }

    pub fn new(
        thread: ThreadId,
        focused: Entity<Focused>,
        composer: Entity<Composer>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let handle = (cx.weak_entity(), window.window_handle());
        let views = &mut cx.global_mut::<Views>().0;
        views.retain(|_, (view, _)| view.upgrade().is_some());
        views.insert(thread, handle);
        Self {
            thread,
            header: cx.new(|cx| Header::new(thread, focused.clone(), cx)),
            strip: cx.new(|cx| Strip::new(thread, focused.clone(), cx)),
            talk: None,
            map: None,
            page: None,
            echo: cx.new(|cx| Echo::new(thread, focused.clone(), cx)),
            shown: focused.read(cx).view,
            carrying: false,
            _subscriptions: vec![
                // Whether the thread is there at all.
                fleet::on_change([Topic::Threads], cx, |this, _, cx| {
                    if this.talk.is_none() || cx.fleet().thread(this.thread).is_none() {
                        cx.notify();
                    }
                }),
                cx.observe(&nav::navigator(cx), |_, _, cx| cx.notify()),
                cx.observe(&focused, |this, focused, cx| {
                    let focused = focused.read(cx);
                    if this.shown != focused.view || this.carrying != focused.is_carrying() {
                        cx.notify();
                    }
                }),
                cx.subscribe(&composer, |this, composer, _: &RoomChanged, cx| {
                    let room = composer.read(cx).room();
                    this.focused.update(cx, |focused, cx| {
                        if focused.room != room {
                            focused.room = room;
                            cx.notify();
                        }
                    });
                }),
            ],
            composer,
            focused,
        }
    }

    fn show(&mut self, view: View, cx: &mut Context<Self>) {
        // A small screen has only the chat.
        if !is_touch(cx) {
            let thread = self.thread;
            self.focused
                .update(cx, |focused, cx| focused.show(view, thread, cx));
        }
    }

    fn map(&mut self, cx: &mut Context<Self>) -> Entity<Map> {
        let (thread, focused) = (self.thread, &self.focused);
        let map = self.map.get_or_insert_with(|| {
            let focused = focused.clone();
            cx.new(|cx| Map::new(thread, focused, cx))
        });
        map.clone()
    }

    fn page(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<ThreadPage> {
        let (thread, focused, composer) = (self.thread, &self.focused, &self.composer);
        let page = self.page.get_or_insert_with(|| {
            let (focused, composer) = (focused.clone(), composer.clone());
            cx.new(|cx| ThreadPage::new(thread, focused, composer, window, cx))
        });
        page.clone()
    }

    /// `None` while the thread is not known, or no longer.
    fn talk(&mut self, cx: &mut Context<Self>) -> Option<AnyView> {
        let lanes = {
            let fleet = cx.fleet();
            let thread = fleet.thread(self.thread)?;
            matches!(thread.orchestration, Orchestration::Lanes { .. })
        };
        if self.talk.is_none() {
            let thread = self.thread;
            self.talk = Some(if lanes {
                Talk::Lanes(cx.new(|cx| Lanes::new(thread, self.focused.clone(), cx)))
            } else {
                let transcript =
                    cx.new(|cx| Transcript::new(thread, self.focused.clone(), None, cx));
                self._subscriptions
                    .push(cx.subscribe(&transcript, |this, _, GoTo(agent), cx| {
                        let focused = &this.focused;
                        focused.update(cx, |focused, cx| focused.select(Some(*agent), cx));
                    }));
                Talk::Together(transcript)
            });
        }
        self.talk.as_ref().map(|talk| match talk {
            Talk::Together(transcript) => transcript.clone().into(),
            Talk::Lanes(lanes) => lanes.clone().into(),
        })
    }

    /// Lies over the chat and its composer while someone is carried.
    fn landing(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let primary = cx.theme().primary;
        let ground = cx.theme().background;
        let carried = self.focused.read(cx).carried.as_ref();
        let says = carried.and_then(WeakEntity::upgrade);
        let says = says.map(|ghost| ghost.read(cx).invitation());
        let area = div()
            .id("drop-on-chat")
            .test_support()
            .absolute()
            .inset(px(10.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(20.))
            .border_2()
            .border_dashed()
            .border_color(primary.opacity(0.5))
            .bg(ground.opacity(0.6))
            .drag_over::<Carried>(move |style, _, _, _| {
                style.border_color(primary).bg(ground.opacity(0.8))
            })
            .on_drop(cx.listener(Self::land))
            .children(says.map(|words| {
                div()
                    .px(px(18.))
                    .py(px(9.))
                    .rounded_full()
                    .bg(primary)
                    .text_color(cx.theme().primary_foreground)
                    .font_semibold()
                    .child(words)
            }));
        deferred(area).with_priority(1)
    }

    /// Someone was dropped on the chat.
    fn land(&mut self, carried: &Carried, window: &mut Window, cx: &mut Context<Self>) {
        match carried.who {
            Who::Agent(agent) => {
                self.focused
                    .update(cx, |focused, cx| focused.select(Some(agent), cx));
                let composer = self.composer.clone();
                window.defer(cx, move |window, cx| {
                    composer.update(cx, |composer, cx| composer.write(window, cx));
                });
            }
            Who::New(_) => {
                let lead = cx.fleet().thread(self.thread).map(|t| t.lead);
                if let Some(lead) = lead {
                    carried.drop_on(lead, cx);
                }
            }
        }
    }

    /// Those on screen, the one with the focus first.
    fn transcripts(&self, cx: &App) -> Vec<Entity<Transcript>> {
        match &self.talk {
            Some(Talk::Together(transcript)) => vec![transcript.clone()],
            Some(Talk::Lanes(lanes)) => lanes.read(cx).transcripts(cx),
            None => Vec::new(),
        }
    }

    /// Look at the next agent, or the one before. Everyone comes before the first.
    fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        let agents = family(&cx.fleet(), self.thread);
        let now = self.focused.read(cx).agent;
        let at = now.and_then(|now| agents.iter().position(|(id, _)| *id == now));
        let places = agents.len() as isize + 1;
        let next = (at.map_or(0, |at| at as isize + 1) + by).rem_euclid(places);
        let agent = (next > 0).then(|| agents[next as usize - 1].0);
        self.focused
            .update(cx, |focused, cx| focused.select(agent, cx));
    }
}

/// The agents of a thread, each followed by those it started, with their depth.
fn family(fleet: &Fleet, thread: ThreadId) -> Vec<(AgentId, usize)> {
    let agents: Vec<(AgentId, Option<AgentId>)> = fleet
        .thread_agents(thread)
        .map(|agent| (agent.id, agent.parent))
        .collect();
    if agents.iter().all(|(_, parent)| parent.is_none()) {
        return agents.into_iter().map(|(id, _)| (id, 0)).collect();
    }
    let mut children: HashMap<_, _> = agents.iter().map(|(id, _)| (*id, Vec::new())).collect();
    let mut found = Vec::with_capacity(agents.len());
    let mut open = Vec::new();
    for (id, parent) in agents.into_iter().rev() {
        match parent.and_then(|id| children.get_mut(&id)) {
            Some(siblings) => siblings.push(id),
            None => open.push((id, 0)),
        }
    }
    while let Some((agent, depth)) = open.pop() {
        found.push((agent, depth));
        open.extend(children[&agent].iter().map(|&child| (child, depth + 1)));
    }
    found
}

/// Interrupt all agents of a thread. Asks first if that is more than one.
fn stop_everything(thread: ThreadId, window: &mut Window, cx: &mut App) {
    let (daemon, running) = {
        let fleet = cx.fleet();
        let found = fleet.thread(thread).map(|t| (t.daemon, t.online));
        let Some((daemon, online)) = found else {
            return;
        };
        if !online {
            drop(fleet);
            return toast::failed("Its machine is offline. Try again when it is back.", cx);
        }
        let running = fleet.thread_agents(thread).filter(is_active).count();
        (daemon, running)
    };
    match running {
        0 => toast::done("Nothing is running here", cx),
        1 => cx.send(daemon, Request::StopThread { thread }),
        _ => {
            window.open_alert_dialog(cx, move |alert, _, cx| {
                alert
                    .title(format!("Stop {running} agents?"))
                    .description(
                        "What they have done so far stays. You can go on with any of them.",
                    )
                    .answers("Cancel", "Stop all", ButtonVariant::Danger, cx)
                    .on_ok(move |_, _, cx| {
                        cx.send(daemon, Request::StopThread { thread });
                        true
                    })
            });
        }
    }
}

/// Whether it works, as far as anyone can know: of a lost machine only what was is known.
fn is_active(agent: &Of<Agent>) -> bool {
    agent.online && agent.status.is_active()
}

/// The state of an agent in words, and the status to ring its face with.
fn state(agent: &Of<Agent>) -> (Tone, &'static str, AgentStatus) {
    let status = agent.status;
    match status {
        _ if agent.online || !status.is_active() => {
            let (tone, words) = status::agent(status);
            (tone, words, status)
        }
        AgentStatus::Waiting => (Tone::Quiet, "Was waiting for you", AgentStatus::Idle),
        _ => (Tone::Quiet, "Was working", AgentStatus::Idle),
    }
}

/// "Lead" says nothing where there is only one agent without a parent.
fn role(agent: &Of<Agent>) -> Option<SharedString> {
    (agent.role != "Lead" && !agent.role.is_empty()).then(|| agent.role.clone().into())
}

impl Render for ThreadView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        probe::rendered("thread", cx);
        let Some(talk) = self.talk(cx) else {
            return Empty::new("This thread is gone")
                .detail("It was deleted, or its machine is not connected.")
                .into_any_element();
        };
        let lanes = matches!(self.talk, Some(Talk::Lanes(_)));
        self.shown = self.focused.read(cx).view;
        self.carrying = self.focused.read(cx).is_carrying();
        let view = match self.shown {
            View::Chat if lanes => talk.into_any_element(), // each lane is cached by itself
            View::Chat => cached(talk, window),
            View::Map => cached(self.map(cx), window),
            View::Page => cached(self.page(window, cx), window),
        };
        let pane = |height: f32, view: AnyView| {
            let view = cached(view, window);
            div().flex_none().w_full().h(px(height)).child(view)
        };
        v_flex()
            .size_full()
            // A small screen has it on a page of its own, and no panel that lists the agents.
            .map(|this| match is_touch(cx) {
                false => this.child(pane(header::HEIGHT, self.header.clone().into())),
                true if lanes => this, // they say above each column who it is
                true => this.child(pane(agent_strip::HEIGHT, self.strip.clone().into())),
            })
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(view)
                    .when(self.shown == View::Map, |this| {
                        this.child(deferred(self.echo.clone()))
                    })
                    // As tall as its text, so not cached.
                    .child(self.composer.clone())
                    .when(self.carrying && self.shown == View::Chat, |this| {
                        this.child(self.landing(cx))
                    }),
            )
            .into_any_element()
    }
}
