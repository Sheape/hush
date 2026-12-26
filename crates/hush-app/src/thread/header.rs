//! What a thread is about: its title, how its agents work together, where, and the
//! issues and pull requests it belongs to.

use super::{
    AddLink, Focused, RenameThread, ShowChat, ShowMap, ShowPage, StopEverything, View, forms,
    is_active, stop_everything,
};
use crate::{
    fleet::{self, FleetExt as _, Topic},
    nav::OpenNewThread,
    probe,
    shell::chrome::{Glass as _, Look, icon_button, pressable, tab},
    theme::ActiveHush as _,
    ui::{FINGER, ForFingers as _, is_touch, menu_item, open_link},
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
    project::{Link, LinkKind, Thread},
    transcript::ItemBody,
};
use hush_protocol::Request;

/// Fixed, so that nothing below moves when links come and go.
pub const HEIGHT: f32 = 62.;
/// Below this, the tabs are only their icons.
const NARROW: Pixels = px(620.);

pub struct Header {
    thread: ThreadId,
    focused: Entity<Focused>,
    chips: ScrollHandle,
    details: bool,
    /// Of the tabs, for the arrow keys.
    tabs: [FocusHandle; 3],
    /// Answers that came while the user looked at something else.
    unread: usize,
    /// While the title is being changed.
    title: Option<(Entity<InputState>, Subscription)>,
    _subscriptions: [Subscription; 3],
}

impl Header {
    pub fn new(thread: ThreadId, focused: Entity<Focused>, cx: &mut Context<Self>) -> Self {
        Self {
            thread,
            title: None,
            chips: ScrollHandle::new(),
            details: false,
            tabs: [0; 3].map(|_| cx.focus_handle().tab_stop(true)),
            unread: 0,
            _subscriptions: [
                fleet::repaint_on([Topic::Threads, Topic::Agents, Topic::Status], cx),
                cx.observe(&focused, |this, _, cx| {
                    this.unread = this.count_unread(cx);
                    cx.notify();
                }),
                fleet::on_change([Topic::Transcript(thread)], cx, |this, _, cx| {
                    let unread = this.count_unread(cx);
                    if this.unread != unread {
                        this.unread = unread;
                        cx.notify();
                    }
                }),
            ],
            focused,
        }
    }

    pub fn details(thread: ThreadId, focused: Entity<Focused>, cx: &mut Context<Self>) -> Self {
        Self {
            details: true,
            ..Self::new(thread, focused, cx)
        }
    }

    fn count_unread(&self, cx: &App) -> usize {
        let focused = self.focused.read(cx);
        if focused.view == View::Chat {
            return 0;
        }
        let fleet = cx.fleet();
        let Some(transcript) = fleet.transcript(self.thread) else {
            return 0;
        };
        let new = transcript.items.iter().rev();
        new.take_while(|item| Some(item.id) > focused.read_to)
            .filter(|item| matches!(item.body, ItemBody::Text { .. }) && !item.streaming)
            .count()
    }

    fn tabs(
        &self,
        narrow: bool,
        working: usize,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let now = self.focused.read(cx).view;
        let touch = is_touch(cx);
        let note = |n: usize| {
            let shown = match n {
                0 => return None,
                100.. if touch => "99+".to_string(),
                n => n.to_string(),
            };
            Some(
                div()
                    .text_size(rems(0.8125))
                    .when(touch, |this| this.text_size(px(14.)))
                    .opacity(0.75)
                    .child(shown),
            )
        };
        let words = |n: usize, what: &str| match n {
            0 => String::new(),
            n => format!(", {n} {what}"),
        };
        let tab = |at: usize, id, icon, label: &'static str, view, note, more: String| {
            let on = now == view;
            let control = if touch {
                let theme = cx.theme();
                pressable(id, label, cx)
                    .aria_selected(on)
                    .flex_1()
                    .min_w_0()
                    .h(px(48.))
                    .justify_center()
                    .gap(px(5.))
                    .whitespace_nowrap()
                    .font_medium()
                    .text_size((theme.font_size * 0.875).min(px(20.)))
                    .text_color(if on {
                        theme.primary
                    } else {
                        theme.muted_foreground
                    })
                    .border_b_2()
                    .border_color(if on {
                        theme.primary
                    } else {
                        transparent_black()
                    })
                    .child(label)
            } else {
                let icon = Icon::new(icon).size(px(16.));
                tab(id, icon, label, !narrow, on, Look::Solid, cx)
            };
            control
                .role(Role::Tab)
                .aria_label(format!("{label}{more}"))
                .track_focus(&self.tabs[at])
                .children(note)
                // Without words it has a tooltip already.
                .when(!narrow && !touch, |this| {
                    this.tooltip(move |window, cx| {
                        let tip = match view {
                            View::Chat => Tooltip::new("What was said").action(&ShowChat, None),
                            View::Map => Tooltip::new("Who works for whom").action(&ShowMap, None),
                            View::Page => {
                                Tooltip::new("The page of this thread").action(&ShowPage, None)
                            }
                        };
                        tip.build(window, cx)
                    })
                })
                .on_click(cx.listener(move |this, _, _, cx| this.show(view, cx)))
        };
        let (new, busy) = (words(self.unread, "new"), words(working, "working"));
        h_flex()
            .id("views")
            .test_support()
            .role(Role::TabList)
            .aria_label("How to look at this thread")
            .flex_none()
            .map(|this| match touch {
                true => this.w_full(),
                false => this.p(px(4.)).gap(px(2.)).glass_bar(cx),
            })
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                let by = match event.keystroke.key.as_str() {
                    _ if event.keystroke.modifiers.modified() => return,
                    "left" => 2,
                    "right" => 1,
                    _ => return,
                };
                let views = [View::Chat, View::Map, View::Page];
                let now = this.focused.read(cx).view;
                let at = views.iter().position(|view| *view == now).unwrap_or(0);
                let to = (at + by) % views.len();
                this.show(views[to], cx);
                this.tabs[to].focus(window, cx);
                cx.stop_propagation();
            }))
            .child(tab(
                0,
                "view-chat",
                IconName::MessageSquare,
                "Chat",
                View::Chat,
                note(self.unread),
                new,
            ))
            .child(tab(
                1,
                "view-map",
                IconName::Waypoints,
                "Map",
                View::Map,
                note(working),
                busy,
            ))
            .child(tab(
                2,
                "view-page",
                IconName::FileText,
                "Page",
                View::Page,
                None,
                String::new(),
            ))
    }

    fn show(&self, view: View, cx: &mut Context<Self>) {
        let thread = self.thread;
        self.focused
            .update(cx, |focused, cx| focused.show(view, thread, cx));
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
                false => this.h(px(28.)).line_height(px(26.)),
            })
            .truncate()
            .rounded(cx.theme().radius)
            .border_1()
            .border_color(transparent_black())
            .text_size(rems(if is_touch(cx) { 0.9375 } else { 1.125 }))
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
    quiet("place")
        .gap(px(5.))
        .child(Icon::new(icon).size(px(13.)).flex_none())
        .child(name)
        .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
        .into_any_element()
}

