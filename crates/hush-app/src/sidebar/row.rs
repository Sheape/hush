//! The rows of the list: which there are, and how each looks.

use super::{
    Folded, Key, Sidebar, manage,
    outline::{Branch, Group, Line, Outline, Place, Reach},
    search::{Hit, Search},
};
use crate::{
    fleet::{DaemonId, FleetExt as _},
    nav::{self, Route},
    theme::ActiveHush as _,
    ui::{
        AvatarCluster, FINGER, ForFingers as _, Mascot, MascotKind, Mood, hairline, is_touch,
        status::Tone,
    },
};
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, Icon, Sizable as _, StyledExt as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenu},
        tooltip::Tooltip,
        v_flex,
    },
    prelude::*,
    *,
};
use hush_core::{fleet::Os, project::LinkKind, time::Timestamp};

/// Places in the outline and the search, cheap to copy while painting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Row {
    Project(At),
    Thread(At, usize),
    /// The heading over all threads that need the user, on a touch screen.
    NeedsYou,
    /// A project without threads.
    NoThreads(At),
    /// Shows and hides the archive.
    Archive,
    NothingFound,
    /// The heading over what was found in transcripts.
    Messages,
    Hit {
        at: usize,
        /// The first of its thread names the thread.
        first: bool,
    },
}

/// A group of the outline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct At {
    archived: bool,
    group: usize,
}

impl At {
    fn of(self, outline: &Outline) -> &Group {
        match self.archived {
            true => &outline.archived[self.group],
            false => &outline.projects[self.group],
        }
    }
}

impl Row {
    pub fn height(self, touch: bool) -> Pixels {
        if touch {
            return match self {
                Self::NeedsYou => px(32.),
                Self::Thread(..) => px(64.),
                Self::Hit { first: true, .. } => px(76.),
                Self::Hit { first: false, .. } => px(56.),
                _ => FINGER + px(2.), // its own padding
            };
        }
        px(match self {
            Self::NeedsYou => 26.,
            Self::Project(_) => 34.,
            Self::Thread(..) => 48.,
            Self::NoThreads(_) => 26.,
            Self::Archive | Self::Messages => 34.,
            Self::NothingFound => 40.,
            Self::Hit { first: true, .. } => 60.,
            Self::Hit { first: false, .. } => 42.,
        })
    }

    /// What the keyboard can stop at.
    pub fn key(self, sidebar: &Sidebar) -> Option<Key> {
        match self {
            // The archive is folded as a whole.
            Self::Project(at) if at.archived => None,
            Self::Project(at) => Some(Key::Project(at.of(&sidebar.outline).id)),
            Self::Thread(at, line) => Some(Key::Thread(at.of(&sidebar.outline).threads[line].id)),
            Self::Archive => Some(Key::Archive),
            Self::Hit { at, .. } => Some(Key::Hit(sidebar.search.hits[at].item)),
            Self::NeedsYou | Self::NoThreads(_) | Self::NothingFound | Self::Messages => None,
        }
    }
}

/// With `waiting_first`, who needs the user stands above all projects: a small screen
/// has no other sign of those further down.
pub fn rows(
    outline: &Outline,
    folded: &Folded,
    words: &[String],
    search: &Search,
    waiting_first: bool,
) -> Vec<Row> {
    if !words.is_empty() {
        return found(outline, words, search);
    }
    let mut rows = Vec::new();
    let first = |line: &Line| waiting_first && line.needs_you();
    for (at, group) in groups(outline, false) {
        let lines = group.threads.iter().enumerate();
        let waiting = lines.filter(|(_, line)| first(line));
        rows.extend(waiting.map(|(line, _)| Row::Thread(at, line)));
    }
    if !rows.is_empty() {
        rows.insert(0, Row::NeedsYou);
    }
    for (at, group) in groups(outline, false) {
        rows.push(Row::Project(at));
        if folded.projects.contains(&group.id) {
            continue;
        }
        if group.threads.is_empty() {
            rows.push(Row::NoThreads(at));
        }
        let lines = group.threads.iter().enumerate();
        let others = lines.filter(|(_, line)| !first(line));
        rows.extend(others.map(|(line, _)| Row::Thread(at, line)));
    }
    if !outline.archived.is_empty() {
        rows.push(Row::Archive);
        for (at, group) in groups(outline, true).filter(|_| folded.archive_open) {
            rows.push(Row::Project(at));
            rows.extend((0..group.threads.len()).map(|line| Row::Thread(at, line)));
        }
    }
    rows
}

