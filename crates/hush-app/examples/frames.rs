//! What a frame costs while the demo plays:
//!
//!     cargo run -p hush-app --features shots --example frames -- [page] [many]
//!
//! With `many` there are 4000 threads more.
//!
//! Ten agents write at once on the page `busy`. Counts the thread's CPU time, so a busy
//! machine does not distort it. That includes parsing the app does in the background,
//! but not the GPU's work. A real window also draws at most once per refresh, while
//! here every notification draws.

use gpui_kit::{prelude::*, *};
use hush_app::{demo, nav, probe, shell::Shell, shot::Stage, theme::Appearance};
use rustix::time::{ClockId, clock_gettime};
use std::time::Duration;

const STEP: Duration = Duration::from_millis(50);

fn main() {
    let page = std::env::args().nth(1).unwrap_or_else(|| "busy".into());
    let mut stage = Stage::open(size(px(1320.), px(860.)), Appearance::Dark, |window, cx| {
        if std::env::args().nth(2).is_some_and(|size| size == "many") {
            demo::install_views(demo::many(40, 100), cx);
        }
        cx.new(|cx| Shell::new(window, cx))
    });
    stage.act(|_, cx| {
        let route = demo::route(&page, cx).expect("a demo page");
        nav::go(route, cx);
        demo::play(cx);
    });
    for _ in 0..100 {
        stage.run(STEP);
    }
    let mut frames = 0;
    let mut times: Vec<Duration> = Vec::new();
    for _ in 0..1200 {
        let drawn = stage.read(|cx| probe::renders("shell", cx));
        let started = cpu_time();
        stage.run(STEP);
        let took = cpu_time() - started;
        let drawn = stage.read(|cx| probe::renders("shell", cx)) - drawn;
        frames += drawn;
        if drawn > 0 {
            times.push(took / drawn as u32);
        }
    }
    times.sort();
    let at = |share: f32| times[(share * (times.len() - 1) as f32) as usize];
    println!(
        "{page}: {frames} frames in a minute, median {:.1?}, 95% {:.1?}, worst {:.1?}",
        at(0.5),
        at(0.95),
        at(1.)
    );
}

fn cpu_time() -> Duration {
    clock_gettime(ClockId::ThreadCPUTime)
        .try_into()
        .expect("not negative")
}
