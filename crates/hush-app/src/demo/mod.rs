//! A made-up fleet, for screenshots, tests and `hush-app --demo`. Requests work: they
//! change the state the way a daemon would, so every feature can be tried without one.

mod calls;
#[cfg_attr(target_os = "android", path = "no_config.rs")]
mod config;
mod crowd;
mod live;
mod many;
mod state;

pub(crate) use calls::answer;
pub use calls::heard;
pub use crowd::crowd;
pub use live::play;
pub use many::many;
pub use state::views;

use crate::{
    fleet::{self, DaemonId, FleetExt as _, Topic},
    nav::Route,
};
use gpui_kit::App;
use hush_core::event::Event;
use hush_net::client::View;

/// Show the made-up fleet instead of connecting anywhere. Nothing moves until
/// [`play`].
pub fn install(cx: &mut App) {
    install_views(state::views(), cx);
}

/// Like [`install`], with other made-up daemons. The first is this machine's own.
pub fn install_views(views: Vec<View>, cx: &mut App) {
    config::reset();
    fleet::pretend(views, cx);
}

/// Something happened on a daemon: an agent asks a question, a machine goes away.
pub fn happen(on: DaemonId, event: Event, cx: &mut App) {
    cx.daemons().update(cx, |daemons, cx| {
        daemons.play(on, cx, |view| {
            let topic = Topic::of(&event);
            let _ = view.state.apply(event);
            [topic].into_iter().collect()
        });
    });
}

/// A daemon goes out of reach for `reason`, or comes back.
pub fn lose(daemon: DaemonId, reason: Option<&str>, cx: &mut App) {
    cx.daemons().update(cx, |daemons, cx| {
        daemons.lose(daemon, reason.map(Into::into), cx);
    });
}

/// A page by the name the screenshot command uses. Threads are named after their
/// mode, except `thread`, the one with the longest transcript, and `busy`, where ten
/// agents write at once.
pub fn route(name: &str, cx: &App) -> Option<Route> {
    let titled = |title: &str| {
        let fleet = cx.fleet();
        let thread = fleet.threads().find(|t| t.title == title)?;
        Some(Route::Thread(thread.id))
    };
    match name {
        "fleet" => Some(Route::Fleet),
        "usage" => Some(Route::Usage),
        "config" => Some(Route::Config),
        "settings" => Some(Route::Settings),
        "new-thread" => Some(Route::NewThread),
        "thread" => titled(state::ORCHESTRATOR),
        "busy" => titled(state::BUSY),
        "lanes" => titled(state::LANES),
        "team" => titled(state::TEAM),
        "pipeline" => titled(state::PIPELINE),
        "review" => titled(state::REVIEW),
        "solo" => titled(state::SOLO),
        _ => None,
    }
}

pub const ROUTES: [&str; 12] = [
    "thread",
    "busy",
    "lanes",
    "team",
    "pipeline",
    "review",
    "solo",
    "new-thread",
    "fleet",
    "usage",
    "config",
    "settings",
];
