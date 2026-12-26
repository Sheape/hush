//! Giving someone a task: who can be carried where, who can take one, and the form that
//! asks before anything is sent.

use super::{Focused, is_active, people};
use crate::{
    bind,
    fleet::{DaemonId, Fleet, FleetExt as _, Of},
    shell::chrome::{pressable, section},
    theme::ActiveHush as _,
    toast,
    ui::{AgentAvatar, ForFingers as _, HarnessGlyph, agent_spec, is_touch},
};
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, Icon, StyledExt as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{InputEvent, Textarea, TextareaState},
        v_flex,
    },
    prelude::*,
    *,
};
use hush_core::{
    agent::{Agent, AgentOrigin, AgentSpec},
    harness::{HarnessKind, Permission},
    ids::{AgentId, ThreadId},
    orchestration::Orchestration,
};
use hush_protocol::{ErrorCode, Request, Response};

actions!(handoff, [HandOver, CloseHandoff]);

const CONTEXT: &str = "Handoff";

pub(super) fn init(cx: &mut App) {
    // The field has keys of its own for some of these.
    for context in [CONTEXT, "Handoff > Input"] {
        bind("secondary-enter", HandOver, Some(context), cx);
        bind("escape", CloseHandoff, Some(context), cx);
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Who {
    /// On this thread already.
    Agent(AgentId),
    /// One of the thread's configured workers, not started yet.
    New(AgentSpec),
}

/// A task that is about to be given to someone. The user writes it in the side panel.
#[derive(Debug, Clone, PartialEq)]
pub struct Handoff {
    pub who: Option<Who>,
    pub from: AgentId,
    /// Sent along with the task.
    pub about: Option<String>,
}

impl Focused {
    /// Open the form for a task, or close it. What was written there is kept.
    pub fn hand_off(&mut self, handoff: Option<Handoff>, cx: &mut Context<Self>) {
        if self.hand != handoff {
            self.hand = handoff;
            cx.notify();
        }
    }

    /// Whether someone is being dragged. Nothing says when that ends, but the window is
    /// drawn again.
    pub(crate) fn is_carrying(&self) -> bool {
        self.carried
            .as_ref()
            .is_some_and(|it| it.upgrade().is_some())
    }
}

/// What is dragged.
#[derive(Clone)]
pub struct Carried {
    pub who: Who,
    focused: Entity<Focused>,
}

impl Carried {
    pub fn new(who: Who, focused: &Entity<Focused>) -> Self {
        let focused = focused.clone();
        Self { who, focused }
    }

    /// Say beside the pointer what a drop would do.
    pub fn says(&self, words: impl Into<SharedString>, cx: &mut App) {
        let words = words.into();
        let ghost = self.focused.read(cx).carried.as_ref();
        if let Some(ghost) = ghost.and_then(WeakEntity::upgrade) {
            ghost.update(cx, |ghost, cx| {
                if ghost.says != words {
                    ghost.says = words;
                    cx.notify();
                }
            });
        }
    }

    /// For `on_drag`.
    pub fn lift(&self, grip: Point<Pixels>, _: &mut Window, cx: &mut App) -> Entity<Ghost> {
        let (seed, harness, name) = match &self.who {
            Who::New(spec) => (None, spec.harness, spec.harness.label().into()),
            Who::Agent(id) => match cx.fleet().agent(*id) {
                Some(agent) => (
                    Some(agent.persona.avatar_seed),
                    agent.spec.harness,
                    agent.persona.name.clone().into(),
                ),
                None => (None, HarnessKind::ClaudeCode, SharedString::default()),
            },
        };
        let ghost = cx.new(|_| Ghost {
            seed,
            harness,
            name,
            says: SharedString::default(),
            grip,
        });
        self.focused.update(cx, |focused, cx| {
            focused.carried = Some(ghost.downgrade());
            cx.notify();
        });
        ghost
    }

    /// What a drop on the card of `from` does, or why nothing.
    pub fn over(&self, from: AgentId, cx: &mut App) {
        if self.who == Who::Agent(from) {
            return self.says("", cx);
        }
        let words = {
            let fleet = cx.fleet();
            let giver = fleet.agent(from).map(|a| a.persona.name.clone());
            offer(&fleet, from, &self.who).map_or_else(
                |why| why,
                |_| {
                    let (taker, giver) = (name(&fleet, &self.who), giver.unwrap_or_default());
                    match self.who {
                        Who::Agent(_) => format!("Hand {taker} part of {giver}'s work"),
                        Who::New(_) => format!("Start {taker} for {giver}"),
                    }
                },
            )
        };
        self.says(words, cx);
    }

    /// Dropped on someone who has work to give.
    pub fn drop_on(&self, from: AgentId, cx: &mut App) {
        if self.who == Who::Agent(from) {
            return;
        }
        let offered = offer(&cx.fleet(), from, &self.who);
        match offered {
            Ok(handoff) => self
                .focused
                .update(cx, |focused, cx| focused.hand_off(Some(handoff), cx)),
            Err(why) => toast::failed(why, cx),
        }
    }
}

/// Follows the pointer.
pub struct Ghost {
    seed: Option<u64>,
    harness: HarnessKind,
    name: SharedString,
    says: SharedString,
    /// Where the row was taken. The kit keeps that point below the pointer.
    grip: Point<Pixels>,
}

impl Ghost {
    /// What the chat does with it.
    pub fn invitation(&self) -> String {
        match self.seed {
            Some(_) => format!("Write to {}", self.name),
            None => format!("Give {} a task", self.name),
        }
    }
}

impl Render for Ghost {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let hush = cx.hush();
        div()
            .pl(self.grip.x + px(12.))
            .pt(self.grip.y + px(10.))
            .child(
                h_flex()
                    .max_w(px(300.))
                    .pl(px(8.))
                    .pr(px(14.))
                    .py(px(7.))
                    .gap(px(9.))
                    .rounded(px(15.))
                    .border_1()
                    .border_color(hush.rim)
                    .bg(cx.theme().popover)
                    .shadow_lg()
                    .text_sm()
                    .text_color(cx.theme().foreground)
                    .child(match self.seed {
                        Some(seed) => AgentAvatar::from_seed(seed).into_any_element(),
                        None => HarnessGlyph::new(self.harness)
                            .size(px(20.))
                            .into_any_element(),
                    })
                    .child(
                        v_flex()
                            .min_w_0()
                            .child(div().font_semibold().child(self.name.clone()))
                            .when(!self.says.is_empty(), |this| {
                                this.child(
                                    div()
                                        .text_size(rems(0.7875))
                                        .line_height(relative(1.35))
                                        .text_color(cx.theme().muted_foreground)
                                        .child(self.says.clone()),
                                )
                            }),
                    ),
            )
    }
}

fn name(fleet: &Fleet, who: &Who) -> String {
    match who {
        Who::New(spec) => spec.harness.label().into(),
        Who::Agent(id) => fleet
            .agent(*id)
            .map_or_else(|| "Someone".into(), |a| a.persona.name.clone()),
    }
}

/// Whom `agent` could start. The daemon has the same rules and the last word.
fn helpers(fleet: &Fleet, agent: AgentId) -> Vec<AgentSpec> {
    let Some(mut at) = fleet.agent(agent) else {
        return Vec::new();
    };
    let Some(thread) = fleet.thread(at.thread) else {
        return Vec::new();
    };
    let (workers, limits) = match &thread.orchestration {
        Orchestration::Orchestrator {
            workers, limits, ..
        } => (workers.clone(), limits),
        Orchestration::Team { limits, .. } => (vec![at.spec.clone()], limits),
        _ => return Vec::new(),
    };
    for _ in 0..limits.max_depth {
        match at.origin {
            AgentOrigin::Thread => return workers,
            AgentOrigin::Native => break,
            AgentOrigin::Delegated => match at.parent.and_then(|id| fleet.agent(id)) {
                Some(parent) => at = parent,
                None => break,
            },
        }
    }
    Vec::new()
}

/// Lanes must not hear of each other, and stages have a fixed order.
pub fn shares_work(orchestration: &Orchestration) -> bool {
    matches!(
        orchestration,
        Orchestration::Orchestrator { .. } | Orchestration::Team { .. }
    )
}

fn is_busy(agent: &Of<Agent>) -> bool {
    is_active(agent) || !agent.queued.is_empty()
}

/// Whether tasks are never handed to it, busy or not.
fn stands_apart(fleet: &Fleet, agent: &Of<Agent>) -> Option<String> {
    let name = &agent.persona.name;
    let thread = fleet.thread(agent.thread)?;
    if !shares_work(&thread.orchestration) {
        return Some("Everyone on this thread keeps to their own part.".into());
    }
    if agent.origin == AgentOrigin::Native {
        return Some(format!(
            "{name} works inside another agent, where hush cannot reach it."
        ));
    }
    let led = matches!(thread.orchestration, Orchestration::Orchestrator { .. });
    (led && agent.id == thread.lead)
        .then(|| format!("{name} leads this thread. Write to it in the chat."))
}

/// The daemon to ask, or why `who` cannot take work from `from`.
fn check(fleet: &Fleet, from: AgentId, who: &Who) -> Result<DaemonId, String> {
    let gone = || "This agent is gone.".to_string();
    let giver = fleet.agent(from).ok_or_else(gone)?;
    let taker = match who {
        Who::Agent(id) => {
            let taker = fleet.agent(*id).ok_or_else(gone)?;
            if let Some(why) = stands_apart(fleet, &taker) {
                return Err(why);
            }
            taker
        }
        Who::New(spec) => {
            if !helpers(fleet, from).contains(spec) {
                let lead = fleet.thread(giver.thread).map(|t| t.lead);
                let lead = lead.filter(|lead| *lead != from);
                let lead = lead.and_then(|lead| fleet.agent(lead));
                let instead = lead.map(|lead| format!(" Choose {} for that.", lead.persona.name));
                let name = &giver.persona.name;
                return Err(format!(
                    "{name} cannot start anyone here.{}",
                    instead.unwrap_or_default()
                ));
            }
            giver
        }
    };
    let name = &taker.persona.name;
    if !taker.online {
        return Err(format!("The machine of {name} is out of reach."));
    }
    if matches!(who, Who::Agent(_)) && is_busy(&taker) {
        return Err(format!("{name} is still busy. Pick someone who is free."));
    }
    Ok(taker.daemon)
}

/// The form for `who` to take part of the work of `from`, or why not.
pub fn offer(fleet: &Fleet, from: AgentId, who: &Who) -> Result<Handoff, String> {
    check(fleet, from, who)?;
    let about = match who {
        // Its parent knows what it is for, and reads the result.
        Who::New(_) => None,
        Who::Agent(_) => fleet.agent(from).and_then(|giver| {
            let task = giver.task.as_ref()?;
            Some(format!("Part of {}'s work: {task}", giver.persona.name))
        }),
    };
    Ok(Handoff {
        who: Some(who.clone()),
        from,
        about,
    })
}

/// Whether anyone could take work from `agent` now.
pub fn can_hand_off(fleet: &Fleet, agent: &Of<Agent>) -> bool {
    agent.online
        && agent.origin != AgentOrigin::Native
        && (!helpers(fleet, agent.id).is_empty()
            || fleet.thread_agents(agent.thread).any(|other| {
                other.id != agent.id && check(fleet, agent.id, &Who::Agent(other.id)).is_ok()
            }))
}

/// Nobody can hand out more freedom than they have.
fn granted(spec: &AgentSpec, parent: Option<&AgentSpec>) -> Permission {
    let rank = |permission: Permission| match permission {
        Permission::Plan => 0,
        Permission::Ask => 1,
        Permission::AcceptEdits => 2,
        Permission::Full => 3,
    };
    let both = [Some(spec), parent].into_iter().flatten();
    let least = both.map(|spec| spec.permission).min_by_key(|p| rank(*p));
    least.unwrap_or_default()
}

fn freedom(permission: Permission) -> &'static str {
    match permission {
        Permission::Plan => "It reads and plans, and changes nothing.",
        Permission::Ask => "It asks before edits and commands.",
        Permission::AcceptEdits => "It edits freely and asks before commands.",
        Permission::Full => "It never asks before it acts.",
    }
}

