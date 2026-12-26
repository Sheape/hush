//! The whole window on demo data, with the keyboard and the mouse.

use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, Bounds, Point, Size, TestAppContext, Window,
    WindowBounds, WindowOptions,
    component::{ActiveTheme as _, WindowExt as _},
    px, size,
    test::TestWindowExt as _,
};
use hush_app::{
    command_palette,
    config::{self, model},
    demo,
    fleet::{DaemonId, FleetExt as _},
    nav::{self, Route},
    prefs::{self, Prefs},
    probe,
    shell::{Shell, notify::Wanted},
    theme::{self, Appearance, Motion, TextSize},
};
use hush_core::{harness::HarnessKind, sync::StepState};
use hush_protocol::{Request, Response};
use std::time::Duration;

pub const LARGE: Size<gpui_kit::Pixels> = Size {
    width: px(1290.),
    height: px(900.),
};

/// The shell on the fleet that `connect` provides.
pub async fn open(
    route: Route,
    wanted: Size<gpui_kit::Pixels>,
    connect: impl FnOnce(&mut App) + 'static,
    cx: &mut TestAppContext,
) -> AnyWindowHandle {
    let opened = cx.update(|cx| {
        hush_app::init(Prefs::default(), cx);
        connect(cx);
        nav::go(route, cx);
        let bounds = Bounds::new(Point::default(), wanted);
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

pub fn draw(window: AnyWindowHandle, cx: &mut TestAppContext) {
    for _ in 0..3 {
        cx.run_until_parked();
        act(window, cx, |window, cx| window.render_frame(cx));
    }
    cx.run_until_parked();
}

pub fn act<R>(
    window: AnyWindowHandle,
    cx: &mut TestAppContext,
    f: impl FnOnce(&mut Window, &mut App) -> R,
) -> R {
    cx.update_window(window, |_, window, cx| f(window, cx))
        .unwrap()
}

pub fn click(id: &'static str, window: AnyWindowHandle, cx: &mut TestAppContext) {
    act(window, cx, |window, cx| window.click(id, cx));
    draw(window, cx);
}

fn press(keys: &str, window: AnyWindowHandle, cx: &mut TestAppContext) {
    act(window, cx, |window, cx| window.press(keys, cx));
    draw(window, cx);
}

/// Dialogs leave with an animation.
async fn no_dialog(window: AnyWindowHandle, cx: &mut TestAppContext) {
    use gpui_kit::test::TestAppContextExt as _;
    cx.wait_for(window, Duration::from_secs(2), |window, cx| {
        !window.has_active_dialog(cx)
    })
    .await;
}

fn config<R>(cx: &mut TestAppContext, f: impl FnOnce(&model::Config) -> R) -> R {
    cx.update(|cx| {
        let config = model::get(cx);
        f(config.read(cx))
    })
}

#[gpui_kit::test]
async fn a_conflict_is_applied_only_when_picked(cx: &mut TestAppContext) {
    let window = open(Route::Config, LARGE, demo::install, cx).await;
    let before = config(cx, |config| {
        let accepted = config.review.as_ref().unwrap().accept();
        (accepted.total(), accepted.kept)
    });
    assert!(before.0 > 0 && before.1 > 0, "{before:?}");

    click("pick-0-mcp/codex/issues", window, cx);
    press("secondary-enter", window, cx);
    assert!(
        cx.update(|cx| cx.fleet().runs().next().is_none()),
        "asks before it applies"
    );
    click("ok", window, cx);
    no_dialog(window, cx).await;
    draw(window, cx);

    let runs: Vec<_> = cx.update(|cx| cx.fleet().runs().map(|run| run.it.clone()).collect());
    let mut count = model::Count::default();
    runs.iter().for_each(|run| count.add(run));
    assert_eq!((count.tried(), count.skipped), (before.0 + 1, before.1 - 1));
    let steps = runs.iter().flat_map(|run| &run.steps);
    let mut done = steps.filter(|s| s.state == StepState::Done);
    assert!(done.any(|step| step.change == "mcp/codex/issues"));
    // Looked again by itself: what failed and what was not picked is still there.
    let after = config(cx, |config| {
        let accepted = config.review.as_ref().unwrap().accept();
        (accepted.total(), accepted.kept)
    });
    assert_eq!(after, (1, before.1 - 1));
    act(window, cx, |window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("dismiss").is_some(), "the report shows");
    });
}

#[gpui_kit::test]
async fn cancelling_applies_nothing(cx: &mut TestAppContext) {
    let window = open(Route::Config, LARGE, demo::install, cx).await;
    for way in ["cancel", "escape"] {
        click("apply-changes", window, cx);
        match way {
            "cancel" => click("cancel", window, cx),
            keys => press(keys, window, cx),
        }
        no_dialog(window, cx).await;
        config(cx, |config| {
            assert!(config.applying.is_none());
        });
        assert!(cx.update(|cx| cx.fleet().runs().next().is_none()));
    }
}

#[gpui_kit::test]
async fn the_keyboard_reaches_every_change(cx: &mut TestAppContext) {
    let window = open(Route::Config, LARGE, demo::install, cx).await;
    let conflicts = config(cx, |config| config.review.as_ref().unwrap().conflicts());
    act(window, cx, |window, cx| window.click("config-overview", cx));
    // Down through everything, picking wherever there is a choice.
    for _ in 0..60 {
        press("down", window, cx);
        press("space", window, cx);
    }
    // The last one was toggled again and again: an odd count leaves it on or off.
    let kept = config(cx, |config| config.review.as_ref().unwrap().accept().kept);
    assert!(kept <= 1, "{kept} of {conflicts} were never reached");
    press("up", window, cx);
    press("enter", window, cx);
}

#[gpui_kit::test]
async fn a_mistake_is_shown_at_its_line_and_cannot_be_saved(cx: &mut TestAppContext) {
    let window = open(Route::Config, LARGE, demo::install, cx).await;
    let saved = config(cx, |config| config.text().unwrap().clone());
    cx.update(|cx| {
        model::get(cx).update(cx, |config, cx| {
            config.write(format!("{}\n[harnes.pi]\nversion = 1\n", saved.toml), cx);
        });
    });
    cx.executor().advance_clock(Duration::from_millis(200));
    draw(window, cx);
    config(cx, |config| {
        let problem = config.problem.as_ref().expect("a problem");
        let line = problem.line.expect("with a line");
        let text: Vec<&str> = config.draft.lines().collect();
        assert!(text[line - 1].contains("harnes"), "line {line}");
        assert!(!config.can_save());
    });
    press("secondary-s", window, cx);
    act(window, cx, |window, _| {
        assert!(window.try_find("manifest-problem").is_some());
    });
    config(cx, |config| assert_eq!(config.text(), Some(&saved)));
}

#[gpui_kit::test]
async fn typing_and_saving_plans_again(cx: &mut TestAppContext) {
    let window = open(Route::Config, LARGE, demo::install, cx).await;
    let plan = config(cx, |config| {
        config.review.as_ref().unwrap().shares().to_vec()
    });
    // From the row of a tool to its place in the text.
    click("row-Tool-just", window, cx);
    act(window, cx, |window, cx| window.input("# newer\n", cx));
    draw(window, cx);
    config(cx, |config| {
        assert!(
            config.draft.contains("# newer\n[tool.just]"),
            "{}",
            config.draft
        );
        assert!(config.is_edited());
    });
    cx.executor().advance_clock(Duration::from_millis(200));
    draw(window, cx);
    press("secondary-s", window, cx);
    config(cx, |config| {
        assert!(!config.is_edited(), "saved");
        assert_ne!(
            config.review.as_ref().unwrap().shares(),
            plan,
            "planned again"
        );
    });
}

#[gpui_kit::test]
async fn the_first_manifest_comes_from_a_machine_or_the_example(cx: &mut TestAppContext) {
    let window = open(Route::Config, LARGE, demo::install, cx).await;
    let other = cx.update(|cx| {
        let daemons = cx.daemons();
        let id = daemons.read(cx).list()[1].id;
        model::get(cx).update(cx, |config, cx| config.move_home(id, cx));
        id
    });
    draw(window, cx);
    act(window, cx, |window, _| {
        assert!(window.try_find("config-first-steps").is_some());
    });

    click("start-example", window, cx);
    cx.executor().advance_clock(Duration::from_millis(200));
    draw(window, cx);
    config(cx, |config| {
        assert_eq!(config.home(), other);
        assert!(
            config.can_save(),
            "the example is valid: {:?}",
            config.problem
        );
        assert!(config.text().is_none(), "and not saved by itself");
        config.draft.clone()
    });
    cx.update(|cx| {
        model::get(cx).update(cx, |config, cx| config.revert(cx));
    });
    draw(window, cx);
    click("import-0", window, cx);
    config(cx, |config| {
        assert!(
            config
                .text()
                .is_some_and(|text| text.toml.contains("3.3.8"))
        );
        assert!(!config.import_notes.is_empty());
        assert!(config.review.is_some());
    });
    // Remembered for the next start.
    let home: Option<hush_core::ids::MachineId> = cx.update(|cx| prefs::get("config_home", cx));
    assert!(home.is_some());
}

/// The commented lines of the example are as valid as the others.
#[test]
fn the_whole_example_is_valid() {
    let all: Vec<String> = config::EXAMPLE
        .lines()
        .map(|line| match line.strip_prefix('#') {
            Some(line) if line.starts_with(|c: char| c == '[' || c.is_ascii_lowercase()) => {
                line.to_owned()
            }
            _ => line.to_owned(),
        })
        .collect();
    let all = all.join("\n").replace("MACHINE", "laptop");
    assert!(all.contains("\n[skills]") && all.contains("\nheaders"));
    if let Err(error) = hush_sync::Manifest::parse(&all) {
        panic!("{error}\n{all}");
    }
}

#[gpui_kit::test]
async fn a_small_window_has_everything_too(cx: &mut TestAppContext) {
    let window = open(Route::Config, size(px(820.), px(520.)), demo::install, cx).await;
    act(window, cx, |window, _| {
        assert!(window.try_find("config-overview").is_some());
        assert!(window.try_find("save-manifest").is_none(), "one at a time");
    });
    // The way from a row to the text changes the tab.
    click("row-Harness-Claude Code", window, cx);
    act(window, cx, |window, _| {
        assert!(window.try_find("save-manifest").is_some());
    });
}

/// How often the views rendered while `f` ran.
fn renders(
    views: &[&'static str],
    cx: &mut TestAppContext,
    f: impl FnOnce(&mut TestAppContext),
) -> Vec<usize> {
    let count = |cx: &mut TestAppContext| -> Vec<usize> {
        cx.update(|cx| views.iter().map(|view| probe::renders(view, cx)).collect())
    };
    let before = count(cx);
    f(cx);
    let after = count(cx);
    after.iter().zip(before).map(|(a, b)| a - b).collect()
}

#[gpui_kit::test]
async fn agents_at_work_do_not_wake_these_pages(cx: &mut TestAppContext) {
    let _window = open(Route::Config, LARGE, demo::install, cx).await;
    cx.update(demo::play);
    for route in [Route::Config, Route::Settings] {
        cx.update(|cx| nav::go(route, cx));
        let pass = |cx: &mut TestAppContext, times: usize| {
            for _ in 0..times {
                cx.executor().advance_clock(Duration::from_millis(50));
                cx.run_until_parked();
            }
        };
        pass(cx, 20);
        let views = ["config_overview", "config_manifest", "settings"];
        let woken = renders(&views, cx, |cx| pass(cx, 100));
        assert_eq!(woken, [0, 0, 0], "{route:?}");
    }
}

/// A keystroke, or a clock beside the button, must not draw the whole matrix again.
#[gpui_kit::test]
async fn each_side_is_drawn_only_for_itself(cx: &mut TestAppContext) {
    let window = open(Route::Config, LARGE, demo::install, cx).await;
    let checked = |cx: &mut TestAppContext| {
        act(window, cx, |window, _| {
            window.find("checked").label().unwrap().to_owned()
        })
    };
    assert_eq!(checked(cx), "now");
    // Not with the keyboard: the test's own keys draw everything.
    let write = |cx: &mut TestAppContext| {
        cx.update(|cx| {
            model::get(cx).update(cx, |config, cx| {
                config.write(format!("{}# more\n", config.draft), cx);
            });
        });
        cx.run_until_parked();
    };
    // That there are unsaved edits is news for both.
    write(cx);
    let views = ["config_overview", "config_manifest"];
    let woken = renders(&views, cx, write);
    assert_eq!(woken[0], 0);
    assert!(woken[1] > 0);

    let minute = |cx: &mut TestAppContext| {
        cx.executor().advance_clock(Duration::from_secs(60));
        cx.run_until_parked();
    };
    let woken = renders(&["config", "config_overview"], cx, minute);
    assert!(woken[0] > 0, "how long ago it was checked");
    assert_eq!(woken[1], 0);
    assert_eq!(checked(cx), "1m");
    minute(cx);
    assert_eq!(checked(cx), "2m");
    cx.executor().advance_clock(Duration::from_secs(17));
    click("check-machines", window, cx);
    cx.executor().advance_clock(Duration::from_secs(59));
    cx.run_until_parked();
    assert_eq!(checked(cx), "now");
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    assert_eq!(checked(cx), "1m");
}

// Settings ------------------------------------------------------------------------------

fn tab(at: usize, window: AnyWindowHandle, cx: &mut TestAppContext) {
    act(window, cx, |window, cx| {
        window.within("settings-tabs").click(at, cx);
    });
    draw(window, cx);
}

#[gpui_kit::test]
async fn appearance_changes_at_once_and_is_remembered(cx: &mut TestAppContext) {
    let window = open(Route::Settings, LARGE, demo::install, cx).await;
    tab(2, window, cx);
    act(window, cx, |_, cx| {
        assert!(cx.theme().is_dark(), "dark unless told otherwise")
    });
    click("appearance-Light", window, cx);
    act(window, cx, |_, cx| {
        assert!(!cx.theme().is_dark());
        assert_eq!(theme::appearance(cx), Appearance::Light);
    });
    let size = act(window, cx, |_, cx| cx.theme().font_size);
    click("text-size-Largest", window, cx);
    act(window, cx, |_, cx| {
        assert!(cx.theme().font_size > size);
        assert_eq!(theme::text_size(cx), TextSize::Largest);
        // The other variant has it as well.
        theme::toggle(cx);
        assert!(cx.theme().is_dark() && cx.theme().font_size > size);
    });
    click("motion-Reduced", window, cx);
    act(window, cx, |_, cx| {
        assert!(cx.reduce_motion());
        assert_eq!(theme::motion(cx), Motion::Reduced);
    });
    click("motion-Full", window, cx);
    act(window, cx, |_, cx| assert!(!cx.reduce_motion()));
}

/// The test platform's system is light and cannot be made to change.
#[gpui_kit::test]
async fn the_system_decides_only_when_told_to(cx: &mut TestAppContext) {
    let window = open(Route::Settings, LARGE, demo::install, cx).await;
    tab(2, window, cx);
    let is_dark = |cx: &mut TestAppContext| cx.update(|cx| cx.theme().is_dark());
    assert!(is_dark(cx), "the system is light, and yet");
    click("appearance-System", window, cx);
    assert!(!is_dark(cx));
    click("appearance-Dark", window, cx);
    assert!(is_dark(cx));
}

#[gpui_kit::test]
async fn notifications_are_switched(cx: &mut TestAppContext) {
    let window = open(Route::Settings, LARGE, demo::install, cx).await;
    tab(3, window, cx);
    click("notify-finished", window, cx);
    cx.update(|cx| {
        let wanted = Wanted::get(cx);
        assert_eq!(
            (
                wanted.needs_you,
                wanted.finished,
                wanted.failed,
                wanted.badge
            ),
            (true, false, true, true)
        );
    });
}

#[gpui_kit::test]
async fn a_device_is_removed_only_after_asking(cx: &mut TestAppContext) {
    let window = open(Route::Settings, LARGE, demo::install, cx).await;
    async fn devices(cx: &mut TestAppContext) -> usize {
        let answer = cx.update(|cx| cx.call(DaemonId::LOCAL, Request::ListDevices));
        match answer.await {
            Ok(Response::Devices { devices }) => devices.len(),
            other => panic!("{other:?}"),
        }
    }
    let before = devices(cx).await;
    click("revoke-0-d1", window, cx);
    press("escape", window, cx);
    no_dialog(window, cx).await;
    assert_eq!(devices(cx).await, before);
    click("revoke-0-d1", window, cx);
    click("ok", window, cx);
    assert_eq!(devices(cx).await, before - 1);
    no_dialog(window, cx).await;
    draw(window, cx);
    act(window, cx, |window, _| {
        assert!(window.try_find("revoke-0-d1").is_none());
        assert!(window.try_find("revoke-0-d2").is_some());
    });
}

#[gpui_kit::test]
async fn a_pairing_code_runs_out_and_is_hidden_when_nobody_looks(cx: &mut TestAppContext) {
    let window = open(Route::Fleet, LARGE, demo::install, cx).await;
    act(window, cx, |window, cx| {
        window.dispatch_action(Box::new(command_palette::OpenPalette), cx)
    });
    draw(window, cx);
    act(window, cx, |window, cx| window.input("pair a phone", cx));
    draw(window, cx);
    press("enter", window, cx);
    no_dialog(window, cx).await;
    draw(window, cx);
    let shows = |id: &'static str, cx: &mut TestAppContext| {
        act(window, cx, |window, cx| {
            window.render_frame(cx);
            window.try_find(id).is_some()
        })
    };
    assert!(shows("pairing-qr", cx) && shows("pairing-code", cx));

    for _ in 0..601 {
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
    }
    assert!(!shows("pairing-code", cx), "it has run out");
    click("new-code", window, cx);
    assert!(shows("pairing-code", cx));

    cx.update(|cx| nav::go(Route::Fleet, cx));
    draw(window, cx);
    cx.update(|cx| nav::go(Route::Settings, cx));
    draw(window, cx);
    assert!(!shows("pairing-code", cx));
}

#[gpui_kit::test]
async fn every_harness_says_what_its_terms_say(cx: &mut TestAppContext) {
    let window = open(Route::Settings, LARGE, demo::install, cx).await;
    tab(1, window, cx);
    for kind in HarnessKind::ALL {
        let row: &'static str = format!("harness-2-{}", kind.slug()).leak();
        let link: &'static str = format!("terms-2-{kind:?}").leak();
        act(window, cx, |window, _| {
            assert!(window.try_find(link).is_none())
        });
        click(row, window, cx);
        act(window, cx, |window, _| {
            assert!(window.try_find(link).is_some(), "{kind:?}");
        });
        click(row, window, cx);
    }
}

#[gpui_kit::test]
async fn the_palette_asks_before_applying_too(cx: &mut TestAppContext) {
    let window = open(Route::Config, LARGE, demo::install, cx).await;
    act(window, cx, |window, cx| {
        window.dispatch_action(Box::new(command_palette::OpenPalette), cx)
    });
    draw(window, cx);
    act(window, cx, |window, cx| window.input("apply changes", cx));
    draw(window, cx);
    press("enter", window, cx);
    draw(window, cx);
    act(window, cx, |window, _| {
        assert!(window.try_find("ok").is_some());
    });
}
