//! The rail: projects, the threads of the open one, and the way to every page. A phone
//! shows the threads of all projects under each other instead.

mod manage;
mod offers;
pub mod outline;
mod row;
mod search;

pub use manage::{archive_thread, delete_thread, rename_thread};

use crate::{
    bind,
    command_palette::{self, Command},
    fleet::{self, DaemonId, FleetExt as _, Topic},
    nav::{self, Route, Spot},
    new_thread::add_project,
    prefs, probe,
    theme::ActiveHush as _,
    toast,
    ui::{ForFingers as _, hairline, is_touch, time},
};
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Icon, Selectable as _, Sizable as _, VirtualListScrollHandle,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Input, InputEvent, InputState},
        scroll::ScrollableElement as _,
        v_flex, v_virtual_list,
    },
    prelude::*,
    *,
};
use hush_core::ids::{ItemId, ProjectId, ThreadId};
use outline::{Group, Known, Outline, Reach};
use row::Row;
use search::Search;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    rc::Rc,
    time::{Duration, Instant},
};

actions!(
    sidebar,
    [
        SearchThreads,
        FocusSidebar,
        NextThread,
        PreviousThread,
        NextWaiting,
        RenameThread,
        ArchiveThread,
        DeleteThread,
        AddProject,
        Up,
        Down,
        First,
        Last,
        Collapse,
        Expand,
        Open,
        Leave
    ]
);

/// Changes of agents come in bursts. One look at all of them is enough.
const PACE: Duration = Duration::from_millis(100);
/// How long rows stay put after the pointer last moved over them. A pointer that was
/// left there must not stop the list for good.
const HOLD: Duration = Duration::from_secs(8);

pub fn is_large_text(window: &Window, cx: &App) -> bool {
    is_touch(cx) && window.rem_size() > px(22.)
}

pub(crate) fn init(cx: &mut App) {
    bind("secondary-p", SearchThreads, None, cx);
    bind("secondary-0", FocusSidebar, None, cx);
    bind("ctrl-tab", NextThread, None, cx);
    bind("ctrl-shift-tab", PreviousThread, None, cx);
    bind("secondary-shift-j", NextWaiting, None, cx);
    let list = Some("ThreadList");
    bind("up", Up, list, cx);
    bind("down", Down, list, cx);
    bind("home", First, list, cx);
    bind("end", Last, list, cx);
    bind("left", Collapse, list, cx);
    bind("right", Expand, list, cx);
    bind("enter", Open, list, cx);
    bind("escape", Leave, list, cx);
    bind("f2", RenameThread, list, cx);
    bind("e", ArchiveThread, list, cx);
    bind("backspace", DeleteThread, list, cx);
    bind("delete", DeleteThread, list, cx);
    let field = Some("ThreadSearch > Input");
    bind("down", Down, field, cx);
    bind("escape", Leave, field, cx);
    command_palette::register(cx, offers::offers);
    command_palette::register(cx, |cx| {
        let mut commands = vec![
            Command::action("Search threads", IconName::Search, SearchThreads).keywords([
                "find",
                "messages",
                "transcripts",
            ]),
            Command::action("Next thread that needs you", IconName::Bell, NextWaiting)
                .keywords(["waiting", "approval", "question"]),
            Command::action("Next thread", IconName::ArrowDown, NextThread),
            Command::action("Previous thread", IconName::ArrowUp, PreviousThread),
            Command::action("Go to the sidebar", IconName::PanelLeft, FocusSidebar)
                .keywords(["focus", "keyboard"]),
            Command::action("Add project", IconName::FolderPlus, AddProject)
                .keywords(["folder", "repository"]),
        ];
        if let Route::Thread(id) = nav::current(cx)
            && let Some(thread) = cx.fleet().thread(id)
        {
            let (archive, icon) = match thread.archived {
                true => ("Restore thread", IconName::ArchiveRestore),
                false => ("Archive thread", IconName::Archive),
            };
            commands.extend([
                Command::action(archive, icon, ArchiveThread),
                Command::action("Delete thread", IconName::Trash, DeleteThread)
                    .keywords(["remove"]),
            ]);
        }
        commands
    });
}

