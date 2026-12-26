//! Where the user writes to an agent, with the requests that wait for an answer docked
//! above it. See "Requests" and "Composer" in `docs/design/app.md`.

mod card;
pub mod drafts;
mod glass;
pub use glass::WithoutGlass;
pub mod images;
pub mod prompt;
mod question;
mod requests;
mod verbatim;

use crate::{
    bind,
    command_palette::{self, Command},
    fleet::{self, DaemonId, Fleet, FleetExt as _, Of, Topic},
    nav::{self, Route},
    shell::chrome::Glass as _,
    theme::ActiveHush as _,
    thread::{Focused, View},
    ui::{
        AgentAvatar, AvatarSize, FINGER, ForFingers as _, agent_spec::SpecButton, fmt, is_touch,
        keyboard_visible,
    },
};
pub use card::everything_allowed;
use drafts::Draft;
pub use drafts::Quote;
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, Icon, Sizable as _, StyledExt as _, WindowExt as _,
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
    agent::{Agent, AgentOrigin, AgentSpec, Message},
    harness::Capabilities,
    ids::{AgentId, ItemId, MessageId, ThreadId},
    limits::{AccountLimits, LimitWindow},
    time::Timestamp,
};
use hush_protocol::{ErrorCode, Failure, Request, Setting};
use prompt::{Prompt, PromptEvent};
use requests::{Cleared, Requests, SMALL};

actions!(composer, [WriteMessage, AnswerRequest, InterruptAgent]);

