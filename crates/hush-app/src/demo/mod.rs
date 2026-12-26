mod client_requests;
#[cfg_attr(target_os = "android", path = "no_config.rs")]
mod config;
mod crowd;
mod live;
mod many;
mod page;
mod page_media;
mod state;

pub(crate) use client_requests::answer;
pub use client_requests::heard;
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

pub fn install(cx: &mut App) {
    install_views(state::views(), cx);
}

pub fn showcase(cx: &mut App) {
    let mut views = state::views();
    config::reset();
    page::reset();
    state::showcase(&mut views[0]);
    fleet::pretend(views, cx);
}

pub fn install_views(views: Vec<View>, cx: &mut App) {
    config::reset();
    page::reset();
    fleet::pretend(views, cx);
}

pub fn happen(on: DaemonId, event: Event, cx: &mut App) {
    cx.daemons().update(cx, |daemons, cx| {
        daemons.play(on, cx, |view| {
            if let Event::ThreadDeleted { thread } = &event {
                page::delete(view, *thread);
            }
            let topic = Topic::of(&event);
            let _ = view.state.apply(event);
            [topic].into_iter().collect()
        });
    });
}

pub fn lose(daemon: DaemonId, reason: Option<&str>, cx: &mut App) {
    cx.daemons().update(cx, |daemons, cx| {
        daemons.lose(daemon, reason.map(Into::into), cx);
    });
}

pub fn route(name: &str, cx: &App) -> Option<Route> {
    let titled = |title: &str| {
        let fleet = cx.fleet();
        let thread = fleet.threads().find(|t| t.title == title)?;
        Some(Route::Thread(thread.id))
    };
    match name {
        "assistant" => Some(Route::Assistant),
        "inbox" => Some(Route::Inbox),
        "watchlists" => Some(Route::Watchlists),
        "experiments" => Some(Route::Experiments),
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

pub const ROUTES: [&str; 16] = [
    "assistant",
    "inbox",
    "watchlists",
    "experiments",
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
