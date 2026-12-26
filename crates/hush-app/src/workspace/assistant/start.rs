//! Starts a conversation or an experiment: the folder first, then the agent in it.

use super::scratch;
use crate::{
    composer::{
        drafts::{self, Draft},
        prompt::{self, Prompt, PromptEvent},
    },
    fleet::{DaemonId, FleetExt as _, Topic},
    nav::{self, Route},
    new_thread::terms,
    prefs,
    shell::chrome::{self, Glass as _},
    theme::ActiveHush as _,
    toast,
    ui::{
        ForFingers as _, HarnessGlyph,
        agent_spec::{SpecButton, blocked, default_spec, harnesses, refusal},
        fmt, is_touch, margin, menu_item,
    },
};
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, Sizable as _, StyledExt as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        menu::DropdownMenu as _,
        scroll::ScrollableElement as _,
        tooltip::Tooltip,
        v_flex,
    },
    prelude::*,
    *,
};
use hush_core::{
    agent::AgentSpec,
    harness::{HarnessKind, HarnessStatus},
    ids::{MachineId, ProjectId, ThreadId},
    limits::LimitWindow,
    orchestration::Orchestration,
    project::WorkspaceKind,
    time::Timestamp,
};
use hush_protocol::{ErrorCode, Failure, Request, Response};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

const WIDTH: Pixels = px(712.);
const ROUND: Pixels = px(29.);

/// Stored under the preference `assistant`.
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Remembered {
    machine: Option<MachineId>,
    specs: BTreeMap<MachineId, AgentSpec>,
}

const REMEMBERED: &str = "assistant";

/// A folder that has nothing in it yet.
struct Made {
    daemon: DaemonId,
    project: ProjectId,
    /// What was asked for in it, should that have got through after all.
    sent: Option<String>,
}

pub(in crate::workspace) struct Start {
    route: Route,
    kind: WorkspaceKind,
    prompt: Entity<Prompt>,
    daemon: Option<DaemonId>,
    spec: AgentSpec,
    /// The user has changed them, so they are theirs to keep.
    chose_machine: bool,
    chose_spec: bool,
    made: Option<Made>,
    starting: Option<Task<()>>,
    /// Enter was pressed while something was missing.
    pressed: bool,
    _subscriptions: Vec<Subscription>,
}

impl Start {
    pub fn new(
        route: Route,
        kind: WorkspaceKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (key, hint) = match kind {
            WorkspaceKind::Conversation => ("new conversation", "What’s on your mind?"),
            WorkspaceKind::Experiment => ("new experiment", "What should be tried?"),
        };
        let prompt = cx.new(|cx| Prompt::new(key.into(), 2, window, cx));
        prompt.update(cx, |prompt, cx| prompt.set_placeholder(hint, window, cx));
        let _subscriptions = vec![
            cx.subscribe_in(&cx.daemons(), window, |this, _, changed, window, cx| {
                let shown = [
                    Topic::Projects,
                    Topic::Threads,
                    Topic::Machines,
                    Topic::Limits,
                    Topic::Status,
                ];
                if shown.iter().any(|topic| changed.changes.touches(*topic)) {
                    this.catch_up(window, cx);
                }
            }),
            cx.subscribe_in(&prompt, window, |this, _, event, window, cx| match event {
                PromptEvent::Submit => this.start(window, cx),
                PromptEvent::Edited => {
                    this.pressed = false;
                    cx.notify();
                }
            }),
            cx.observe_in(&nav::navigator(cx), window, |this, _, window, cx| {
                this.write_soon(window, cx)
            }),
        ];
        let mut this = Self {
            route,
            kind,
            prompt,
            daemon: None,
            spec: default_spec(HarnessKind::ClaudeCode, &[]),
            chose_machine: false,
            chose_spec: false,
            made: None,
            starting: None,
            pressed: false,
            _subscriptions,
        };
        this.catch_up(window, cx);
        this.write_soon(window, cx);
        this
    }

    /// The folder that is being filled, which no list has to show yet.
    pub fn folder(&self) -> Option<ProjectId> {
        self.made.as_ref().map(|made| made.project)
    }

    pub fn is_empty(&self, cx: &App) -> bool {
        self.prompt.read(cx).is_empty(cx)
    }

    /// Use a folder that was made before and has nothing in it.
    pub fn go_on_in(
        &mut self,
        project: ProjectId,
        daemon: DaemonId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.starting.is_some() {
            return;
        }
        self.choose_machine(daemon, cx);
        self.made = Some(Made {
            daemon,
            project,
            sent: None,
        });
        self.write(window, cx);
        cx.notify();
    }

