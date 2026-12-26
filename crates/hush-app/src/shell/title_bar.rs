//! Where you are on the left, how things are on the right.

use super::{
    ShowProjects, ToggleSidePanel, ToggleSidebar,
    chrome::{self, Glass as _, Look, icon_button},
    limits,
    limits::Glance,
};
use crate::{
    command_palette::OpenPalette,
    fleet::{self, DaemonId, Fleet, FleetExt as _, Topic},
    nav::{
        self, GoBack, GoForward, OpenAssistant, OpenConfig, OpenExperiments, OpenFleet, OpenInbox,
        OpenNewThread, OpenSettings, OpenUsage, OpenWatchlists, Route, Scope,
    },
    probe,
    sidebar::{
        AddProject, NextWaiting, Sidebar,
        outline::{Outline, Reach},
    },
    theme::ActiveHush as _,
    ui::{Mascot, MascotKind, Mood, fmt, time},
    workspace,
};
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Icon, Sizable as _, StyledExt as _, TitleBar,
        button::{Button, ButtonVariants as _},
        h_flex,
        kbd::Kbd,
        menu::{DropdownMenu as _, PopupMenuItem},
        tooltip::Tooltip,
        v_flex,
    },
    prelude::*,
    *,
};
use hush_core::{fleet::MachineStatus, ids::ProjectId};
use std::{collections::HashSet, rc::Rc, time::Duration};

pub const HEIGHT: Pixels = px(64.);

/// Below this width of the window the right side has pictures instead of words.
const NARROW: Pixels = px(1100.);
/// Below this one only the most pressing is left of it.
const SMALL: Pixels = px(900.);
/// Some window managers make a window smaller than it asks for. The rest is in the menu
/// then.
const TINY: Pixels = px(720.);
/// Projects and threads in the menu. The rail and the palette have all of them.
const LISTED: usize = 12;

