//! What the main pane shows, with a history.

use crate::{
    bind, command_palette, command_palette::Command, fleet::FleetExt as _, prefs, ui::is_touch,
};
use gpui_kit::assets::IconName;
use gpui_kit::*;
use hush_core::ids::{AgentId, ItemId, ProjectId, RequestId, ThreadId};
use serde::{Deserialize, Serialize};

actions!(
    hush,
    [
        GoBack,
        GoForward,
        OpenAssistant,
        OpenInbox,
        OpenWatchlists,
        OpenExperiments,
        OpenNewThread,
        OpenFleet,
        OpenUsage,
        OpenConfig,
        OpenSettings
    ]
);

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Route {
    Assistant,
    Inbox,
    Watchlists,
    Experiments,
    Thread(ThreadId),
    /// Optionally for a project chosen already.
    #[default]
    #[serde(skip)]
    NewThread,
    #[serde(skip)]
    NewThreadIn(ProjectId),
    /// The list of threads, where there is no room for it beside them.
    Threads,
    Fleet,
    Usage,
    Config,
    Settings,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    Assistant,
    Projects,
}

pub fn scope(cx: &App) -> Scope {
    match current(cx) {
        Route::Assistant | Route::Inbox | Route::Watchlists | Route::Experiments => {
            Scope::Assistant
        }
        Route::Thread(id) => {
            let fleet = cx.fleet();
            let personal = fleet
                .thread(id)
                .and_then(|t| fleet.project(t.project))
                .is_some_and(|p| p.workspace.is_some());
            if personal {
                Scope::Assistant
            } else {
                Scope::Projects
            }
        }
        _ => Scope::Projects,
    }
}

const HISTORY: usize = 100;

#[derive(Default)]
pub struct Navigator {
    current: Route,
    back: Vec<Route>,
    forward: Vec<Route>,
    spot: Option<(ThreadId, Spot)>,
    watch: Option<WatchTarget>,
}

pub(crate) enum WatchTarget {
    New,
    Detail(ThreadId),
}

/// What to show in a thread one goes to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Spot {
    /// Scroll here, as from a search hit.
    Item(ItemId),
    Agent(AgentId),
    Request(RequestId),
}

struct GlobalNavigator(Entity<Navigator>);
impl Global for GlobalNavigator {}

pub(crate) fn init(cx: &mut App) {
    let current = prefs::get::<Option<Route>>("route", cx).unwrap_or_default();
    let navigator = cx.new(|_| Navigator {
        current,
        ..Navigator::default()
    });
    cx.set_global(GlobalNavigator(navigator));

    cx.on_action(|_: &GoBack, cx| back(cx));
    cx.on_action(|_: &GoForward, cx| forward(cx));
    cx.on_action(|_: &OpenAssistant, cx| go(Route::Assistant, cx));
    cx.on_action(|_: &OpenInbox, cx| go(Route::Inbox, cx));
    cx.on_action(|_: &OpenWatchlists, cx| go(Route::Watchlists, cx));
    cx.on_action(|_: &OpenExperiments, cx| go(Route::Experiments, cx));
    cx.on_action(|_: &OpenNewThread, cx| go(Route::NewThread, cx));
    cx.on_action(|_: &OpenFleet, cx| go(Route::Fleet, cx));
    cx.on_action(|_: &OpenUsage, cx| go(Route::Usage, cx));
    cx.on_action(|_: &OpenConfig, cx| go(Route::Config, cx));
    cx.on_action(|_: &OpenSettings, cx| go(Route::Settings, cx));
    bind("secondary-[", GoBack, None, cx);
    bind("secondary-]", GoForward, None, cx);
    bind("secondary-shift-a", OpenAssistant, None, cx);
    bind("secondary-shift-i", OpenInbox, None, cx);
    bind("secondary-n", OpenNewThread, None, cx);
    bind("secondary-shift-f", OpenFleet, None, cx);
    bind("secondary-u", OpenUsage, None, cx);
    bind("secondary-shift-c", OpenConfig, None, cx);
    bind("secondary-,", OpenSettings, None, cx);
    command_palette::register(cx, |_| {
        vec![
            Command::action("Assistant", IconName::MessageSquare, OpenAssistant)
                .keywords(["chat", "conversation"]),
            Command::action("Inbox", IconName::Bell, OpenInbox).keywords(["updates", "requests"]),
            Command::action("Watchlists", IconName::Droplet, OpenWatchlists)
                .keywords(["checks", "reports"]),
            Command::action("Experiments", IconName::FlaskConical, OpenExperiments)
                .keywords(["workbench"]),
            Command::action("New thread", IconName::SquarePen, OpenNewThread),
            Command::action("Fleet", IconName::Cpu, OpenFleet).keywords(["machines", "cores"]),
            Command::action("Usage", IconName::Gauge, OpenUsage)
                .keywords(["limits", "cost", "tokens"]),
            Command::action("Config", IconName::FolderSync, OpenConfig)
                .keywords(["sync", "skills", "mcp", "manifest"]),
            Command::action("Settings", IconName::Settings, OpenSettings)
                .keywords(["devices", "pair", "harness"]),
            Command::action("Back", IconName::ArrowLeft, GoBack),
            Command::action("Forward", IconName::ArrowRight, GoForward),
        ]
    });
}

