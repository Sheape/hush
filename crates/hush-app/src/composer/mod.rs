//! Where the user writes to an agent, with the requests that wait for an answer docked
//! above it. See "Requests" and "Composer" in `docs/design/app.md`.

mod card;
pub mod drafts;
pub mod images;
pub mod prompt;
mod question;
mod requests;
mod verbatim;

use crate::{
    bind,
    fleet::{self, DaemonId, Fleet, FleetExt as _, Of, Topic},
    nav::{self, Route},
    palette::{self, Command},
    theme::ActiveHush as _,
    thread::Focused,
    ui::{AgentAvatar, AvatarSize, ForFingers as _, agent_spec::SpecButton, fmt, is_touch},
};
pub use card::everything_allowed;
use drafts::Draft;
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, Icon, Sizable as _, StyledExt as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        menu::{DropdownMenu as _, PopupMenuItem},
        tooltip::Tooltip,
        v_flex,
    },
    prelude::*,
    *,
};
use hush_core::{
    agent::{Agent, AgentOrigin, AgentSpec, Message, MessageKind},
    harness::Capabilities,
    ids::{AgentId, MessageId, ThreadId},
    limits::{AccountLimits, LimitWindow},
    project::ModeRun,
    time::Timestamp,
};
use hush_protocol::{ErrorCode, Failure, Request, Setting};
use prompt::{Prompt, PromptEvent};
use requests::{Cleared, Requests};

actions!(composer, [WriteMessage, AnswerRequest, InterruptAgent]);

const CONTEXT: &str = "Composer";
/// Title bar and the head of the thread.
const ABOVE: Pixels = px(164.);

pub(crate) fn init(cx: &mut App) {
    drafts::init(cx);
    card::init(cx);
    cx.set_global(Open::default());
    bind("escape", InterruptAgent, Some(CONTEXT), cx);
    bind("secondary-l", WriteMessage, None, cx);
    bind("secondary-j", AnswerRequest, None, cx);
    cx.on_action(|_: &WriteMessage, cx| {
        on_screen(cx, |this, window, cx| {
            this.prompt
                .update(cx, |prompt, cx| prompt.focus(window, cx))
        })
    });
    cx.on_action(|_: &AnswerRequest, cx| {
        on_screen(cx, |this, window, cx| {
            this.requests
                .update(cx, |requests, cx| requests.focus(window, cx))
        })
    });
    cx.on_action(|_: &InterruptAgent, cx| on_screen(cx, |this, _, cx| this.interrupt(cx)));
    palette::register(cx, |cx| {
        if !matches!(nav::current(cx), Route::Thread(_)) {
            return Vec::new();
        }
        vec![
            Command::action("Write a message", IconName::SquarePen, WriteMessage),
            Command::action("Answer what waits for you", IconName::Bell, AnswerRequest)
                .keywords(["approve", "allow", "deny", "question"]),
            Command::action("Interrupt the agent", IconName::Square, InterruptAgent)
                .keywords(["stop", "cancel"]),
        ]
    });
}

/// The composers that exist, for shortcuts that work wherever the focus is.
#[derive(Default)]
struct Open(Vec<(ThreadId, AnyWindowHandle, WeakEntity<Composer>)>);
impl Global for Open {}

/// Do something with the composer of the thread on screen.
fn on_screen(
    cx: &mut App,
    act: impl FnOnce(&mut Composer, &mut Window, &mut Context<Composer>) + 'static,
) {
    let Route::Thread(current) = nav::current(cx) else {
        return;
    };
    let open = &cx.global::<Open>().0;
    let found = open
        .iter()
        .rev()
        .find(|(thread, _, composer)| *thread == current && composer.upgrade().is_some());
    let Some((_, window, composer)) = found.cloned() else {
        return;
    };
    // The window is busy handing out the action.
    cx.defer(move |cx| {
        let _ = window.update(cx, |_, window, cx| {
            composer.update(cx, |composer, cx| act(composer, window, cx))
        });
    });
}

pub struct Composer {
    thread: ThreadId,
    focused: Entity<Focused>,
    prompt: Entity<Prompt>,
    requests: Entity<Requests>,
    /// Queued messages on their way back.
    leaving: Vec<MessageId>,
    _subscriptions: Vec<Subscription>,
}