/// Folded or archived, what matches is shown.
fn found(outline: &Outline, words: &[String], search: &Search) -> Vec<Row> {
    let mut rows = Vec::new();
    for (at, group) in groups(outline, false).chain(groups(outline, true)) {
        let name = group.name.to_lowercase();
        let lines = group.threads.iter().enumerate();
        let mut lines = lines
            .filter(|(_, line)| matches(line, &name, words))
            .map(|(line, _)| Row::Thread(at, line))
            .peekable();
        if lines.peek().is_some() {
            rows.push(Row::Project(at));
            rows.extend(lines);
        }
    }
    if rows.is_empty() && search.hits.is_empty() && !search.is_on() {
        rows.push(Row::NothingFound);
    }
    if search.is_on() || !search.hits.is_empty() {
        rows.push(Row::Messages);
        rows.extend(search.hits.iter().enumerate().map(|(at, hit)| Row::Hit {
            at,
            first: at == 0 || search.hits[at - 1].thread != hit.thread,
        }));
    }
    rows
}

fn groups(outline: &Outline, archived: bool) -> impl Iterator<Item = (At, &Group)> {
    let groups = match archived {
        true => &outline.archived,
        false => &outline.projects,
    };
    let at = move |(group, it)| (At { archived, group }, it);
    groups.iter().enumerate().map(at)
}

/// Every word is in the title, the project's name, the branch or the link.
fn matches(line: &Line, project: &str, words: &[String]) -> bool {
    let title = line.title.to_lowercase();
    let branch = line.branch.as_ref().map(|b| b.name.to_lowercase());
    let link = line.link.as_ref().map(|(_, label)| label.to_lowercase());
    words.iter().all(|word| {
        let has = |text: &Option<String>| text.as_ref().is_some_and(|t| t.contains(word));
        title.contains(word) || project.contains(word) || has(&branch) || has(&link)
    })
}

/// The box of everything in the sidebar that can be clicked.
pub fn frame(id: impl Into<ElementId>, selected: bool, cx: &App) -> Stateful<Div> {
    let theme = cx.theme();
    h_flex()
        .id(id)
        .w_full()
        .px_2()
        .gap_2()
        .rounded(theme.radius)
        .cursor_pointer()
        .map(|this| match selected {
            true => this.bg(theme.list_active).font_medium(),
            false => this.hover(|this| this.bg(theme.list_hover)),
        })
}

impl Sidebar {
    pub(super) fn row(&self, row: Row, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let content = match row {
            Row::Project(at) => self.project(at, cx),
            Row::Thread(at, line) => self.thread(at, line, cx),
            Row::NoThreads(at) => {
                let project = at.of(&self.outline).id;
                h_flex()
                    .id(SharedString::from(format!("no-threads-{project}")))
                    .h_full()
                    .pl(px(28.))
                    .text_xs()
                    .text_color(cx.hush().faint)
                    .cursor_pointer()
                    .hover(|this| this.text_color(cx.theme().foreground))
                    .child("No threads yet. Start one")
                    .on_click(move |_, _, cx| nav::go(Route::NewThreadIn(project), cx))
                    .into_any_element()
            }
            Row::NeedsYou => quiet("Needs you", cx),
            Row::Archive => self.archive(cx),
            Row::NothingFound => quiet("No thread matches", cx),
            Row::Messages => quiet(self.search.heading(self.rows.len() > 1), cx),
            Row::Hit { at, first } => self.hit(&self.search.hits[at], first, cx),
        };
        let marked = self.cursor.is_some()
            && self.list.is_focused(window)
            && window.last_input_was_keyboard()
            && row.key(self) == self.cursor;
        div()
            .relative()
            .h(row.height(is_touch(cx)))
            .px_2()
            .py(px(1.))
            .child(content)
            .when(marked, |this| {
                this.child(
                    div()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .left(px(7.))
                        .right(px(7.))
                        .rounded(cx.theme().radius)
                        .border_1()
                        .border_color(cx.theme().ring),
                )
            })
            .into_any_element()
    }

