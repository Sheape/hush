//! What the main pane shows, with a history.

use crate::{bind, palette, palette::Command, prefs, ui::is_touch};
use gpui_kit::assets::IconName;
use gpui_kit::*;
use hush_core::ids::{AgentId, ItemId, ProjectId, ThreadId};
use serde::{Deserialize, Serialize};

actions!(
    hush,
    [
        GoBack,
        GoForward,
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

const HISTORY: usize = 100;

#[derive(Default)]
pub struct Navigator {
    current: Route,
    back: Vec<Route>,
    forward: Vec<Route>,
    spot: Option<(ThreadId, Spot)>,
}

/// What to show in a thread one goes to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Spot {
    /// Scroll here, as from a search hit.
    Item(ItemId),
    Agent(AgentId),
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
    cx.on_action(|_: &OpenNewThread, cx| go(Route::NewThread, cx));
    cx.on_action(|_: &OpenFleet, cx| go(Route::Fleet, cx));
    cx.on_action(|_: &OpenUsage, cx| go(Route::Usage, cx));
    cx.on_action(|_: &OpenConfig, cx| go(Route::Config, cx));
    cx.on_action(|_: &OpenSettings, cx| go(Route::Settings, cx));
    bind("secondary-[", GoBack, None, cx);
    bind("secondary-]", GoForward, None, cx);
    bind("secondary-n", OpenNewThread, None, cx);
    bind("secondary-shift-f", OpenFleet, None, cx);
    bind("secondary-u", OpenUsage, None, cx);
    bind("secondary-shift-c", OpenConfig, None, cx);
    bind("secondary-,", OpenSettings, None, cx);
    palette::register(cx, |_| {
        vec![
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

/// What to show in `thread`, once, if it is of the kind that `mine` picks.
pub fn take_spot<T>(
    thread: ThreadId,
    mine: impl FnOnce(Spot) -> Option<T>,
    cx: &mut App,
) -> Option<T> {
    navigator(cx).update(cx, |navigator, _| {
        let (_, spot) = navigator.spot.filter(|(wanted, _)| *wanted == thread)?;
        let mine = mine(spot)?;
        navigator.spot = None;
        Some(mine)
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
