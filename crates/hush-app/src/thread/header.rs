//! What a thread is about: its title, how its agents work together, where, and the
//! issues and pull requests it belongs to.

use super::{AddLink, Focused, RenameThread, StopEverything, forms, is_active, stop_everything};
use crate::{
    fleet::{self, FleetExt as _, Topic},
    probe,
    ui::{Chip, FINGER, ForFingers as _, is_touch, menu_item, open_link},
};
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Icon, Sizable as _, StyledExt as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Escape, Input, InputEvent, InputState},
        menu::DropdownMenu as _,
        tooltip::Tooltip,
        v_flex,
    },
    prelude::*,
    *,
};
use hush_core::{
    agent::Checkout,
    ids::ThreadId,
    orchestration::Orchestration,
    project::{Link, LinkKind},
};
use hush_protocol::Request;

/// Fixed, so that nothing below moves when links come and go.
pub const HEIGHT: f32 = 68.;

pub struct Header {
    thread: ThreadId,
    focused: Entity<Focused>,
    chips: ScrollHandle,
    /// While the title is being changed.
    title: Option<(Entity<InputState>, Subscription)>,
    _subscriptions: [Subscription; 2],
}

impl Header {
    pub fn new(thread: ThreadId, focused: Entity<Focused>, cx: &mut Context<Self>) -> Self {
        Self {
            thread,
            title: None,
            chips: ScrollHandle::new(),
            _subscriptions: [
                fleet::repaint_on([Topic::Threads, Topic::Agents, Topic::Status], cx),
                cx.observe(&focused, |_, _, cx| cx.notify()),
            ],
            focused,
        }
    }

    /// Let the user change the title in place.
    pub fn edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(title) = cx.fleet().thread(self.thread).map(|t| t.title.clone()) else {
            return;
        };
        let input = cx.new(|cx| InputState::new(window, cx).default_value(title));
        let events = cx.subscribe_in(&input, window, |this, _, event, window, cx| match event {
            InputEvent::PressEnter { .. } | InputEvent::Blur => this.rename(window, cx),
            _ => {}
        });
        input.update(cx, |input, cx| input.focus(window, cx));
        self.title = Some((input, events));
        cx.notify();
    }

    fn rename(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        let Some((input, _)) = self.title.take() else {
            return;
        };
        cx.notify();
        let title = input.read(cx).value().trim().to_string();
        let changed = {
            let fleet = cx.fleet();
            let thread = fleet.thread(self.thread);
            thread.filter(|t| t.title != title).map(|t| t.daemon)
        };
        if let Some(daemon) = changed.filter(|_| !title.is_empty()) {
            cx.send(
                daemon,
                Request::UpdateThread {
                    thread: self.thread,
                    title: Some(title),
                    archived: None,
                    links: None,
                },
            );
        }
    }

    fn title(&self, title: String, cx: &mut Context<Self>) -> AnyElement {
        if let Some((input, _)) = &self.title {
            return div()
                .flex_1()
                .min_w_0()
                .on_action(cx.listener(|this, _: &Escape, _, cx| {
                    this.title = None;
                    cx.notify();
                }))
                .child(
                    Input::new(input)
                        .id("title-input")
                        .small()
                        .aria_label("Title"),
                )
                .into_any_element();
        }
        div()
            .id("thread-title")
            .test_support()
            .role(Role::Button)
            .aria_label(format!("{title}. Rename"))
            .tab_index(0)
            .min_w_0()
            .ml(px(-7.))
            .px(px(6.))
            .map(|this| match is_touch(cx) {
                true => this.h(FINGER).line_height(FINGER - px(2.)),
                false => this.h(px(26.)).line_height(px(24.)),
            })
            .truncate()
            .rounded(cx.theme().radius)
            .border_1()
            .border_color(transparent_black())
            .text_size(px(15.))
            .font_semibold()
            .cursor_text()
            .hover(|this| this.bg(cx.theme().list_hover))
            .focus_visible(|this| this.border_color(cx.theme().ring))
            .child(title)
            .tooltip(|window, cx| {
                Tooltip::new("Rename")
                    .action(&RenameThread, None)
                    .build(window, cx)
            })
            .on_click(cx.listener(|this, _, window, cx| this.edit(window, cx)))
            .into_any_element()
    }
}