/// The task comes first: its beginning becomes the title of the work.
fn message(task: &str, about: Option<&String>) -> String {
    match about {
        None => task.to_string(),
        Some(about) => {
            let quoted: Vec<_> = about.lines().map(|line| format!("> {line}")).collect();
            format!("{task}\n\nFor context:\n\n{}", quoted.join("\n"))
        }
    }
}

pub struct Form {
    thread: ThreadId,
    focused: Entity<Focused>,
    task: Entity<TextareaState>,
    problem: Option<SharedString>,
    sending: bool,
    _subscriptions: [Subscription; 2],
}

/// What the form says about its handoff, read from the fleet at once.
struct Shown {
    giver: AnyElement,
    choices: Vec<AnyElement>,
    /// Where it works, what it may do, and what happens afterwards.
    terms: Vec<String>,
    refused: Option<String>,
    button: String,
}

impl Form {
    pub fn new(
        thread: ThreadId,
        focused: Entity<Focused>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let task = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(4, 12)
                .placeholder("What should it do?")
        });
        Self {
            thread,
            problem: None,
            sending: false,
            _subscriptions: [
                cx.subscribe(&task, |this, _, event, cx| {
                    if let InputEvent::Change = event {
                        this.problem = None;
                        cx.notify();
                    }
                }),
                cx.observe(&focused, |this, _, cx| {
                    this.problem = None;
                    cx.notify();
                }),
            ],
            focused,
            task,
        }
    }

    pub fn write(&self, window: &mut Window, cx: &mut Context<Self>) {
        if !is_touch(cx) {
            self.task.update(cx, |task, cx| task.focus(window, cx));
        }
    }

    fn text(&self, cx: &App) -> String {
        self.task.read(cx).value().trim().to_string()
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        self.focused.update(cx, |f, cx| f.hand_off(None, cx));
    }

    fn hand_over(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let task = self.text(cx);
        let handoff = self.focused.read(cx).hand.clone();
        let Some(handoff) = handoff.filter(|_| !self.sending && !task.is_empty()) else {
            return;
        };
        let Some(who) = handoff.who.clone() else {
            return;
        };
        // It may have become busy since it was chosen.
        let checked = {
            let fleet = cx.fleet();
            check(&fleet, handoff.from, &who).and_then(|daemon| {
                let refused = refusal(&fleet, daemon, &who);
                refused.map_or(Ok((daemon, name(&fleet, &who))), Err)
            })
        };
        let (daemon, name) = match checked {
            Ok(checked) => checked,
            Err(why) => {
                self.problem = Some(why.into());
                return cx.notify();
            }
        };
        let task = message(&task, handoff.about.as_ref());
        let request = match &who {
            Who::New(worker) => Request::StartWorker {
                parent: handoff.from,
                worker: worker.clone(),
                task,
            },
            Who::Agent(agent) => Request::Send {
                agent: *agent,
                text: task,
                images: Vec::new(),
            },
        };
        self.sending = true;
        self.problem = None;
        cx.notify();
        let sent = cx.call(daemon, request);
        cx.spawn_in(window, async move |this, cx| {
            let failure = match sent.await {
                Ok(answer) => {
                    let agent = match (answer, who) {
                        (Response::Worker { agent }, _) | (_, Who::Agent(agent)) => Some(agent),
                        _ => None,
                    };
                    let _ = this.update_in(cx, |this, window, cx| {
                        this.finish(&handoff, agent, window, cx);
                    });
                    return;
                }
                Err(failure) => failure,
            };
            let why = match failure.code {
                ErrorCode::OutcomeUnknown => format!(
                    "The answer got lost. See on the map whether {name} works on it before you \
                     try again."
                ),
                _ => failure.message,
            };
            let told = this.update(cx, |this, cx| {
                this.sending = false;
                this.problem = Some(why.clone().into());
                cx.notify();
                this.focused.read(cx).hand.is_some()
            });
            if !told.unwrap_or(false) {
                let _ = cx.update(|_, cx| {
                    toast::failed(format!("{name} did not get the task: {why}"), cx)
                });
            }
        })
        .detach();
    }

    fn finish(
        &mut self,
        handoff: &Handoff,
        agent: Option<AgentId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.sending = false;
        self.task
            .update(cx, |task, cx| task.set_value("", window, cx));
        self.focused.update(cx, |focused, cx| {
            // Unless the user has gone on to something else.
            if focused.hand.as_ref() == Some(handoff) {
                focused.select(agent, cx);
            }
        });
        cx.notify();
    }

    fn choice(
        &self,
        at: usize,
        who: Who,
        handoff: &Handoff,
        fleet: &Fleet,
        cx: &App,
    ) -> AnyElement {
        let theme = cx.theme();
        let quiet = theme.muted_foreground;
        let on = handoff.who.as_ref() == Some(&who);
        let name = name(fleet, &who);
        let (picture, spec, note) = match &who {
            Who::New(spec) => {
                let machine = fleet
                    .agent(handoff.from)
                    .and_then(|giver| fleet.machine_of(giver.daemon));
                let picture = HarnessGlyph::new(spec.harness).size(px(20.));
                let spec = people::tuning(spec, machine.as_ref(), quiet);
                (picture.into_any_element(), spec, "new")
            }
            Who::Agent(id) => {
                let Some(agent) = fleet.agent(*id) else {
                    return Empty.into_any_element();
                };
                let note = match agent.online {
                    false => "out of reach",
                    true if is_busy(&agent) => "busy",
                    true => "free",
                };
                let picture = AgentAvatar::new(&agent).on(theme.sidebar);
                let spec = people::spec(&agent, fleet, quiet);
                (picture.into_any_element(), spec, note)
            }
        };
        let can = matches!(note, "new" | "free") && !self.sending;
        let (focused, task) = (self.focused.clone(), self.task.clone());
        let handoff = handoff.clone();
        pressable(("taker", at), format!("{name}, {note}"), cx)
            .role(Role::RadioButton)
            .aria_selected(on)
            .w_full()
            .for_fingers(cx)
            .px(px(9.))
            .py(px(6.))
            .gap(px(11.))
            .rounded(px(13.))
            .when(on, |this| this.bg(cx.hush().raise))
            .when(!on && can, |this| {
                this.hover(|this| this.bg(cx.hush().wash))
            })
            .when(!can, |this| {
                this.opacity(0.5).cursor_default().tab_stop(false)
            })
            .child(
                h_flex()
                    .flex_none()
                    .size(px(28.))
                    .justify_center()
                    .child(picture),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        h_flex()
                            .gap(px(7.))
                            .child(div().min_w_0().truncate().font_semibold().child(name))
                            .child(small(note, cx)),
                    )
                    .child(spec),
            )
            .child(
                Icon::new(if on {
                    IconName::CircleCheck
                } else {
                    IconName::Circle
                })
                .size(px(16.))
                .flex_none()
                .text_color(if on { theme.primary } else { cx.hush().faint }),
            )
            .when(can, |this| {
                this.on_click(move |event, window, cx| {
                    let who = Some(who.clone());
                    let handoff = Handoff {
                        who,
                        ..handoff.clone()
                    };
                    focused.update(cx, |f, cx| f.hand_off(Some(handoff), cx));
                    // From the keyboard one may want to go on to the next.
                    if !is_touch(cx) && matches!(event, ClickEvent::Mouse(_)) {
                        task.update(cx, |task, cx| task.focus(window, cx));
                    }
                })
            })
            .into_any_element()
    }

    fn read(&self, handoff: &Handoff, cx: &App) -> Option<Shown> {
        let fleet = cx.fleet();
        let giver = fleet.agent(handoff.from)?;
        let mut takers: Vec<Who> = helpers(&fleet, giver.id)
            .into_iter()
            .map(Who::New)
            .collect();
        let mut others: Vec<_> = fleet
            .thread_agents(self.thread)
            .filter(|a| a.id != giver.id && stands_apart(&fleet, a).is_none())
            .collect();
        others.sort_by_key(|a| !a.online || is_busy(a));
        takers.extend(others.iter().map(|a| Who::Agent(a.id)));
        let choices = takers.into_iter().enumerate();
        let choices = choices
            .map(|(at, who)| self.choice(at, who, handoff, &fleet, cx))
            .collect();

        let mut terms = Vec::new();
        let mut refused = None;
        let mut button = "Choose who takes it".to_string();
        if let Some(who) = &handoff.who {
            let taker = match who {
                Who::Agent(id) => fleet.agent(*id),
                Who::New(_) => None,
            };
            let place = |agent: &Of<Agent>| {
                let machine = fleet.machine(agent.machine);
                machine.map_or("its machine".into(), |m| m.name.clone())
            };
            let (spec, reader) = match (who, &taker) {
                (Who::New(spec), _) => {
                    terms.push(format!(
                        "It starts on {} in the same folder as {}, with the {} account there.",
                        place(&giver),
                        giver.persona.name,
                        spec.harness.label()
                    ));
                    button = format!("Start {}", spec.harness.label());
                    terms.push(freedom(granted(spec, Some(&giver.spec))).into());
                    (Some(spec), Some(giver.id))
                }
                (_, Some(taker)) => {
                    terms.push(format!(
                        "It goes on where it is on {}, with the {} account there.",
                        place(taker),
                        taker.spec.harness.label()
                    ));
                    button = format!("Hand it to {}", taker.persona.name);
                    terms.push(freedom(taker.spec.permission).into());
                    let started = taker.origin == AgentOrigin::Delegated;
                    (Some(&taker.spec), taker.parent.filter(|_| started))
                }
                _ => (None, None),
            };
            if let Some(reader) = reader.and_then(|id| fleet.agent(id)) {
                terms.push(format!(
                    "When it is done, {} reads the result and carries on.",
                    reader.persona.name
                ));
            }
            refused = match check(&fleet, giver.id, who) {
                Err(why) => Some(why),
                Ok(daemon) => spec.and_then(|_| refusal(&fleet, daemon, who)),
            };
        }
        let name = giver.persona.name.clone();
        Some(Shown {
            giver: h_flex()
                .gap(px(11.))
                .child(AgentAvatar::new(&giver).on(cx.theme().sidebar))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .font_semibold()
                                .child(format!("{name} hands over a task")),
                        )
                        .child(small("Nothing is sent until you confirm it below.", cx)),
                )
                .into_any_element(),
            choices,
            terms,
            refused,
            button,
        })
    }
}