/// Stored under the preference `sidebar`.
#[derive(Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Folded {
    projects: Vec<ProjectId>,
    /// The archive is shut unless opened.
    archive_open: bool,
    /// The project whose threads the rail lists. The first one, unless chosen.
    open: Option<ProjectId>,
    /// Its threads are folded away.
    shut: bool,
}

/// Something in the list, whatever row it is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Key {
    Project(ProjectId),
    Thread(ThreadId),
    Archive,
    Hit(ItemId),
}

pub struct Sidebar {
    outline: Outline,
    rows: Vec<Row>,
    heights: Rc<Vec<Size<Pixels>>>,
    measured_for: Option<(Pixels, Pixels)>,
    folded: Folded,
    /// Daemons that went away or never came, until they are back.
    lost: Vec<DaemonId>,
    scroll: VirtualListScrollHandle,

    field: Entity<InputState>,
    /// What is searched for, in lower case. Empty shows everything.
    words: Vec<String>,
    search: Search,
    /// The field is there only while it is used, except on a phone.
    searching: bool,

    /// The thread last looked at in each project, to come back to.
    seen: HashMap<ProjectId, ThreadId>,

    list: FocusHandle,
    /// Where the keyboard is in the list.
    cursor: Option<Key>,
    /// When the pointer last moved over the list, while it is there.
    pointer: Option<Instant>,

    /// Looks at the agents again soon.
    refresh: Option<Task<()>>,
    /// Puts the rows in order once the pointer is gone or rests.
    release: Option<Task<()>>,
    _minute: time::Tick,
    _subscriptions: Vec<Subscription>,
}