/// Where one is when nothing is open.
pub fn home(cx: &App) -> Route {
    match is_touch(cx) {
        true => Route::Threads,
        false => Route::NewThread,
    }
}

/// Observe this to follow the current route.
pub fn navigator(cx: &App) -> Entity<Navigator> {
    cx.global::<GlobalNavigator>().0.clone()
}

pub fn current(cx: &App) -> Route {
    cx.global::<GlobalNavigator>().0.read(cx).current
}

/// Whether there is anything to go back and forward to.
pub fn history(cx: &App) -> (bool, bool) {
    let navigator = cx.global::<GlobalNavigator>().0.read(cx);
    (!navigator.back.is_empty(), !navigator.forward.is_empty())
}

pub fn go(route: Route, cx: &mut App) {
    travel(cx, |n| {
        if n.current != route {
            n.back.push(std::mem::replace(&mut n.current, route));
            n.forward.clear();
            if n.back.len() > HISTORY {
                n.back.remove(0);
            }
        }
    });
}

/// Go to a thread and to something in it. Whoever shows `spot` picks it up with
/// [`take_spot`], when it is made and whenever the navigator notifies.
pub fn go_to(thread: ThreadId, spot: Spot, cx: &mut App) {
    navigator(cx).update(cx, |navigator, cx| {
        navigator.spot = Some((thread, spot));
        cx.notify(); // the thread may be on screen already
    });
    go(Route::Thread(thread), cx);
}

pub fn open_watch(thread: Option<ThreadId>, cx: &mut App) {
    navigator(cx).update(cx, |navigator, cx| {
        navigator.watch = Some(thread.map_or(WatchTarget::New, WatchTarget::Detail));
        cx.notify();
    });
    go(Route::Watchlists, cx);
}

pub(crate) fn take_watch(cx: &mut App) -> Option<WatchTarget> {
    navigator(cx).update(cx, |navigator, _| navigator.watch.take())
}

/// What to show in `thread`, once.
pub(crate) fn take_spot(thread: ThreadId, cx: &mut App) -> Option<Spot> {
    navigator(cx).update(cx, |navigator, _| {
        let (_, spot) = navigator.spot.filter(|(wanted, _)| *wanted == thread)?;
        navigator.spot = None;
        Some(spot)
    })
}

/// Show `route` without a way back to what it replaces, such as a thread that was
/// just deleted or a sheet that has been sent.
pub fn replace(route: Route, cx: &mut App) {
    travel(cx, |n| n.current = route);
}

pub fn back(cx: &mut App) {
    travel(cx, |n| {
        if let Some(route) = n.back.pop() {
            n.forward.push(std::mem::replace(&mut n.current, route));
        }
    });
}

pub fn forward(cx: &mut App) {
    travel(cx, |n| {
        if let Some(route) = n.forward.pop() {
            n.back.push(std::mem::replace(&mut n.current, route));
        }
    });
}

fn travel(cx: &mut App, change: impl FnOnce(&mut Navigator)) {
    let before = current(cx);
    navigator(cx).update(cx, |navigator, cx| {
        change(navigator);
        if navigator.current != before {
            cx.notify();
        }
    });
    let route = current(cx);
    if route != before && !matches!(route, Route::NewThread | Route::NewThreadIn(_)) {
        prefs::set("route", &route, cx);
    }
}
