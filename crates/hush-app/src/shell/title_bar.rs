//! Where you are on the left, how things are on the right.

use super::{ToggleSidePanel, ToggleSidebar, limits, limits::Glance};
use crate::{
    fleet::{self, DaemonId, Fleet, FleetExt as _, Topic},
    nav::{self, GoBack, GoForward, OpenFleet, OpenUsage, Route},
    palette::OpenPalette,
    probe,
    sidebar::{
        NextWaiting, Sidebar,
        outline::{Outline, Reach},
    },
    theme::ActiveHush as _,
    ui::{HarnessGlyph, fmt},
};
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, Icon, Sizable as _, StyledExt as _, TitleBar,
        button::{Button, ButtonVariants as _},
        h_flex,
        kbd::Kbd,
        tooltip::Tooltip,
        v_flex,
    },
    prelude::*,
    *,
};
use hush_core::{fleet::MachineStatus, time::Timestamp};
use std::{collections::HashSet, rc::Rc, time::Duration};

pub const HEIGHT: Pixels = px(38.);

/// Below this width of the window some of the right side is left out.
const NARROW: Pixels = px(1000.);

pub struct TitleBarView {
    sidebar: Entity<Sidebar>,
    /// Threads that need the user.
    waiting: usize,
    _subscriptions: [Subscription; 3],
    /// Limits run out and reset with time, not only with new readings.
    _minute: Task<()>,
}