    fn project(&self, at: At, cx: &mut Context<Self>) -> AnyElement {
        let group = at.of(&self.outline);
        let (id, name) = (group.id, group.name.clone());
        let shut = !at.archived && self.words.is_empty() && self.folded.projects.contains(&id);
        let (faint, muted) = (cx.hush().faint, cx.theme().muted_foreground);
        let hover: SharedString = format!("project-{id}-{}", at.archived).into();
        let several = self.outline.places.len() > 1;
        let place = self.outline.place(group.daemon).filter(|_| several);
        let (waiting, working) = (group.waiting(), group.working());

        let menu = {
            let (name, whole) = (name.clone(), group.archived);
            move |menu: PopupMenu, _: &mut Window, cx: &mut Context<PopupMenu>| {
                manage::project_menu(menu, id, name.clone(), whole, cx)
            }
        };
        h_flex()
            .id(hover.clone())
            .test_support()
            .group(hover.clone())
            .h_full()
            .map(|this| match is_touch(cx) {
                true => this.items_center(),
                false => this.items_end().pb(px(3.)),
            })
            .pl(px(5.))
            .gap(px(5.))
            .rounded(cx.theme().radius)
            .text_xs()
            .text_color(muted)
            .role(Role::Button)
            .aria_label(name.clone())
            .when(!at.archived, |this| {
                this.cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| this.fold(id, None, cx)))
            })
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .h(px(20.))
                    .gap(px(5.))
                    .when(!at.archived, |this| {
                        this.child(
                            Icon::new(match shut {
                                true => IconName::ChevronRight,
                                false => IconName::ChevronDown,
                            })
                            .size(px(12.))
                            .flex_none()
                            .text_color(faint),
                        )
                    })
                    .when(at.archived, |this| this.pl(px(3.)))
                    .child(div().truncate().font_semibold().child(name.clone()))
                    // What goes on inside must not be lost by folding it away.
                    .when(shut && waiting > 0, |this| {
                        this.child(count(waiting, Tone::Waiting, cx))
                    })
                    .when(shut && working > 0, |this| {
                        this.child(count(working, Tone::Working, cx))
                    })
                    .children(place.map(|place| machine(place, cx))),
            )
            .child(
                h_flex()
                    .flex_none()
                    .when(!is_touch(cx), |this| this.h(px(20.)))
                    .when(!at.archived, |this| {
                        this.child(
                            Button::new("new-thread-in")
                                .ghost()
                                .xsmall()
                                .for_fingers(cx)
                                .icon(Icon::new(IconName::Plus).text_color(faint))
                                .accessibility_label(format!("New thread in {name}"))
                                .tooltip("New thread in this project")
                                .on_click(move |_, _, cx| {
                                    cx.stop_propagation();
                                    nav::go(Route::NewThreadIn(id), cx)
                                }),
                        )
                    })
                    .child(
                        more(format!("More for {name}"), faint)
                            .for_fingers(cx)
                            .dropdown_menu(menu.clone()),
                    ),
            )
            .context_menu(menu)
            .into_any_element()
    }

    fn thread(&self, at: At, line: usize, cx: &mut Context<Self>) -> AnyElement {
        let line = &at.of(&self.outline).threads[line];
        let (id, title) = (line.id, line.title.clone());
        let selected = nav::current(cx) == Route::Thread(id);
        let theme = cx.theme();
        let faint = cx.hush().faint;
        let touch = is_touch(cx);
        // Above all projects, it has to say to which it belongs.
        let project = &at.of(&self.outline).name;
        let project = (touch && line.needs_you()).then(|| project.clone());
        let hover: SharedString = format!("thread-{id}").into();
        let behind = theme.sidebar.blend(match selected {
            true => theme.list_active,
            false => theme.list_hover,
        });
        let (words, color) = words(line, cx);
        let menu = {
            let (title, archived) = (title.clone(), line.archived);
            move |menu: PopupMenu, _: &mut Window, cx: &mut Context<PopupMenu>| {
                manage::thread_menu(menu, id, title.clone(), archived, cx)
            }
        };
        frame(hover.clone(), selected, cx)
            .test_support()
            .group(hover.clone())
            .relative()
            .h_full()
            .role(Role::Button)
            .aria_label(format!("{title}, {words}"))
            .child(
                div()
                    .flex_none()
                    .when(!line.online, |this| this.opacity(0.5))
                    .child(AvatarCluster::new(
                        &line.faces,
                        line.agents,
                        if selected { behind } else { theme.sidebar },
                    )),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(1.))
                    .child(
                        h_flex()
                            .gap_1()
                            .child(
                                div()
                                    .id("title")
                                    .test_support()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .child(title.clone()),
                            )
                            .when(line.needs_you(), |this| {
                                this.child(
                                    div()
                                        .size(px(7.))
                                        .flex_none()
                                        .rounded_full()
                                        .bg(cx.hush().waiting),
                                )
                            }),
                    )
                    .child(
                        h_flex()
                            .gap(px(7.))
                            .overflow_hidden()
                            .text_xs()
                            .font_normal()
                            .text_color(faint)
                            .child(div().flex_none().text_color(color).child(words))
                            .children(project.map(|name| div().truncate().child(name)))
                            .children(line.branch.as_ref().map(branch))
                            .children(line.link.as_ref().map(|(kind, label)| {
                                h_flex()
                                    .min_w_0()
                                    .max_w(px(96.))
                                    .gap(px(3.))
                                    .child(Icon::new(link_icon(*kind)).size(px(11.)).flex_none())
                                    .child(div().truncate().child(label.clone()))
                            })),
                    ),
            )
            .when(touch, |this| {
                let more = more(format!("More for {title}"), faint).for_fingers(cx);
                this.child(more.dropdown_menu(menu.clone()))
            })
            // Over the row, so that it takes no room from the title until it is wanted.
            .when(!touch, |this| {
                this.child(
                    h_flex()
                        .absolute()
                        .right_0()
                        .top_0()
                        .bottom_0()
                        .invisible()
                        .group_hover(hover, |this| this.visible())
                        // The text fades out under it instead of being cut through a letter.
                        .child(div().h_full().w(px(20.)).bg(linear_gradient(
                            90.,
                            linear_color_stop(behind.opacity(0.), 0.),
                            linear_color_stop(behind, 1.),
                        )))
                        .child(
                            h_flex()
                                .h_full()
                                .pr_1()
                                .rounded_r(theme.radius)
                                .bg(behind)
                                .child(
                                    more(format!("More for {title}"), faint)
                                        .dropdown_menu(menu.clone()),
                                ),
                        ),
                )
            })
            .when(title.chars().count() > 24, |this| {
                let title = title.clone();
                this.tooltip(move |window, cx| Tooltip::new(title.clone()).build(window, cx))
            })
            .on_click(move |_, _, cx| nav::go(Route::Thread(id), cx))
            .context_menu(menu)
            .into_any_element()
    }

    fn archive(&self, cx: &mut Context<Self>) -> AnyElement {
        let open = self.folded.archive_open;
        let threads: usize = self.outline.archived.iter().map(|g| g.threads.len()).sum();
        let label = match threads {
            0 => "Archived".to_string(),
            _ => format!("Archived ({threads})"),
        };
        let color = cx.theme().muted_foreground;
        frame("archive", false, cx)
            .test_support()
            .map(|this| match is_touch(cx) {
                true => this.h_full(),
                false => this.h(px(28.)).mt(px(4.)),
            })
            .pl(px(5.))
            .gap(px(5.))
            .text_xs()
            .text_color(color)
            .role(Role::Button)
            .aria_label(label.clone())
            .child(
                Icon::new(match open {
                    true => IconName::ChevronDown,
                    false => IconName::ChevronRight,
                })
                .size(px(12.))
                .text_color(cx.hush().faint),
            )
            .child(label)
            .on_click(cx.listener(move |this, _, _, cx| this.open_archive(!open, cx)))
            .into_any_element()
    }

    fn hit(&self, hit: &Hit, first: bool, cx: &mut Context<Self>) -> AnyElement {
        let item = hit.item;
        let title = match self.outline.thread(hit.thread) {
            Some(line) => line.title.clone(),
            None => "Unknown thread".into(),
        };
        let strong = HighlightStyle {
            color: Some(cx.theme().foreground),
            font_weight: Some(FontWeight::SEMIBOLD),
            ..HighlightStyle::default()
        };
        let marks: Vec<_> = hit.marks.iter().map(|at| (at.clone(), strong)).collect();
        frame(SharedString::from(format!("hit-{item}")), false, cx)
            .test_support()
            .h_full()
            .role(Role::Button)
            .aria_label(format!("{title}: {}", hit.snippet))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .text_xs()
                    .when(first, |this| this.child(div().truncate().child(title)))
                    .child(
                        div()
                            .line_clamp(2)
                            .text_color(cx.hush().faint)
                            .child(StyledText::new(hit.snippet.clone()).with_highlights(marks)),
                    ),
            )
            .on_click(cx.listener(move |this, _, _, cx| this.open(Key::Hit(item), cx)))
            .into_any_element()
    }

    /// The machines that cannot be reached, and what to do about each.
    pub(super) fn trouble(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let places = self.outline.places.iter();
        let mut lost = places
            .filter(|place| self.lost.contains(&place.daemon))
            .peekable();
        lost.peek()?;
        if self.outline.projects.is_empty() {
            return None; // the page says it already
        }
        let line = |place: &Place| {
            let daemon = place.daemon;
            let button = Button::new(("reach", daemon.0 as usize))
                .ghost()
                .xsmall()
                .for_fingers(cx);
            let (words, button) = match place.reach {
                Reach::Locked => (
                    "Has to be paired again",
                    button
                        .label("Settings")
                        .on_click(|_, _, cx| nav::go(Route::Settings, cx)),
                ),
                Reach::Connecting => ("Reconnecting", button.label("Try now").disabled(true)),
                _ if daemon == DaemonId::LOCAL => (
                    "hush is not running",
                    button.label("Start").on_click(|_, _, cx| {
                        cx.daemons()
                            .update(cx, |daemons, cx| daemons.start_local(cx))
                    }),
                ),
                _ => (
                    "Offline, trying again",
                    button
                        .label("Try now")
                        .on_click(|_, _, cx| cx.daemons().read(cx).wake()),
                ),
            };
            h_flex()
                .id(("lost", daemon.0 as usize))
                .test_support()
                .gap_2()
                .px_2()
                .child(animal(place).size(px(22.)))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .text_xs()
                        .child(div().truncate().child(place.name.clone()))
                        .child(
                            div()
                                .truncate()
                                .text_color(cx.theme().muted_foreground)
                                .child(words),
                        ),
                )
                .child(button)
        };
        let lines = v_flex()
            .flex_none()
            .child(hairline(cx))
            .child(v_flex().p_2().gap_2().children(lost.map(line)));
        Some(lines.into_any_element())
    }
}