/// Something about the thread that is only there to be read.
fn quiet(id: &'static str) -> Stateful<Div> {
    h_flex().flex_none().text_size(rems(0.8)).id(id)
}

/// How its agents work together, and how far a review has come.
fn mode(thread: &Thread) -> String {
    let mode = &thread.orchestration;
    match (mode, &thread.run) {
        (Orchestration::ReviewLoop { max_rounds, .. }, Some(run)) => {
            format!("{}, round {} of {max_rounds}", mode.label(), run.round)
        }
        _ => mode.label().to_string(),
    }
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
        .rounded(px(7.))
        .bg(cx.hush().wash)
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
        if self.details {
            return self.contents(None, cx);
        }
        if is_touch(cx) {
            let running = cx
                .fleet()
                .thread_agents(self.thread)
                .filter(is_active)
                .count();
            return self.tabs(false, running, cx).into_any_element();
        }
        let view = cx.entity();
        container_query(move |size, _, cx| {
            view.update(cx, |this, cx| this.contents(Some(size.width), cx))
        })
        .into_any_element()
    }
}

impl Header {
    fn contents(&mut self, width: Option<Pixels>, cx: &mut Context<Self>) -> AnyElement {
        let id = self.thread;
        let (title, chips, running) = {
            let cx: &App = cx;
            let fleet = cx.fleet();
            let Some(thread) = fleet.thread(id) else {
                return div().into_any_element();
            };
            let why = explain(&thread.orchestration);
            let mut chips = vec![
                quiet("mode")
                    .child(mode(&thread))
                    .tooltip(move |window, cx| Tooltip::new(why).build(window, cx))
                    .into_any_element(),
            ];
            let lanes = matches!(thread.orchestration, Orchestration::Lanes { .. });
            // Each lane has its own, shown above it.
            let agent = (!lanes).then(|| self.focused.read(cx).recipient(thread.lead));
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
        let stop = (running > 0).then(|| {
            let label = if running == 1 { "Stop" } else { "Stop all" };
            let small = width.is_some_and(|width| width < NARROW);
            Button::new("stop")
                .ghost()
                .small()
                .for_fingers(cx)
                .flex_none()
                .rounded(px(16.))
                .icon(IconName::CircleStop)
                .accessibility_label(label)
                .when(!small, |this| this.label(label))
                .tooltip_with_action(
                    "Interrupt every agent of this thread",
                    &StopEverything,
                    None,
                )
                .on_click(move |_, window, cx| stop_everything(id, window, cx))
        });
        let about = self.about(chips, cx);
        let title = self.title(title, cx);
        let Some(width) = width else {
            let top = h_flex().min_h(px(28.)).gap_2().justify_between();
            return v_flex()
                .w_full()
                .justify_center()
                .gap(px(3.))
                .px_4()
                .child(top.child(title).children(stop))
                .child(about)
                .into_any_element();
        };
        let another = icon_button(
            "another-thread",
            IconName::Plus,
            "New thread",
            OpenNewThread,
            cx,
        );
        h_flex()
            .size_full()
            .pl(px(28.))
            .pr(px(20.))
            .gap(px(10.))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(h_flex().min_w_0().child(title))
                    .child(about),
            )
            .children(stop)
            .child(self.tabs(width < NARROW, running, cx))
            .child(another)
            .into_any_element()
    }

    fn about(&self, chips: Vec<AnyElement>, cx: &App) -> Div {
        let (id, alone) = (self.thread, chips.len() < 3);
        h_flex()
            .min_h(px(22.))
            .min_w_0()
            .gap(px(8.))
            .text_color(cx.theme().muted_foreground)
            .child(
                div()
                    .relative()
                    .min_w_0()
                    .child(
                        h_flex()
                            .id("about")
                            .test_support()
                            .gap(px(12.))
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
            )
    }
}