impl Sidebar {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let field = cx.new(|cx| InputState::new(window, cx).placeholder("Search threads"));
        let now = [
            Topic::Projects,
            Topic::Threads,
            Topic::Machines,
            Topic::Status,
        ];
        let _subscriptions = vec![
            fleet::on_change(now, cx, |this, _, cx| this.look(cx)),
            fleet::on_change([Topic::Agents, Topic::Requests], cx, |this, _, cx| {
                this.look_soon(cx)
            }),
            cx.observe(&nav::navigator(cx), |this, _, cx| {
                this.follow(cx);
                cx.notify();
            }),
            cx.subscribe(&field, |this, field, event: &InputEvent, cx| match event {
                InputEvent::Change => {
                    let text = field.read(cx).value();
                    this.search_for(text.trim(), cx);
                }
                InputEvent::PressEnter { .. } => this.open_first(cx),
                InputEvent::Focus => cx.notify(),
                InputEvent::Blur => {
                    this.searching = !this.words.is_empty();
                    cx.notify();
                }
            }),
        ];
        let mut this = Self {
            outline: Outline::default(),
            rows: Vec::new(),
            heights: Rc::default(),
            measured_for: None,
            folded: prefs::get("sidebar", cx),
            lost: Vec::new(),
            scroll: VirtualListScrollHandle::new(),
            field,
            words: Vec::new(),
            search: Search::default(),
            searching: false,
            seen: HashMap::new(),
            list: cx.focus_handle(),
            cursor: None,
            pointer: None,
            refresh: None,
            release: None,
            _minute: time::every_minute(cx),
            _subscriptions,
        };
        this.look(cx);
        this.follow(cx);
        this
    }

    // What is in the list.

    pub fn outline(&self) -> &Outline {
        &self.outline
    }

    /// How many threads need the user.
    pub fn waiting(&self) -> usize {
        self.outline.projects.iter().map(Group::waiting).sum()
    }

    /// The project whose threads are listed.
    pub fn current_project(&self) -> Option<&Group> {
        let chosen = |group: &&Group| Some(group.id) == self.folded.open;
        let folders = || self.outline.folders();
        folders().find(chosen).or(folders().next())
    }

    /// Where going to a project leads: the thread one was in, else its first.
    pub fn way_to(&self, group: &Group) -> Route {
        let seen = self.seen.get(&group.id);
        let seen = seen.filter(|id| group.threads.iter().any(|line| line.id == **id));
        match seen.copied().or(group.threads.first().map(|line| line.id)) {
            Some(thread) => Route::Thread(thread),
            None => Route::NewThreadIn(group.id),
        }
    }

    /// Open the project of what is on screen.
    fn follow(&mut self, cx: &mut Context<Self>) {
        let route = nav::current(cx);
        let project = match route {
            Route::Thread(id) => {
                let has = |group: &&Group| group.threads.iter().any(|line| line.id == id);
                let project = self.outline.folders().find(has).map(|group| group.id);
                if let Some(project) = project {
                    self.seen.insert(project, id);
                }
                project
            }
            Route::NewThreadIn(project) => Some(project),
            _ => None,
        };
        if let Some(project) = project
            && self.folded.open != Some(project)
        {
            self.show_threads_of(project, cx);
        }
        if let Route::Thread(id) = route {
            self.reveal(Key::Thread(id));
        }
    }

    fn show_threads_of(&mut self, project: ProjectId, cx: &mut Context<Self>) {
        self.folded.open = Some(project);
        self.folded.shut = false;
        self.folded_changed(cx);
    }

    /// Bring the outline up to date. Repaints only if it looks different.
    fn look(&mut self, cx: &mut Context<Self>) {
        self.refresh = None;
        let held = self.held_for(cx);
        let outline = {
            let daemons: Vec<Known> = cx
                .daemons()
                .read(cx)
                .list()
                .iter()
                .map(Known::from)
                .collect();
            Outline::of(&cx.fleet(), &daemons, held.map(|_| &self.outline))
        };
        if outline != self.outline {
            self.outline = outline;
            self.find_lost();
            self.lay_out(cx);
        }
        // In the end the order must be right, even if nothing changes any more.
        self.release = held.map(|left| {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(left).await;
                let _ = this.update(cx, |this, cx| this.look(cx));
            })
        });
    }

    /// Each new attempt to connect would make the note about it come and go, so one
    /// that is lost stays so until it answers.
    fn find_lost(&mut self) {
        let places = &self.outline.places;
        let lost = places.iter().filter(|place| match place.reach {
            Reach::Online => false,
            Reach::Connecting => self.lost.contains(&place.daemon),
            // Who only looks at other machines need not run a daemon here.
            _ => place.daemon != DaemonId::LOCAL || place.os.is_some() || places.len() == 1,
        });
        self.lost = lost.map(|place| place.daemon).collect();
    }

    fn look_soon(&mut self, cx: &mut Context<Self>) {
        if self.refresh.is_none() {
            self.refresh = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(PACE).await;
                let _ = this.update(cx, |this, cx| this.look(cx));
            }));
        }
    }

    /// How much longer the rows stay where they are, because the pointer is on them.
    fn held_for(&self, cx: &App) -> Option<Duration> {
        let resting = cx.background_executor().now().duration_since(self.pointer?);
        HOLD.checked_sub(resting).filter(|left| !left.is_zero())
    }

    fn pointer_moved(&mut self, cx: &mut Context<Self>) {
        self.pointer = Some(cx.background_executor().now());
    }

    fn pointer_left(&mut self, cx: &mut Context<Self>) {
        if self.pointer.take().is_some() && self.release.is_some() {
            self.look(cx);
        }
    }

    /// Work out the rows from the outline, what is folded and what is searched for.
    fn lay_out(&mut self, cx: &mut Context<Self>) {
        let touch = is_touch(cx);
        self.rows = row::rows(
            &self.outline,
            &self.folded,
            &self.words,
            &self.search,
            touch,
        );
        self.measured_for = None;
        cx.notify();
    }

    fn measure(&mut self, window: &Window, cx: &App) {
        let width = if is_large_text(window, cx) {
            let insets = window.insets().effective();
            window.viewport_size().width - insets.left - insets.right
        } else {
            px(0.)
        };
        let now = Some((window.rem_size(), width));
        if self.measured_for == now {
            return;
        }
        let heights = self.rows.iter();
        let heights = heights.map(|row| size(px(0.), self.height(*row, width, window, cx)));
        self.heights = Rc::new(heights.collect());
        self.measured_for = now;
    }

    fn fold(&mut self, project: ProjectId, shut: Option<bool>, cx: &mut Context<Self>) {
        let projects = &mut self.folded.projects;
        let was_shut = projects.contains(&project);
        if shut.unwrap_or(!was_shut) == was_shut {
            return;
        }
        match was_shut {
            true => projects.retain(|p| *p != project),
            false => projects.push(project),
        }
        self.folded_changed(cx);
    }

    fn open_archive(&mut self, open: bool, cx: &mut Context<Self>) {
        self.folded.archive_open = open;
        self.folded_changed(cx);
    }

    fn folded_changed(&mut self, cx: &mut Context<Self>) {
        prefs::set("sidebar", &self.folded, cx);
        self.lay_out(cx);
    }

    // Finding.

    fn search_for(&mut self, text: &str, cx: &mut Context<Self>) {
        self.words = text
            .to_lowercase()
            .split_whitespace()
            .map(Into::into)
            .collect();
        search::start(self, text, cx);
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        self.cursor = None;
        self.lay_out(cx);
    }

    pub fn focus_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.searching = true;
        self.field.update(cx, |field, cx| {
            field.focus(window, cx);
            field.select_all(window, cx);
        });
        cx.notify();
    }

    /// Search for `text`, as if it was typed into the field.
    pub fn look_up(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.field.update(cx, |field, cx| {
            field.set_value(text.to_string(), window, cx)
        });
        self.search_for(text, cx);
        self.focus_search(window, cx);
    }

    fn clear_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.searching = false;
        self.field
            .update(cx, |field, cx| field.set_value("", window, cx));
        self.search_for("", cx);
    }

    fn open_first(&mut self, cx: &mut Context<Self>) {
        let first = self.rows.iter().map(|row| row.key(self));
        let mut found = first.filter(|key| matches!(key, Some(Key::Thread(_) | Key::Hit(_))));
        if let Some(Some(key)) = found.next() {
            self.open(key, cx);
        }
    }

    // Moving about.

    pub fn focus_list(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.list.focus(window, cx);
        let current = match nav::current(cx) {
            Route::Thread(id) => Some(Key::Thread(id)),
            _ => None,
        };
        let known = |key: &Key| self.row_of(*key).is_some();
        self.cursor = (self.cursor.filter(known))
            .or(current.filter(known))
            .or_else(|| self.rows.iter().find_map(|row| row.key(self)));
        if let Some(key) = self.cursor {
            self.reveal(key);
        }
        cx.notify();
    }

    fn row_of(&self, key: Key) -> Option<usize> {
        self.rows.iter().position(|row| row.key(self) == Some(key))
    }

    /// Scroll as little as needed for a row to be in view.
    fn reveal(&self, key: Key) {
        if let Some(at) = self.row_of(key) {
            self.scroll.scroll_to_item(at, ScrollStrategy::Nearest);
        }
    }

    fn step(&mut self, by: isize, window: &mut Window, cx: &mut Context<Self>) {
        if !self.list.is_focused(window) {
            self.cursor = None; // from the search field, down leads to the first row
            self.list.focus(window, cx);
        }
        let stops: Vec<Key> = self.rows.iter().filter_map(|row| row.key(self)).collect();
        let at = self
            .cursor
            .and_then(|key| stops.iter().position(|k| *k == key));
        let next = match at {
            Some(0) if by < 0 && !self.words.is_empty() => {
                self.focus_search(window, cx);
                return;
            }
            Some(at) => at
                .saturating_add_signed(by)
                .min(stops.len().saturating_sub(1)),
            None => 0,
        };
        self.cursor = stops.get(next).copied();
        if let Some(key) = self.cursor {
            self.reveal(key);
        }
        cx.notify();
    }

    fn open(&mut self, key: Key, cx: &mut Context<Self>) {
        match key {
            Key::Project(project) if is_touch(cx) => self.fold(project, None, cx),
            Key::Project(project) => {
                let group = self
                    .outline
                    .projects
                    .iter()
                    .find(|group| group.id == project);
                if let Some(route) = group.map(|group| self.way_to(group)) {
                    self.show_threads_of(project, cx);
                    nav::go(route, cx);
                }
            }
            Key::Archive => self.open_archive(!self.folded.archive_open, cx),
            Key::Thread(thread) => nav::go(Route::Thread(thread), cx),
            Key::Hit(item) => {
                if let Some(thread) = self.search.thread_of(item) {
                    nav::go_to(thread, Spot::Item(item), cx);
                }
            }
        }
    }

    fn unfold(&mut self, open: bool, cx: &mut Context<Self>) {
        match self.cursor {
            Some(Key::Project(project)) if is_touch(cx) => self.fold(project, Some(!open), cx),
            Some(Key::Project(project)) => {
                let listed = self
                    .current_project()
                    .is_some_and(|open| open.id == project);
                match open {
                    true if !listed || self.folded.shut => self.show_threads_of(project, cx),
                    // Right of an open project is its first thread.
                    true => {
                        let first = self.current_project().and_then(|open| open.threads.first());
                        if let Some(first) = first.map(|line| Key::Thread(line.id)) {
                            self.cursor = Some(first);
                            self.reveal(first);
                            cx.notify();
                        }
                    }
                    false if listed => {
                        self.folded.shut = true;
                        self.folded_changed(cx);
                    }
                    false => {}
                }
            }
            Some(Key::Archive) => self.open_archive(open, cx),
            // Left of a thread is its project, or the archive.
            Some(Key::Thread(thread)) if !open => {
                let has = |group: &&Group| group.threads.iter().any(|t| t.id == thread);
                self.cursor = Some(match self.outline.projects.iter().find(has) {
                    Some(group) => Key::Project(group.id),
                    None => Key::Archive,
                });
                cx.notify();
            }
            _ => {}
        }
    }

    /// The thread an action is about, its title and whether it is archived: the one
    /// under the keyboard's cursor, or else the one on screen.
    pub fn subject(&self, window: &Window, cx: &App) -> Option<(ThreadId, SharedString, bool)> {
        let id = match (self.cursor, nav::current(cx)) {
            (Some(Key::Thread(thread)), _) if self.list.is_focused(window) => thread,
            (_, Route::Thread(thread)) => thread,
            _ => return None,
        };
        let line = self.outline.thread(id)?;
        Some((id, line.title.clone(), line.archived))
    }

    /// Go to the thread `by` places further down the list, folded projects included.
    pub fn go_along(&mut self, by: isize, cx: &mut Context<Self>) {
        let threads: Vec<ThreadId> = self
            .outline
            .projects
            .iter()
            .flat_map(|g| &g.threads)
            .map(|t| t.id)
            .collect();
        let at = threads
            .iter()
            .position(|id| nav::current(cx) == Route::Thread(*id));
        let next = match at {
            Some(at) => (at as isize + by).rem_euclid(threads.len() as isize) as usize,
            None => 0,
        };
        if let Some(thread) = threads.get(next) {
            nav::go(Route::Thread(*thread), cx);
        }
    }

    /// Go to the next thread that waits for the user, the first after the one on screen.
    pub fn go_to_waiting(&mut self, cx: &mut Context<Self>) {
        let threads = || self.outline.projects.iter().flat_map(|g| &g.threads);
        let here = threads().position(|t| nav::current(cx) == Route::Thread(t.id));
        let after = threads().skip(here.map_or(0, |at| at + 1));
        match after.chain(threads()).find(|t| t.needs_you()) {
            Some(thread) => nav::go(Route::Thread(thread.id), cx),
            None => toast::done("Nothing needs you right now", cx),
        }
    }

    /// The way to the pages that are about no project.
    fn pages(cx: &App) -> impl IntoElement {
        let page = |label: &'static str, icon, route| {
            let here = nav::current(cx) == route;
            Button::new(label)
                .ghost()
                .small()
                .size(px(34.))
                .selected(here)
                .icon(Icon::new(icon).size(px(17.)).text_color(match here {
                    true => cx.theme().primary,
                    false => cx.theme().muted_foreground,
                }))
                .accessibility_label(label)
                .tooltip(label)
                .on_click(move |_, _, cx| nav::go(route, cx))
        };
        h_flex()
            .flex_none()
            .justify_between()
            .px(px(14.))
            .py(px(8.))
            .child(page("Fleet", IconName::Cpu, Route::Fleet))
            .child(page("Usage", IconName::Gauge, Route::Usage))
            .child(page("Config", IconName::FolderSync, Route::Config))
            .child(page("Settings", IconName::Settings, Route::Settings))
    }

    fn find(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focused = self.field.read(cx).focus_handle(cx).is_focused(window);
        let theme = cx.theme();
        let touch = is_touch(cx);
        h_flex()
            .key_context("ThreadSearch")
            .flex_none()
            .map(|this| match touch {
                true => this.px_2().pb_2(),
                false => this.px(px(12.)).pt(px(12.)),
            })
            .gap_1()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .rounded(px(12.))
                    .border_1()
                    .border_color(if focused { theme.ring } else { theme.border })
                    .bg(theme.background)
                    .child(
                        Input::new(&self.field)
                            .small()
                            .for_fingers(cx)
                            .appearance(false)
                            .cleanable(true)
                            .prefix(
                                Icon::new(IconName::Search)
                                    .size(px(13.))
                                    .text_color(cx.hush().faint),
                            ),
                    ),
            )
            .when(touch, |this| {
                this.child(
                    Button::new("add-project")
                        .ghost()
                        .small()
                        .for_fingers(cx)
                        .icon(IconName::FolderPlus)
                        .accessibility_label("Add project")
                        .tooltip("Add a project")
                        .on_click(|_, window, cx| add_project(window, cx)),
                )
            })
    }

    fn list(&self, cx: &mut Context<Self>) -> AnyElement {
        if self.rows.is_empty() {
            return div()
                .flex_1()
                .px_4()
                .py_2()
                .text_xs()
                .text_color(cx.hush().faint)
                .child("Projects you add show up here.")
                .into_any_element();
        }
        div()
            .id("threads")
            .key_context("ThreadList")
            .track_focus(&self.list)
            .relative()
            .flex_1()
            .min_h_0()
            .on_hover(cx.listener(|this, over: &bool, _, cx| {
                if !over {
                    this.pointer_left(cx)
                }
            }))
            .on_mouse_move(cx.listener(|this, _, _, cx| this.pointer_moved(cx)))
            .child(
                v_virtual_list(
                    cx.entity(),
                    "thread-rows",
                    self.heights.clone(),
                    |this, range, window, cx| {
                        range
                            .filter_map(|at| this.row(at, window, cx))
                            .collect::<Vec<_>>()
                    },
                )
                .track_scroll(&self.scroll)
                .size_full(),
            )
            .vertical_scrollbar(&self.scroll)
            .into_any_element()
    }
}

