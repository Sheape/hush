//! What an agent runs with: a button that says it in a few words, and the panel behind
//! it to choose a harness, model, effort and permission.

use super::{FINGER, ForFingers as _, HarnessGlyph, copy_button, is_touch, status};
use crate::{
    fleet::{DaemonId, FleetExt as _},
    theme::ActiveHush as _,
};
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Icon, Selectable as _, Sizable as _, Size, StyledExt as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Input, InputState},
        popover::Popover,
        scroll::ScrollableElement as _,
        v_flex,
    },
    prelude::*,
    *,
};
use hush_core::{
    agent::AgentSpec,
    harness::{AuthState, Effort, HarnessKind, HarnessStatus, ModelInfo, Permission},
};
use hush_protocol::{Request, harness_install_hint, harness_login_hint};
use std::rc::Rc;

/// What stands in the way of using a harness.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Blocked {
    /// The machine has not been looked at yet.
    Unknown,
    NotInstalled,
    SignedOut,
    /// In the daemon's words.
    Broken(String),
}

impl Blocked {
    pub fn why(&self) -> SharedString {
        match self {
            Self::Unknown => "Not looked for yet".into(),
            Self::NotInstalled => "Not installed. To install it, run".into(),
            Self::SignedOut => "Not signed in. To sign in, run".into(),
            Self::Broken(why) => why.clone().into(),
        }
    }

    /// What helps when the user runs it in a terminal. hush never does.
    pub fn command(&self, kind: HarnessKind) -> Option<&'static str> {
        match self {
            Self::NotInstalled => Some(harness_install_hint(kind)),
            Self::SignedOut => Some(harness_login_hint(kind)),
            Self::Unknown | Self::Broken(_) => None,
        }
    }
}

/// Why `kind` cannot be used on a machine with these harnesses. `None` if it can.
pub fn blocked(kind: HarnessKind, known: &[HarnessStatus]) -> Option<Blocked> {
    if known.is_empty() {
        return Some(Blocked::Unknown);
    }
    let status = known.iter().find(|h| h.kind == kind);
    let Some(status) = status.filter(|h| h.path.is_some()) else {
        return Some(Blocked::NotInstalled);
    };
    if status.usable() {
        return None;
    }
    Some(match (&status.auth, &status.problem) {
        (AuthState::SignedOut, _) | (_, None) => Blocked::SignedOut,
        (_, Some(problem)) => Blocked::Broken(problem.clone()),
    })
}

/// Why an agent could not be started with `spec`, in a sentence. `None` if it could.
pub fn refusal(spec: &AgentSpec, known: &[HarnessStatus]) -> Option<String> {
    let name = spec.harness.label();
    if let Some(blocked) = blocked(spec.harness, known) {
        return Some(match blocked {
            Blocked::Unknown => format!("The machine has not looked for {name} yet."),
            Blocked::NotInstalled => format!(
                "{name} is not installed there. The list of harnesses says how to install it."
            ),
            Blocked::SignedOut => {
                format!(
                    "{name} is not signed in. Run {}.",
                    harness_login_hint(spec.harness)
                )
            }
            Blocked::Broken(why) => why,
        });
    }
    cannot_ask(spec.permission, spec.harness, known)
        .then(|| format!("{name} cannot ask before it acts. Give it full access or plan only."))
}

/// A command for the user's terminal, all of it to read, with a button that copies it.
pub fn command(id: impl Into<ElementId>, command: &'static str, cx: &App) -> impl IntoElement {
    h_flex()
        .items_start()
        .gap_1()
        .child(
            div()
                .min_w_0()
                .font_family(cx.theme().mono_font_family.clone())
                .child(command),
        )
        .child(
            div().flex_none().child(
                copy_button(id, Size::XSmall, cx)
                    .value(command)
                    .accessibility_label(format!("Copy {command}"))
                    .tooltip("Copy the command"),
            ),
        )
}

fn cannot_ask(permission: Permission, kind: HarnessKind, known: &[HarnessStatus]) -> bool {
    matches!(permission, Permission::Ask | Permission::AcceptEdits)
        && known
            .iter()
            .any(|h| h.kind == kind && !h.capabilities.approvals)
}

pub fn effort(effort: Effort) -> &'static str {
    match effort {
        Effort::None => "None",
        Effort::Minimal => "Minimal",
        Effort::Low => "Low",
        Effort::Medium => "Medium",
        Effort::High => "High",
        Effort::XHigh => "Extra high",
        Effort::Max => "Max",
    }
}