pub struct TitleBarView {
    sidebar: Entity<Sidebar>,
    /// Threads that need the user.
    waiting: usize,
    project: Option<ProjectId>,
    /// What is new in the inbox.
    inbox: usize,
    _subscriptions: [Subscription; 5],
    /// Limits run out and reset with time, not only with new readings.
    _minute: time::Tick,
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
        let news = [
            Topic::Requests,
            Topic::Agents,
            Topic::Jobs,
            Topic::Status,
            Topic::Projects,
            Topic::Threads,
        ];
        Self {
            _subscriptions: [
                fleet::repaint_on(topics, cx),
                fleet::on_change(news, cx, |this, _, cx| this.look_at_inbox(cx)),
                cx.observe_global::<workspace::ReadThrough>(Self::look_at_inbox),
                cx.observe(&nav::navigator(cx), |_, _, cx| cx.notify()),
                // It has counted them already, and says so far more often.
                cx.observe(&sidebar, |this, sidebar, cx| {
                    let sidebar = sidebar.read(cx);
                    let shown = (
                        sidebar.waiting(),
                        sidebar.current_project().map(|open| open.id),
                    );
                    if (this.waiting, this.project) != shown {
                        (this.waiting, this.project) = shown;
                        cx.notify();
                    }
                }),
            ],
            waiting: sidebar.read(cx).waiting(),
            inbox: workspace::inbox_count(cx),
            project: sidebar.read(cx).current_project().map(|open| open.id),
            sidebar,
            _minute: time::every_minute(cx),
        }
    }

    /// Agents say something all the time, which seldom is news.
    fn look_at_inbox(&mut self, cx: &mut Context<Self>) {
        let inbox = workspace::inbox_count(cx);
        if self.inbox != inbox {
            self.inbox = inbox;
            cx.notify();
        }
    }

    /// The two halves of the app.
    fn scopes(tiny: bool, cx: &App) -> impl IntoElement {
        let scope = nav::scope(cx);
        let face = Mascot::new(MascotKind::HermitCrab, Mood::Idle).size(px(24.));
        let folder = Icon::new(IconName::Folder).size(px(17.));
        let tab = |id, icon: AnyElement, label, its| {
            chrome::tab(id, icon, label, !tiny, scope == its, Look::Tint, cx)
        };
        h_flex()
            .flex_none()
            .p(px(4.))
            .gap(px(2.))
            .glass_bar(cx)
            .child(
                tab(
                    "scope-assistant",
                    face.into_any_element(),
                    "Assistant",
                    Scope::Assistant,
                )
                .on_click(|_, window, cx| window.dispatch_action(Box::new(OpenAssistant), cx)),
            )
            .child(
                tab(
                    "scope-projects",
                    folder.into_any_element(),
                    "Projects",
                    Scope::Projects,
                )
                .on_click(|_, window, cx| window.dispatch_action(Box::new(ShowProjects), cx)),
            )
    }

    /// The open project, and the way to every other one and its threads.
    fn path(&self, small: bool, cx: &App) -> Option<impl IntoElement + use<>> {
        if nav::scope(cx) != Scope::Projects {
            return None;
        }
        let sidebar = self.sidebar.clone();
        let open = sidebar.read(cx).current_project();
        let name = open.map_or("Projects".into(), |group| group.name.clone());
        let muted = cx.theme().muted_foreground;
        let path = Button::new("breadcrumb")
            .ghost()
            .h(px(34.))
            .max_w(px(if small { 116. } else { 200. }))
            .flex_shrink_1()
            .min_w_0()
            .text_color(muted)
            .accessibility_label(format!("Projects and threads, {name} is open"))
            .tooltip("Projects and threads")
            .child(
                h_flex()
                    .min_w_0()
                    .gap(px(6.))
                    .text_sm()
                    .child(div().min_w_0().truncate().child(name))
                    .child(Icon::new(IconName::ChevronDown).size(px(15.)).flex_none()),
            )
            .dropdown_menu(move |menu, _, cx| {
                let sidebar = sidebar.read(cx);
                let open = sidebar.current_project();
                let mut menu = menu.min_w(px(260.)).max_w(px(355.)).label("Projects");
                for group in sidebar.outline().folders().take(LISTED) {
                    let route = sidebar.way_to(group);
                    let here = open.is_some_and(|open| open.id == group.id);
                    menu = menu.item(
                        PopupMenuItem::new(group.name.clone())
                            .checked(here)
                            .on_click(move |_, _, cx| nav::go(route, cx)),
                    );
                }
                if let Some(open) = open.filter(|open| !open.threads.is_empty()) {
                    menu = menu.separator().label("Threads");
                    for line in open.threads.iter().take(LISTED) {
                        let route = Route::Thread(line.id);
                        menu = menu.item(
                            PopupMenuItem::new(line.title.clone())
                                .checked(nav::current(cx) == route)
                                .on_click(move |_, _, cx| nav::go(route, cx)),
                        );
                    }
                }
                menu.separator()
                    .menu_with_icon("New thread", IconName::Plus, Box::new(OpenNewThread))
                    .menu_with_icon("Add project", IconName::FolderPlus, Box::new(AddProject))
            });
        // The menu's own box does not shrink.
        Some(div().min_w_0().overflow_hidden().child(path))
    }

    /// Everything that is not about one project.
    fn links(&self, narrow: bool, tiny: bool, cx: &App) -> impl IntoElement {
        let here = nav::current(cx);
        let unread = self.inbox;
        let link = |id, icon, label: &'static str, route, action: Box<dyn Action>| {
            let selected = here == route;
            let theme = cx.theme();
            let color = match selected {
                true => theme.primary,
                false => theme.muted_foreground,
            };
            let wash = cx.hush().wash;
            chrome::pressable(id, label, cx)
                .aria_selected(selected)
                .h(px(34.))
                .px(px(if narrow { 8. } else { 11. }))
                .gap(px(7.))
                .rounded_full()
                .font_medium()
                .text_color(color)
                .hover(move |this| this.bg(wash))
                .child(Icon::new(icon).size(px(17.)))
                .when(!narrow, |this| this.child(label))
                .when(narrow, |this| {
                    this.tooltip(move |window, cx| Tooltip::new(label).build(window, cx))
                })
                .on_click(move |_, window, cx| window.dispatch_action(action.boxed_clone(), cx))
        };
        h_flex()
            .flex_none()
            .gap(px(2.))
            .child(
                link(
                    "open-inbox",
                    IconName::Bell,
                    "Inbox",
                    Route::Inbox,
                    Box::new(OpenInbox),
                )
                .when(unread > 0, |this| {
                    this.aria_label(format!("Inbox, {unread} new"))
                        .child(chrome::count(unread, cx.theme().primary, cx))
                }),
            )
            .children((!tiny).then(|| {
                link(
                    "open-watchlists",
                    IconName::Droplet,
                    "Watchlists",
                    Route::Watchlists,
                    Box::new(OpenWatchlists),
                )
            }))
            .children((!tiny).then(|| {
                link(
                    "open-experiments",
                    IconName::FlaskConical,
                    "Experiments",
                    Route::Experiments,
                    Box::new(OpenExperiments),
                )
            }))
    }

    fn more(tiny: bool, cx: &App) -> impl IntoElement + use<> {
        let (back, forward) = nav::history(cx);
        Button::new("title-more")
            .ghost()
            .small()
            .size(px(32.))
            .icon(Icon::new(IconName::Ellipsis).size(px(17.)))
            .accessibility_label("More")
            .tooltip("Fleet, usage, settings and more")
            .dropdown_menu(move |menu, _, _| {
                menu.min_w(px(210.))
                    .menu_with_icon_and_disabled(
                        "Back",
                        IconName::ArrowLeft,
                        Box::new(GoBack),
                        !back,
                    )
                    .menu_with_icon_and_disabled(
                        "Forward",
                        IconName::ArrowRight,
                        Box::new(GoForward),
                        !forward,
                    )
                    .menu_with_icon(
                        "Show or hide projects",
                        IconName::PanelLeft,
                        Box::new(ToggleSidebar),
                    )
                    .separator()
                    .when(tiny, |menu| {
                        menu.menu_with_icon(
                            "Watchlists",
                            IconName::Droplet,
                            Box::new(OpenWatchlists),
                        )
                        .menu_with_icon(
                            "Experiments",
                            IconName::FlaskConical,
                            Box::new(OpenExperiments),
                        )
                        .separator()
                    })
                    .menu_with_icon("Fleet", IconName::Cpu, Box::new(OpenFleet))
                    .menu_with_icon("Usage", IconName::Gauge, Box::new(OpenUsage))
                    .menu_with_icon("Config", IconName::FolderSync, Box::new(OpenConfig))
                    .menu_with_icon("Settings", IconName::Settings, Box::new(OpenSettings))
            })
    }

    /// Leads to the next thread that waits. Not there while none does.
    fn needs_you(&self, cx: &App) -> Option<AnyElement> {
        let said = match self.waiting {
            0 => return None,
            1 => "1 thread needs you".to_string(),
            n => format!("{n} threads need you"),
        };
        let color = cx.hush().waiting;
        Some(
            glance("title-waiting", said.clone(), cx)
                .text_color(cx.theme().foreground)
                .bg(color.opacity(0.16))
                .child(div().size(px(6.)).rounded_full().bg(color))
                .child(self.waiting.to_string())
                .tooltip(move |window, cx| {
                    Tooltip::new(format!("{said}. Go to the next one"))
                        .action(&NextWaiting, Some("Shell"))
                        .build(window, cx)
                })
                .on_click(|_, window, cx| window.dispatch_action(Box::new(NextWaiting), cx))
                .into_any_element(),
        )
    }

    fn machines(&self, small: bool, cx: &App) -> Option<AnyElement> {
        let (away, all) = away(&cx.fleet(), self.sidebar.read(cx).outline());
        let capacity = cx.fleet().capacity();
        let online = all - away.len();
        if all == 0 || small && online == all {
            return None;
        }
        let muted = cx.theme().muted_foreground;
        let mut lines = vec![format!(
            "{online} of {all} machines online, {} cores and {} of memory",
            capacity.cores,
            fmt::bytes(capacity.memory_bytes)
        )];
        lines.extend(away.iter().cloned());
        let machines = glance(
            "title-machines",
            format!("{online} of {all} machines online"),
            cx,
        )
        .child(
            Icon::new(IconName::Cpu)
                .size(px(16.))
                .text_color(match away.is_empty() {
                    true => muted,
                    false => cx.hush().waiting,
                }),
        )
        .children((online < all).then(|| format!("{online}/{all}")))
        .tooltip(said(lines, OpenFleet))
        .on_click(|_, window, cx| window.dispatch_action(Box::new(OpenFleet), cx));
        Some(machines.into_any_element())
    }

    /// The limit that runs out first. The tooltip has that of each provider.
    fn limits(&self, cx: &App) -> Option<AnyElement> {
        let limits = limits::glance(&cx.fleet(), time::now(cx));
        let first = limits.first()?;
        let line = |limit: &Glance| format!("{}, {}", limit.harness.label(), limit.words);
        let lines: Vec<String> = limits.iter().map(line).collect();
        let left = |limit: &Glance| {
            let left = fmt::percent(limit.left_percent);
            format!("{} {left} left", limit.harness.label())
        };
        let left: Vec<String> = limits.iter().map(left).collect();
        let color = match first.runs_out {
            Some(Duration::ZERO) => cx.hush().failed,
            Some(_) => cx.hush().waiting,
            None => cx.theme().muted_foreground,
        };
        Some(
            glance(
                "title-limits",
                format!("Plan limits: {}", left.join(", ")),
                cx,
            )
            .text_color(color)
            .child(Icon::new(IconName::Gauge).size(px(16.)))
            // Only what will stop the user is worth a number.
            .when(first.runs_out.is_some(), |this| {
                this.child(fmt::percent(first.left_percent))
            })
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
fn glance(id: &'static str, label: impl Into<SharedString>, cx: &App) -> chrome::Control {
    let wash = cx.hush().wash;
    chrome::pressable(id, label, cx)
        .h(px(28.))
        .px_2()
        .gap(px(6.))
        .rounded_full()
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .hover(move |this| this.bg(wash))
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

impl Render for TitleBarView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        probe::rendered("title_bar", cx);
        let width = window.viewport_size().width;
        let (narrow, small, tiny) = (width < NARROW, width < SMALL, width < TINY);
        let is_thread = matches!(nav::current(cx), Route::Thread(_));
        // The kit's bar never gets narrower than its content, and what is positioned
        // absolutely does not count as content, so a long name is cut off instead.
        let bar = div().relative().flex_1().h_full();
        let left = h_flex()
            .flex_1()
            .min_w_0()
            .gap(px(if small { 4. } else { 14. }))
            .child(Self::scopes(tiny, cx))
            .children((!tiny).then(|| self.path(small, cx)).flatten());
        let right = h_flex()
            .flex_none()
            .gap(px(4.))
            .child(self.links(narrow, tiny, cx))
            // The inbox counts them as well.
            .children((!tiny).then(|| self.needs_you(cx)).flatten())
            .children((!small).then(|| self.limits(cx)).flatten())
            .children(self.machines(small, cx))
            .child(icon_button(
                "palette",
                IconName::Search,
                "Search commands and threads",
                OpenPalette,
                cx,
            ))
            .child(Self::more(tiny, cx))
            .when(is_thread, |this| {
                this.child(icon_button(
                    "toggle-side-panel",
                    IconName::PanelRight,
                    "Toggle side panel",
                    ToggleSidePanel,
                    cx,
                ))
            });
        TitleBar::new()
            .h(HEIGHT)
            .bg(transparent_black())
            .border_b_0()
            .child(
                bar.child(
                    h_flex()
                        .absolute()
                        .inset_0()
                        .pl(px(8.))
                        .pr(px(14.))
                        .gap(px(8.))
                        .text_sm()
                        .child(left)
                        .child(right),
                ),
            )
    }
}