/// What the composer has to know about the agent it writes to.
struct Target {
    daemon: DaemonId,
    online: bool,
    id: AgentId,
    seed: u64,
    name: String,
    spec: AgentSpec,
    active: bool,
    can: Capabilities,
    /// It lives inside another agent's harness, where hush cannot reach it.
    inside: Option<(AgentId, String)>,
    queued: Vec<Waiting>,
}

/// A message of the user that the agent has not read yet.
#[derive(Clone)]
struct Waiting {
    id: MessageId,
    text: SharedString,
    pictures: bool,
}

impl Waiting {
    fn new(message: &Message, run: Option<&ModeRun>) -> Self {
        // The start of a pipeline has the first stage's instructions around what was asked.
        let asked = run.map(|run| &run.request);
        let asked = asked.filter(|asked| {
            message.kind == MessageKind::Step && message.text.ends_with(asked.as_str())
        });
        Self {
            id: message.id,
            text: asked.unwrap_or(&message.text).clone().into(),
            pictures: !message.images.is_empty(),
        }
    }
}

impl Composer {
    pub fn new(
        thread: ThreadId,
        focused: Entity<Focused>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let prompt = cx.new(|cx| Prompt::new(thread.to_string(), 1, window, cx));
        let requests = cx.new(|cx| Requests::new(thread, window, cx));
        let topics = [
            Topic::Threads,
            Topic::Agents,
            Topic::Limits,
            Topic::Machines,
            Topic::Status,
        ];
        let _subscriptions = vec![
            fleet::repaint_on(topics, cx),
            cx.observe(&focused, |_, _, cx| cx.notify()),
            cx.subscribe_in(&prompt, window, |this, _, event, window, cx| match event {
                PromptEvent::Submit => this.send(window, cx),
                PromptEvent::Edited => cx.notify(),
            }),
            cx.subscribe_in(&requests, window, |this, _, Cleared, window, cx| {
                if !is_touch(cx) {
                    this.write(window, cx)
                }
            }),
            cx.observe_in(&nav::navigator(cx), window, |this, _, window, cx| {
                if nav::current(cx) == Route::Thread(this.thread) {
                    this.write_soon(window, cx);
                }
            }),
        ];
        let this = cx.weak_entity();
        let window_handle = window.window_handle();
        let open = &mut cx.global_mut::<Open>().0;
        open.retain(|(_, _, composer)| composer.upgrade().is_some());
        open.push((thread, window_handle, this));
        let this = Self {
            thread,
            focused,
            prompt,
            requests,
            leaving: Vec::new(),
            _subscriptions,
        };
        this.write_soon(window, cx);
        this
    }

    fn write(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.prompt
            .update(cx, |prompt, cx| prompt.focus(window, cx));
    }

    /// The shell takes the focus when it shows another page, so go after it.
    fn write_soon(&self, window: &mut Window, cx: &mut Context<Self>) {
        if is_touch(cx) {
            return; // the keyboard would cover what one came to read
        }
        let this = cx.weak_entity();
        window.defer(cx, move |window, cx| {
            let _ = this.update(cx, |this, cx| {
                if nav::current(cx) == Route::Thread(this.thread) {
                    this.write(window, cx);
                }
            });
        });
    }

    fn target(&self, cx: &App) -> Option<Target> {
        let fleet = cx.fleet();
        let thread = fleet.thread(self.thread)?;
        let (lead, run) = (thread.lead, thread.run.as_ref());
        let chosen = self.focused.read(cx).agent.and_then(|id| fleet.agent(id));
        let agent = chosen
            .filter(|a| a.thread == self.thread)
            .or_else(|| fleet.agent(lead))?;
        let machine = fleet.machine_of(agent.daemon);
        let harness = machine
            .as_ref()
            .and_then(|m| m.harnesses.iter().find(|h| h.kind == agent.spec.harness));
        let mine = agent.queued.iter().filter(|m| m.from.is_none());
        Some(Target {
            daemon: agent.daemon,
            online: agent.online,
            id: agent.id,
            seed: agent.persona.avatar_seed,
            name: agent.persona.name.clone(),
            spec: agent.spec.clone(),
            active: agent.status.is_active(),
            can: harness.map(|h| h.capabilities).unwrap_or_default(),
            inside: host(&fleet, agent).map(|a| (a.id, a.persona.name.clone())),
            queued: mine.map(|m| Waiting::new(m, run)).collect(),
        })
    }

    fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(target) = self.target(cx).filter(|t| t.inside.is_none()) else {
            return;
        };
        let refused = if !target.online {
            Some(format!(
                "{} is out of reach. Your text is kept here.",
                target.name
            ))
        } else if self.prompt.read(cx).has_images() && !target.can.images {
            let harness = target.spec.harness.label();
            Some(format!(
                "{harness} cannot look at pictures. Remove them to send this."
            ))
        } else {
            None
        };
        if let Some(why) = refused {
            return self
                .prompt
                .update(cx, |prompt, cx| prompt.complain(why, cx));
        }
        let Some(mut message) = self.prompt.update(cx, |prompt, cx| prompt.message(cx)) else {
            return;
        };
        self.prompt
            .update(cx, |prompt, cx| prompt.clear(window, cx));
        let images = message.images.iter().map(|p| (*p.upload).clone());
        let sent = cx.call(
            target.daemon,
            Request::Send {
                agent: target.id,
                text: message.text.trim().to_string(),
                images: images.collect(),
            },
        );
        let thread = self.thread;
        // Of the app, not of this view, which may be gone when the answer comes.
        cx.spawn(async move |_, cx| {
            if let Err(failure) = sent.await {
                cx.update(|cx| {
                    if nav::current(cx) != Route::Thread(thread) {
                        let why = format!("{} was not told: {}", target.name, failure.message);
                        crate::toast::failed(why, cx);
                    }
                    message.problem = Some(failure.message.into());
                    drafts::give_back(&thread.to_string(), message, cx);
                });
            }
        })
        .detach();
    }

    fn interrupt(&mut self, cx: &mut Context<Self>) {
        let target = self.target(cx);
        if let Some(target) = target.filter(|t| t.active && t.inside.is_none() && t.can.interrupt) {
            cx.send(target.daemon, Request::Interrupt { agent: target.id });
        }
    }

    /// Take back a message that waits. It returns to the field unless another one is being
    /// written there.
    fn take_back(&mut self, waiting: Waiting, window: &mut Window, cx: &mut Context<Self>) {
        let target = self.target(cx);
        let Some(target) = target.filter(|_| !self.leaving.contains(&waiting.id)) else {
            return;
        };
        let to_field = self.prompt.read(cx).is_empty(cx);
        let removed = cx.call(
            target.daemon,
            Request::RemoveQueued {
                agent: target.id,
                message: waiting.id,
            },
        );
        self.leaving.push(waiting.id);
        // The button that has the focus is about to go.
        self.write(window, cx);
        let thread = self.thread;
        // Detached: the text must come back even if the user has left the thread.
        cx.spawn(async move |this, cx| {
            let failure = removed.await.err();
            cx.update(|cx| {
                let _ = this.update(cx, |this, cx| {
                    this.leaving.retain(|id| *id != waiting.id);
                    cx.notify();
                });
                // Without an answer it may be gone, and the text with it.
                let unsure = |f: &Failure| f.code == ErrorCode::OutcomeUnknown;
                if to_field && failure.as_ref().is_none_or(unsure) {
                    let pictures = "Its pictures did not come back. Add them again.";
                    let pictures = waiting.pictures.then(|| pictures.into());
                    let draft = Draft {
                        text: waiting.text.to_string(),
                        images: Vec::new(),
                        problem: failure.map(|f| f.message.into()).or(pictures),
                    };
                    return drafts::give_back(&thread.to_string(), draft, cx);
                }
                let Some(Failure { message, .. }) = failure else {
                    return;
                };
                if nav::current(cx) != Route::Thread(thread) {
                    return crate::toast::failed(message, cx);
                }
                let _ = this.update(cx, |this, cx| {
                    this.prompt
                        .update(cx, |prompt, cx| prompt.complain(message, cx))
                });
            });
        })
        .detach();
        cx.notify();
    }

    /// Only what is different, so that a change from elsewhere stays.
    fn set_spec(&mut self, id: AgentId, spec: AgentSpec, cx: &mut Context<Self>) {
        let Some(old) = self.target(cx).filter(|t| t.id == id) else {
            return;
        };
        if spec == old.spec {
            return;
        }
        let changed = Request::SetAgent {
            agent: id,
            model: change(&old.spec.model, spec.model),
            effort: change(&old.spec.effort, spec.effort),
            permission: (spec.permission != old.spec.permission).then_some(spec.permission),
        };
        cx.send(old.daemon, changed);
    }

    /// Who gets the message. A menu when there is a choice.
    fn who(&self, target: &Target, cx: &mut Context<Self>) -> AnyElement {
        struct Choice {
            id: AgentId,
            seed: u64,
            name: SharedString,
            role: SharedString,
        }
        let choices: Vec<Choice> = {
            let fleet = cx.fleet();
            let agents = fleet.thread_agents(self.thread);
            let agents = agents.filter(|a| a.origin != AgentOrigin::Native);
            agents
                .map(|a| Choice {
                    id: a.id,
                    seed: a.persona.avatar_seed,
                    name: a.persona.name.clone().into(),
                    role: a.role.clone().into(),
                })
                .collect()
        };
        let many = choices.len() > 1;
        let face = AgentAvatar::from_seed(target.seed).size(AvatarSize::Small);
        let label = h_flex().min_w_0().gap(px(6.)).text_xs().child(face).child(
            div()
                .min_w_0()
                .truncate()
                .font_medium()
                .child(target.name.clone()),
        );
        if !many {
            return label
                .flex_none()
                .max_w(px(140.))
                .pl_1()
                .pr_2()
                .into_any_element();
        }
        let caret = Icon::new(IconName::ChevronDown).xsmall();
        let caret = caret.text_color(cx.theme().muted_foreground);
        let (focused, current) = (self.focused.clone(), target.id);
        Button::new("target")
            .small()
            .for_fingers(cx)
            .ghost()
            .flex_none()
            .max_w(px(140.))
            .accessibility_label(format!("To {}. Choose who gets the message", target.name))
            .tooltip("Choose who gets the message")
            .child(label.child(caret))
            .dropdown_menu_with_anchor(Anchor::BottomLeft, move |menu, _, _| {
                let menu = menu.scrollable(true).max_h(px(320.)).min_w(px(200.));
                choices.iter().fold(menu, |menu, choice| {
                    let (id, seed) = (choice.id, choice.seed);
                    let (name, role) = (choice.name.clone(), choice.role.clone());
                    let focused = focused.clone();
                    let row = PopupMenuItem::element(move |_, cx| {
                        h_flex()
                            .gap_2()
                            .child(AgentAvatar::from_seed(seed).size(AvatarSize::Small))
                            .child(name.clone())
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(role.clone()),
                            )
                    });
                    menu.item(row.checked(id == current).on_click(move |_, _, cx| {
                        focused.update(cx, |focused, cx| focused.select(Some(id), cx))
                    }))
                })
            })
            .into_any_element()
    }

    fn toolbar(&self, target: &Target, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let empty = self.prompt.read(cx).is_empty(cx);
        let (this, id) = (cx.weak_entity(), target.id);
        let locked = target
            .active
            .then_some("The permission can change once this turn ends.");
        let can_stop = target.active && target.can.interrupt && target.online;
        h_flex()
            .id("toolbar")
            .w_full()
            .min_w_0()
            .p_2()
            .pt_1()
            .gap_1()
            // Or stopping an agent would open the phone's keyboard.
            .when(is_touch(cx), |bar| {
                bar.on_click(|_, _, cx| cx.stop_propagation())
            })
            .child(self.who(target, cx))
            .child(
                h_flex().flex_1().min_w_0().child(
                    SpecButton::new(
                        "spec",
                        target.spec.clone(),
                        target.daemon,
                        move |spec, _, cx| {
                            let _ = this.update(cx, |this, cx| this.set_spec(id, spec, cx));
                        },
                    )
                    .fixed()
                    .permission_locked(locked)
                    .anchor(Anchor::BottomLeft),
                ),
            )
            .children(plan(target, cx))
            .when(can_stop, |this| {
                this.child(
                    Button::new("interrupt")
                        .small()
                        .for_fingers(cx)
                        .ghost()
                        .icon(IconName::Square)
                        .accessibility_label("Interrupt")
                        .tooltip_with_action("Interrupt", &InterruptAgent, Some(CONTEXT))
                        .on_click(cx.listener(|this, _, _, cx| this.interrupt(cx))),
                )
            })
            .child(
                Button::new("send")
                    .small()
                    .for_fingers(cx)
                    .primary()
                    .icon(IconName::ArrowUp)
                    .accessibility_label("Send")
                    .tooltip(match (target.active, target.can.steer) {
                        (false, _) => "Send (Enter)",
                        (true, true) => "Send into the running turn (Enter)",
                        (true, false) => "Send when this turn ends (Enter)",
                    })
                    .disabled(empty || !target.online)
                    .on_click(cx.listener(|this, _, window, cx| this.send(window, cx))),
            )
    }

    /// What the user said while the agent was busy and it has not read yet.
    fn queue(
        &self,
        queued: &[Waiting],
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        if queued.is_empty() {
            return None;
        }
        let quiet = cx.theme().muted_foreground;
        let (line, muted) = (cx.hush().hairline, cx.theme().muted);
        let radius = cx.theme().radius;
        let to_field = self.prompt.read(cx).is_empty(cx);
        let rows = queued.iter().enumerate().map(|(at, waiting)| {
            let whole = waiting.text.clone();
            let words = whole.replace('\n', " ");
            let leaving = self.leaving.contains(&waiting.id);
            let remove = Button::new(("take-back", at))
                .xsmall()
                .for_fingers(cx)
                .ghost()
                .icon(IconName::Close)
                .accessibility_label(format!("Take back: {words}"))
                .tooltip(if to_field {
                    "Take it back to the message field"
                } else {
                    "Remove it. What you are writing stays."
                })
                .disabled(leaving)
                .on_click({
                    let waiting = waiting.clone();
                    cx.listener(move |this, _, window, cx| {
                        this.take_back(waiting.clone(), window, cx)
                    })
                });
            h_flex()
                .id(("queued", at))
                .flex_none()
                .min_h(px(24.))
                .pl_2()
                .pr(px(2.))
                .gap_2()
                .rounded(radius)
                .border_1()
                .border_color(line)
                .bg(muted.opacity(0.5))
                .text_xs()
                .child(div().flex_none().text_color(quiet).child("Queued"))
                .child(
                    div()
                        .id("words")
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(words)
                        .tooltip(move |window, cx| Tooltip::new(whole.clone()).build(window, cx)),
                )
                .child(remove)
        });
        Some(
            v_flex()
                .id("queued")
                .test_support()
                .max_h(px(120.))
                .overflow_y_scroll()
                .px_2()
                .pt_2()
                .gap_1()
                .children(rows),
        )
    }

    fn writing(
        &self,
        target: &Target,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let hint = match target {
            Target { online: false, .. } => format!("{} is out of reach", target.name),
            Target {
                active: true, can, ..
            } if !can.steer => {
                format!("Queue a message for {}", target.name)
            }
            _ => format!("Message {}", target.name),
        };
        self.prompt
            .update(cx, |prompt, cx| prompt.set_placeholder(hint, window, cx));
        let (field, edge) = (cx.theme().input_background(), cx.theme().input);
        let edge = match self.prompt.read(cx).has_focus(window, cx) {
            true => cx.theme().ring,
            false => edge,
        };
        let field = v_flex()
            .id("composer")
            .key_context(CONTEXT)
            .on_action(cx.listener(|this, _: &InterruptAgent, _, cx| this.interrupt(cx)))
            .flex_none()
            .w_full()
            .rounded(cx.theme().radius_lg)
            .border_1()
            .border_color(edge)
            .bg(field)
            .children(self.queue(&target.queued, cx))
            .child(self.prompt.clone())
            .child(self.toolbar(target, cx))
            .on_click(cx.listener(|this, _, window, cx| this.write(window, cx)));
        prompt::takes_files(field, &self.prompt, cx).test_support()
    }
}