fn models(kind: HarnessKind, known: &[HarnessStatus]) -> &[ModelInfo] {
    let status = known.iter().find(|h| h.kind == kind);
    status.map_or(&[], |h| &h.models)
}

/// The model with this id, or the one the harness takes by itself.
fn model_of<'a>(
    kind: HarnessKind,
    id: Option<&str>,
    known: &'a [HarnessStatus],
) -> Option<&'a ModelInfo> {
    models(kind, known).iter().find(|m| match id {
        Some(id) => m.id == id,
        None => m.is_default,
    })
}

/// "Opus, high, ask first".
fn summary(spec: &AgentSpec, known: &[HarnessStatus]) -> String {
    let model = spec.model.as_ref().map(|id| {
        let known = models(spec.harness, known).iter().find(|m| m.id == *id);
        known.map_or(id.clone(), |m| m.label.clone())
    });
    let mut words = vec![model.unwrap_or_else(|| "Default model".into())];
    words.extend(spec.effort.map(|e| effort(e).to_lowercase()));
    words.push(status::permission(spec.permission).to_lowercase());
    words.join(", ")
}

type OnChange = Rc<dyn Fn(AgentSpec, &mut Window, &mut App)>;

/// Says what an agent runs with, and opens a panel to change it.
#[derive(IntoElement)]
pub struct SpecButton {
    id: ElementId,
    spec: AgentSpec,
    daemon: DaemonId,
    /// The agent exists: its harness is fixed and hush does not name it again.
    fixed: bool,
    permission_locked: Option<SharedString>,
    anchor: Anchor,
    on_change: OnChange,
}

impl SpecButton {
    /// `daemon` says whose harnesses there are to choose from.
    pub fn new(
        id: impl Into<ElementId>,
        spec: AgentSpec,
        daemon: DaemonId,
        on_change: impl Fn(AgentSpec, &mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            id: id.into(),
            spec,
            daemon,
            fixed: false,
            permission_locked: None,
            anchor: Anchor::TopLeft,
            on_change: Rc::new(on_change),
        }
    }
    /// For an agent that exists, whose harness cannot change.
    pub fn fixed(mut self) -> Self {
        self.fixed = true;
        self
    }
    /// Why the permission cannot change right now.
    pub fn permission_locked(mut self, why: Option<impl Into<SharedString>>) -> Self {
        self.permission_locked = why.map(Into::into);
        self
    }
    /// The corner of the panel that touches the button; `BottomLeft` opens upwards.
    pub fn anchor(mut self, anchor: Anchor) -> Self {
        self.anchor = anchor;
        self
    }
}

impl RenderOnce for SpecButton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let stacked = !self.fixed
            && is_touch(cx)
            && window.viewport_size().width < rems(16.).to_pixels(window.rem_size());
        let (words, blocked) = {
            let fleet = cx.fleet();
            let machine = fleet.machine_of(self.daemon);
            let known = machine.as_ref().map_or(&[][..], |m| &m.it.harnesses);
            (summary(&self.spec, known), refusal(&self.spec, known))
        };
        let quiet = cx.theme().muted_foreground;
        let kind = self.spec.harness;
        let label = format!("{}: {words}", kind.label());
        let words = div().min_w_0().truncate().text_color(quiet).child(words);
        let trigger = Button::new((self.id.clone(), "button"))
            .for_fingers(cx)
            .small()
            .max_w_full()
            .min_w_0()
            .map(|this| {
                if self.fixed {
                    this.ghost()
                } else {
                    this.outline()
                }
            })
            .when(stacked, |button| button.h_auto().p(px(6.)))
            .accessibility_label(label)
            .tooltip(if self.fixed {
                "Change the model, effort and permission"
            } else {
                "Choose the harness, model, effort and permission"
            })
            .child(
                h_flex()
                    .min_w_0()
                    .gap(px(6.))
                    .text_xs()
                    .when(!self.fixed, |this| {
                        this.child(HarnessGlyph::new(kind).size(px(14.)))
                    })
                    .map(|row| {
                        let name = div().font_medium().child(kind.label());
                        if stacked {
                            row.child(
                                v_flex()
                                    .min_w_0()
                                    .whitespace_normal()
                                    .child(name)
                                    .child(words),
                            )
                        } else {
                            row.when(!self.fixed, |row| row.child(name.flex_none()))
                                .child(words)
                        }
                    })
                    .when(!self.fixed && blocked.is_some(), |this| {
                        let color = cx.hush().waiting;
                        this.child(
                            Icon::new(IconName::TriangleAlert)
                                .xsmall()
                                .text_color(color),
                        )
                    })
                    .child(Icon::new(IconName::ChevronDown).xsmall().text_color(quiet)),
            );
        Popover::new(self.id.clone())
            .anchor(self.anchor)
            .trigger(trigger)
            .trigger_style(StyleRefinement::default().min_w_0())
            .p_0()
            .content(move |_, window, cx| {
                let panel = window.use_keyed_state((self.id.clone(), "panel"), cx, SpecPanel::new);
                panel.update(cx, |panel, _| {
                    panel.spec = Some(self.spec.clone());
                    panel.daemon = self.daemon;
                    panel.fixed = self.fixed;
                    panel.permission_locked = self.permission_locked.clone();
                    panel.on_change = Some(self.on_change.clone());
                });
                panel
            })
    }
}