const CONTEXT: &str = "Composer";
/// Title bar and the head of the thread.
const ABOVE: Pixels = px(156.);
const WIDEST: Pixels = px(704.);
const COMPACT: Pixels = px(52.);
const ROUND: Pixels = px(29.);
/// Between the end of the transcript and what floats over it.
const GAP: Pixels = px(18.);
/// Between the requests and the field.
const APART: Pixels = px(8.);
/// How narrow the name of who gets the message may become.
const LEAST: Pixels = px(44.);
/// Around the row below the field's words, and between what stands in it.
const EDGE: Pixels = px(10.);
const BETWEEN: Pixels = px(4.);
const PLAN_EDGE: Pixels = px(6.);
/// How narrow the model may become.
const READABLE: Pixels = px(80.);
/// How far up the words below fade.
const FADE: Pixels = px(120.);
/// As wide as the transcript, and a little more.
const SHADE: Pixels = px(836.);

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
            if let Some(requests) = &this.requests {
                requests.update(cx, |requests, cx| requests.focus(window, cx))
            }
        })
    });
    cx.on_action(|_: &InterruptAgent, cx| on_screen(cx, |this, _, cx| this.interrupt(cx)));
    command_palette::register(cx, |cx| {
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

/// [`Composer::room`] is different now.
pub struct RoomChanged;

/// Floats over the lower end of its parent, which must be `relative`. A reply stands in
/// the flow instead.
pub struct Composer {
    thread: ThreadId,
    /// Where a side conversation began, if this writes to one.
    head: Option<ItemId>,
    focused: Entity<Focused>,
    prompt: Entity<Prompt>,
    /// Not above a reply.
    requests: Option<Entity<Requests>>,
    /// Whether this window can have the system's glass.
    glass: bool,
    room: Pixels,
    /// How large the field is.
    field: Size<Pixels>,
    available: Pixels,
    rows: usize,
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
    fn new(message: &Message) -> Option<Self> {
        Some(Self {
            id: message.id,
            text: message.user_text()?.to_owned().into(),
            pictures: !message.images.is_empty(),
        })
    }
}

impl EventEmitter<RoomChanged> for Composer {}

impl Composer {
    pub fn new(
        thread: ThreadId,
        focused: Entity<Focused>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self::plain(thread, focused, thread.to_string(), 2, window, cx);
        let requests = cx.new(|cx| Requests::new(thread, this.focused.clone(), window, cx));
        this._subscriptions.extend([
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
            // The user may come back from changing how much shines through.
            cx.observe_window_activation(window, |_, _, cx| cx.notify()),
        ]);
        this.requests = Some(requests);
        this.glass = glass::is_supported(window);
        let handle = (thread, window.window_handle(), cx.weak_entity());
        let open = &mut cx.global_mut::<Open>().0;
        open.retain(|(_, _, composer)| composer.upgrade().is_some());
        open.push(handle);
        this.write_soon(window, cx);
        this
    }

    /// Writes to `agent` in the side conversation that began with `head`.
    pub fn reply(
        thread: ThreadId,
        head: ItemId,
        agent: AgentId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focused = cx.new(|cx| {
            let mut focused = Focused::default();
            focused.select(Some(agent), cx);
            focused
        });
        let mut this = Self::plain(thread, focused, format!("{thread}/{head}"), 1, window, cx);
        this.head = Some(head);
        this
    }

    fn plain(
        thread: ThreadId,
        focused: Entity<Focused>,
        draft: String,
        rows: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let prompt = cx.new(|cx| Prompt::new(draft, rows, window, cx));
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
        ];
        Self {
            thread,
            head: None,
            focused,
            prompt,
            requests: None,
            glass: false,
            room: px(0.),
            field: Size::default(),
            available: px(0.),
            rows,
            leaving: Vec::new(),
            _subscriptions,
        }
    }

    /// What the end of the transcript must keep free to be read in full.
    pub fn room(&self) -> Pixels {
        self.room
    }

    /// Put what the user wants to talk about above their message.
    pub fn quote(&mut self, quote: Quote, window: &mut Window, cx: &mut Context<Self>) {
        self.prompt.update(cx, |prompt, cx| prompt.quote(quote, cx));
        self.write(window, cx);
    }

    /// Give the field the keyboard.
    pub fn write(&self, window: &mut Window, cx: &mut Context<Self>) {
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
        let recipient = self.focused.read(cx).recipient(thread.lead);
        let agent = fleet.agent(recipient).filter(|a| a.thread == self.thread)?;
        let machine = fleet.machine_of(agent.daemon);
        let harness = machine
            .as_ref()
            .and_then(|m| m.harnesses.iter().find(|h| h.kind == agent.spec.harness));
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
            queued: agent.queued.iter().filter_map(Waiting::new).collect(),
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
        let (agent, text) = (target.id, message.to_send());
        let images = message.images.iter().map(|p| (*p.upload).clone());
        let images = images.collect();
        let request = match self.head {
            None => Request::Send {
                agent,
                text,
                images,
            },
            Some(head) => Request::ReplyTo {
                agent,
                head,
                text,
                images,
            },
        };
        let sent = cx.call(target.daemon, request);
        let (thread, draft) = (self.thread, self.prompt.read(cx).key().to_string());
        // Of the app, not of this view, which may be gone when the answer comes.
        cx.spawn(async move |_, cx| {
            if let Err(failure) = sent.await {
                cx.update(|cx| {
                    if nav::current(cx) != Route::Thread(thread) {
                        let why = format!("{} was not told: {}", target.name, failure.message);
                        crate::toast::failed(why, cx);
                    }
                    message.problem = Some(failure.message.into());
                    drafts::give_back(&draft, message, cx);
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

    /// Whether a message can return to the field without mixing with another.
    fn is_free(&self, cx: &App) -> bool {
        let prompt = self.prompt.read(cx);
        prompt.is_empty(cx) && !prompt.has_quotes()
    }

    /// Take back a message that waits. It returns to the field unless another one is being
    /// written there.
    fn take_back(&mut self, waiting: Waiting, window: &mut Window, cx: &mut Context<Self>) {
        let target = self.target(cx);
        let Some(target) = target.filter(|_| !self.leaving.contains(&waiting.id)) else {
            return;
        };
        let to_field = self.is_free(cx);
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
                        problem: failure.map(|f| f.message.into()).or(pictures),
                        ..Draft::default()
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

    /// Who gets the message. A menu when there is a choice. Without its name if that would
    /// be cut to a letter: the field says it too.
    fn who(
        &self,
        target: &Target,
        named: bool,
        widest: Pixels,
        cx: &mut Context<Self>,
    ) -> AnyElement {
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
        let face = AgentAvatar::from_seed(target.seed);
        let label = h_flex()
            .min_w_0()
            .gap(px(8.))
            .child(face)
            .when(named, |label| {
                let name = div().min_w_0().truncate().font_semibold();
                label.child(name.child(target.name.clone()))
            })
            // A side talk is as narrow as a phone.
            .when(!is_touch(cx) && self.head.is_none(), |label| {
                label.child(
                    div()
                        .flex_none()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(target.spec.harness.label()),
                )
            });
        if !many || self.head.is_some() {
            return label
                .min_w(LEAST)
                .max_w(widest)
                .pl(px(4.))
                .pr(px(8.))
                .into_any_element();
        }
        let caret = Icon::new(IconName::ChevronDown).size(px(12.));
        let caret = caret.text_color(cx.theme().muted_foreground);
        let (focused, current) = (self.focused.clone(), target.id);
        Button::new("target")
            .small()
            .for_fingers(cx)
            .ghost()
            .flex_shrink(1.)
            .min_w(LEAST)
            .h(px(36.))
            .px(px(8.))
            .max_w(widest)
            .rounded(px(18.))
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

    fn toolbar(
        &self,
        target: &Target,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let empty = self.prompt.read(cx).is_empty(cx);
        let (this, id) = (cx.weak_entity(), target.id);
        let locked = target
            .active
            .then_some("The permission can change once this turn ends.");
        let can_stop = target.active && target.can.interrupt && target.online;
        let round = match is_touch(cx) {
            true => FINGER,
            false => px(36.),
        };
        let buttons = (round + BETWEEN) * (1. + f32::from(u8::from(can_stop)));
        // The name and the model come first, each with a few letters beside its picture and
        // arrow. Then the plan. A side talk has no measure and no plan.
        let letters = window.rem_size();
        let (name, model) = (px(56.) + letters * 3., px(32.) + letters * 3.5);
        let room = self.field.width - (EDGE + px(1.)) * 2. - BETWEEN - buttons;
        let spare = room - name - model;
        let stacked = self.is_narrow(window, cx);
        let named = self.head.is_some() || stacked || spare >= px(0.);
        let widest = match is_touch(cx) {
            true if stacked => room,
            true => px(140.),
            false => px(240.),
        };
        let plan = match self.head {
            None => plan(target, spare - BETWEEN, window, cx),
            Some(_) => None,
        };
        let who = self.who(target, named, widest, cx);
        let model = SpecButton::new(
            "spec",
            target.spec.clone(),
            target.daemon,
            move |spec, _, cx| {
                let _ = this.update(cx, |this, cx| this.set_spec(id, spec, cx));
            },
        )
        .fixed()
        .permission_locked(locked)
        .anchor(Anchor::BottomLeft);
        h_flex()
            .id("toolbar")
            .w_full()
            .min_w_0()
            .when(stacked, |bar| bar.flex_wrap())
            .px(EDGE)
            .pb(EDGE)
            .gap(BETWEEN)
            // Or stopping an agent would open the phone's keyboard.
            .when(is_touch(cx), |bar| {
                bar.on_click(|_, _, cx| cx.stop_propagation())
            })
            .map(|bar| match stacked {
                true => bar
                    .child(h_flex().w_full().child(model))
                    .child(div().flex_1().min_w(LEAST).child(who)),
                false => bar
                    .child(div().min_w(LEAST).child(who))
                    .child(h_flex().flex_1().min_w(READABLE).child(model)),
            })
            .children(plan)
            .when(can_stop, |this| {
                this.child(
                    Button::new("interrupt")
                        .with_size(px(36.))
                        .rounded(px(18.))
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
                    .with_size(px(36.))
                    .rounded(px(18.))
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
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        if queued.is_empty() {
            return None;
        }
        let quiet = cx.theme().muted_foreground;
        let (line, muted) = (cx.hush().hairline, cx.theme().muted);
        let radius = cx.theme().radius;
        let to_field = self.is_free(cx);
        let letters = window.rem_size();
        let narrow = is_touch(cx) && self.field.width < letters * 10.;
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
                .map(|row| {
                    let label = div().flex_none().text_color(quiet).child("Queued");
                    let words =
                        div().id("words").min_w_0().truncate().child(words).tooltip(
                            move |window, cx| Tooltip::new(whole.clone()).build(window, cx),
                        );
                    match narrow {
                        true => row.child(v_flex().flex_1().min_w_0().child(label).child(words)),
                        false => row.child(label).child(words.flex_1()),
                    }
                })
                .child(remove)
        });
        Some(
            v_flex()
                .id("queued")
                .test_support()
                .max_h(px(120.).max(letters * 3.5))
                .overflow_y_scroll()
                .px_2()
                .pt_2()
                .gap_1()
                .children(rows),
        )
    }

    fn compact(&self, target: &Target, window: &Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let label: SharedString = format!("Message {}", target.name).into();
        h_flex()
            .id("compose-message")
            .role(Role::Button)
            .aria_label(label.clone())
            .tab_index(0)
            .w_full()
            .h(COMPACT)
            .px(px(12.))
            .gap(px(10.))
            .text_size(window.rem_size().min(px(22.)))
            .text_color(cx.theme().muted_foreground)
            .child(AgentAvatar::from_seed(target.seed))
            .child(div().flex_1().min_w_0().truncate().child(label))
            .child(Icon::new(IconName::Pencil).size(px(18.)))
            .on_click(cx.listener(|this, _, window, cx| this.write(window, cx)))
    }

    fn writing(
        &self,
        target: &Target,
        short: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let name = &target.name;
        let hints: [SharedString; 3] = match target {
            Target { online: false, .. } => [
                format!("{name} is out of reach").into(),
                "Out of reach".into(),
                "Offline".into(),
            ],
            Target {
                active: true, can, ..
            } if !can.steer => [
                format!("Queue a message for {name}").into(),
                format!("Queue for {name}").into(),
                "Queue".into(),
            ],
            _ => [
                format!("Message {name}").into(),
                "Message".into(),
                "Message".into(),
            ],
        };
        let letters = window.rem_size();
        let room = self.field.width - letters * 1.5 - px(4.);
        let size = prompt::TEXT.to_pixels(letters);
        let any = !is_touch(cx) || self.field.width == px(0.);
        let hint = hints
            .iter()
            .find(|hint| any || width_of(hint, size, window) <= room)
            .unwrap_or(&hints[2]);
        let (least, most) = match (is_touch(cx) && self.available > px(0.), short) {
            (false, _) => (self.rows, 8),
            (true, true) if self.available < letters * 10. => (1, 1),
            (true, true) => (1, 2),
            (true, false) => {
                let lines = (self.available * 0.4 / (letters * 1.25)) as usize;
                (self.rows, lines.clamp(self.rows, 8))
            }
        };
        self.prompt.update(cx, |prompt, cx| {
            prompt.fit(
                least,
                most,
                short && self.focused.read(cx).view != View::Chat,
                cx,
            );
            prompt.set_labeled_placeholder(hint.clone(), hints[0].clone(), window, cx);
        });
        let edge = match self.prompt.read(cx).has_focus(window, cx) {
            true => cx.theme().primary.opacity(0.55),
            false => transparent_black(),
        };
        let queue = match self.head {
            None if !short => self.queue(&target.queued, window, cx),
            _ => None,
        };
        let field = v_flex()
            .id("composer")
            .key_context(CONTEXT)
            .on_action(cx.listener(|this, _: &InterruptAgent, _, cx| this.interrupt(cx)))
            .flex_none()
            .w_full()
            .border_1()
            .border_color(edge)
            .children(queue)
            .child(self.prompt.clone())
            .child(self.toolbar(target, window, cx))
            .on_click(cx.listener(|this, _, window, cx| this.write(window, cx)));
        prompt::takes_files(field, &self.prompt, cx)
    }

    /// Lay the field on glass, or on what stands in for it.
    fn on_surface(&self, field: Stateful<Div>, cx: &App) -> AnyElement {
        // The words below must not hear what is meant for the field, but still scroll.
        let field = field.block_mouse_except_scroll();
        if self.head.is_some() {
            let field = field.rounded(px(22.)).bg(cx.hush().card);
            let field = field.shadow(vec![rim(cx)]);
            return field.test_support().into_any_element();
        }
        if self.glass && glass::is_wanted(cx) {
            return glass::on_glass(field.rounded(ROUND).test_support(), ROUND);
        }
        let field = field.glass_float(cx).rounded(ROUND).test_support();
        // It lets a little through, and words cannot be blurred.
        let page = div().w_full().flex_none().rounded(ROUND);
        page.bg(cx.theme().background)
            .child(field)
            .into_any_element()
    }

    fn measured(&mut self, height: Pixels, cx: &mut Context<Self>) {
        if self.room != height {
            self.room = height;
            cx.emit(RoomChanged);
        }
    }

    fn is_narrow(&self, window: &Window, cx: &App) -> bool {
        let letters = window.rem_size();
        is_touch(cx)
            && self.field.width > px(0.)
            && self.field.width < px(192.) + letters * 4.2
            && (self.head.is_some() || self.available > letters * 6.)
    }

    fn area_measured(&mut self, height: Pixels, cx: &mut Context<Self>) {
        if self.available != height {
            self.available = height;
            cx.notify();
        }
    }

    fn field_measured(&mut self, size: Size<Pixels>, cx: &mut Context<Self>) {
        if self.field != size {
            self.field = size;
            cx.notify();
        }
    }
}

fn rim(cx: &App) -> BoxShadow {
    BoxShadow::new(px(0.), px(0.), cx.hush().rim)
        .spread_radius(px(1.))
        .inset()
}

/// Words that pass below the field go out before they reach the edge of the page. Blurred,
/// because the page has lights of its own, on which a straight edge would show.
fn fade(side: Pixels, cx: &App) -> Div {
    let shade = BoxShadow::new(px(0.), px(0.), cx.theme().background).blur_radius(px(44.));
    h_flex()
        .absolute()
        .left_0()
        .right_0()
        .bottom_0()
        .h(FADE)
        .overflow_hidden()
        .items_end()
        .justify_center()
        .px(side - px(8.))
        .child(
            div()
                .flex_none()
                .w_full()
                .max_w(SHADE)
                .h(px(116.))
                .mb(px(-48.))
                .shadow(vec![shade]),
        )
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

fn width_of(text: &SharedString, size: Pixels, window: &Window) -> Pixels {
    let run = window.text_style().to_run(text.len());
    window
        .text_system()
        .shape_line(text.clone(), size, &[run], None)
        .width()
}

/// What is left of the plan behind the agent's harness: its tightest window.
fn plan(
    target: &Target,
    room: Pixels,
    window: &Window,
    cx: &App,
) -> Option<impl IntoElement + use<>> {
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
    let short: SharedString = format!("{} left", fmt::percent(tightest)).into();
    let size = rems(0.75).to_pixels(window.rem_size());
    if width_of(&short, size, window) + PLAN_EDGE * 2. > room {
        return None;
    }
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
            .px(PLAN_EDGE)
            .rounded(cx.theme().radius)
            .text_xs()
            .text_color(color)
            .hover(|this| this.bg(hover))
            .child(short)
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
        let height = window.viewport_size().height;
        let waiting = self
            .requests
            .as_ref()
            .is_some_and(|r| !r.read(cx).is_empty());
        let view = self.focused.read(cx).view;
        let reading = is_touch(cx) && view != View::Chat;
        let writing = reading && self.prompt.read(cx).has_focus(window, cx);
        if reading
            && view == View::Page
            && !writing
            && !waiting
            && (keyboard_visible(window) || window.has_focused_input(cx))
            && window
                .context_stack()
                .iter()
                .any(|context| context.contains("PageBlocks"))
        {
            self.measured(px(0.), cx);
            return div().into_any_element();
        }
        let compact = reading
            && !writing
            && !(self.field.height > COMPACT && base::GlobalState::is_in_deferred_context(cx))
            && match waiting {
                true => self.available < window.rem_size() * 10.,
                false => self.prompt.read(cx).untouched(cx),
            };
        let short = is_touch(cx)
            && self.available > px(0.)
            && self.available < window.rem_size() * 16.
            && (waiting || reading);
        let below = match &target.inside {
            None => {
                let field = match compact {
                    true => self.compact(&target, window, cx),
                    false => self.writing(&target, short, window, cx),
                };
                self.on_surface(field, cx)
            }
            Some((host, name)) => {
                let (focused, host) = (self.focused.clone(), *host);
                let field = h_flex()
                    .id("read-only")
                    .w_full()
                    .flex_wrap()
                    .gap_2()
                    .py_3()
                    .px_5()
                    .justify_between()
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
                    );
                self.on_surface(field, cx)
            }
        };
        let this = cx.weak_entity();
        let field = canvas(
            move |bounds, _, cx| {
                let _ = this.update(cx, |this, cx| this.field_measured(bounds.size, cx));
            },
            |_, (), _, _| {},
        );
        let Some(requests) = &self.requests else {
            return match is_touch(cx) {
                true => div()
                    .relative()
                    .w_full()
                    .child(below)
                    .child(field.absolute().size_full())
                    .into_any_element(),
                false => below,
            };
        };
        let requests = waiting.then(|| requests.clone());
        let (side, bottom) = match is_touch(cx) {
            true => (px(10.), px(10.)),
            false if height < SMALL => (px(24.), px(12.)),
            false => (px(24.), px(22.)),
        };
        let tallest = match is_touch(cx) && self.available > px(0.) {
            true => (self.available - bottom).max(px(0.)),
            false => (height - ABOVE).max(px(160.)),
        };
        if let Some(requests) = &requests {
            let room = (tallest - self.field.height - APART).max(px(0.));
            let room = if reading {
                room.min(tallest * 0.6)
            } else {
                room
            };
            requests.update(cx, |requests, cx| requests.fit(room, cx));
        }
        let below = div().relative().flex_none().w_full().child(below);
        let below = below.child(field.absolute().size_full());
        let this = cx.weak_entity();
        let measure = canvas(
            move |bounds, _, cx| {
                let room = bounds.size.height + bottom + GAP;
                let _ = this.update(cx, |this, cx| this.measured(room, cx));
            },
            |_, (), _, _| {},
        );
        let column = v_flex()
            .relative()
            .w_full()
            .max_w(WIDEST)
            .max_h(tallest)
            .gap(APART)
            .child(measure.absolute().size_full())
            .children(requests)
            .child(below);
        let dock = h_flex()
            .absolute()
            .left_0()
            .right_0()
            .bottom_0()
            .justify_center()
            .px(side)
            .pb(bottom)
            .child(fade(side, cx))
            .child(column);
        if !is_touch(cx) {
            return dock.into_any_element();
        }
        let this = cx.weak_entity();
        let area = canvas(
            move |bounds, _, cx| {
                let _ = this.update(cx, |this, cx| this.area_measured(bounds.size.height, cx));
            },
            |_, (), _, _| {},
        );
        div()
            .absolute()
            .inset_0()
            .child(area.absolute().size_full())
            .child(dock)
            .into_any_element()
    }
}
