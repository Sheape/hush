//! The rows of the list: which there are, and how each looks.

use super::{
    Folded, Key, SearchThreads, Sidebar, is_large_text, manage,
    outline::{Branch, Group, Line, Outline, Place, Reach},
    search::{Hit, Search},
};
use crate::{
    fleet::{DaemonId, FleetExt as _},
    nav::{self, Route},
    new_thread::add_project,
    shell::chrome,
    theme::ActiveHush as _,
    ui::{
        AvatarCluster, FINGER, ForFingers as _, Mascot, MascotKind, Mood, hairline, is_touch,
        status::Tone, time,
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
use hush_core::{fleet::Os, project::LinkKind};
use std::rc::Rc;

const LEADING: f32 = 1.3;
const NO_THREADS: &str = "No threads yet. Start one";
const NEEDS_YOU: &str = "Needs you";
const NOTHING_FOUND: &str = "No thread matches";

/// Places in the outline and the search, cheap to copy while painting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Row {
    /// The heading over the rail's projects.
    Projects,
    /// A project of the rail.
    Folder(At),
    /// The heading over the threads of the rail's open project.
    Threads(At),
    /// Where that project is.
    Path(At),
    /// There is no project yet.
    NoProjects,
    /// A project over its threads: on a touch screen, in the archive, and what was found.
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
            Self::Projects => 48.,
            Self::Threads(_) => 58.,
            Self::Folder(_) | Self::Thread(..) => 40.,
            Self::Path(_) | Self::NoProjects => 56.,
            Self::Project(_) => 34.,
            Self::NoThreads(_) => 30.,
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
            Self::Project(at) | Self::Folder(at) => Some(Key::Project(at.of(&sidebar.outline).id)),
            Self::Thread(at, line) => Some(Key::Thread(at.of(&sidebar.outline).threads[line].id)),
            Self::Archive => Some(Key::Archive),
            Self::Hit { at, .. } => Some(Key::Hit(sidebar.search.hits[at].item)),
            _ => None,
        }
    }
}

/// On a touch screen all threads are listed under their projects, and who needs the user
/// stands above them: it has no other sign of those further down.
pub fn rows(
    outline: &Outline,
    folded: &Folded,
    words: &[String],
    search: &Search,
    touch: bool,
) -> Vec<Row> {
    if !words.is_empty() {
        return found(outline, words, search);
    }
    if !touch {
        return rail(outline, folded);
    }
    let mut rows = Vec::new();
    let first = |line: &Line| line.needs_you();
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
    rows.extend(archive(outline, folded));
    rows
}

fn rail(outline: &Outline, folded: &Folded) -> Vec<Row> {
    let folders = || groups(outline, false).filter(|(_, group)| !group.scratch);
    let mut rows = vec![Row::Projects];
    rows.extend(folders().map(|(at, _)| Row::Folder(at)));
    let chosen = folders().find(|(_, group)| Some(group.id) == folded.open);
    let open = chosen.or(folders().next());
    match open {
        None => rows.push(Row::NoProjects),
        Some((at, group)) => {
            rows.push(Row::Threads(at));
            if group.threads.is_empty() {
                rows.push(Row::NoThreads(at));
            } else if !folded.shut {
                rows.extend((0..group.threads.len()).map(|line| Row::Thread(at, line)));
            }
        }
    }
    rows.extend(archive(outline, folded));
    rows.extend(open.map(|(at, _)| Row::Path(at)));
    rows
}