fn explain(mode: &Orchestration) -> &'static str {
    match mode {
        Orchestration::Solo { .. } => "One agent does the work",
        Orchestration::Orchestrator { .. } => "A lead splits the work and hands it to workers",
        Orchestration::Lanes { .. } => {
            "Everyone gets the same task and works alone, for you to compare"
        }
        Orchestration::Team { .. } => "Equals who share a board of tasks and write to each other",
        Orchestration::Pipeline { .. } => "Each stage hands its result to the next",
        Orchestration::ReviewLoop { .. } => "One works and another reviews until it is accepted",
    }
}

/// Where an agent works. hush only shows it.
pub fn place(checkout: &Checkout, folder: &str) -> AnyElement {
    let (icon, what) = if checkout.worktree {
        (IconName::FolderGit2, "Worktree")
    } else {
        (IconName::GitBranch, "Branch")
    };
    let branch = checkout.branch.clone();
    let name = branch.unwrap_or_else(|| "Detached".into());
    let tooltip = format!("{what} {name} in {folder}");
    div()
        .id("place")
        .flex_none()
        .child(Chip::new(name).icon(icon))
        .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
        .into_any_element()
}

/// A link opens in the browser. Its menu changes it.
fn link(at: usize, link: &Link, thread: ThreadId, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let icon = match link.kind() {
        LinkKind::Issue => IconName::CircleDot,
        LinkKind::PullRequest => IconName::GitPullRequest,
        LinkKind::Other => IconName::Link,
    };
    let (label, url) = (link.label(), SharedString::from(link.url.clone()));
    let (to_open, shown) = (url.clone(), url.clone());
    let link = link.clone();
    let height = if is_touch(cx) { FINGER } else { px(20.) };
    h_flex()
        .flex_none()
        .h(height)
        .rounded(px(5.))
        .bg(theme.muted)
        .text_xs()
        .text_color(theme.muted_foreground)
        .child(
            h_flex()
                .id(("link", at))
                .test_support()
                .role(Role::Link)
                .aria_label(label.clone())
                .tab_index(0)
                .h_full()
                .max_w(px(220.))
                .pl(px(6.))
                .pr_1()
                .gap_1()
                .rounded(px(5.))
                .border_1()
                .border_color(transparent_black())
                .cursor_pointer()
                .hover(|this| this.text_color(theme.foreground))
                .focus_visible(|this| this.border_color(theme.ring))
                .child(Icon::new(icon).size(px(12.)).flex_none())
                .child(div().min_w_0().truncate().child(label.clone()))
                .tooltip(move |window, cx| Tooltip::new(shown.clone()).build(window, cx))
                .on_click(move |_, _, cx| open_link(&to_open, cx)),
        )
        .child(
            Button::new(("link-menu", at))
                .ghost()
                .xsmall()
                .h(height)
                .w(px(18.))
                .for_fingers(cx)
                .icon(Icon::new(IconName::ChevronDown).size(px(11.)))
                .accessibility_label(format!("Change {label}"))
                .tooltip("Edit or remove")
                .dropdown_menu(move |menu, _, cx| {
                    let (edited, copied, removed) = (link.clone(), url.clone(), url.clone());
                    menu.item(menu_item("Edit", cx).icon(IconName::Pencil).on_click(
                        move |_, window, cx| {
                            forms::link(thread, Some(&edited), window, cx);
                        },
                    ))
                    .item(
                        menu_item("Copy address", cx).icon(IconName::Copy).on_click(
                            move |_, _, cx| super::transcript::copy(copied.to_string(), cx),
                        ),
                    )
                    .separator()
                    .item(
                        menu_item("Remove", cx)
                            .icon(IconName::Trash)
                            .danger()
                            .on_click(move |_, _, cx| {
                                let gone = removed.clone();
                                let remove = move |links: &mut Vec<Link>| {
                                    links.retain(|link| link.url != *gone);
                                };
                                forms::change_links(thread, remove, cx);
                            }),
                    )
                }),
        )
        .into_any_element()
}

