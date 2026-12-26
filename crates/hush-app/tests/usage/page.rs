//! The real shell on made-up data, used the way a person would.

use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, Bounds, Context, ElementId, Empty, IntoElement as _,
    ParentElement as _, Point, Render, Role, ScrollDelta, Styled as _, TestAppContext, Window,
    WindowBounds, WindowOptions, point, px, size,
    test::{TestQueryExt as _, TestWindowExt as _},
};
use hush_app::{
    composer::drafts,
    demo,
    fleet::FleetExt as _,
    nav::{self, Route},
    prefs::{self, Prefs},
    probe,
    shell::{Shell, page::Page},
    theme::{self, TextSize},
    ui::{FINGER, Touch},
};
use hush_core::{event::Event, harness::HarnessKind, limits::AccountLimits, time::Timestamp};
use hush_net::client::View;
use std::{rc::Rc, time::Duration};

async fn open(prefs: Prefs, views: Vec<View>, cx: &mut TestAppContext) -> AnyWindowHandle {
    let opened = cx.update(|cx| {
        hush_app::init(prefs, cx);
        demo::install_views(views, cx);
        nav::go(Route::Usage, cx);
        // Tall enough for the whole page.
        let bounds = Bounds::new(Point::default(), size(px(1320.), px(2400.)));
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
    for _ in 0..3 {
        cx.run_until_parked();
        act(window, cx, |window, cx| window.render_frame(cx));
    }
}

fn act<R>(
    window: AnyWindowHandle,
    cx: &mut TestAppContext,
    act: impl FnOnce(&mut Window, &mut App) -> R,
) -> R {
    cx.update_window(window, |_, window, cx| act(window, cx))
        .unwrap()
}

fn press(keys: &str, window: AnyWindowHandle, cx: &mut TestAppContext) {
    act(window, cx, |window, cx| window.press(keys, cx));
    draw(window, cx);
}

/// What a screen reader says about each of the elements `id` 0, 1, 2...
fn labels(id: &'static str, window: AnyWindowHandle, cx: &mut TestAppContext) -> Vec<String> {
    act(window, cx, |window, _| {
        (0_usize..)
            .map_while(|at| Some(window.try_find((id, at))?.label()?.to_string()))
            .collect()
    })
}

fn title(window: AnyWindowHandle, cx: &mut TestAppContext) -> String {
    act(window, cx, |window, _| {
        let title = window.find("usage-title");
        title.label().expect("a title").to_string()
    })
}

fn claude_of(view: &mut View) -> &mut AccountLimits {
    let mut all = view.state.limits.iter_mut();
    all.find(|l| l.harness == HarnessKind::ClaudeCode).unwrap()
}

/// Every label on the page that contains `words`.
fn containing(words: &str, window: AnyWindowHandle, cx: &mut TestAppContext) -> Vec<String> {
    act(window, cx, |window, _| {
        let all = window.elements();
        let labels = all.iter().filter_map(|e| e.label());
        labels
            .filter(|label| label.contains(words))
            .map(Into::into)
            .collect()
    })
}

#[gpui_kit::test]
async fn limits_show_each_account_once_and_say_what_to_do(cx: &mut TestAppContext) {
    let window = open(Prefs::default(), demo::views(), cx).await;

    // Two machines are signed in to the same accounts of these.
    let accounts = labels("account", window, cx);
    let of = |name: &str| accounts.iter().filter(|a| a.starts_with(name)).count();
    assert_eq!((of("Claude Code"), of("Codex")), (1, 1), "{accounts:?}");
    assert!(accounts[0].contains(" and "), "both machines: {accounts:?}");

    let session = containing("Session: 39% left. Ahead of pace", window, cx);
    assert_eq!(session.len(), 1);
    assert!(session[0].contains("Resets in 2h 1"), "{session:?}");
    let monthly = containing("Monthly: 100% left", window, cx);
    assert!(
        monthly[0].contains("Reset, not yet confirmed"),
        "{monthly:?}"
    );

    let missing = labels("missing", window, cx);
    assert!(
        missing
            .iter()
            .any(|m| m == "pi: Not signed in. Run `pi auth login`.")
    );
    assert!(
        missing
            .iter()
            .any(|m| m == "Freehand: Does not report plan limits.")
    );
}

#[gpui_kit::test]
async fn limits_age_once_a_minute_only_while_visible(cx: &mut TestAppContext) {
    let window = open(Prefs::default(), demo::views(), cx).await;
    let age = |cx: &mut TestAppContext| labels("account", window, cx).remove(0);
    let renders = |cx: &mut TestAppContext| cx.update(|cx| probe::renders("limits", cx));
    let advance = |seconds, cx: &mut TestAppContext| {
        cx.executor().advance_clock(Duration::from_secs(seconds));
        cx.run_until_parked();
    };
    assert!(age(cx).contains("Read 2m ago"));
    let before = renders(cx);
    advance(59, cx);
    assert_eq!(renders(cx), before);
    advance(1, cx);
    assert_eq!(renders(cx), before + 1);
    assert!(age(cx).contains("Read 3m ago"));
    press("c", window, cx);
    let hidden = renders(cx);
    advance(120, cx);
    assert_eq!(renders(cx), hidden);
    press("l", window, cx);
    assert!(age(cx).contains("Read 5m ago"));
}

#[gpui_kit::test]
async fn percentages_come_from_the_newest_reading_alone(cx: &mut TestAppContext) {
    let mut views = demo::views();
    // One machine read last, but was told neither the plan nor about banked resets.
    let mut newest = claude_of(&mut views[0]).clone();
    newest.fetched_at = Timestamp::now();
    newest.plan = None;
    newest.credits.clear();
    newest.windows.truncate(1);
    newest.windows[0].used_percent = 50.;
    *claude_of(&mut views[1]) = newest;

    let window = open(Prefs::default(), views, cx).await;
    let account = labels("account", window, cx).remove(0);
    assert!(account.starts_with("Claude Code on "), "{account}");
    assert!(
        account.ends_with("Read just now. Max. 1 banked reset"),
        "{account}"
    );
    let session = act(window, cx, |window, _| {
        let account = window.within(("account", 0_usize));
        let windows = account.elements();
        windows
            .iter()
            .filter_map(|w| w.label())
            .map(String::from)
            .collect::<Vec<_>>()
    });
    assert!(
        session.iter().any(|w| w.starts_with("Session: 50% left")),
        "{session:?}"
    );
    // The other machine still knows of a weekly limit, but from another moment.
    assert!(
        !session.iter().any(|w| w.starts_with("Weekly")),
        "{session:?}"
    );
}

#[gpui_kit::test]
async fn refresh_asks_the_harnesses_again(cx: &mut TestAppContext) {
    let window = open(Prefs::default(), demo::views(), cx).await;
    let oldest = |cx: &mut TestAppContext| {
        cx.update(|cx| {
            let fleet = cx.fleet();
            let limits = fleet.limits();
            limits.iter().map(|l| l.fetched_at).min().unwrap()
        })
    };
    let before = oldest(cx);
    press("r", window, cx);
    assert!(before < oldest(cx));
}

#[gpui_kit::test]
async fn days_are_walked_with_keys_and_picked_with_the_mouse(cx: &mut TestAppContext) {
    let window = open(Prefs::default(), demo::views(), cx).await;
    press("c", window, cx);
    assert_eq!(title(window, cx), "Last 30 days");
    let days = labels("usage-day", window, cx);
    assert_eq!(days.len(), 30);
    let whole = labels("usage-line", window, cx);

    // Every day can be reached, and its table says the same as its bar.
    press("end", window, cx);
    for day in days.iter().rev() {
        let (date, spent) = day.split_once(": ").unwrap();
        assert_eq!(title(window, cx), date);
        let lines = labels("usage-line", window, cx);
        let bar = spent.split(". ").skip(1).count();
        assert_eq!(lines.len(), bar, "{day}: {lines:?}");
        press("left", window, cx);
    }
    // It stays at the first one.
    assert!(days[0].starts_with(&title(window, cx)));

    press("escape", window, cx);
    assert_eq!(title(window, cx), "Last 30 days");
    assert_eq!(labels("usage-line", window, cx), whole);

    // A click picks a day, a second one lets go of it.
    for expected in [days[20].split(": ").next().unwrap(), "Last 30 days"] {
        act(window, cx, |window, cx| {
            window.click(("usage-day", 20_usize), cx)
        });
        draw(window, cx);
        assert_eq!(title(window, cx), expected);
    }
}

#[gpui_kit::test]
async fn the_choice_is_remembered(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("app.json");
    let window = open(Prefs::load(file.clone()), demo::views(), cx).await;
    press("t", window, cx);
    press("1", window, cx);
    act(window, cx, |window, cx| {
        window.within("usage-group").click(1_usize, cx); // by model
        window.click("usage-provider", cx);
    });
    draw(window, cx);
    press("down", window, cx); // all providers
    press("down", window, cx); // the first one
    press("enter", window, cx);
    let lines = labels("usage-line", window, cx);
    let days = labels("usage-day", window, cx);
    assert_eq!(days.len(), 7);
    let stored = cx.update(|cx| prefs::get::<serde_json::Value>("usage", cx));
    assert_eq!(stored["tab"], "tokens");
    assert_eq!(stored["group"], "model");
    assert_eq!(stored["period"], "week");
    assert!(stored["harness"].is_string(), "{stored}");

    let again = open(Prefs::load(file), demo::views(), cx).await;
    assert_eq!(labels("usage-day", again, cx), days);
    assert_eq!(labels("usage-line", again, cx), lines);
}

#[gpui_kit::test]
async fn a_line_leads_to_its_thread(cx: &mut TestAppContext) {
    let window = open(Prefs::default(), demo::views(), cx).await;
    press("c", window, cx);
    act(window, cx, |window, cx| {
        window.within("usage-group").click(3_usize, cx);
    });
    draw(window, cx);
    let line = labels("usage-line", window, cx).remove(0);
    act(window, cx, |window, cx| {
        window.click(("usage-line", 0_usize), cx)
    });
    draw(window, cx);
    cx.update(|cx| {
        let Route::Thread(id) = nav::current(cx) else {
            panic!("a thread is open");
        };
        let fleet = cx.fleet();
        assert!(line.starts_with(&fleet.thread(id).unwrap().title), "{line}");
    });
}

#[gpui_kit::test]
async fn filters_that_leave_nothing_can_be_cleared(cx: &mut TestAppContext) {
    let window = open(Prefs::default(), demo::views(), cx).await;
    press("c", window, cx);
    cx.update(|cx| {
        let unknown = uuid::Uuid::from_u128(7);
        prefs::set(
            "usage",
            &serde_json::json!({"tab": "cost", "machine": unknown}),
            cx,
        );
    });
    draw(window, cx);
    act(window, cx, |window, cx| window.click("usage-clear", cx));
    draw(window, cx);
    assert!(!labels("usage-line", window, cx).is_empty());
}

#[gpui_kit::test]
async fn what_a_lost_machine_spent_is_said_to_be_missing(cx: &mut TestAppContext) {
    let window = open(Prefs::default(), demo::views(), cx).await;
    press("c", window, cx);
    let before = labels("usage-line", window, cx);
    cx.update(|cx| {
        let other = cx.daemons().read(cx).list()[1].id;
        demo::lose(other, Some("No answer."), cx);
    });
    draw(window, cx);
    assert_eq!(
        containing("is not connected, so its usage is missing", window, cx).len(),
        1
    );
    assert_ne!(labels("usage-line", window, cx), before);
}

#[gpui_kit::test]
async fn an_empty_fleet_leads_to_a_first_thread(cx: &mut TestAppContext) {
    let window = open(Prefs::default(), vec![View::default()], cx).await;
    press("c", window, cx);
    act(window, cx, |window, cx| {
        window.click("usage-new-thread", cx)
    });
    cx.update(|cx| assert_eq!(nav::current(cx), Route::NewThread));
}

/// How often each view rendered while the demo played for four seconds.
fn renders(views: &[&'static str], cx: &mut TestAppContext) -> Vec<usize> {
    let count = |cx: &mut TestAppContext| -> Vec<usize> {
        cx.update(|cx| views.iter().map(|view| probe::renders(view, cx)).collect())
    };
    let play = |steps: usize, cx: &mut TestAppContext| {
        for _ in 0..steps {
            cx.executor().advance_clock(Duration::from_millis(50));
            cx.run_until_parked();
        }
    };
    play(40, cx);
    let before = count(cx);
    play(80, cx);
    let after = count(cx);
    after.iter().zip(before).map(|(a, b)| a - b).collect()
}

#[gpui_kit::test]
async fn nothing_repaints_unless_it_changed(cx: &mut TestAppContext) {
    let window = open(Prefs::default(), demo::views(), cx).await;
    let views = ["usage", "limits", "spending", "usage_chart"];
    // Agents write and machines report, but nothing is spent.
    cx.update(demo::play);
    for tab in ["l", "c"] {
        press(tab, window, cx);
        assert_eq!(renders(&views, cx), [0; 4], "{tab}");
    }

    // New limits do not wake the tab that shows costs.
    cx.update(|cx| {
        let first = cx.daemons().read(cx).list()[0].id;
        let mut limits = {
            let fleet = cx.fleet();
            let all = fleet.limits();
            let it = all.iter().find(|l| l.harness == HarnessKind::ClaudeCode);
            it.unwrap().it.clone()
        };
        limits.windows[0].used_percent = 70.;
        demo::happen(first, Event::Limits { limits }, cx);
    });
    assert_eq!(renders(&views, cx), [0; 4]);
    press("l", window, cx);
    assert_eq!(containing("Session: 30% left", window, cx).len(), 1);
}

struct Phone(gpui_kit::AnyView);

impl Render for Phone {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl gpui_kit::IntoElement {
        gpui_kit::div().size_full().text_sm().child(self.0.clone())
    }
}

async fn phone(route: Route, cx: &mut TestAppContext) -> AnyWindowHandle {
    let opened = cx.update(|cx| {
        cx.set_global(Touch {
            open_url: Rc::new(|_| {}),
            text_scale: 2.,
            notifications: Rc::new(|_| Empty.into_any_element()),
        });
        hush_app::init(Prefs::default(), cx);
        theme::set_text_size(TextSize::Largest, cx);
        demo::install(cx);
        nav::go(route, cx);
        let bounds = Bounds::new(Point::default(), size(px(320.), px(640.)));
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            ..Default::default()
        };
        gpui_kit::open_window(options, cx, move |window, cx| {
            cx.new(|cx| Phone(Page::new(route, window, cx).main))
        })
    });
    let window = opened.await.expect("the window opens").0;
    draw(window, cx);
    window
}

fn fits(control: &gpui_kit::test::ElementSnapshot, window: &Window) {
    let area = control.bounds();
    let width = window.viewport_size().width;
    assert!(
        area.left() >= px(0.)
            && area.right() <= width
            && area.size.width >= FINGER - px(0.5)
            && area.size.height >= FINGER - px(0.5),
        "{:?}: {area:?} in {width:?}",
        control.label()
    );
}

#[gpui_kit::test]
async fn large_text_keeps_the_usage_tabs_and_filters_on_a_phone(cx: &mut TestAppContext) {
    let window = phone(Route::Usage, cx).await;
    for width in [320., 340., 360., 411., 480.] {
        cx.simulate_window_resize(window, size(px(width), px(640.)));
        for (text, scale) in [
            (TextSize::Normal, 1.),
            (TextSize::Largest, 1.),
            (TextSize::Largest, 1.3),
            (TextSize::Largest, 2.),
        ] {
            cx.update(|cx| {
                cx.global_mut::<Touch>().text_scale = scale;
                theme::set_text_size(text, cx);
            });
            draw(window, cx);
            for tab in ["Limits", "Cost", "Tokens"] {
                act(window, cx, |window, cx| {
                    let tabs = window.find_all_by_role(Role::Tab);
                    let choice = tabs
                        .iter()
                        .find(|e| e.label().is_some_and(|l| l == tab))
                        .unwrap();
                    fits(choice, window);
                    let at = choice.bounds().center();
                    window.drag(at, at, cx);
                });
                draw(window, cx);
                act(window, cx, |window, _| {
                    let tabs = window.find_all_by_role(Role::Tab);
                    assert!(
                        tabs.iter()
                            .any(|e| e.selected() == Some(true)
                                && e.label().is_some_and(|l| l == tab)),
                        "{tab} at {width}, {text:?} x {scale}"
                    );
                    for id in ["usage-machine", "usage-provider", "usage-refresh"]
                        .into_iter()
                        .chain((tab != "Limits").then_some("usage-period"))
                    {
                        let button = window.find(id);
                        assert!(button.label().is_some());
                        fits(&button, window);
                    }
                });
            }
        }
    }
}

#[gpui_kit::test]
async fn large_text_leaves_room_for_usage_below_the_filters(cx: &mut TestAppContext) {
    let window = phone(Route::Usage, cx).await;
    act(window, cx, |window, cx| {
        assert!(window.find(("account", 0_usize)).visible());
        window.scroll(
            "usage-header",
            ScrollDelta::Pixels(point(px(0.), px(-1000.))),
            cx,
        );
    });
    draw(window, cx);
    act(window, cx, |window, _| {
        assert!(window.find("usage-refresh").visible())
    });
}

#[gpui_kit::test]
async fn large_text_keeps_machine_actions_on_a_phone(cx: &mut TestAppContext) {
    let window = phone(Route::Settings, cx).await;
    act(window, cx, |window, _| {
        for id in [
            "add-machine",
            "rename-1",
            "disconnect-1",
            "pair-0",
            "pair-1",
        ] {
            fits(&window.find(id), window);
        }
    });
}

#[gpui_kit::test]
async fn large_text_keeps_the_assistant_pickers_and_list_on_a_phone(cx: &mut TestAppContext) {
    let window = phone(Route::Assistant, cx).await;
    act(window, cx, |window, cx| {
        window.scroll(
            "workspace-page",
            ScrollDelta::Pixels(point(px(0.), px(-10000.))),
            cx,
        );
    });
    draw(window, cx);
    act(window, cx, |window, cx| {
        let spec = window.find((ElementId::from("start-spec"), "button"));
        let machine = window.find("machine");
        let limits = window.find("start-limits");
        let send = window.find("start-send");
        for control in [&spec, &machine, &limits, &send] {
            assert!(control.visible());
            fits(control, window);
        }
        assert!(spec.bounds().bottom() <= machine.bounds().top());
        assert!(machine.bounds().bottom() <= limits.bounds().top());
        assert!(limits.bounds().right() <= send.bounds().left());
        window.click((ElementId::from("start-spec"), "button"), cx);
    });
    draw(window, cx);
    act(window, cx, |window, cx| {
        for id in [
            ("harness", HarnessKind::ClaudeCode as usize),
            ("model", 1_usize),
        ] {
            let choice = window.find(id);
            fits(&choice, window);
            assert!(choice.visible());
        }
        window.click(("model", 1_usize), cx);
    });
    draw(window, cx);
    act(window, cx, |window, cx| {
        assert_eq!(window.find(("model", 1_usize)).selected(), Some(true));
        window.press("escape", cx);
    });
    draw(window, cx);
    act(window, cx, |window, cx| window.click("machine", cx));
    draw(window, cx);
    act(window, cx, |window, cx| {
        let other = window.find_all_by_label("basalt");
        let machine = other
            .iter()
            .find(|e| e.visible())
            .expect("a machine to choose");
        fits(machine, window);
        let at = machine.bounds().center();
        window.drag(at, at, cx);
    });
    draw(window, cx);
    act(window, cx, |window, cx| {
        assert!(
            window
                .find("machine")
                .label()
                .is_some_and(|l| l == "On basalt")
        );
        fits(&window.find("show-list"), window);
        window.click("show-list", cx);
    });
    draw(window, cx);
    act(window, cx, |window, _| {
        assert!(window.find("scratch-rail").visible())
    });
}

#[gpui_kit::test]
async fn large_text_keeps_project_terms_and_start_on_a_phone(cx: &mut TestAppContext) {
    let window = phone(Route::NewThread, cx).await;
    let kind = HarnessKind::ClaudeCode as usize;
    act(window, cx, |window, cx| {
        for e in [
            window.find("project"),
            window.find(("terms-link", kind)),
            window.find(("terms-seen", kind)),
            window.find("start"),
        ] {
            fits(&e, window);
        }
        assert!(window.find("project").visible());
        assert!(window.find("start").visible());
        let dy =
            window.find("notes").bounds().top() - window.find(("terms-link", kind)).bounds().top();
        window.scroll("notes", ScrollDelta::Pixels(point(px(0.), dy)), cx);
    });
    draw(window, cx);
    act(window, cx, |window, cx| {
        assert!(window.find(("terms-link", kind)).visible());
        assert!(window.find(("terms-seen", kind)).visible());
        window.click(("terms-seen", kind), cx);
    });
    draw(window, cx);
    act(window, cx, |window, cx| {
        assert!(window.try_find("notes").is_none());
        let dy = window.find("project").bounds().center().y
            - window.find("worktree-label").bounds().center().y;
        window.scroll("project", ScrollDelta::Pixels(point(px(0.), dy)), cx);
    });
    draw(window, cx);
    act(window, cx, |window, cx| {
        assert!(window.find("worktree-label").visible());
        window.click("worktree-label", cx);
        drafts::give_back(
            "new",
            drafts::Draft {
                text: "Run".into(),
                ..Default::default()
            },
            cx,
        );
    });
    draw(window, cx);
    act(window, cx, |window, cx| window.click("start", cx));
    draw(window, cx);
    assert!(demo::heard().iter().any(|ask| matches!(
        ask,
        hush_protocol::Request::CreateThread { worktree: true, .. }
    )));
}
