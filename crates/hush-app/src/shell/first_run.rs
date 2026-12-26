//! What stands in for a page while something is still missing: a daemon, a harness or
//! a project. It says which, and what to do next.

use crate::{
    fleet::{DaemonId, FleetExt as _, Status},
    nav::{self, Route},
    new_thread::add_project,
    theme::ActiveHush as _,
    ui::{
        ForFingers as _, HarnessGlyph, Mascot, MascotKind, Mood,
        agent_spec::{Blocked, blocked, command},
    },
};
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, StyledExt as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Input, InputEvent, InputState},
        v_flex,
    },
    prelude::*,
    *,
};
use hush_core::harness::{HarnessKind, HarnessStatus};
use hush_net::{Endpoint, PairingUrl};
use hush_protocol::Request;

/// The first thing that is missing.
#[derive(Debug, Clone, PartialEq)]
pub enum Missing {
    /// Nothing yet: the daemon is being started or connected to.
    Starting,
    Daemon {
        reason: SharedString,
    },
    /// No harness can be used on any machine. Those that are there, and why not; if there
    /// are none, all that can be installed.
    Harness(Vec<(HarnessKind, Blocked)>),
    Project,
}

impl Missing {
    pub fn now(cx: &App) -> Option<Self> {
        let route = nav::current(cx);
        if route == Route::Settings {
            return None; // where devices are paired and harnesses are looked at
        }
        let daemons = cx.daemons();
        let daemons = daemons.read(cx).list();
        let fleet = cx.fleet();
        if !daemons.iter().any(|d| fleet.machine_of(d.id).is_some()) {
            return Self::daemon(daemons.iter().map(|d| (d.id, d.status())));
        }
        let new_thread = matches!(route, Route::NewThread | Route::NewThreadIn(_));
        // A scratch folder of the assistant is no project of the user's.
        if !new_thread
            || fleet
                .projects()
                .any(|project| !project.archived && project.workspace.is_none())
        {
            return None;
        }
        let machines = fleet.machines();
        let looked: Vec<&HarnessStatus> = machines
            .iter()
            .filter(|machine| machine.online)
            .flat_map(|machine| &machine.harnesses)
            .collect();
        // Before the machine was looked at there are none, not even missing ones.
        if !looked.is_empty() && !looked.iter().any(|harness| harness.usable()) {
            let why =
                |h: &&HarnessStatus| Some((h.kind, blocked(h.kind, std::slice::from_ref(h))?));
            let mut found: Vec<_> = looked.iter().filter_map(why).collect();
            if looked.iter().any(|harness| harness.path.is_some()) {
                found.retain(|(_, why)| *why != Blocked::NotInstalled);
            }
            // The same on another machine. One that works is enough to begin.
            found.sort_by_key(|(kind, _)| *kind); // stable
            found.dedup_by_key(|(kind, _)| *kind);
            return Some(Self::Harness(found));
        }
        Some(Self::Project)
    }

    fn daemon(all: impl Iterator<Item = (DaemonId, Status)>) -> Option<Self> {
        let mut why = None;
        for (id, status) in all {
            match status {
                Status::Online { .. } => return None,
                Status::Connecting => return Some(Self::Starting),
                Status::Offline { reason } | Status::Unauthorized { message: reason } => {
                    // Why this machine's does not run matters most: it can be started.
                    if id == DaemonId::LOCAL || why.is_none() {
                        why = Some(reason.into());
                    }
                }
            }
        }
        why.map(|reason| Self::Daemon { reason })
    }
}