/// The agent whose harness runs `agent`, if hush cannot talk to it.
fn host<'a>(fleet: &'a Fleet, agent: Of<'a, Agent>) -> Option<Of<'a, Agent>> {
    let mut above = agent;
    while above.origin == AgentOrigin::Native {
        above = fleet.agent(above.parent?)?;
    }
    (above.id != agent.id).then_some(above)
}

/// What changes between two values that may be the harness's default.
fn change<T: PartialEq>(old: &Option<T>, new: Option<T>) -> Setting<T> {
    if new == *old {
        return Setting::Keep;
    }
    new.map_or(Setting::Default, Setting::Set)
}

/// What is left of the plan behind the agent's harness: its tightest window.
fn plan(target: &Target, cx: &App) -> Option<impl IntoElement + use<>> {
    let now = Timestamp::now();
    let fleet = cx.fleet();
    let machine = fleet.machine_of(target.daemon).map(|m| m.id);
    // The newest reading of the account may be from another machine.
    let accounts = fleet.all_limits();
    let mut accounts = accounts.iter().filter(|readings| {
        let here =
            |l: &Of<AccountLimits>| l.harness == target.spec.harness && Some(l.machine) == machine;
        readings.iter().any(here)
    });
    let limits = accounts.next()?.first()?;
    let left = |w: &LimitWindow| w.left_percent(now);
    let tightest = limits.windows.iter().map(left).min_by(f32::total_cmp)?;
    let color = match tightest {
        0.0..10.0 => cx.hush().failed,
        10.0..25.0 => cx.hush().waiting,
        _ => cx.theme().muted_foreground,
    };
    let windows = limits.windows.iter().map(|window| {
        let left = fmt::percent(left(window));
        let reset = window.resets_in(now).filter(|d| !d.is_zero());
        let reset = reset.map(|d| format!(", resets in {}", fmt::countdown(d)));
        format!("{}: {left} left{}", window.label, reset.unwrap_or_default())
    });
    let words = windows.collect::<Vec<_>>().join("\n");
    let hover = cx.theme().list_hover;
    Some(
        h_flex()
            .id("plan-limits")
            .test_support()
            .flex_none()
            .h(px(24.))
            .for_fingers(cx)
            .justify_center()
            .px(px(6.))
            .rounded(cx.theme().radius)
            .text_xs()
            .text_color(color)
            .hover(|this| this.bg(hover))
            .child(format!("{} left", fmt::percent(tightest)))
            .tooltip(move |window, cx| Tooltip::new(words.clone()).build(window, cx))
            .on_click(|_, _, cx| nav::go(Route::Usage, cx)),
    )
}

