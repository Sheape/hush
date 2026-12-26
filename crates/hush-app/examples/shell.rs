//! The window, its sidebar and the palette in every state worth looking at, as PNGs:
//!
//!     cargo run -p hush-app --features shots --example shell -- target/shots/app [name]

use gpui_kit::{prelude::*, test::TestWindowExt as _, *};
use hush_app::{
    command_palette::OpenPalette,
    demo,
    fleet::{DaemonId, FleetExt as _},
    nav,
    shell::Shell,
    shot::Stage,
    sidebar::{DeleteThread, FocusSidebar, SearchThreads},
    theme::Appearance::{self, Dark, Light},
};
use hush_net::client::View;
use std::{path::PathBuf, time::Duration};

const LARGE: (f32, f32) = (1320., 860.);
const SMALL: (f32, f32) = (820., 520.);

fn main() {
    let mut args = std::env::args().skip(1);
    let out = PathBuf::from(args.next().expect("a folder for the pictures"));
    let only = args.next().unwrap_or_default();
    let shoot = |name: &str,
                 size: (f32, f32),
                 look: Appearance,
                 views: fn() -> Vec<View>,
                 act: fn(&mut Stage)| {
        if !name.contains(&only) {
            return;
        }
        let mut stage = stage(size, look, views);
        act(&mut stage);
        stage.settle();
        let file = out.join(format!("shell-{name}.png"));
        stage.save(&file).expect("the picture is saved");
        println!("{}", file.display());
    };
    let demo = demo::views;
    shoot("dark", LARGE, Dark, demo, |s| page(s, "review"));
    shoot("light", LARGE, Light, demo, |s| page(s, "review"));
    shoot("small", SMALL, Dark, demo, |s| page(s, "thread"));
    shoot("small-drawer", SMALL, Light, demo, |s| {
        page(s, "thread");
        press(s, "secondary-alt-b");
    });
    shoot("keyboard", LARGE, Dark, demo, |s| {
        page(s, "team");
        s.act(|window, cx| window.dispatch_action(Box::new(FocusSidebar), cx));
        press(s, "down");
        press(s, "down");
    });
    shoot("menu", LARGE, Dark, demo, |s| {
        let id = thread(s, "team");
        s.act(|window, cx| window.right_click(id, cx));
    });
    shoot("hover", LARGE, Light, demo, |s| {
        let id = thread(s, "team");
        s.act(|window, cx| window.hover(id, cx));
    });
    shoot("limits", LARGE, Dark, demo, |s| {
        s.act(|window, cx| window.hover("title-limits", cx));
        s.advance(Duration::from_secs(2));
    });
    shoot("archive", LARGE, Dark, demo, |s| {
        page(s, "team");
        for _ in 0..2 {
            press(s, "secondary-0");
            press(s, "e");
            press(s, "down");
        }
        s.advance(Duration::from_secs(20));
        press(s, "end");
        press(s, "enter");
        press(s, "end");
    });
    shoot("folded", LARGE, Light, demo, |s| {
        page(s, "team");
        press(s, "secondary-0");
        for _ in 0..3 {
            press(s, "left");
            press(s, "left");
            press(s, "down");
        }
    });
    shoot("search", LARGE, Dark, demo, |s| {
        page(s, "thread");
        s.act(|window, cx| window.dispatch_action(Box::new(SearchThreads), cx));
        s.act(|window, cx| window.input("retry", cx));
        s.advance(Duration::from_secs(1));
    });
    shoot("search-nothing", SMALL, Light, demo, |s| {
        s.act(|window, cx| window.dispatch_action(Box::new(SearchThreads), cx));
        s.act(|window, cx| window.input("xyzzy", cx));
        s.advance(Duration::from_secs(1));
    });
    shoot("offline", LARGE, Dark, demo, |s| {
        page(s, "thread");
        lose_second(s);
    });
    shoot("offline-light", LARGE, Light, demo, |s| {
        page(s, "thread");
        lose_second(s);
    });
    let many = || demo::many(40, 100);
    shoot("many", LARGE, Dark, many, |s| {
        page(s, "thread");
        // Into the crowd, away from the threads of the plain demo.
        press(s, "secondary-0");
        for _ in 0..40 {
            press(s, "down");
        }
    });
    shoot("delete", LARGE, Dark, demo, |s| {
        page(s, "lanes");
        s.act(|window, cx| window.dispatch_action(Box::new(DeleteThread), cx));
    });
    shoot("rename", SMALL, Dark, demo, |s| {
        page(s, "lanes");
        press(s, "secondary-0");
        press(s, "f2");
    });
    shoot("palette", LARGE, Dark, demo, |s| palette(s, ""));
    shoot("palette-typed", LARGE, Dark, demo, |s| palette(s, "re"));
    shoot("palette-light", SMALL, Light, demo, |s| palette(s, "th up"));
    shoot("no-daemon", LARGE, Dark, nothing, no_daemon);
    shoot("no-daemon-small", SMALL, Light, nothing, no_daemon);
    shoot("connect", LARGE, Dark, nothing, |s| {
        no_daemon(s);
        s.act(|window, cx| window.click("connect-machine", cx));
    });
    shoot("no-harness", LARGE, Dark, no_harness, |_| {});
    shoot("no-project", LARGE, Dark, no_project, |_| {});
    shoot("no-project-light", SMALL, Light, no_project, |_| {});
}

fn stage((w, h): (f32, f32), look: Appearance, views: fn() -> Vec<View>) -> Stage {
    Stage::open(size(px(w), px(h)), look, move |window, cx| {
        demo::install_views(views(), cx);
        cx.new(|cx| Shell::new(window, cx))
    })
}

fn page(stage: &mut Stage, name: &'static str) {
    stage.act(|_, cx| nav::go(demo::route(name, cx).expect("a demo page"), cx));
}

/// The row of a thread in the sidebar.
fn thread(stage: &mut Stage, name: &str) -> SharedString {
    match stage.read(|cx| demo::route(name, cx)) {
        Some(nav::Route::Thread(id)) => format!("thread-{id}").into(),
        _ => panic!("{name} is a thread"),
    }
}

fn press(stage: &mut Stage, keys: &str) {
    stage.act(|window, cx| window.press(keys, cx));
}

fn palette(stage: &mut Stage, text: &'static str) {
    page(stage, "thread");
    stage.act(|window, cx| window.dispatch_action(Box::new(OpenPalette), cx));
    if !text.is_empty() {
        stage.act(|window, cx| window.input(text, cx));
    }
}

fn lose_second(stage: &mut Stage) {
    stage.act(|_, cx| {
        let second = cx.daemons().read(cx).list()[1].id;
        demo::lose(second, Some("The connection was closed."), cx);
    });
}

fn no_daemon(stage: &mut Stage) {
    stage.act(|_, cx| {
        let reason = "The hush program is not installed. Put `hush` beside the app or on your \
                      PATH, then try again.";
        demo::lose(DaemonId::LOCAL, Some(reason), cx);
    });
}

fn nothing() -> Vec<View> {
    vec![View::default()]
}

fn no_project() -> Vec<View> {
    let mut views = demo::views();
    views.truncate(1);
    let state = &mut views[0].state;
    state.projects.clear();
    state.threads.clear();
    state.agents.clear();
    state.requests.clear();
    state.transcripts.clear();
    views
}

fn no_harness() -> Vec<View> {
    use hush_core::harness::AuthState;
    let mut views = no_project();
    for machine in views[0].state.machines.values_mut() {
        for harness in &mut machine.harnesses {
            harness.auth = AuthState::SignedOut;
        }
    }
    views
}