impl TitleBarView {
    pub fn new(sidebar: Entity<Sidebar>, cx: &mut Context<Self>) -> Self {
        let topics = [
            Topic::Status,
            Topic::Projects,
            Topic::Threads,
            Topic::Machines,
            Topic::Limits,
        ];
        Self {
            _subscriptions: [
                fleet::repaint_on(topics, cx),
                cx.observe(&nav::navigator(cx), |_, _, cx| cx.notify()),
                // It has counted them already, and says so far more often.
                cx.observe(&sidebar, |this, sidebar, cx| {
                    let waiting = sidebar.read(cx).waiting();
                    if this.waiting != waiting {
                        this.waiting = waiting;
                        cx.notify();
                    }
                }),
            ],
            waiting: sidebar.read(cx).waiting(),
            sidebar,
            _minute: cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor()
                        .timer(Duration::from_secs(60))
                        .await;
                    if this.update(cx, |_, cx| cx.notify()).is_err() {
                        break;
                    }
                }
            }),
        }
    }

    /// Where the route is: the parts of a path, the last one being the page itself.
    fn breadcrumb(cx: &App) -> Vec<SharedString> {
        let fleet = cx.fleet();
        match nav::current(cx) {
            Route::Thread(id) => match fleet.thread(id) {
                Some(thread) => {
                    let project = fleet.project(thread.project);
                    let name = project.map(|p| p.name.clone().into());
                    name.into_iter()
                        .chain([thread.title.clone().into()])
                        .collect()
                }
                None => vec!["Thread".into()],
            },
            Route::NewThread => vec!["New thread".into()],
            Route::NewThreadIn(id) => fleet
                .project(id)
                .map(|p| p.name.clone().into())
                .into_iter()
                .chain(["New thread".into()])
                .collect(),
            Route::Threads => vec!["Threads".into()],
            Route::Fleet => vec!["Fleet".into()],
            Route::Usage => vec!["Usage".into()],
            Route::Config => vec!["Config".into()],
            Route::Settings => vec!["Settings".into()],
        }
    }

    /// Leads to the next thread that waits. Not there while none does.
    fn needs_you(&self, narrow: bool, cx: &App) -> Option<AnyElement> {
        let words = match (self.waiting, narrow) {
            (0, _) => return None,
            (n, true) => n.to_string(),
            (1, _) => "1 needs you".into(),
            (n, _) => format!("{n} need you"),
        };
        let color = cx.hush().waiting;
        Some(
            glance("title-waiting", "Threads that need you", cx)
                .test_support()
                .text_color(cx.theme().foreground)
                .bg(color.opacity(0.16))
                .child(div().size(px(6.)).rounded_full().bg(color))
                .child(words)
                .tooltip(|window, cx| {
                    Tooltip::new("Go to the next thread that needs you")
                        .action(&NextWaiting, Some("Shell"))
                        .build(window, cx)
                })
                .on_click(|_, window, cx| window.dispatch_action(Box::new(NextWaiting), cx))
                .into_any_element(),
        )
    }

    fn machines(&self, narrow: bool, cx: &App) -> Option<AnyElement> {
        let (away, all) = away(&cx.fleet(), self.sidebar.read(cx).outline());
        let capacity = cx.fleet().capacity();
        let online = all - away.len();
        if all == 0 {
            return None;
        }
        let words = match (online == all, narrow) {
            (true, true) => all.to_string(),
            (true, false) => fmt::plural(all, "machine"),
            (false, true) => format!("{online}/{all}"),
            (false, false) => format!("{online} of {all} machines"),
        };
        let muted = cx.theme().muted_foreground;
        let mut lines = vec![format!(
            "{} cores and {} of memory online",
            capacity.cores,
            fmt::bytes(capacity.memory_bytes)
        )];
        lines.extend(away.iter().cloned());
        let machines = glance(
            "title-machines",
            format!("{online} of {all} machines online"),
            cx,
        )
        .test_support()
        .child(
            Icon::new(IconName::Cpu)
                .size(px(13.))
                .text_color(match away.is_empty() {
                    true => muted,
                    false => cx.hush().waiting,
                }),
        )
        .child(words)
        .tooltip(said(lines, OpenFleet))
        .on_click(|_, window, cx| window.dispatch_action(Box::new(OpenFleet), cx));
        Some(machines.into_any_element())
    }

    /// What is left of the window that runs out first, for each provider.
    fn limits(&self, narrow: bool, cx: &App) -> Option<AnyElement> {
        let mut limits = limits::glance(&cx.fleet(), Timestamp::now());
        if limits.is_empty() {
            return None;
        }
        let line = |limit: &Glance| format!("{}, {}", limit.harness.label(), limit.words);
        let lines = limits.iter().map(line).collect();
        limits.truncate(if narrow { 2 } else { 3 });
        let muted = cx.theme().muted_foreground;
        Some(
            glance("title-limits", "Plan limits", cx)
                .test_support()
                .gap(px(10.))
                .children(limits.into_iter().map(|limit| {
                    let color = match limit.runs_out {
                        Some(Duration::ZERO) => cx.hush().failed,
                        Some(_) => cx.hush().waiting,
                        None => muted,
                    };
                    h_flex()
                        .gap(px(5.))
                        .text_color(color)
                        .child(HarnessGlyph::new(limit.harness).size(px(12.)).color(color))
                        .child(fmt::percent(limit.left_percent))
                }))
                .tooltip(said(lines, OpenUsage))
                .on_click(|_, window, cx| window.dispatch_action(Box::new(OpenUsage), cx))
                .into_any_element(),
        )
    }
}

/// The machines that are out of reach, in words, and how many there are in all. One that
/// the app cannot reach is away even if another machine still can: the sidebar says so too.
fn away(fleet: &Fleet, outline: &Outline) -> (Vec<String>, usize) {
    let machines = fleet.machines();
    let mut all = machines.len();
    let mut lost = HashSet::new();
    let mut away = Vec::new();
    for place in &outline.places {
        let words = match place.reach {
            Reach::Online => continue,
            Reach::Connecting => "connecting",
            Reach::Offline => "offline",
            Reach::Locked => "has to be paired again",
        };
        let new = match fleet.machine_of(place.daemon) {
            Some(machine) => lost.insert(machine.id),
            // This machine need not run hush.
            None if place.daemon == DaemonId::LOCAL => false,
            None => {
                all += 1;
                true
            }
        };
        if new {
            away.push(format!("{}: {words}", place.name));
        }
    }
    for machine in machines.iter().filter(|m| !lost.contains(&m.id)) {
        if !machine.online {
            away.push(format!("{}: out of reach", machine.name));
        } else if machine.status != MachineStatus::Online {
            away.push(format!("{}: offline", machine.name));
        }
    }
    (away, all)
}