/// From here on a list of models gets a field to search it.
const MANY_MODELS: usize = 8;
const ROW: Pixels = px(28.);

struct SpecPanel {
    spec: Option<AgentSpec>,
    daemon: DaemonId,
    fixed: bool,
    permission_locked: Option<SharedString>,
    on_change: Option<OnChange>,
    filter: Entity<InputState>,
    checking: Option<Task<()>>,
    _filtered: Subscription,
}

impl SpecPanel {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder("Find a model"));
        Self {
            spec: None,
            daemon: DaemonId::LOCAL,
            fixed: false,
            permission_locked: None,
            on_change: None,
            _filtered: cx.observe(&filter, |_, _, cx| cx.notify()),
            filter,
            checking: None,
        }
    }

    fn change(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut AgentSpec),
    ) {
        let Some(spec) = &mut self.spec else { return };
        change(spec);
        let (spec, tell) = (spec.clone(), self.on_change.clone());
        cx.notify();
        // Its owner may be what is drawing this panel.
        window.defer(cx, move |window, cx| {
            if let Some(tell) = tell {
                tell(spec, window, cx);
            }
        });
    }

    fn choose_harness(&mut self, kind: HarnessKind, window: &mut Window, cx: &mut Context<Self>) {
        let known = harnesses(self.daemon, cx);
        self.change(window, cx, |spec| {
            if spec.harness == kind {
                return;
            }
            let permission = if cannot_ask(spec.permission, kind, &known) {
                Permission::Plan
            } else {
                spec.permission
            };
            *spec = AgentSpec {
                permission,
                ..default_spec(kind, &known)
            };
        });
    }

    fn choose_model(&mut self, id: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let known = harnesses(self.daemon, cx);
        self.change(window, cx, |spec| {
            let model = model_of(spec.harness, id.as_deref(), &known);
            let efforts = model.map_or(&[][..], |m| &m.efforts);
            spec.effort = spec.effort.filter(|e| efforts.contains(e));
            spec.model = id;
        });
    }

    fn check_again(&mut self, cx: &mut Context<Self>) {
        let checked = cx.call(self.daemon, Request::RefreshHarnesses);
        self.checking = Some(cx.spawn(async move |this, cx| {
            let _ = checked.await;
            let _ = this.update(cx, |this, cx| {
                this.checking = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn harness_column(
        &self,
        stacked: bool,
        spec: &AgentSpec,
        known: &[HarnessStatus],
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let quiet = cx.theme().muted_foreground;
        let list = v_flex()
            .id("harnesses")
            .flex_none()
            .w(if stacked { px(264.) } else { px(232.) })
            .p_2()
            .gap(px(2.))
            .child(heading("Harness", cx))
            .children(HarnessKind::ALL.map(|kind| {
                let blocked = blocked(kind, known);
                let glyph = HarnessGlyph::new(kind);
                let name = h_flex().gap_2().child(glyph).child(kind.label());
                match blocked {
                    None => row(("harness", kind as usize), kind == spec.harness, cx)
                        .child(name.flex_1())
                        .when(kind == spec.harness, |this| this.child(check(cx)))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.choose_harness(kind, window, cx)
                        }))
                        .test_support()
                        .into_any_element(),
                    Some(blocked) => v_flex()
                        .id(("harness-blocked", kind as usize))
                        .test_support()
                        .px_2()
                        .py_1()
                        .gap(px(2.))
                        .child(name.opacity(0.5))
                        .child(
                            v_flex()
                                .pl(px(24.))
                                .text_xs()
                                .text_color(quiet)
                                .child(blocked.why())
                                .children(
                                    blocked
                                        .command(kind)
                                        .map(|line| command(("copy", kind as usize), line, cx)),
                                ),
                        )
                        .into_any_element(),
                }
            }))
            .child(
                h_flex().pt_1().child(
                    Button::new("check-again")
                        .for_fingers(cx)
                        .ghost()
                        .xsmall()
                        .icon(IconName::RefreshCw)
                        .label("Check again")
                        .loading(self.checking.is_some())
                        .on_click(cx.listener(|this, _, _, cx| this.check_again(cx))),
                ),
            )
            .overflow_y_scrollbar();
        div()
            .flex()
            .flex_none()
            .map(|panel| {
                if stacked {
                    panel.h(relative(0.4)).border_b_1()
                } else {
                    panel.border_r_1()
                }
            })
            .border_color(cx.hush().hairline)
            .child(list)
    }

    fn model_list(
        &self,
        spec: &AgentSpec,
        known: &[HarnessStatus],
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let all = models(spec.harness, known);
        let wanted = self.filter.read(cx).value().trim().to_lowercase();
        let mut shown: Vec<(Option<String>, SharedString)> = Vec::new();
        if wanted.is_empty() {
            shown.push((None, "Default model".into()));
        }
        let fits = |m: &&ModelInfo| {
            m.label.to_lowercase().contains(&wanted) || m.id.to_lowercase().contains(&wanted)
        };
        shown.extend(
            all.iter()
                .filter(fits)
                .map(|m| (Some(m.id.clone()), m.label.clone().into())),
        );
        // Chosen earlier, or on another machine, and not on the list.
        if let Some(id) = spec
            .model
            .as_ref()
            .filter(|id| !all.iter().any(|m| m.id == **id))
            && wanted.is_empty()
        {
            shown.push((Some(id.clone()), id.clone().into()));
        }
        let (rows, chosen) = (shown.len(), spec.model.clone());
        let height = if is_touch(cx) && !self.fixed {
            FINGER.max(cx.theme().font_size * 2.)
        } else {
            ROW
        };
        let list = uniform_list(
            "models",
            rows,
            cx.processor(move |_, range: std::ops::Range<usize>, _, cx| {
                range
                    .map(|ix| {
                        let (id, label) = shown[ix].clone();
                        let on = id == chosen;
                        row(("model", ix), on, cx)
                            .h(height)
                            .child(div().flex_1().min_w_0().truncate().child(label))
                            .when(on, |this| this.child(check(cx)))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.choose_model(id.clone(), window, cx)
                            }))
                            .test_support()
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .h(height * rows.min(6) as f32);
        v_flex()
            .child(heading("Model", cx))
            .when(all.len() > MANY_MODELS, |this| {
                this.child(div().px_1().pb_1().child(Input::new(&self.filter).small()))
            })
            .child(list)
            .when(rows == 0, |this| {
                let quiet = cx.theme().muted_foreground;
                this.child(div().px_2().py_1().text_color(quiet).child("No such model"))
            })
    }

    fn effort_row(
        &self,
        spec: &AgentSpec,
        known: &[HarnessStatus],
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement> {
        let model = model_of(spec.harness, spec.model.as_deref(), known)?;
        if model.efforts.is_empty() {
            return None;
        }
        let choices = [None].into_iter();
        let choices = choices.chain(model.efforts.iter().copied().map(Some));
        Some(
            v_flex().child(heading("Effort", cx)).child(
                h_flex()
                    .px_1()
                    .gap_1()
                    .flex_wrap()
                    .children(choices.map(|choice| {
                        let at = choice.map_or(0, |e| e as usize + 1);
                        Button::new(("effort", at))
                            .for_fingers(cx)
                            .xsmall()
                            .map(|this| match choice == spec.effort {
                                true => this.outline(),
                                false => this.ghost(),
                            })
                            .label(choice.map_or("Default", effort))
                            .selected(choice == spec.effort)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.change(window, cx, |spec| spec.effort = choice)
                            }))
                    })),
            ),
        )
    }

    fn permissions(
        &self,
        spec: &AgentSpec,
        known: &[HarnessStatus],
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let quiet = cx.theme().muted_foreground;
        let all = [
            (Permission::Plan, "Reads and plans, changes nothing"),
            (Permission::Ask, "Asks before edits and commands"),
            (
                Permission::AcceptEdits,
                "Edits freely, asks before commands",
            ),
            (Permission::Full, "Never asks"),
        ];
        v_flex()
            .child(heading("Permission", cx))
            .children(
                self.permission_locked
                    .clone()
                    .map(|why| div().px_2().pb_1().text_xs().text_color(quiet).child(why)),
            )
            .children(all.map(|(permission, words)| {
                let on = permission == spec.permission;
                let deaf = cannot_ask(permission, spec.harness, known);
                let off = deaf || self.permission_locked.is_some() && !on;
                let words = if deaf {
                    "This harness cannot ask"
                } else {
                    words
                };
                row(("permission", permission as usize), on, cx)
                    .child(
                        v_flex()
                            .flex_1()
                            .child(status::permission(permission))
                            .child(div().text_xs().text_color(quiet).child(words)),
                    )
                    .when(on, |this| this.child(check(cx)))
                    .map(|this| {
                        if off {
                            return this.opacity(0.5).cursor_default();
                        }
                        this.on_click(cx.listener(move |this, _, window, cx| {
                            this.change(window, cx, |spec| spec.permission = permission)
                        }))
                    })
                    .test_support()
            }))
    }
}

impl Render for SpecPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(spec) = self.spec.clone() else {
            return div().into_any_element();
        };
        let known = harnesses(self.daemon, cx);
        let tallest = window.viewport_size().height - px(48.);
        let stacked = !self.fixed && is_touch(cx) && window.viewport_size().width < px(520.);
        h_flex()
            .items_stretch()
            .max_h(tallest)
            .when(stacked, |panel| panel.flex_col().h(tallest))
            .text_sm()
            .when(!self.fixed, |this| {
                this.child(self.harness_column(stacked, &spec, &known, cx))
            })
            .child(
                v_flex()
                    .id("spec")
                    .w(px(264.))
                    .when(stacked, |panel| panel.h(relative(0.6)))
                    .p_2()
                    .gap_2()
                    .child(self.model_list(&spec, &known, cx))
                    .children(self.effort_row(&spec, &known, cx))
                    .child(self.permissions(&spec, &known, cx))
                    .overflow_y_scrollbar(),
            )
            .into_any_element()
    }
}