    pub fn write(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.prompt
            .update(cx, |prompt, cx| prompt.focus(window, cx));
    }

    /// The shell takes the focus when it shows another page, so go after it.
    pub fn write_soon(&self, window: &mut Window, cx: &mut Context<Self>) {
        if is_touch(cx) {
            return; // the keyboard would cover half the page
        }
        let this = cx.weak_entity();
        window.defer(cx, move |window, cx| {
            let _ = this.update(cx, |this, cx| {
                if nav::current(cx) == this.route {
                    this.write(window, cx);
                }
            });
        });
    }

    /// Machines and harnesses may only be known after the page opened, and an answer that
    /// got lost shows in what the daemon has.
    fn catch_up(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let made = self.made.as_ref().filter(|_| self.starting.is_none());
        let filled = made.and_then(|made| scratch::thread_in(&cx.fleet(), made.project));
        if let Some(thread) = filled {
            let sent = self.made.take().and_then(|made| made.sent);
            if let Some(sent) = sent {
                self.started(thread, &sent, window, cx);
            }
        }
        let reachable = self.daemon.is_some_and(|daemon| is_online(daemon, cx));
        if !reachable && !self.chose_machine {
            self.daemon = usual_machine(cx);
        }
        if !self.chose_spec {
            self.load_spec(cx);
        }
        cx.notify();
    }

    fn choose_machine(&mut self, daemon: DaemonId, cx: &mut Context<Self>) {
        if self.daemon != Some(daemon) {
            self.daemon = Some(daemon);
            self.chose_spec = false;
            self.load_spec(cx);
        }
        self.chose_machine = true;
        self.pressed = false;
        cx.notify();
    }

    fn choose_spec(&mut self, spec: AgentSpec, cx: &mut Context<Self>) {
        (self.spec, self.chose_spec, self.pressed) = (spec, true, false);
        cx.notify();
    }

    fn load_spec(&mut self, cx: &App) {
        let Some(daemon) = self.daemon else { return };
        let mut remembered: Remembered = prefs::get(REMEMBERED, cx);
        let known = harnesses(daemon, cx);
        let last = machine_id(daemon, cx).and_then(|id| remembered.specs.remove(&id));
        self.spec = last.unwrap_or_else(|| {
            let mut kinds = HarnessKind::ALL.into_iter();
            let ready = kinds.find(|kind| blocked(*kind, &known).is_none());
            default_spec(ready.unwrap_or(HarnessKind::ClaudeCode), &known)
        });
    }

    /// What is still missing before this can start.
    fn missing(&self, known: &[HarnessStatus], cx: &App) -> Option<String> {
        let Some(daemon) = self.daemon else {
            return Some("No machine is online. Your text is kept here.".into());
        };
        if !is_online(daemon, cx) {
            let machine = machine_name(daemon, cx);
            return Some(format!(
                "{machine} is out of reach. Your text is kept here."
            ));
        }
        if let Some(why) = refusal(&self.spec, known) {
            return Some(why);
        }
        let prompt = self.prompt.read(cx);
        let kind = self.spec.harness;
        let sees = |h: &HarnessStatus| h.kind == kind && h.capabilities.images;
        if prompt.has_images() && !known.iter().any(sees) {
            return Some(format!("{} cannot look at pictures.", kind.label()));
        }
        (!prompt.has_words(cx)).then(|| "Write something first.".into())
    }

    fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.starting.is_some() {
            return;
        }
        let known = self.daemon.map_or(Vec::new(), |id| harnesses(id, cx));
        let missing = self.missing(&known, cx);
        let (Some(daemon), None) = (self.daemon, missing) else {
            self.pressed = true;
            return cx.notify();
        };
        let Some(message) = self.prompt.update(cx, |prompt, cx| prompt.message(cx)) else {
            return;
        };
        let sent = message.to_send();
        let made = self.made.take().filter(|made| made.daemon == daemon);
        let made = made.map(|made| made.project);
        let folder = Request::CreateWorkspace {
            kind: self.kind,
            name: scratch::name(&message.text),
        };
        let spec = self.spec.clone();
        let agent = Orchestration::Solo {
            agent: spec.clone(),
        };
        let images: Vec<_> = message.images.iter().map(|p| (*p.upload).clone()).collect();
        self.starting = Some(cx.spawn_in(window, async move |this, cx| {
            let result = async {
                let project = match made {
                    Some(project) => project,
                    None => {
                        let asked = this.update(cx, |_, cx| cx.call(daemon, folder));
                        match asked.map_err(gone)?.await? {
                            Response::Project { project } => project,
                            _ => return Err(unexpected()),
                        }
                    }
                };
                let asked = this.update(cx, |this, cx| {
                    this.made = Some(Made {
                        daemon,
                        project,
                        sent: Some(sent.clone()),
                    });
                    let request = Request::CreateThread {
                        project,
                        title: None,
                        orchestration: agent,
                        prompt: sent.clone(),
                        images,
                        worktree: false,
                    };
                    cx.call(daemon, request)
                });
                match asked.map_err(gone)?.await? {
                    Response::Thread { thread } => Ok(thread),
                    _ => Err(unexpected()),
                }
            }
            .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.starting = None;
                match result {
                    Ok(thread) => {
                        this.made = None;
                        remember(daemon, spec, cx);
                        this.started(thread, &sent, window, cx);
                    }
                    Err(failure) => this.failed(failure, cx),
                }
                this.catch_up(window, cx);
            });
        }));
        cx.notify();
    }

    fn started(
        &mut self,
        thread: ThreadId,
        sent: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.chose_spec = false;
        self.prompt.update(cx, |prompt, cx| {
            // More may have been written since.
            if drafts::get(prompt.key(), cx).to_send() == sent {
                prompt.clear(window, cx);
            }
        });
        if nav::current(cx) == self.route {
            nav::go(Route::Thread(thread), cx);
        } else {
            let words = match self.kind {
                WorkspaceKind::Conversation => "The conversation has started",
                WorkspaceKind::Experiment => "The experiment has started",
            };
            toast::done(words, cx);
        }
    }

    fn failed(&mut self, failure: Failure, cx: &mut Context<Self>) {
        if failure.code == ErrorCode::NotFound {
            self.made = None;
        }
        let why = match self.made {
            Some(_) => format!(
                "Its folder is there, but nothing runs in it. {}",
                failure.message
            ),
            None => failure.message,
        };
        self.prompt
            .update(cx, |prompt, cx| prompt.complain(why, cx));
    }

    fn heading(&self, cx: &App) -> impl IntoElement + use<> {
        let (title, words) = match self.kind {
            WorkspaceKind::Conversation => (
                "Ask anything",
                "Start with a question. It gets a private folder of its own, so no project is \
                 needed.",
            ),
            WorkspaceKind::Experiment => (
                "Try something",
                "It runs in a private folder of its own. Keep it as a project later, or put it \
                 away.",
            ),
        };
        v_flex()
            .gap_1()
            .child(div().text_2xl().font_semibold().child(title))
            .child(div().text_color(cx.theme().muted_foreground).child(words))
    }

    /// The harnesses that can answer on this machine.
    fn harness_cards(
        &self,
        known: &[HarnessStatus],
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let ready: Vec<HarnessKind> = HarnessKind::ALL
            .into_iter()
            .filter(|kind| blocked(*kind, known).is_none())
            .collect();
        let (card, primary, rim) = (cx.hush().card, cx.theme().primary, cx.hush().rim);
        let muted = cx.theme().muted_foreground;
        let none = ready.is_empty() && self.daemon.is_some();
        let cards = ready.into_iter().map(|kind| {
            let on = self.spec.harness == kind;
            let model = model(
                on.then_some(self.spec.model.as_deref()).flatten(),
                kind,
                known,
            );
            let edge = if on { primary } else { rim };
            chrome::pressable(("answers", kind as usize), kind.label(), cx)
                .role(Role::RadioButton)
                .aria_selected(on)
                .w(px(216.))
                .p(px(10.))
                .gap(px(10.))
                .rounded(px(15.))
                .border_1()
                .border_color(edge)
                .bg(match on {
                    true => card.blend(primary.opacity(0.14)),
                    false => card,
                })
                .when(!on, |this| {
                    this.hover(move |this| this.border_color(primary.opacity(0.5)))
                })
                .child(HarnessGlyph::new(kind).size(px(24.)))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(div().truncate().font_medium().child(kind.label()))
                        .child(div().truncate().text_xs().text_color(muted).child(model)),
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    if this.spec.harness != kind {
                        let known = this.daemon.map_or(Vec::new(), |id| harnesses(id, cx));
                        this.choose_spec(default_spec(kind, &known), cx);
                    }
                    this.write(window, cx);
                }))
        });
        h_flex()
            .id("who-answers")
            .role(Role::RadioGroup)
            .aria_label("Who answers")
            .flex_wrap()
            .gap_2()
            .children(cards)
            .when(none, |this| {
                this.child(div().id("no-harness").test_support().text_color(muted).child(
                    "No harness is ready on this machine. The list below the field says what each \
                     one needs.",
                ))
            })
    }

    fn ideas(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let ideas = match self.kind {
            WorkspaceKind::Conversation => [
                "What’s the difference between a crab and a lobster?",
                "Explain Rust borrowing without code",
                "What should I check before I buy a second disk?",
            ],
            WorkspaceKind::Experiment => [
                "Draw a small penguin in the terminal",
                "Time three ways to read a large file in Rust",
                "Build a page that shows a clock, in one HTML file",
            ],
        };
        let empty = self.prompt.read(cx).is_empty(cx);
        let wash = cx.hush().wash;
        let rows = ideas.into_iter().enumerate().map(|(at, idea)| {
            chrome::pressable(("idea", at), idea, cx)
                .max_w_full()
                .for_fingers(cx)
                .px(px(12.))
                .py(px(6.))
                .rounded(px(10.))
                .hover(move |this| this.bg(wash))
                .child(div().min_w_0().truncate().child(idea))
                .on_click(cx.listener(move |this, _, window, cx| {
                    let key = this.prompt.read(cx).key().to_string();
                    let draft = Draft {
                        text: idea.into(),
                        ..Draft::default()
                    };
                    drafts::give_back(&key, draft, cx);
                    this.write(window, cx);
                }))
        });
        v_flex()
            .items_start()
            .ml(px(-12.))
            .gap(px(2.))
            .text_color(cx.theme().muted_foreground)
            // They would be put before what is written.
            .when(!empty, |this| this.invisible())
            .children(rows)
    }

    fn machine_button(
        &self,
        room: Pixels,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let daemons = cx.daemons();
        let daemons = daemons.read(cx).list().iter();
        let choices: Vec<_> = daemons
            .map(|d| {
                (
                    d.id,
                    d.is_online(),
                    SharedString::from(machine_name(d.id, cx)),
                )
            })
            .collect();
        if choices.len() < 2 || self.made.is_some() {
            return None;
        }
        let here = self.daemon;
        let name = here.map_or("Choose a machine".into(), |id| machine_name(id, cx));
        let label = SharedString::from(format!("On {name}"));
        let this = cx.weak_entity();
        Some(
            Button::new("machine")
                .small()
                .for_fingers(cx)
                .ghost()
                .flex_none()
                .map(|button| match is_touch(cx) {
                    true => button
                        .max_w(room)
                        .h_auto()
                        .py_1()
                        .px(px(6.))
                        .accessibility_label(label.clone())
                        .child(div().min_w_0().whitespace_normal().child(label)),
                    false => button.label(label),
                })
                .dropdown_caret(true)
                .tooltip("Choose the machine it runs on")
                .dropdown_menu_with_anchor(Anchor::BottomLeft, move |menu, window, cx| {
                    let menu = menu.when(is_touch(cx), |menu| {
                        menu.min_w(px(160.))
                            .max_w(window.viewport_size().width - px(32.))
                    });
                    choices.iter().fold(menu, |menu, (id, online, name)| {
                        let (id, this) = (*id, this.clone());
                        let item = menu_item(name.clone(), cx)
                            .checked(here == Some(id))
                            .disabled(!online);
                        menu.item(item.on_click(move |_, _, cx| {
                            let _ = this.update(cx, |this, cx| this.choose_machine(id, cx));
                        }))
                    })
                }),
        )
    }

    fn field(&self, ready: bool, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let this = cx.weak_entity();
        let edge = match self.prompt.read(cx).has_focus(window, cx) {
            true => cx.theme().primary.opacity(0.55),
            false => transparent_black(),
        };
        let daemon = self.daemon.unwrap_or(DaemonId::LOCAL);
        let spec = SpecButton::new(
            "start-spec",
            self.spec.clone(),
            daemon,
            move |spec, _, cx| {
                let _ = this.update(cx, |this, cx| this.choose_spec(spec, cx));
            },
        );
        let inset = px(10.);
        let room = window.viewport_size().width.min(WIDTH)
            - (margin(cx).to_pixels(window.rem_size()) + inset + px(1.)) * 2.;
        let stacked = is_touch(cx) && room < rems(22.).to_pixels(window.rem_size());
        let tools = h_flex()
            .id("start-tools")
            .w_full()
            .min_w_0()
            .px(inset)
            .pb(inset)
            .gap_1()
            .when(stacked, |tools| tools.flex_wrap().gap(px(6.)).justify_end())
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(
                h_flex()
                    .min_w_0()
                    .gap_1()
                    .map(|row| {
                        if stacked {
                            row.w_full().flex_col().items_stretch()
                        } else {
                            row.flex_1()
                        }
                    })
                    .child(spec.anchor(Anchor::BottomLeft))
                    .children(self.machine_button(room, cx)),
            )
            .children(self.plan_left(cx))
            .child(
                Button::new("start-send")
                    .with_size(px(36.))
                    .rounded(px(18.))
                    .for_fingers(cx)
                    .primary()
                    .icon(IconName::ArrowUp)
                    .accessibility_label("Start")
                    .tooltip("Start (Enter)")
                    .loading(self.starting.is_some())
                    .disabled(!ready || self.starting.is_some())
                    .on_click(cx.listener(|this, _, window, cx| this.start(window, cx))),
            );
        let field = v_flex()
            .id("start-field")
            .w_full()
            .glass_float(cx)
            .rounded(ROUND)
            .border_1()
            .border_color(edge)
            .child(self.prompt.clone())
            .child(tools)
            .on_click(cx.listener(|this, _, window, cx| this.write(window, cx)));
        prompt::takes_files(field, &self.prompt, cx)
            .test_support()
            .into_any_element()
    }

    /// What is left of the plan behind the harness on that machine: its tightest window.
    fn plan_left(&self, cx: &App) -> Option<impl IntoElement + use<>> {
        let machine = machine_id(self.daemon?, cx)?;
        let (now, kind) = (Timestamp::now(), self.spec.harness);
        let fleet = cx.fleet();
        let accounts = fleet.all_limits();
        // The newest reading of the account may be from another machine.
        let account = accounts.iter().find(|readings| {
            let mut readings = readings.iter();
            readings.any(|l| l.harness == kind && l.machine == machine)
        })?;
        let left = |window: &LimitWindow| window.left_percent(now);
        let windows = account.first()?.windows.iter();
        let window = windows.min_by(|a, b| left(a).total_cmp(&left(b)))?;
        let tightest = left(window);
        let color = match tightest {
            0.0..10.0 => cx.hush().failed,
            10.0..25.0 => cx.hush().waiting,
            _ => cx.theme().muted_foreground,
        };
        let words = format!("{} left", fmt::percent(tightest));
        let whole = format!("{}: {words}", window.label);
        let wash = cx.hush().wash;
        Some(
            chrome::pressable("start-limits", format!("{words}. Open usage"), cx)
                .for_fingers(cx)
                .h(px(24.))
                .px(px(6.))
                .rounded_full()
                .text_xs()
                .text_color(color)
                .hover(move |this| this.bg(wash))
                .child(words)
                .tooltip(move |window, cx| Tooltip::new(whole.clone()).build(window, cx))
                .on_click(|_, _, cx| nav::go(Route::Usage, cx)),
        )
    }

    /// Below the field: what is missing, or where it will run.
    fn footnote(
        &self,
        missing: Option<String>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let waits = self.pressed && missing.is_some();
        let folder = self.made.as_ref().and_then(|made| {
            let fleet = cx.fleet();
            let project = fleet.project(made.project)?;
            Some(project.name.clone())
        });
        let can_leave = folder.is_some() && self.starting.is_none();
        let written = self.prompt.read(cx).has_words(cx);
        let words = match (missing, folder) {
            (Some(missing), _) if waits || written || self.daemon.is_none() => missing,
            (_, Some(name)) => format!("Goes on in the empty folder “{name}”."),
            _ => {
                let machine = self.daemon.map(|id| machine_name(id, cx));
                format!(
                    "Runs in a private folder on {}.",
                    machine.unwrap_or_default()
                )
            }
        };
        let color = match waits {
            true => cx.hush().waiting,
            false => cx.hush().faint,
        };
        h_flex()
            .w_full()
            .min_h(px(28.))
            .px(px(20.))
            .gap_2()
            .text_xs()
            .text_color(color)
            .child(
                div()
                    .id(if waits { "start-missing" } else { "start-note" })
                    .test_support()
                    .min_w_0()
                    .child(words),
            )
            .when(can_leave, |this| {
                this.child(
                    Button::new("new-folder")
                        .xsmall()
                        .for_fingers(cx)
                        .ghost()
                        .label("Use a new one")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.made = None;
                            this.write(window, cx);
                            cx.notify();
                        })),
                )
            })
    }
}