pub struct FirstRun {
    missing: Missing,
    /// The form for another machine is open.
    connecting: bool,
    address: Entity<InputState>,
    code: Entity<InputState>,
    problem: Option<SharedString>,
    pairing: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl FirstRun {
    pub fn new(missing: Missing, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let address =
            cx.new(|cx| InputState::new(window, cx).placeholder("hush://… or the machine's name"));
        let code = cx.new(|cx| InputState::new(window, cx).placeholder("Code"));
        let enter = |field: &Entity<InputState>, window: &mut Window, cx: &mut Context<Self>| {
            cx.subscribe_in(field, window, |this, _, event, window, cx| match event {
                InputEvent::PressEnter { .. } => this.pair(window, cx),
                InputEvent::Change => cx.notify(),
                _ => {}
            })
        };
        let _subscriptions = vec![enter(&address, window, cx), enter(&code, window, cx)];
        Self {
            missing,
            connecting: false,
            address,
            code,
            problem: None,
            pairing: None,
            _subscriptions,
        }
    }

    pub fn show(&mut self, missing: Missing, cx: &mut Context<Self>) {
        if self.missing != missing {
            self.missing = missing;
            cx.notify();
        }
    }

    fn link(&self, cx: &App) -> Option<PairingUrl> {
        self.address.read(cx).value().parse().ok()
    }

    fn pair(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (endpoint, code) = match self.link(cx) {
            Some(link) => (link.endpoint(), link.code),
            None => {
                let code = self.code.read(cx).value().trim().to_string();
                match self.address.read(cx).value().trim().parse::<Endpoint>() {
                    Ok(endpoint) if !code.is_empty() => (endpoint, code),
                    Ok(_) => return self.fail("Enter the code that `hush pair` shows.", cx),
                    Err(why) => return self.fail(format!("Check the address: {why}."), cx),
                }
            }
        };
        self.problem = None;
        let paired = cx
            .daemons()
            .update(cx, |daemons, cx| daemons.pair(endpoint, code, cx));
        self.pairing = Some(cx.spawn_in(window, async move |this, cx| {
            let outcome = paired.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.pairing = None;
                match outcome {
                    Ok(_) => {
                        this.connecting = false;
                        for field in [&this.address, &this.code] {
                            field.update(cx, |field, cx| field.set_value("", window, cx));
                        }
                    }
                    Err(failure) => this.problem = Some(failure.message.into()),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn fail(&mut self, problem: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.problem = Some(problem.into());
        cx.notify();
    }

    fn connect_button(&self, cx: &mut Context<Self>) -> Button {
        Button::new("connect-machine")
            .for_fingers(cx)
            .label("Connect another machine")
            .on_click(cx.listener(|this, _, window, cx| {
                this.connecting = true;
                this.address.update(cx, |field, cx| field.focus(window, cx));
                cx.notify();
            }))
    }

    fn form(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let busy = self.pairing.is_some();
        let by_link = self.link(cx).is_some();
        v_flex()
            .w(px(380.))
            .gap_2()
            .child(
                Input::new(&self.address)
                    .aria_label("Pairing link or address")
                    .disabled(busy),
            )
            // A link has the code in it.
            .when(!by_link, |this| {
                this.child(Input::new(&self.code).aria_label("Code").disabled(busy))
            })
            .children(
                self.problem
                    .clone()
                    .map(|problem| div().text_xs().text_color(cx.hush().failed).child(problem)),
            )
            .child(
                h_flex()
                    .mt_2()
                    .gap_2()
                    .justify_center()
                    .child(
                        Button::new("back-to-start")
                            .for_fingers(cx)
                            .label("Back")
                            .disabled(busy)
                            .on_click(cx.listener(|this, _, _, cx| {
                                (this.connecting, this.problem) = (false, None);
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("pair")
                            .for_fingers(cx)
                            .primary()
                            .label(if busy { "Connecting" } else { "Connect" })
                            .loading(busy)
                            .on_click(cx.listener(|this, _, window, cx| this.pair(window, cx))),
                    ),
            )
    }

    fn harnesses(
        &self,
        found: &[(HarnessKind, Blocked)],
        window: &Window,
        cx: &App,
    ) -> impl IntoElement {
        // The buttons below it must stay on screen.
        let room = window.viewport_size().height - px(352.);
        let muted = cx.theme().muted_foreground;
        let rows = found.iter().map(|(kind, blocked)| {
            h_flex()
                .gap_3()
                .px_3()
                .py_2()
                .child(HarnessGlyph::new(*kind).size(px(18.)))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(div().font_medium().child(kind.label()))
                        .child(
                            v_flex()
                                .text_xs()
                                .text_color(muted)
                                .child(coded(&blocked.why(), cx))
                                .children(
                                    blocked
                                        .command(*kind)
                                        .map(|line| command(("copy", *kind as usize), line, cx)),
                                ),
                        ),
                )
        });
        v_flex()
            .id("harnesses")
            .w(px(420.))
            .max_h(room.clamp(px(96.), px(300.)))
            .overflow_y_scroll()
            .rounded(cx.theme().radius_lg)
            .bg(cx.theme().secondary)
            .children(rows)
    }
}

impl Render for FirstRun {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (mood, title, detail): (_, _, SharedString) = match &self.missing {
            _ if self.connecting => (
                Mood::Happy,
                "Connect another machine",
                "Run `hush pair` on that machine. Paste the link it prints, or its address and code."
                    .into(),
            ),
            Missing::Starting => (
                Mood::Working,
                "Starting hush",
                "The daemon runs your agents. It keeps going when you close this window.".into(),
            ),
            Missing::Daemon { .. } => (
                Mood::Worried,
                "hush is not running here",
                "Its daemon runs your agents in the background. Start it on this machine, or \
                 connect to a machine where it runs already."
                    .into(),
            ),
            Missing::Harness(found) if found.iter().all(|(_, why)| *why == Blocked::NotInstalled) => (
                Mood::Worried,
                "No coding agent found",
                "hush drives the agents you have. Install one of these and sign in to it in a \
                 terminal, then check again."
                    .into(),
            ),
            Missing::Harness(_) => (
                Mood::Worried,
                "No coding agent is ready",
                "Fix one of these, then check again.".into(),
            ),
            Missing::Project => (
                Mood::Happy,
                "Add your first project",
                "Choose the folder your agents should work in.".into(),
            ),
        };
        let body = match &self.missing {
            _ if self.connecting => Some(self.form(cx).into_any_element()),
            Missing::Daemon { reason } => Some(
                div()
                    .max_w(px(420.))
                    .text_center()
                    .text_xs()
                    .text_color(cx.hush().faint)
                    .child(coded(reason, cx))
                    .into_any_element(),
            ),
            Missing::Harness(found) => Some(self.harnesses(found, window, cx).into_any_element()),
            _ => None,
        };
        let buttons = match &self.missing {
            _ if self.connecting => Vec::new(),
            Missing::Starting => Vec::new(),
            Missing::Daemon { .. } => vec![
                self.connect_button(cx),
                Button::new("start-daemon")
                    .for_fingers(cx)
                    .primary()
                    .label("Start hush")
                    .on_click(|_, _, cx| {
                        cx.daemons()
                            .update(cx, |daemons, cx| daemons.start_local(cx))
                    }),
            ],
            Missing::Harness(_) => vec![
                self.connect_button(cx),
                Button::new("check-again")
                    .for_fingers(cx)
                    .primary()
                    .label("Check again")
                    .on_click(|_, _, cx| look_again(cx)),
            ],
            Missing::Project => vec![
                self.connect_button(cx),
                Button::new("add-first-project")
                    .for_fingers(cx)
                    .primary()
                    .icon(IconName::FolderPlus)
                    .label("Add a project")
                    .on_click(|_, window, cx| add_project(window, cx)),
            ],
        };
        v_flex()
            .id("first-run")
            .test_support()
            .size_full()
            .items_center()
            .justify_center()
            .p_6()
            .child(Mascot::new(MascotKind::HermitCrab, mood).size(px(104.)))
            .child(div().mt_4().text_lg().font_semibold().child(title))
            .child(
                div()
                    .mt_1()
                    .max_w(px(420.))
                    .text_center()
                    .text_color(cx.theme().muted_foreground)
                    .child(coded(&detail, cx)),
            )
            .children(body.map(|body| div().mt_4().child(body)))
            .when(!buttons.is_empty(), |this| {
                this.child(h_flex().mt_5().gap_2().children(buttons))
            })
    }
}

/// Text with commands in backticks, which are shown strong instead.
fn coded(text: &str, cx: &App) -> StyledText {
    let strong = HighlightStyle {
        color: Some(cx.theme().foreground),
        font_weight: Some(FontWeight::MEDIUM),
        ..HighlightStyle::default()
    };
    let mut plain = String::with_capacity(text.len());
    let mut marks = Vec::new();
    for (nth, part) in text.split('`').enumerate() {
        let start = plain.len();
        plain.push_str(part);
        if nth % 2 == 1 {
            marks.push((start..plain.len(), strong));
        }
    }
    StyledText::new(plain).with_highlights(marks)
}

/// Have every machine look for its harnesses, and whether they are signed in.
fn look_again(cx: &mut App) {
    let daemons = cx.daemons();
    let online = daemons.read(cx).list().iter().filter(|d| d.is_online());
    let online: Vec<DaemonId> = online.map(|d| d.id).collect();
    for daemon in online {
        cx.send(daemon, Request::RefreshHarnesses);
    }
}