/// The harnesses on a daemon's own machine, where its agents run.
pub fn harnesses(daemon: DaemonId, cx: &App) -> Vec<HarnessStatus> {
    let fleet = cx.fleet();
    let machine = fleet.machine_of(daemon);
    machine.map_or(Vec::new(), |m| m.harnesses.clone())
}

/// A harness with its default model. It asks before it acts if it can.
pub fn default_spec(kind: HarnessKind, known: &[HarnessStatus]) -> AgentSpec {
    let permission = if cannot_ask(Permission::Ask, kind, known) {
        Permission::Plan
    } else {
        Permission::Ask
    };
    AgentSpec {
        harness: kind,
        model: None,
        effort: None,
        permission,
    }
}

fn heading(title: &'static str, cx: &App) -> impl IntoElement {
    div()
        .px_2()
        .pb_1()
        .text_xs()
        .font_medium()
        .text_color(cx.hush().faint)
        .child(title)
}

fn check(cx: &App) -> Icon {
    Icon::new(IconName::Check)
        .small()
        .text_color(cx.theme().primary)
}

/// One line of the panel. Enter and Space choose it when it has the focus.
fn row(id: impl Into<ElementId>, on: bool, cx: &App) -> Stateful<Div> {
    let (hover, ring) = (cx.theme().list_hover, cx.theme().ring);
    h_flex()
        .id(id)
        .role(Role::RadioButton)
        .aria_selected(on)
        .w_full()
        .px_2()
        .py_1()
        .gap_2()
        .rounded(cx.theme().radius)
        .border_1()
        .border_color(transparent_black())
        .tab_index(0)
        .cursor_pointer()
        .hover(|this| this.bg(hover))
        .focus_visible(|this| this.border_color(ring))
}