fn gone<E>(_: E) -> Failure {
    Failure::new(ErrorCode::Offline, "The window was closed.")
}

fn unexpected() -> Failure {
    let why = "The daemon did not start it. Update hush on that machine, then try again.";
    Failure::new(ErrorCode::Unknown, why)
}

fn is_online(daemon: DaemonId, cx: &App) -> bool {
    let daemons = cx.daemons();
    daemons.read(cx).get(daemon).is_some_and(|d| d.is_online())
}

fn machine_id(daemon: DaemonId, cx: &App) -> Option<MachineId> {
    cx.fleet().machine_of(daemon).map(|machine| machine.id)
}

fn machine_name(daemon: DaemonId, cx: &App) -> String {
    let fleet = cx.fleet();
    let machine = fleet.machine_of(daemon);
    machine.map_or("this machine".into(), |machine| machine.name.clone())
}

/// The one used last, else this one, else any that is online.
fn usual_machine(cx: &App) -> Option<DaemonId> {
    let daemons = cx.daemons();
    let online = || daemons.read(cx).list().iter().filter(|d| d.is_online());
    let last = prefs::get::<Remembered>(REMEMBERED, cx).machine;
    let last = last.and_then(|last| online().find(|d| machine_id(d.id, cx) == Some(last)));
    last.or_else(|| online().next()).map(|daemon| daemon.id)
}

