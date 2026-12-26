//! Every harness on every machine: whether it can work, and what to know about it.

use super::heading;
use crate::{
    fleet::{self, FleetExt as _, Topic},
    theme::ActiveHush as _,
    ui::{Chip, ForFingers as _, HarnessGlyph, Mascot, copy_button, open_link, status::Tone},
};
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, Icon, Sizable as _, Size, StyledExt as _,
        button::{Button, ButtonVariants as _},
        h_flex, v_flex,
    },
    prelude::*,
    *,
};
use hush_core::{
    fleet::{Machine, MachineLink},
    harness::{AuthState, Capabilities, HarnessKind, HarnessStatus},
    ids::MachineId,
    terms,
};
use hush_protocol::{Request, harness_install_hint, harness_login_hint};
use std::collections::BTreeSet;

pub struct Harnesses {
    open: BTreeSet<(MachineId, HarnessKind)>,
    checking: bool,
    _checking: Task<()>,
    _subscription: Subscription,
}

impl Harnesses {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            open: BTreeSet::new(),
            checking: false,
            _checking: Task::ready(()),
            _subscription: fleet::repaint_on([Topic::Machines, Topic::Status], cx),
        }
    }

    /// Ask the harnesses themselves again, as after signing in.
    fn check(&mut self, cx: &mut Context<Self>) {
        let daemons = cx.daemons();
        let online = daemons.read(cx).list().iter().filter(|d| d.is_online());
        let online: Vec<_> = online.map(|d| d.id).collect();
        let answers: Vec<_> = online
            .into_iter()
            .map(|daemon| cx.call(daemon, Request::RefreshHarnesses))
            .collect();
        self.checking = true;
        self._checking = cx.spawn(async move |this, cx| {
            for answer in answers {
                if let Err(failure) = answer.await {
                    cx.update(|cx| crate::toast::failed(failure.message, cx));
                }
            }
            let _ = this.update(cx, |this, cx| {
                this.checking = false;
                cx.notify();
            });
        });
        cx.notify();
    }

    fn machine(&self, at: usize, machine: &Machine, mascot: Mascot, cx: &mut Context<Self>) -> Div {
        let quiet = cx.theme().muted_foreground;
        let there: Vec<HarnessKind> = machine.harnesses.iter().map(|h| h.kind).collect();
        let missing = HarnessKind::ALL.into_iter().filter(|k| !there.contains(k));
        let missing: Vec<&str> = missing.map(HarnessKind::label).collect();
        let words = match (&machine.link, there.is_empty()) {
            (MachineLink::Ssh { .. }, true) => Some("Only runs jobs, so it needs none.".into()),
            (_, true) => Some("None installed yet. The Config page can install them.".into()),
            (_, false) if missing.is_empty() => None,
            (_, false) => Some(format!("Not installed: {}.", missing.join(", "))),
        };
        let rows: Vec<AnyElement> = machine
            .harnesses
            .iter()
            .map(|status| self.row(at, machine.id, status, cx).into_any_element())
            .collect();
        v_flex()
            .child(
                h_flex().gap_2().pb_1().child(mascot.size(px(22.))).child(
                    div()
                        .min_w_0()
                        .truncate()
                        .font_semibold()
                        .child(machine.name.clone()),
                ),
            )
            .children(rows)
            .children(words.map(|words| div().py_2().text_color(quiet).child(words)))
    }

    fn row(
        &self,
        at: usize,
        machine: MachineId,
        status: &HarnessStatus,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let kind = status.kind;
        let open = self.open.contains(&(machine, kind));
        let slug = kind.slug();
        let faint = cx.hush().faint;
        let there = status.path.is_some();
        let (tone, auth): (Tone, SharedString) = match &status.auth {
            _ if !there => (Tone::Quiet, "Not installed".into()),
            AuthState::SignedIn {
                method: Some(method),
            } => (Tone::Working, format!("Signed in, {method}").into()),
            AuthState::SignedIn { method: None } => (Tone::Working, "Signed in".into()),
            AuthState::SignedOut => (Tone::Waiting, "Not signed in".into()),
            AuthState::Unknown => (Tone::Quiet, "Sign-in unknown".into()),
        };
        // Said in full below.
        let trouble = status
            .problem
            .as_ref()
            .filter(|_| there && status.auth != AuthState::SignedOut);
        let chevron = match open {
            true => IconName::ChevronDown,
            false => IconName::ChevronRight,
        };
        let toggle = cx.listener(move |this: &mut Self, _: &ClickEvent, _, cx| {
            if !this.open.remove(&(machine, kind)) {
                this.open.insert((machine, kind));
            }
            cx.notify();
        });
        let summary = h_flex()
            .id(SharedString::from(format!("harness-{at}-{slug}")))
            .test_support()
            .role(Role::Button)
            .aria_label(kind.label())
            .aria_expanded(open)
            .tab_index(0)
            .h(px(40.))
            .for_fingers(cx)
            .px_2()
            .gap_3()
            .rounded(cx.theme().radius)
            .border_1()
            .border_color(transparent_black())
            .focus_visible(|this| this.border_color(cx.theme().ring))
            .cursor_pointer()
            .hover(|this| this.bg(cx.theme().list_hover))
            .child(
                Icon::new(chevron)
                    .flex_none()
                    .size(px(12.))
                    .text_color(faint),
            )
            .child(HarnessGlyph::new(kind).size(px(18.)))
            .child(
                div()
                    .flex_none()
                    .w(px(104.))
                    .font_medium()
                    .child(kind.label()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(cx.theme().muted_foreground)
                    .children(
                        there.then(|| status.version.clone().unwrap_or("Unknown version".into())),
                    ),
            )
            .children(trouble.map(|_| Chip::new("Has a problem").color(Tone::Failed.color(cx))))
            .child(
                h_flex()
                    .flex_none()
                    .gap(px(6.))
                    .child(div().size(px(6.)).rounded_full().bg(tone.color(cx)))
                    .child(auth),
            )
            .on_click(toggle);
        v_flex()
            .ml(px(-8.))
            .child(summary)
            .children(
                match (there, &status.auth) {
                    (false, _) => Some(("To install it, run", harness_install_hint(kind))),
                    (true, AuthState::SignedOut) => {
                        Some(("To sign in, run", harness_login_hint(kind)))
                    }
                    _ => None,
                }
                .map(|(say, command)| {
                    let line = in_terminal(at, kind, say, command, cx);
                    div().pl(px(62.)).pb_2().child(line)
                }),
            )
            .children(trouble.map(|problem| {
                div()
                    .pl(px(62.))
                    .pb_2()
                    .text_color(cx.hush().failed)
                    .child(problem.clone())
            }))
            .children(open.then(|| self.detail(at, status, cx)))
    }

    fn detail(&self, at: usize, status: &HarnessStatus, cx: &App) -> impl IntoElement + use<> {
        let kind = status.kind;
        let quiet = cx.theme().muted_foreground;
        let part = |title: &'static str| {
            v_flex()
                .gap_1()
                .child(div().text_xs().text_color(cx.hush().faint).child(title))
        };
        let note = terms::note(kind);
        let host = note.url.split('/').nth(2).unwrap_or(note.url);
        let lacks = lacks(&status.capabilities);
        v_flex()
            .pl(px(62.))
            .pr_2()
            .pt_1()
            .pb_4()
            .gap_4()
            .children(
                (status.path.is_some() && status.auth == AuthState::Unknown).then(|| {
                    part("Sign-in")
                        .child("hush cannot see whether it is signed in.")
                        .child(in_terminal(
                            at,
                            kind,
                            "If its agents fail, run",
                            harness_login_hint(kind),
                            cx,
                        ))
                }),
            )
            .children(status.path.clone().map(|path| {
                part("Program").child(
                    h_flex()
                        .gap_1()
                        .child(
                            div()
                                .min_w_0()
                                .font_family(cx.theme().mono_font_family.clone())
                                .text_size(cx.theme().mono_font_size)
                                .child(path.clone()),
                        )
                        .child(
                            copy_button(
                                SharedString::from(format!("path-{at}-{kind:?}")),
                                Size::Medium,
                                cx,
                            )
                            .value(path)
                            .tooltip("Copy the path"),
                        ),
                )
            }))
            .child(
                part("What it cannot do")
                    .when(lacks.is_empty(), |this| {
                        this.child("Nothing: it supports all of hush.")
                    })
                    .children(lacks),
            )
            .child(
                part("What its terms say")
                    .child(note.says)
                    .child(note.advice)
                    .child(
                        h_flex()
                            .gap_1()
                            .text_color(quiet)
                            .child(format!("Read on {}.", terms::CHECKED))
                            .child(
                                Button::new(SharedString::from(format!("terms-{at}-{kind:?}")))
                                    .for_fingers(cx)
                                    .link()
                                    .small()
                                    .icon(IconName::ExternalLink)
                                    .label(host)
                                    .on_click(move |_, _, cx| open_link(note.url, cx)),
                            ),
                    ),
            )
    }
}