fn quiet(words: impl Into<SharedString>, cx: &App) -> AnyElement {
    h_flex()
        .h_full()
        .items_end()
        .pb(px(5.))
        .px_2()
        .text_xs()
        .text_color(cx.hush().faint)
        .child(words.into())
        .into_any_element()
}

fn more(label: String, faint: Hsla) -> Button {
    Button::new("more")
        .ghost()
        .xsmall()
        .icon(Icon::new(IconName::Ellipsis).text_color(faint))
        .accessibility_label(label)
        .tooltip("Rename, archive and more")
}

fn count(n: usize, tone: Tone, cx: &App) -> impl IntoElement {
    let color = tone.color(cx);
    h_flex()
        .flex_none()
        .gap(px(3.))
        .text_color(color)
        .child(div().size(px(6.)).rounded_full().bg(color))
        .child(n.to_string())
}

/// How the thread is doing, or was when its machine was last heard from.
fn words(line: &Line, cx: &App) -> (SharedString, Hsla) {
    if !line.online && line.status.is_active() {
        let words = match line.status.needs_you() {
            true => "Was waiting for you",
            false => "Was working",
        };
        return (words.into(), cx.hush().faint);
    }
    let color = match line.status.tone {
        Tone::Quiet => cx.hush().faint,
        tone => tone.color(cx),
    };
    (line.status.words(Timestamp::now()).into(), color)
}

