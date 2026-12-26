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
    let before = rendered(&mut stage);
    let mut times = Vec::with_capacity(1200);
    for _ in 0..1200 {
        let started = cpu_time();
        stage.run(STEP);
        times.push(cpu_time() - started);
    }
    let draws = rendered(&mut stage) - before;
    assert!(draws != 0, "nothing on {page} changed");
    times.sort_unstable();
    let total: Duration = times.iter().sum();
    let at = |percent: usize| times[(times.len() - 1) * percent / 100];
    println!(
        "{page}: {draws} view renders in a simulated minute, main-thread CPU {total:.2?}, per 50 ms step: median {:.1?}, 95% {:.1?}, worst {:.1?}",
        at(50),
        at(95),
        at(100)
    );
}

fn rendered(stage: &mut Stage) -> usize {
    stage.read(|cx| {
        [
            "shell",
            "title_bar",
            "sidebar",
            "transcript",
            "map",
            "page",
            "composer",
            "fleet",
        ]
        .iter()
        .map(|view| probe::renders(view, cx))
        .sum()
    })
}

fn cpu_time() -> Duration {
    clock_gettime(ClockId::ThreadCPUTime)
        .try_into()
        .expect("not negative")
}