impl Render for Harnesses {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let machines: Vec<(Machine, Mascot)> = {
            let fleet = cx.fleet();
            let machines = fleet.machines();
            let with_mascot = machines
                .iter()
                .map(|m| (m.it.clone(), Mascot::of_machine(m)));
            with_mascot.collect()
        };
        let check = Button::new("check-harnesses")
            .for_fingers(cx)
            .icon(IconName::RefreshCw)
            .label(if self.checking {
                "Checking"
            } else {
                "Check again"
            })
            .tooltip("After you sign in or update one")
            .disabled(self.checking)
            .on_click(cx.listener(|this, _, _, cx| this.check(cx)));
        let parts: Vec<Div> = machines
            .into_iter()
            .enumerate()
            .map(|(at, (machine, mascot))| self.machine(at, &machine, mascot, cx))
            .collect();
        v_flex()
            .gap_6()
            .child(heading("Harnesses", Some(check.into_any_element())))
            .children(parts)
    }
}

/// A command for the user to run. hush never does.
fn in_terminal(
    at: usize,
    kind: HarnessKind,
    say: &'static str,
    command: &'static str,
    cx: &App,
) -> impl IntoElement + use<> {
    h_flex()
        .flex_wrap()
        .gap_x_2()
        .gap_y_1()
        .child(div().flex_none().child(say))
        .child(
            h_flex()
                .max_w_full()
                .gap_2()
                .child(
                    div()
                        .min_w_0()
                        .px(px(6.))
                        .rounded(px(5.))
                        .bg(cx.theme().muted)
                        .font_family(cx.theme().mono_font_family.clone())
                        .text_size(cx.theme().mono_font_size)
                        .child(command),
                )
                .child(
                    div().flex_none().child(
                        copy_button(
                            SharedString::from(format!("command-{at}-{kind:?}")),
                            Size::Medium,
                            cx,
                        )
                        .value(command)
                        .accessibility_label(format!("Copy {command}"))
                        .tooltip("Copy the command"),
                    ),
                ),
        )
}

/// What a user would miss, in their words.
fn lacks(can: &Capabilities) -> Vec<&'static str> {
    [
        (
            can.interrupt,
            "It cannot be stopped in the middle of a turn.",
        ),
        (can.steer, "Messages wait until its turn is over."),
        (can.approvals, "It does not ask before it acts."),
        (can.questions, "It cannot give you answers to choose from."),
        (can.native_subagents, "It has no subagents of its own."),
        (
            can.mcp,
            "It cannot use hush's tools, so it cannot lead other agents.",
        ),
        (can.resume, "It starts over when hush restarts."),
        (can.fork, "Its threads cannot be forked."),
        (can.images, "It takes no pictures."),
        (
            can.reports_cost,
            "Its cost is an estimate from published prices.",
        ),
        (
            can.reports_limits,
            "It does not say how much of your plan is left.",
        ),
    ]
    .into_iter()
    .filter_map(|(can, lack)| (!can).then_some(lack))
    .collect()
}
