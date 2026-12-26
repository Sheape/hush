//! One thread: its header, its agents, what they said, and its side panel. See
//! "Thread" in `docs/design/app.md`.

mod forms;
mod header;
mod lanes;
mod side_panel;
mod spent;
mod strip;
mod transcript;

pub use header::Header;
pub use side_panel::SidePanel;

use crate::{
    bind,
    composer::Composer,
    fleet::{self, Fleet, FleetExt as _, Of, Topic},
    nav::{self, Route, Spot},
    palette::{self, Command},
    probe,
    shell::cached,
    toast,
    ui::{
        Answers as _, Empty, is_touch,
        status::{self, Tone},
    },
};
use gpui_kit::{
    assets::IconName,
    component::{WindowExt as _, button::ButtonVariant, v_flex},
    prelude::*,
    *,
};
use hush_core::{
    agent::{Agent, AgentStatus},
    ids::{AgentId, ThreadId},
    orchestration::Orchestration,
};
use hush_protocol::Request;
use lanes::Lanes;
use std::collections::HashMap;
use strip::Strip;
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
        if let Some(agent) = this.focused.read(cx).agent.or(lead) {
            forms::persona(agent, window, cx);
        }
    });
    act_on::<NextAgent>(cx, |this, _, cx| this.step(1, cx));
    act_on::<PreviousAgent>(cx, |this, _, cx| this.step(-1, cx));
    act_on::<ShowEveryone>(cx, |this, _, cx| {
        this.focused
            .update(cx, |focused, cx| focused.select(None, cx));
    });
    act_on::<JumpToLatest>(cx, |this, _, cx| {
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
        if let Some(transcript) = this.transcripts(cx).first() {
            transcript.update(cx, |transcript, cx| transcript.pick(window, cx));
        }
    });
    transcript::init(cx);
    bind("secondary-.", StopEverything, None, cx);
    bind("secondary-alt-l", AddLink, None, cx);
    bind("secondary-alt-r", RenameThread, None, cx);
    bind("secondary-alt-right", NextAgent, None, cx);
    bind("secondary-alt-left", PreviousAgent, None, cx);
    bind("secondary-alt-up", ShowEveryone, None, cx);
    bind("secondary-alt-down", JumpToLatest, None, cx);
    bind("secondary-alt-c", PickMessage, None, cx);
    palette::register(cx, |cx| {
        if !matches!(nav::current(cx), Route::Thread(_)) {
            return Vec::new();
        }
        vec![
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

/// Which agent of a thread the user is looking at and talking to. The thread view,
/// its composer and its side panel share one: observe it, and change it with
/// [`Self::select`].
#[derive(Default)]
pub struct Focused {
    /// `None` is everyone; the composer then talks to the thread's lead.
    pub agent: Option<AgentId>,
}

impl Focused {
    pub fn select(&mut self, agent: Option<AgentId>, cx: &mut Context<Self>) {
        if self.agent != agent {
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
    composer: Entity<Composer>,
    _subscriptions: Vec<Subscription>,
}

enum Talk {
    Together(Entity<Transcript>),
    Lanes(Entity<Lanes>),
}

impl ThreadView {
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
            composer,
            _subscriptions: vec![
                // Whether the thread is there at all.
                fleet::on_change([Topic::Threads], cx, |this, _, cx| {
                    if this.talk.is_none() || cx.fleet().thread(this.thread).is_none() {
                        cx.notify();
                    }
                }),
                cx.observe(&nav::navigator(cx), |_, _, cx| cx.notify()),
                cx.observe(&focused, |this, focused, cx| {
                    if let Some(Talk::Together(transcript)) = &this.talk {
                        let agent = focused.read(cx).agent;
                        transcript.update(cx, |t, cx| t.show_only(agent, cx));
                    }
                }),
            ],
            focused,
        }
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
                let transcript = cx.new(|cx| Transcript::new(thread, cx));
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

    /// Show the item one came for, such as a search hit.
    fn show_spot(&mut self, cx: &mut Context<Self>) {
        let item = |spot| match spot {
            Spot::Item(item) => Some(item),
            Spot::Agent(_) => None,
        };
        let Some(item) = nav::take_spot(self.thread, item, cx) else {
            return;
        };
        match &self.talk {
            Some(Talk::Together(transcript)) => {
                let transcript = transcript.clone();
                self.focused.update(cx, |f, cx| f.select(None, cx));
                transcript.update(cx, |transcript, cx| {
                    transcript.show_only(None, cx); // before it looks
                    transcript.look_for(item, cx);
                });
            }
            Some(Talk::Lanes(lanes)) => {
                lanes
                    .clone()
                    .update(cx, |lanes, cx| lanes.look_for(item, cx));
            }
            None => {}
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
        let family = family(&cx.fleet(), self.thread);
        let agents: Vec<AgentId> = family.into_iter().map(|(agent, _)| agent).collect();
        let now = self.focused.read(cx).agent;
        let at = now.and_then(|now| agents.iter().position(|a| *a == now));
        let places = agents.len() as isize + 1;
        let next = (at.map_or(0, |at| at as isize + 1) + by).rem_euclid(places);
        let agent = (next > 0).then(|| agents[next as usize - 1]);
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
    let known = |id: AgentId| agents.iter().any(|(agent, _)| *agent == id);
    let mut found = Vec::with_capacity(agents.len());
    let mut open: Vec<(AgentId, usize)> = agents
        .iter()
        .rev()
        .filter(|(_, parent)| parent.is_none_or(|parent| !known(parent)))
        .map(|(agent, _)| (*agent, 0))
        .collect();
    while let Some((agent, depth)) = open.pop() {
        found.push((agent, depth));
        let children = agents.iter().rev().filter(|(_, p)| *p == Some(agent));
        open.extend(children.map(|(child, _)| (*child, depth + 1)));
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
        self.show_spot(cx);
        let lanes = matches!(self.talk, Some(Talk::Lanes(_)));
        let pane = |height: f32, view: AnyView| {
            let view = cached(view, window);
            div().flex_none().w_full().h(px(height)).child(view)
        };
        v_flex()
            .size_full()
            // A small screen has it on a page of its own.
            .when(!is_touch(cx), |this| {
                this.child(pane(header::HEIGHT, self.header.clone().into()))
            })
            // Lanes say above each column who it is.
            .when(!lanes, |this| {
                this.child(pane(strip::HEIGHT, self.strip.clone().into()))
            })
            .child(div().flex_1().min_h_0().child(if lanes {
                talk.into_any_element() // each lane is cached by itself
            } else {
                cached(talk, window)
            }))
            .child(self.composer.clone()) // as tall as its text, so not cached
            .into_any_element()
    }
}