/// Lets chips fade out at an edge that hides more of them.
fn fades(chips: &ScrollHandle, background: Hsla) -> impl IntoElement + use<> {
    let chips = chips.clone();
    // Drawn after them, so it knows how far they reach in this very frame.
    canvas(
        |_, _, _| {},
        move |area, _, window, _| {
            let (before, all) = (-chips.offset().x, chips.max_offset().x);
            let width = px(28.).min(area.size.width);
            let size = size(width, area.size.height);
            let mut fade = |at: Point<Pixels>, angle: f32| {
                let solid = linear_color_stop(background, 0.);
                let clear = linear_color_stop(background.opacity(0.), 1.);
                let colors = linear_gradient(angle, solid, clear);
                window.paint_quad(fill(Bounds::new(at, size), colors));
            };
            if before > px(1.) {
                fade(area.origin, 90.);
            }
            if all - before > px(1.) {
                fade(area.top_right() - point(width, px(0.)), 270.);
            }
        },
    )
    .absolute()
    .inset_0()
}

impl Render for Header {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        probe::rendered("header", cx);
        let id = self.thread;
        let (title, chips, running) = {
            let cx: &App = cx;
            let fleet = cx.fleet();
            let Some(thread) = fleet.thread(id) else {
                return div().into_any_element();
            };
            let why = explain(&thread.orchestration);
            let mut chips = vec![
                div()
                    .id("mode")
                    .flex_none()
                    .child(Chip::new(thread.orchestration.label()))
                    .tooltip(move |window, cx| Tooltip::new(why).build(window, cx))
                    .into_any_element(),
            ];
            let lanes = matches!(thread.orchestration, Orchestration::Lanes { .. });
            // Each lane has its own, shown above it.
            let agent = (!lanes).then(|| self.focused.read(cx).agent.unwrap_or(thread.lead));
            if let Some(agent) = agent.and_then(|id| fleet.agent(id))
                && let Some(checkout) = &agent.checkout
            {
                chips.push(place(checkout, &agent.cwd));
            }
            let links = thread.links.iter().enumerate();
            chips.extend(links.map(|(at, l)| link(at, l, id, cx)));
            let running = fleet.thread_agents(id).filter(is_active).count();
            (thread.title.clone(), chips, running)
        };
        let alone = chips.len() < 3;
        v_flex()
            .w_full()
            .when(!is_touch(cx), |this| this.h_full())
            .justify_center()
            .gap(px(3.))
            .px_4()
            .child(
                h_flex()
                    .min_h(px(28.))
                    .gap_2()
                    .justify_between()
                    .child(self.title(title, cx))
                    .when(running > 0, |this| {
                        let label = if running == 1 { "Stop" } else { "Stop all" };
                        this.child(
                            Button::new("stop")
                                .outline()
                                .small()
                                .for_fingers(cx)
                                .flex_none()
                                .icon(IconName::CircleStop)
                                .label(label)
                                .tooltip_with_action(
                                    "Interrupt every agent of this thread",
                                    &StopEverything,
                                    None,
                                )
                                .on_click(move |_, window, cx| stop_everything(id, window, cx)),
                        )
                    }),
            )
            .child(
                h_flex()
                    .min_h(px(22.))
                    .gap(px(6.))
                    .child(
                        div()
                            .relative()
                            .min_w_0()
                            .child(
                                h_flex()
                                    .id("about")
                                    .test_support()
                                    .gap(px(6.))
                                    .overflow_x_scroll()
                                    .track_scroll(&self.chips)
                                    .children(chips),
                            )
                            .child(fades(&self.chips, cx.theme().background)),
                    )
                    .child(
                        Button::new("add-link")
                            .ghost()
                            .xsmall()
                            .for_fingers(cx)
                            .flex_none()
                            .icon(IconName::Plus)
                            .accessibility_label("Link an issue or pull request")
                            // Say what it is for until there is an example beside it.
                            .when(alone, |this| this.label("Link"))
                            .tooltip_with_action("Link an issue or pull request", &AddLink, None)
                            .on_click(move |_, window, cx| forms::link(id, None, window, cx)),
                    ),
            )
            .into_any_element()
    }
}