fn branch(branch: &Branch) -> impl IntoElement + use<> {
    let icon = match branch.worktree {
        true => IconName::FolderTree,
        false => IconName::GitBranch,
    };
    h_flex()
        .flex_none()
        .max_w(px(92.))
        .gap(px(3.))
        .child(Icon::new(icon).size(px(11.)).flex_none())
        .child(div().truncate().child(branch.name.clone()))
}

pub fn link_icon(kind: LinkKind) -> IconName {
    match kind {
        LinkKind::PullRequest => IconName::GitPullRequest,
        LinkKind::Issue => IconName::CircleDot,
        LinkKind::Other => IconName::Link,
    }
}

fn animal(place: &Place) -> Mascot {
    let who = match place.os {
        Some(Os::MacOs) => MascotKind::Ferris,
        Some(Os::Linux) => MascotKind::Penguin,
        None => MascotKind::HermitCrab,
    };
    let mood = match place.reach {
        Reach::Online => Mood::Idle,
        _ => Mood::Asleep,
    };
    Mascot::new(who, mood)
}

fn machine(place: &Place, cx: &App) -> impl IntoElement + use<> {
    let (words, color): (SharedString, _) = match place.reach {
        Reach::Online => (place.name.clone(), cx.hush().faint),
        Reach::Connecting => ("Reconnecting".into(), cx.hush().faint),
        Reach::Offline => ("Offline".into(), cx.hush().waiting),
        Reach::Locked => ("Not paired".into(), cx.hush().waiting),
    };
    let name = place.name.clone();
    h_flex()
        .id("machine")
        .min_w_0()
        .flex_shrink_1()
        .gap(px(4.))
        .text_color(color)
        .child(animal(place).size(px(16.)))
        .child(div().truncate().child(words))
        .tooltip(move |window, cx| Tooltip::new(format!("On {name}")).build(window, cx))
}