/// Why its harness cannot run there.
fn refusal(fleet: &Fleet, daemon: DaemonId, who: &Who) -> Option<String> {
    let machine = fleet.machine_of(daemon)?;
    match who {
        Who::New(spec) => agent_spec::refusal(spec, &machine.harnesses),
        Who::Agent(id) => agent_spec::refusal(&fleet.agent(*id)?.spec, &machine.harnesses),
    }
}

fn small(words: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .text_size(rems(0.7875))
        .line_height(relative(1.4))
        .text_color(cx.theme().muted_foreground)
        .child(words.into())
}

impl Render for Form {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let handoff = self.focused.read(cx).hand.clone();
        let Some((handoff, shown)) = handoff.and_then(|it| Some((it.clone(), self.read(&it, cx)?)))
        else {
            return div()
                .px(px(18.))
                .child(small("This agent is gone.", cx))
                .into_any_element();
        };
        let ready = handoff.who.is_some()
            && shown.refused.is_none()
            && !self.sending
            && !self.text(cx).is_empty();
        let problem = self.problem.clone().or(shown.refused.map(Into::into));
        let failed = cx.hush().failed;
        v_flex()
            .id("handoff")
            .test_support()
            .key_context(CONTEXT)
            .role(Role::Group)
            .aria_label("Hand off")
            .on_action(cx.listener(|this, _: &HandOver, window, cx| this.hand_over(window, cx)))
            .on_action(cx.listener(|this, _: &CloseHandoff, _, cx| this.close(cx)))
            .size_full()
            .overflow_y_scroll()
            .px(px(18.))
            .pb(px(18.))
            .gap(px(14.))
            .child(div().flex_none().child(shown.giver))
            .child(
                v_flex()
                    .id("takers")
                    .role(Role::RadioGroup)
                    .aria_label("Who takes it")
                    .flex_none()
                    .child(section("Who takes it"))
                    .children(shown.choices),
            )
            .child(
                v_flex()
                    .flex_none()
                    .gap(px(6.))
                    .child(section("Task"))
                    .child(
                        div().id("handoff-task").test_support().child(
                            Textarea::new(&self.task)
                                .aria_label("Task")
                                .disabled(self.sending),
                        ),
                    ),
            )
            .children(handoff.about.clone().map(|about| {
                h_flex()
                    .id("sent-along")
                    .test_support()
                    .role(Role::Group)
                    .aria_label(format!("Sent along: {about}"))
                    .flex_none()
                    .items_start()
                    .gap(px(8.))
                    .pl(px(11.))
                    .border_l_2()
                    .border_color(cx.theme().primary)
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(small("Sent along", cx))
                            .child(div().line_clamp(4).child(about)),
                    )
                    .child(
                        pressable("leave-out", "Do not send this along", cx)
                            .size(px(26.))
                            .for_fingers(cx)
                            .justify_center()
                            .rounded_full()
                            .hover(|this| this.bg(cx.hush().wash))
                            .child(Icon::new(IconName::X).size(px(14.)))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let about = None;
                                let handoff = Handoff {
                                    about,
                                    ..handoff.clone()
                                };
                                this.focused
                                    .update(cx, |f, cx| f.hand_off(Some(handoff), cx));
                            })),
                    )
            }))
            .children((!shown.terms.is_empty()).then(|| {
                v_flex()
                    .flex_none()
                    .gap(px(3.))
                    .children(shown.terms.into_iter().map(|words| small(words, cx)))
            }))
            .children(problem.map(|problem| {
                div()
                    .id("handoff-problem")
                    .test_support()
                    .role(Role::Status)
                    .aria_label(problem.clone())
                    .flex_none()
                    .px_3()
                    .py_2()
                    .rounded(cx.theme().radius)
                    .bg(failed.opacity(0.12))
                    .child(problem)
            }))
            .child(
                Button::new("hand-over")
                    .primary()
                    .flex_none()
                    .w_full()
                    .for_fingers(cx)
                    .label(shown.button)
                    .loading(self.sending)
                    .disabled(!ready)
                    .on_click(cx.listener(|this, _, window, cx| this.hand_over(window, cx))),
            )
            .into_any_element()
    }
}