impl Render for Composer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::probe::rendered("composer", cx);
        let Some(target) = self.target(cx) else {
            return div().into_any_element();
        };
        let below = match &target.inside {
            None => self.writing(&target, window, cx).into_any_element(),
            Some((host, name)) => {
                let (focused, host) = (self.focused.clone(), *host);
                h_flex()
                    .id("read-only")
                    .test_support()
                    .w_full()
                    .flex_wrap()
                    .gap_2()
                    .p_3()
                    .justify_between()
                    .rounded(cx.theme().radius_lg)
                    .border_1()
                    .border_color(cx.hush().hairline)
                    .text_color(cx.theme().muted_foreground)
                    .child(format!(
                        "{} works for {name} and only listens to them.",
                        target.name
                    ))
                    .child(
                        Button::new("to-host")
                            .small()
                            .for_fingers(cx)
                            .outline()
                            .label(format!("Write to {name}"))
                            .on_click(move |_, _, cx| {
                                focused.update(cx, |f, cx| f.select(Some(host), cx))
                            }),
                    )
                    .into_any_element()
            }
        };
        let waiting = !self.requests.read(cx).is_empty();
        let tallest = (window.viewport_size().height - ABOVE).max(px(160.));
        v_flex()
            .flex_none()
            .w_full()
            .max_h(tallest)
            .px_3()
            .pb_3()
            .gap_2()
            .bg(cx.theme().background)
            .when(waiting, |this| this.child(self.requests.clone()))
            .child(below)
            .into_any_element()
    }
}