impl Render for Sidebar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        probe::rendered("sidebar", cx);
        self.measure(window, cx);
        v_flex()
            .id("sidebar")
            .test_support()
            .size_full()
            // The rail is on glass.
            .when(is_touch(cx), |this| this.bg(cx.theme().sidebar))
            .on_action(cx.listener(|this, _: &Up, window, cx| this.step(-1, window, cx)))
            .on_action(cx.listener(|this, _: &Down, window, cx| this.step(1, window, cx)))
            .on_action(cx.listener(|this, _: &First, window, cx| this.step(isize::MIN, window, cx)))
            .on_action(cx.listener(|this, _: &Last, window, cx| this.step(isize::MAX, window, cx)))
            .on_action(cx.listener(|this, _: &Collapse, _, cx| this.unfold(false, cx)))
            .on_action(cx.listener(|this, _: &Expand, _, cx| this.unfold(true, cx)))
            .on_action(cx.listener(|this, _: &Open, _, cx| {
                if let Some(key) = this.cursor {
                    this.open(key, cx);
                }
            }))
            .on_action(
                cx.listener(|this, _: &Leave, window, cx| match this.words.is_empty() {
                    true => window.dispatch_action(Box::new(crate::shell::FocusPage), cx),
                    false => this.clear_search(window, cx),
                }),
            )
            .when(is_touch(cx) || self.searching, |this| {
                this.child(self.find(window, cx))
            })
            .child(self.list(cx))
            .children(self.trouble(window, cx))
            // A small screen has its own way to them.
            .when(!is_touch(cx), |this| {
                this.child(hairline(cx)).child(Self::pages(cx))
            })
    }
}