fn archive(outline: &Outline, folded: &Folded) -> Vec<Row> {
    let mut rows = Vec::new();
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

impl Line {
    fn has_details(&self) -> bool {
        self.needs_you() || self.branch.is_some() || self.link.is_some()
    }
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
    pub(super) fn height(&self, row: Row, width: Pixels, window: &Window, cx: &App) -> Pixels {
        let usual = row.height(is_touch(cx));
        if !is_large_text(window, cx) {
            return usual;
        }
        let rem = window.rem_size();
        let (normal, small) = (rem * 0.875, rem * 0.75);
        let line = small * LEADING;
        let width = width - px(16.);
        let words = |words: &'static str| {
            line * line_count(&words.into(), small, width - rem, window) as f32 + px(5.)
        };
        let wanted = match row {
            Row::Thread(at, thread) => {
                let thread = &at.of(&self.outline).threads[thread];
                let title = (normal * LEADING * 2.).max(FINGER);
                let below = if thread.has_details() { 2. } else { 1. };
                title + line * below + px(8.)
            }
            Row::Project(_) if self.outline.places.len() > 1 => line * 2.,
            Row::Hit { first, .. } => line * if first { 3. } else { 2. },
            Row::NoThreads(_) => {
                line * line_count(&NO_THREADS.into(), small, width - px(28.), window) as f32
            }
            Row::NeedsYou => words(NEEDS_YOU),
            Row::NothingFound => words(NOTHING_FOUND),
            Row::Messages => words(self.search.heading(self.rows.len() > 1)),
            _ => line,
        };
        usual.max((wanted + px(4.)).ceil())
    }

    pub(super) fn row(
        &self,
        at: usize,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let row = *self.rows.get(at)?;
        let height = self.heights.get(at)?.height;
        let touch = is_touch(cx);
        let large = is_large_text(window, cx);
        let content = match row {
            Row::Projects => projects_heading(cx),
            Row::Folder(at) => self.folder(at, cx),
            Row::Threads(at) => self.threads_heading(at),
            Row::Path(at) => self.path(at, cx),
            Row::NoProjects => div()
                .px(px(10.))
                .text_color(cx.hush().faint)
                .child("Projects you add show up here.")
                .into_any_element(),
            Row::Project(at) => self.project(at, large, cx),
            Row::Thread(at, line) if touch => self.thread(at, line, large, cx),
            Row::Thread(at, line) => self.line(at, line, cx),
            Row::NoThreads(at) => {
                let project = at.of(&self.outline).id;
                h_flex()
                    .id(SharedString::from(format!("no-threads-{project}")))
                    .h_full()
                    .pl(px(if touch { 28. } else { 10. }))
                    .text_xs()
                    .text_color(cx.hush().faint)
                    .cursor_pointer()
                    .hover(|this| this.text_color(cx.theme().foreground))
                    .child(div().min_w_0().child(NO_THREADS))
                    .on_click(move |_, _, cx| nav::go(Route::NewThreadIn(project), cx))
                    .into_any_element()
            }
            Row::NeedsYou => quiet(NEEDS_YOU, cx),
            Row::Archive => self.archive(cx),
            Row::NothingFound => quiet(NOTHING_FOUND, cx),
            Row::Messages => quiet(self.search.heading(self.rows.len() > 1), cx),
            Row::Hit { at, first } => self.hit(&self.search.hits[at], first, cx),
        };
        let marked = self.cursor.is_some()
            && self.list.is_focused(window)
            && window.last_input_was_keyboard()
            && row.key(self) == self.cursor;
        let row = div()
            .relative()
            .h(height)
            .when(large, |this| this.line_height(relative(LEADING)))
            .px(px(if touch { 8. } else { 12. }))
            .py(px(1.))
            .child(content)
            .when(marked, |this| {
                this.child(
                    div()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .left(px(if touch { 7. } else { 11. }))
                        .right(px(if touch { 7. } else { 11. }))
                        .rounded(px(12.))
                        .border_1()
                        .border_color(cx.theme().ring),
                )
            });
        Some(row.into_any_element())
    }

    /// A project of the rail.
    fn folder(&self, at: At, cx: &mut Context<Self>) -> AnyElement {
        let group = at.of(&self.outline);
        let (id, name) = (group.id, group.name.clone());
        let open = self.current_project().is_some_and(|open| open.id == id);
        let several = self.outline.places.len() > 1;
        let place = self.outline.place(group.daemon).filter(|_| several);
        let away = place.filter(|place| place.reach != Reach::Online);
        let (waiting, working) = (group.waiting(), group.working());

        let mut said = vec![name.to_string()];
        said.extend(place.map(|place| match place.reach {
            Reach::Online => format!("On {}", place.name),
            Reach::Connecting => format!("On {}, reconnecting", place.name),
            Reach::Offline => format!("On {}, offline", place.name),
            Reach::Locked => format!("On {}, has to be paired again", place.name),
        }));
        said.extend((waiting > 0).then(|| match waiting {
            1 => "1 thread needs you".to_string(),
            _ => format!("{waiting} threads need you"),
        }));
        said.extend((working > 0).then(|| format!("{working} at work")));
        let menu = move |menu: PopupMenu, _: &mut Window, cx: &mut Context<PopupMenu>| {
            manage::project_menu(menu, id, name.clone(), false, cx)
        };
        let icon = Icon::new(IconName::Folder);
        chrome::row(
            SharedString::from(format!("project-{id}")),
            icon.size(px(17.)).flex_none(),
            group.name.clone(),
            open,
            cx,
        )
        .aria_label(said.join(", "))
        .when(away.is_some(), |this| this.opacity(0.6))
        .when(waiting > 0, |this| {
            this.child(chrome::count(waiting, cx.hush().waiting, cx))
        })
        .when(waiting == 0 && working > 0, |this| {
            this.child(dot(Tone::Working, cx))
        })
        .children(place.map(|place| animal(place).size(px(16.))))
        .tooltip(lines(said))
        .on_click(cx.listener(move |this, _, _, cx| this.open(Key::Project(id), cx)))
        .context_menu(menu)
        .into_any_element()
    }

    fn threads_heading(&self, at: At) -> AnyElement {
        let group = at.of(&self.outline);
        let (id, name) = (group.id, group.name.clone());
        let hidden = match self.folded.shut {
            true => format!("Threads ({})", group.threads.len()),
            false => "Threads".into(),
        };
        h_flex()
            .h_full()
            .items_end()
            .pb(px(5.))
            .pl(px(10.))
            .child(
                chrome::section(hidden).child(
                    div().ml_auto().child(
                        Button::new("new-thread-in")
                            .secondary()
                            .small()
                            .rounded(px(16.))
                            .icon(Icon::new(IconName::Plus).size(px(14.)))
                            .label("New")
                            .accessibility_label(format!("New thread in {name}"))
                            .tooltip("New thread in this project")
                            .on_click(move |_, _, cx| nav::go(Route::NewThreadIn(id), cx)),
                    ),
                ),
            )
            .into_any_element()
    }

    fn path(&self, at: At, cx: &App) -> AnyElement {
        let id = at.of(&self.outline).id;
        let path = cx.fleet().project(id).map(|project| project.path.clone());
        div()
            .px(px(10.))
            .pt(px(14.))
            .text_xs()
            .text_color(cx.hush().faint)
            .child(div().line_clamp(2).children(path))
            .into_any_element()
    }

    /// A thread of the rail.
    fn line(&self, at: At, line: usize, cx: &mut Context<Self>) -> AnyElement {
        let line = &at.of(&self.outline).threads[line];
        let (id, title) = (line.id, line.title.clone());
        let selected = nav::current(cx) == Route::Thread(id);
        let hover: SharedString = format!("thread-{id}").into();
        let (words, color) = words(line, cx);
        let mut said = vec![title.to_string(), words.to_string()];
        said.extend(line.branch.as_ref().map(|branch| match branch.worktree {
            true => format!("{}, in a worktree", branch.name),
            false => branch.name.to_string(),
        }));
        said.extend(line.link.as_ref().map(|(_, label)| label.to_string()));
        // A picture as well as a colour, for who cannot tell the colours apart.
        let (icon, tone) = match line.status.tone {
            _ if !line.online => (IconName::MessageSquareOff, None),
            Tone::Waiting => (IconName::MessageSquareDot, Some(color)),
            Tone::Failed => (IconName::MessageSquareWarning, Some(color)),
            _ => (IconName::MessageSquare, None),
        };
        let icon = Icon::new(icon).size(px(17.)).flex_none();
        let working = line.online && line.status.tone == Tone::Working;
        let menu = {
            let (title, archived) = (title.clone(), line.archived);
            move |menu: PopupMenu, _: &mut Window, cx: &mut Context<PopupMenu>| {
                manage::thread_menu(menu, id, title.clone(), archived, cx)
            }
        };
        chrome::row(
            hover.clone(),
            icon.when_some(tone, |icon, color| icon.text_color(color)),
            title.clone(),
            selected,
            cx,
        )
        .group(hover.clone())
        .aria_label(format!("{title}, {words}"))
        .when(working, |this| this.child(dot(Tone::Working, cx)))
        .child(
            // It takes no room from the title until it is wanted.
            div()
                .absolute()
                .right(px(5.))
                .invisible()
                .group_hover(hover, |this| this.visible())
                .rounded(px(8.))
                .bg(cx.hush().raise)
                .child(
                    more(format!("More for {title}"), cx.theme().muted_foreground)
                        .dropdown_menu(menu.clone()),
                ),
        )
        .relative()
        .tooltip(lines(said))
        .on_click(move |_, _, cx| nav::go(Route::Thread(id), cx))
        .context_menu(menu)
        .into_any_element()
    }

    fn project(&self, at: At, large: bool, cx: &mut Context<Self>) -> AnyElement {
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
        let place = place.map(|place| machine(place, cx));
        let (beside, below) = if large { (None, place) } else { (place, None) };
        let heading = h_flex()
            .flex_1()
            .min_w_0()
            .when(!large, |this| this.h(px(20.)))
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
            .children(beside);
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
            .map(|this| match below {
                None => this.child(heading),
                Some(place) => this.child(v_flex().flex_1().min_w_0().child(heading).child(place)),
            })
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
                                .when(large, |this| this.size(FINGER))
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
                            .when(large, |this| this.size(FINGER))
                            .dropdown_menu(menu.clone()),
                    ),
            )
            .context_menu(menu)
            .into_any_element()
    }

    /// A thread on a touch screen.
    fn thread(&self, at: At, line: usize, large: bool, cx: &mut Context<Self>) -> AnyElement {
        let line = &at.of(&self.outline).threads[line];
        let (id, title) = (line.id, line.title.clone());
        let selected = nav::current(cx) == Route::Thread(id);
        let theme = cx.theme();
        let faint = cx.hush().faint;
        // Above all projects, it has to say to which it belongs.
        let project = &at.of(&self.outline).name;
        let project = line.needs_you().then(|| project.clone());
        let hover: SharedString = format!("thread-{id}").into();
        let behind = match selected {
            true => theme.sidebar.blend(theme.list_active),
            false => theme.sidebar,
        };
        let (words, color) = words(line, cx);
        let menu = {
            let (title, archived) = (title.clone(), line.archived);
            move |menu: PopupMenu, _: &mut Window, cx: &mut Context<PopupMenu>| {
                manage::thread_menu(menu, id, title.clone(), archived, cx)
            }
        };
        let faces = div()
            .flex_none()
            .when(!line.online, |this| this.opacity(0.5))
            .child(AvatarCluster::new(&line.faces, line.agents, behind));
        let heading = h_flex()
            .gap_1()
            .child(
                div()
                    .id("title")
                    .test_support()
                    .text_sm()
                    .flex_1()
                    .min_w_0()
                    .map(|this| match large {
                        true => this.line_clamp(2).text_ellipsis(),
                        false => this.truncate(),
                    })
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
            });
        let quiet_line = || {
            h_flex()
                .gap(px(7.))
                .overflow_hidden()
                .text_xs()
                .font_normal()
                .text_color(faint)
        };
        let state = div()
            .id("state")
            .test_support()
            .text_color(color)
            .map(|this| match large {
                true => this.truncate(),
                false => this.flex_none(),
            })
            .child(words.clone());
        let project = project.map(|name| div().truncate().child(name).into_any_element());
        let branch = line
            .branch
            .as_ref()
            .map(|it| branch(it, large).into_any_element());
        let link = line.link.as_ref().map(|(kind, label)| {
            h_flex()
                .min_w_0()
                .when(!large, |this| this.max_w(px(96.)))
                .gap(px(3.))
                .child(Icon::new(link_icon(*kind)).size(px(11.)).flex_none())
                .child(div().truncate().child(label.clone()))
                .into_any_element()
        });
        let details = project.into_iter().chain(branch).chain(link);
        let more = more(format!("More for {title}"), faint).for_fingers(cx);
        frame(hover.clone(), selected, cx)
            .test_support()
            .group(hover.clone())
            .relative()
            .h_full()
            .role(Role::Button)
            .aria_label(format!("{title}, {words}"))
            .map(|this| match large {
                true => this.px(px(8.)).child(
                    v_flex()
                        .w_full()
                        .child(
                            h_flex()
                                .gap(px(8.))
                                .child(faces)
                                .child(heading.flex_1().min_w_0())
                                .child(more.size(FINGER).dropdown_menu(menu.clone())),
                        )
                        .child(quiet_line().child(state))
                        .when(line.has_details(), |this| {
                            this.child(quiet_line().children(details))
                        }),
                ),
                false => this
                    .child(faces)
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap(px(1.))
                            .child(heading)
                            .child(quiet_line().child(state).children(details)),
                    )
                    .child(more.dropdown_menu(menu.clone())),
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
                            .text_ellipsis()
                            .text_color(cx.hush().faint)
                            .child(StyledText::new(hit.snippet.clone()).with_highlights(marks)),
                    ),
            )
            .on_click(cx.listener(move |this, _, _, cx| this.open(Key::Hit(item), cx)))
            .into_any_element()
    }

    /// The machines that cannot be reached, and what to do about each.
    pub(super) fn trouble(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let large = is_large_text(window, cx);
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
                .when(large, |this| {
                    this.flex_wrap().line_height(relative(LEADING))
                })
                .child(animal(place).size(px(22.)))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w(px(if large { 160. } else { 0. }))
                        .text_xs()
                        .child(div().truncate().child(place.name.clone()))
                        .child(
                            div()
                                .when(!large, |this| this.truncate())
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

fn projects_heading(cx: &App) -> AnyElement {
    let button = |id: &'static str, icon, tooltip: &'static str| {
        let muted = cx.theme().muted_foreground;
        Button::new(id)
            .ghost()
            .small()
            .icon(Icon::new(icon).size(px(16.)).text_color(muted))
            .accessibility_label(tooltip)
    };
    let find = button("find-thread", IconName::Search, "Search threads")
        .tooltip_with_action("Search threads", &SearchThreads, None)
        .on_click(|_, window, cx| window.dispatch_action(Box::new(SearchThreads), cx));
    let add = button("add-project", IconName::Plus, "Add project")
        .tooltip("Add a project")
        .on_click(|_, window, cx| add_project(window, cx));
    h_flex()
        .h_full()
        .items_end()
        .pb(px(4.))
        .pl(px(10.))
        .child(
            chrome::section("Projects")
                .child(add)
                .child(div().ml_auto().child(find)),
        )
        .into_any_element()
}

fn dot(tone: Tone, cx: &App) -> Div {
    div()
        .flex_none()
        .size(px(7.))
        .rounded_full()
        .bg(tone.color(cx))
}

/// A tooltip of several lines, the first one being what it is about.
fn lines(said: Vec<String>) -> impl Fn(&mut Window, &mut App) -> AnyView {
    let said: Rc<[SharedString]> = said.into_iter().map(Into::into).collect();
    move |window, cx| {
        let said = said.clone();
        Tooltip::element(move |_, cx| {
            let quiet = cx.theme().muted_foreground;
            let line = |(at, line): (usize, SharedString)| {
                div()
                    .max_w(px(320.))
                    .when(at > 0, |this| this.text_color(quiet))
                    .child(line)
            };
            v_flex().children(said.iter().cloned().enumerate().map(line))
        })
        .build(window, cx)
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
        .child(div().min_w_0().child(words.into()))
        .into_any_element()
}

fn line_count(text: &SharedString, size: Pixels, width: Pixels, window: &Window) -> usize {
    let run = window.text_style().to_run(text.len());
    let system = window.text_system();
    let lines = system.shape_text(text.clone(), size, &[run], Some(width), None);
    let count = |lines: &[WrappedLine]| lines.iter().map(|l| l.wrap_boundaries().len() + 1).sum();
    lines.map_or(1, |lines| count(&lines))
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
    (line.status.words(time::now(cx)).into(), color)
}

fn branch(branch: &Branch, large: bool) -> impl IntoElement + use<> {
    let icon = match branch.worktree {
        true => IconName::FolderTree,
        false => IconName::GitBranch,
    };
    h_flex()
        .map(|this| match large {
            true => this.min_w_0(),
            false => this.flex_none().max_w(px(92.)),
        })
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
        // The rail has room for the project's name only.
        .when(is_touch(cx) || place.reach != Reach::Online, |this| {
            this.child(div().truncate().child(words))
        })
        .tooltip(move |window, cx| Tooltip::new(format!("On {name}")).build(window, cx))
}