fn remember(daemon: DaemonId, spec: AgentSpec, cx: &mut App) {
    terms::mark_seen(&[spec.harness], cx);
    let Some(machine) = machine_id(daemon, cx) else {
        return;
    };
    let mut remembered: Remembered = prefs::get(REMEMBERED, cx);
    remembered.machine = Some(machine);
    remembered.specs.insert(machine, spec);
    prefs::set(REMEMBERED, &remembered, cx);
}

/// The name of a model, or of the one the harness takes by itself.
pub(in crate::workspace) fn model(
    id: Option<&str>,
    kind: HarnessKind,
    known: &[HarnessStatus],
) -> SharedString {
    let models = known
        .iter()
        .filter(|h| h.kind == kind)
        .flat_map(|h| &h.models);
    let mut models = models.filter(|model| match id {
        Some(id) => model.id == id,
        None => model.is_default,
    });
    let label = models.next().map(|model| model.label.clone());
    let label = label.or_else(|| id.map(Into::into));
    label.map_or("Default model".into(), Into::into)
}

impl Render for Start {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let known = self.daemon.map_or(Vec::new(), |id| harnesses(id, cx));
        let missing = self.missing(&known, cx);
        let this = cx.weak_entity();
        let notes: Vec<_> = terms::unseen([self.spec.harness], cx)
            .into_iter()
            .filter(|kind| blocked(*kind, &known).is_none())
            .map(|kind| {
                let this = this.clone();
                let seen = move |_: &mut Window, cx: &mut App| {
                    let _ = this.update(cx, |_, cx| cx.notify());
                };
                terms::note(kind, seen, cx)
            })
            .collect();
        let ready = missing.is_none();
        let side = margin(cx);
        v_flex()
            .size_full()
            .child(
                div().flex_1().min_h_0().child(
                    v_flex()
                        .id("start-page")
                        .size_full()
                        .items_center()
                        .child(
                            v_flex()
                                .flex_none()
                                .w_full()
                                .max_w(WIDTH)
                                .px(side)
                                .pt(px(28.))
                                .pb_4()
                                .gap_5()
                                .child(self.heading(cx))
                                .child(self.harness_cards(&known, cx))
                                .child(self.ideas(cx)),
                        )
                        .overflow_y_scrollbar(),
                ),
            )
            .child(
                v_flex()
                    .flex_none()
                    .w_full()
                    .items_center()
                    .pb(px(8.))
                    .child(
                        v_flex()
                            .w_full()
                            .max_w(WIDTH)
                            .px(side)
                            .gap_1()
                            .children(notes)
                            .child(self.field(ready, window, cx))
                            .child(self.footnote(missing, cx)),
                    ),
            )
    }
}
