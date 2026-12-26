//! The app on made-up data, without a window on screen.
//! Import kit types by name: `use gpui_kit::*` shadows Rust's `#[test]`.

use gpui_kit::{
    AnyWindowHandle, AppContext as _, Bounds, Point, TestAppContext, WindowBounds, WindowOptions,
    component::ActiveTheme as _,
    px, size,
    test::{TestAppContextExt as _, TestQueryExt as _, TestWindowExt as _},
};
use hush_app::{
    demo,
    fleet::FleetExt as _,
    nav::{self, Route},
    prefs::{self, Prefs},
    probe,
    shell::Shell,
};
use hush_core::transcript::ItemBody;
use std::time::Duration;

async fn open(cx: &mut TestAppContext) -> AnyWindowHandle {
    let opened = cx.update(|cx| {
        hush_app::init(Prefs::default(), cx);
        demo::install(cx);
        let bounds = Bounds::new(Point::default(), size(px(1280.), px(900.)));
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            ..Default::default()
        };
        gpui_kit::open_window(options, cx, |window, cx| {
            cx.new(|cx| Shell::new(window, cx))
        })
    });
    let window = opened.await.expect("the window opens").0;
    draw(window, cx);
    window
}

fn draw(window: AnyWindowHandle, cx: &mut TestAppContext) {
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| window.render_frame(cx))
        .unwrap();
    cx.run_until_parked();
}

fn press(keys: &str, window: AnyWindowHandle, cx: &mut TestAppContext) {
    cx.update_window(window, |_, window, cx| window.press(keys, cx))
        .unwrap();
    draw(window, cx);
}

fn go(page: &str, window: AnyWindowHandle, cx: &mut TestAppContext) {
    cx.update(|cx| {
        let route = demo::route(page, cx).expect("a demo page");
        nav::go(route, cx);
    });
    draw(window, cx);
}

#[gpui_kit::test]
async fn every_page_opens_and_the_history_leads_back(cx: &mut TestAppContext) {
    let window = open(cx).await;
    for page in demo::ROUTES {
        go(page, window, cx);
    }
    press("secondary-u", window, cx);
    press("secondary-shift-f", window, cx);
    assert_eq!(cx.update(|cx| nav::current(cx)), Route::Fleet);
    press("secondary-[", window, cx);
    assert_eq!(cx.update(|cx| nav::current(cx)), Route::Usage);
    press("secondary-[", window, cx);
    assert_eq!(cx.update(|cx| nav::current(cx)), Route::Settings);
    press("secondary-]", window, cx);
    assert_eq!(cx.update(|cx| nav::current(cx)), Route::Usage);
    press("secondary-shift-f", window, cx);
    assert!(
        !cx.update(|cx| nav::history(cx)).1,
        "going on forgets the way forward"
    );
}

#[gpui_kit::test]
async fn the_palette_finds_commands_and_threads(cx: &mut TestAppContext) {
    let window = open(cx).await;
    for (text, page) in [("mcp", "config"), ("retry uploads", "review")] {
        press("secondary-k", window, cx);
        cx.update_window(window, |_, window, cx| window.input(text, cx))
            .unwrap();
        draw(window, cx);
        press("enter", window, cx);
        cx.update(|cx| assert_eq!(Some(nav::current(cx)), demo::route(page, cx), "{text}"));
        cx.wait_for(window, Duration::from_secs(2), |window, cx| {
            use gpui_kit::component::WindowExt as _;
            !window.has_active_dialog(cx)
        })
        .await;
    }
}

#[gpui_kit::test]
async fn a_message_reaches_the_agent_and_the_transcript(cx: &mut TestAppContext) {
    let window = open(cx).await;
    go("solo", window, cx);
    cx.update_window(window, |_, window, cx| {
        window.click("composer", cx);
        window.input("Try again tomorrow", cx);
        window.press("enter", cx);
    })
    .unwrap();
    draw(window, cx);
    cx.update(|cx| {
        let Route::Thread(thread) = nav::current(cx) else {
            panic!("a thread is open");
        };
        let fleet = cx.fleet();
        let last = fleet.transcript(thread).unwrap().items.last().unwrap();
        assert!(
            matches!(&last.body, ItemBody::Prompt { text, .. } if text == "Try again tomorrow")
        );
    });
}

/// How often each view rendered while the demo played for `time`.
fn renders_in(time: Duration, views: &[&'static str], cx: &mut TestAppContext) -> Vec<usize> {
    let count = |cx: &mut TestAppContext| -> Vec<usize> {
        cx.update(|cx| views.iter().map(|view| probe::renders(view, cx)).collect())
    };
    // Not `draw`, which paints everything whether it changed or not.
    let play = |time: Duration, cx: &mut TestAppContext| {
        let step = Duration::from_millis(50);
        for _ in 0..time.div_duration_f32(step) as usize {
            cx.executor().advance_clock(step);
            cx.run_until_parked();
        }
    };
    play(Duration::from_secs(1), cx); // pictures load and layouts settle
    let before = count(cx);
    play(time, cx);
    let after = count(cx);
    before
        .iter()
        .zip(after)
        .map(|(before, after)| after - before)
        .collect()
}

#[gpui_kit::test]
async fn updates_wake_only_what_shows_them(cx: &mut TestAppContext) {
    let window = open(cx).await;
    cx.update(demo::play);

    // Agents write all the time, but nobody looks; each of three machines reports
    // once a second.
    go("fleet", window, cx);
    let views = ["core_grid", "sidebar", "title_bar"];
    let renders = renders_in(Duration::from_secs(4), &views, cx);
    assert!((12..=15).contains(&renders[0]), "{renders:?}");
    assert_eq!(renders[1..], [0; 2]);

    // Ten agents write into the thread on screen, and machines still report.
    go("busy", window, cx);
    let views = ["transcript", "sidebar", "title_bar", "core_grid"];
    let renders = renders_in(Duration::from_secs(4), &views, cx);
    assert!(renders[0] >= 40, "{renders:?}");
    assert_eq!(renders[1..], [0; 3]);

    // The panel beside them says how many cores are idle, and draws only when that changes.
    let idle = |cx: &mut TestAppContext| -> Vec<String> {
        cx.update_window(window, |_, window, _| {
            let labels = window.elements().into_iter();
            let labels = labels.filter_map(|e| e.label().map(|label| label.to_string()));
            labels.filter(|l| l.contains("cores idle")).collect()
        })
        .unwrap()
    };
    let panel = |cx: &mut TestAppContext| cx.update(|cx| probe::renders("side_panel", cx));
    let (before, mut said, mut changes) = (panel(cx), idle(cx), 0);
    assert!(!said.is_empty());
    for _ in 0..80 {
        cx.executor().advance_clock(Duration::from_millis(50));
        cx.run_until_parked();
        let now = idle(cx);
        changes += usize::from(now != said);
        said = now;
    }
    assert_eq!(panel(cx) - before, changes, "{said:?}");
}

#[gpui_kit::test]
async fn appearance_and_page_survive_a_restart(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("app.json");
    cx.update(|cx| {
        hush_app::init(Prefs::load(file.clone()), cx);
        demo::install(cx);
        assert!(cx.theme().is_dark());
        hush_app::theme::toggle(cx);
        nav::go(Route::Usage, cx);
    });
    cx.run_until_parked();
    cx.update(|cx| {
        hush_app::init(Prefs::load(file), cx);
        assert!(!cx.theme().is_dark());
        assert_eq!(nav::current(cx), Route::Usage);
        assert!(prefs::get::<Option<u8>>("unknown", cx).is_none());
    });
}