/// Something small at the right that says how things are, and leads there.
fn glance(id: &'static str, label: impl Into<SharedString>, cx: &App) -> Stateful<Div> {
    let hover = cx.theme().list_hover;
    h_flex()
        .id(id)
        .role(Role::Button)
        .aria_label(label)
        .h(px(24.))
        .px_2()
        .gap(px(6.))
        .rounded(cx.theme().radius)
        .cursor_pointer()
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .hover(move |this| this.bg(hover))
}

/// A tooltip of several lines, with the shortcut of what a click does.
fn said(
    lines: Vec<String>,
    action: impl Action + Clone,
) -> impl Fn(&mut Window, &mut App) -> AnyView {
    let lines: Rc<[SharedString]> = lines.into_iter().map(Into::into).collect();
    move |window, cx| {
        let (lines, action) = (lines.clone(), action.clone());
        Tooltip::element(move |window, _| {
            let kbd = Kbd::global_binding_for_action(&action, window);
            v_flex()
                .gap(px(3.))
                .children(lines.iter().cloned())
                .children(kbd.map(|kbd| h_flex().mt_1().child(kbd)))
        })
        .build(window, cx)
    }
}

fn icon_button(
    id: &'static str,
    icon: IconName,
    tooltip: &'static str,
    action: impl Action + Clone,
) -> Button {
    let shown = action.clone();
    Button::new(id)
        .ghost()
        .small()
        .icon(icon)
        .tooltip_with_action(tooltip, &shown, Some("Shell"))
        .on_click(move |_, window, cx| window.dispatch_action(Box::new(action.clone()), cx))
}

impl Render for TitleBarView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        probe::rendered("title_bar", cx);
        let narrow = window.viewport_size().width < NARROW;
        let (back, forward) = nav::history(cx);
        let crumbs = Self::breadcrumb(cx);
        let last = crumbs.len() - 1;
        let is_thread = matches!(nav::current(cx), Route::Thread(_));
        let faint = cx.hush().faint;
        // The kit's bar never gets narrower than its content, and what is positioned
        // absolutely does not count as content, so a long title is cut off instead.
        let bar = div().relative().flex_1().h_full();
        TitleBar::new().h(HEIGHT).bg(cx.theme().title_bar).child(
            bar.child(
                h_flex()
                    .absolute()
                    .inset_0()
                    .pr_2()
                    .gap_3()
                    .text_sm()
                    .child(
                        h_flex()
                            .gap(px(2.))
                            .child(icon_button(
                                "toggle-sidebar",
                                IconName::PanelLeft,
                                "Toggle sidebar",
                                ToggleSidebar,
                            ))
                            .child(
                                icon_button("back", IconName::ArrowLeft, "Back", GoBack)
                                    .disabled(!back),
                            )
                            .child(
                                icon_button("forward", IconName::ArrowRight, "Forward", GoForward)
                                    .disabled(!forward),
                            ),
                    )
                    .child(
                        h_flex()
                            .id("breadcrumb")
                            .test_support()
                            .flex_1()
                            .min_w_0()
                            .gap(px(6.))
                            .children(crumbs.into_iter().enumerate().map(|(i, crumb)| {
                                h_flex()
                                    .min_w_0()
                                    .gap(px(6.))
                                    // A long name of a project leaves room for the title.
                                    .when(i < last, |this| this.flex_none().max_w(px(180.)))
                                    .when(i > 0, |this| {
                                        this.child(div().text_color(faint).child("/"))
                                    })
                                    .child(
                                        div()
                                            .truncate()
                                            .when(i == last, |this| this.font_medium())
                                            .when(i < last, |this| {
                                                this.text_color(cx.theme().muted_foreground)
                                            })
                                            .child(crumb),
                                    )
                            })),
                    )
                    .child(
                        h_flex()
                            .flex_none()
                            .gap_1()
                            .children(self.needs_you(narrow, cx))
                            .children(self.limits(narrow, cx))
                            .children(self.machines(narrow, cx))
                            .child(icon_button(
                                "palette",
                                IconName::Search,
                                "Search commands and threads",
                                OpenPalette,
                            ))
                            .when(is_thread, |this| {
                                this.child(icon_button(
                                    "toggle-side-panel",
                                    IconName::PanelRight,
                                    "Toggle side panel",
                                    ToggleSidePanel,
                                ))
                            }),
                    ),
            ),
        )
    }
}
