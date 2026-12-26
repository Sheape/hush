use gpui_kit::{
    AnyWindowHandle, AppContext as _, Bounds, ElementId, Empty, Entity, IntoElement as _, Pixels,
    PlatformInput, Point, Role, ScrollDelta, ScrollEvent, TestAppContext, VisualTestContext,
    WindowBounds, WindowOptions,
    component::WindowExt as _,
    point, px, size,
    test::{ElementSnapshot, TestQueryExt as _, TestWindowExt as _},
};
use hush_android::phone::Phone;
use hush_app::{
    demo,
    fleet::{Changed, DaemonId, FleetExt as _},
    nav::{self, Route},
    prefs::Prefs,
    theme::{self, TextSize},
    ui::{FINGER, Touch},
};
use hush_protocol::{Request, Response};
use std::{rc::Rc, time::Duration};

const WIDTH: Pixels = px(411.);

async fn open(cx: &mut TestAppContext) -> AnyWindowHandle {
    open_with(cx, demo::install).await
}

async fn open_with(cx: &mut TestAppContext, install: fn(&mut gpui_kit::App)) -> AnyWindowHandle {
    let opened = cx.update(|cx| {
        cx.set_global(Touch {
            open_url: Rc::new(|_| {}),
            text_scale: 1.,
            notifications: Rc::new(|_| Empty.into_any_element()),
        });
        hush_app::init(Prefs::default(), cx);
        install(cx);
        let bounds = Bounds::new(Point::default(), size(WIDTH, px(914.)));
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            ..Default::default()
        };
        gpui_kit::open_window(options, cx, |window, cx| -> Entity<Phone> {
            cx.new(|cx| Phone::new(window, cx))
        })
    });
    let window = opened.await.expect("the window opens").0;
    draw(window, cx);
    window
}

#[gpui_kit::test]
async fn an_unpaired_phone_can_start_pairing_from_fleet(cx: &mut TestAppContext) {
    let window = open_with(cx, |cx| demo::install_views(Vec::new(), cx)).await;
    press("Fleet", window, cx);
    let pairing_hint = cx
        .update_window(window, |_, window, _| {
            window
                .find_all("empty")
                .iter()
                .any(|e| e.visible() && e.label().is_some_and(|text| text.contains("Pair")))
        })
        .unwrap();
    assert!(pairing_hint);
    press("Add machine", window, cx);
    assert!(shows("Pair", window, cx));
    back(window, cx);
    assert_eq!(now(cx), Route::Fleet);
    assert!(!shows("Pair", window, cx));
}

fn draw(window: AnyWindowHandle, cx: &mut TestAppContext) {
    for _ in 0..2 {
        cx.run_until_parked();
        cx.update_window(window, |_, window, cx| window.render_frame(cx))
            .unwrap();
    }
    cx.run_until_parked();
}

fn click(id: impl Into<ElementId>, window: AnyWindowHandle, cx: &mut TestAppContext) {
    let id = id.into();
    cx.update_window(window, |_, window, cx| window.click(id, cx))
        .unwrap();
    draw(window, cx);
}

fn back(window: AnyWindowHandle, cx: &mut TestAppContext) {
    cx.update_window(window, |_, window, cx| window.press("escape", cx))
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

fn now(cx: &mut TestAppContext) -> Route {
    cx.update(|cx| nav::current(cx))
}

fn pressable(window: AnyWindowHandle, cx: &mut TestAppContext) -> Vec<ElementSnapshot> {
    let roles = [
        Role::Button,
        Role::Tab,
        Role::Link,
        Role::CheckBox,
        Role::RadioButton,
        Role::Switch,
        Role::MenuItem,
    ];
    let all = cx.update_window(window, |_, window, _| {
        roles.map(|role| window.find_all_by_role(role)).concat()
    });
    let all = all.unwrap().into_iter();
    all.filter(ElementSnapshot::visible).collect()
}

fn press(label: &str, window: AnyWindowHandle, cx: &mut TestAppContext) {
    press_where(label, window, cx, |e| e.label().is_some_and(|l| l == label));
}

fn slide_tabs(window: AnyWindowHandle, cx: &mut TestAppContext) {
    let slide = ScrollEvent {
        position: point(px(200.), px(24.)),
        delta: ScrollDelta::Pixels(point(px(-120.), px(0.))),
        ..Default::default()
    };
    cx.update_window(window, |_, window, cx| {
        window.dispatch_event(PlatformInput::Scroll(slide), cx)
    })
    .unwrap();
    draw(window, cx);
}

fn press_first(id: &'static str, window: AnyWindowHandle, cx: &mut TestAppContext) {
    let last = ElementId::from(id);
    press_where(id, window, cx, |e| e.path().last() == Some(&last));
}

fn press_where(
    what: &str,
    window: AnyWindowHandle,
    cx: &mut TestAppContext,
    is_it: impl Fn(&ElementSnapshot) -> bool,
) {
    cx.update_window(window, |_, window, cx| {
        let mut all = window
            .elements()
            .into_iter()
            .filter(ElementSnapshot::visible);
        let found = all.find(is_it).unwrap_or_else(|| panic!("no {what:?}"));
        let at = found.bounds().center();
        window.drag(at, at, cx);
    })
    .unwrap();
    draw(window, cx);
}

fn shows(label: &str, window: AnyWindowHandle, cx: &mut TestAppContext) -> bool {
    let all = pressable(window, cx);
    all.iter().any(|e| e.label().is_some_and(|l| l == label))
}

fn sees(id: impl Into<ElementId>, window: AnyWindowHandle, cx: &mut TestAppContext) -> bool {
    let id = id.into();
    cx.update_window(window, |_, window, _| {
        window.find_all(id).iter().any(ElementSnapshot::visible)
    })
    .unwrap()
}

fn slides(element: &ElementSnapshot) -> bool {
    let rows = ["agents", "about", "settings-tabs", "lanes"];
    let path = element.path().iter().map(ToString::to_string);
    path.into_iter().any(|part| rows.contains(&part.as_str()))
}

fn out_of_reach(page: &str, window: AnyWindowHandle, cx: &mut TestAppContext) -> Vec<String> {
    let mut wrong = Vec::new();
    for element in pressable(window, cx) {
        let area = element.bounds();
        let path: Vec<String> = element.path().iter().map(ToString::to_string).collect();
        let around = path.iter().any(|part| part == "reach");
        let cross = path.last().is_some_and(|id| id == "close")
            && element.label().is_none_or(|l| l == "Close");
        let small = area.size.height < FINGER - px(0.5) && !around && !cross;
        let beside = !slides(&element) && (area.left() < px(0.) || area.right() > WIDTH);
        if small || beside {
            let name = element.label().unwrap_or_default();
            let end = &path[path.len().saturating_sub(2)..];
            wrong.push(format!("{page}: {name:?} {end:?} {area:?}"));
        }
    }
    wrong
}

#[gpui_kit::test]
async fn everything_that_can_be_pressed_is_large_enough_and_on_screen(cx: &mut TestAppContext) {
    let window = open(cx).await;
    let mut wrong = Vec::new();
    for text in [TextSize::Normal, TextSize::Largest] {
        cx.update(|cx| theme::set_text_size(text, cx));
        for page in ["threads"].into_iter().chain(demo::ROUTES) {
            match page {
                "threads" => cx.update(|cx| nav::go(Route::Threads, cx)),
                "config" => continue,
                page => go(page, window, cx),
            }
            draw(window, cx);
            wrong.extend(out_of_reach(page, window, cx));
            if page == "settings" {
                for section in ["Harnesses", "Appearance", "Notifications", "About"] {
                    slide_tabs(window, cx);
                    press(section, window, cx);
                    wrong.extend(out_of_reach(section, window, cx));
                }
            }
        }
        go("thread", window, cx);
        click("details", window, cx);
        wrong.extend(out_of_reach("details", window, cx));
        click("delete", window, cx);
        assert!(shows("Delete thread", window, cx));
        wrong.extend(out_of_reach("a question", window, cx));
        press("Cancel", window, cx);
        assert!(!shows("Delete thread", window, cx));
        cx.update(|cx| nav::go(Route::Threads, cx));
        draw(window, cx);
        press_first("more", window, cx);
        wrong.extend(out_of_reach("a menu", window, cx));
        back(window, cx);
        go("fleet", window, cx);
        click("add-machine", window, cx);
        wrong.extend(out_of_reach("add a machine", window, cx));
        click("by-hand", window, cx);
        wrong.extend(out_of_reach("type an address", window, cx));
        back(window, cx);
    }
    wrong.dedup();
    assert!(wrong.is_empty(), "{}:\n{}", wrong.len(), wrong.join("\n"));
}

fn can_answer(window: AnyWindowHandle, cx: &mut TestAppContext) -> bool {
    let answers = ["allow", "always-allow", "deny", "deny-with-reason"];
    let mut seen = [false; 4];
    for _ in 0..50 {
        cx.update_window(window, |_, window, cx| {
            let below = window.find("composer").bounds().top();
            let card = window.find("request").bounds();
            let details = window.find("request-details").bounds();
            assert!(card.bottom() <= below);
            assert!(card.top() >= window.find("about").bounds().bottom());
            let mut step = px(90.);
            for (id, seen) in answers.iter().zip(&mut seen) {
                let button = window.find(*id);
                let answer = button.bounds();
                let viewport = if button.path().contains(&"request-details".into()) {
                    details
                } else {
                    card
                };
                *seen |= button.visible()
                    && answer.top() >= viewport.top()
                    && answer.bottom() <= viewport.bottom()
                    && answer.left() >= viewport.left()
                    && answer.right() <= viewport.right()
                    && answer.size.height >= FINGER;
                if !*seen && answer.top() > viewport.top() {
                    step = step.min(answer.top() - viewport.top());
                }
            }
            let down = ScrollDelta::Pixels(point(px(0.), -step));
            window.scroll("request", down, cx);
        })
        .unwrap();
        if seen.iter().all(|seen| *seen) {
            return true;
        }
        draw(window, cx);
    }
    false
}

#[gpui_kit::test]
async fn a_short_hint_still_names_the_recipient_to_a_screen_reader(cx: &mut TestAppContext) {
    let window = open(cx).await;
    cx.simulate_window_resize(window, size(px(320.), px(640.)));
    cx.update(|cx| {
        cx.global_mut::<Touch>().text_scale = 2.;
        theme::set_text_size(TextSize::Largest, cx);
    });
    go("thread", window, cx);
    draw(window, cx);
    cx.update_window(window, |_, window, cx| {
        let Route::Thread(thread) = nav::current(cx) else {
            panic!("not a thread")
        };
        let fleet = cx.fleet();
        let agent = fleet.agent(fleet.thread(thread).unwrap().lead).unwrap();
        let input = window.find_all_by_role(Role::MultilineTextInput).remove(0);
        let label = input.label().unwrap();
        assert!(label.contains(&agent.persona.name));
        assert!(input.placeholder().unwrap().len() < label.len());
    })
    .unwrap();
    assert!(can_answer(window, cx));
}

#[gpui_kit::test]
async fn every_phone_has_room_to_choose_stop_send_and_leave(cx: &mut TestAppContext) {
    let window = open(cx).await;
    let mut wrong = Vec::new();
    let mut plans = Vec::new();
    for width in [320., 340., 360., 393., 411., 480.] {
        cx.simulate_window_resize(window, size(px(width), px(800.)));
        for (text, scale) in [
            (TextSize::Small, 0.85),
            (TextSize::Normal, 1.),
            (TextSize::Largest, 1.),
            (TextSize::Largest, 1.3),
            (TextSize::Largest, 2.),
        ] {
            cx.update(|cx| {
                cx.global_mut::<Touch>().text_scale = scale;
                theme::set_text_size(text, cx);
            });
            cx.update(|cx| nav::go(Route::Threads, cx));
            draw(window, cx);
            let mut tabs = pressable(window, cx);
            tabs.retain(|e| e.path().contains(&"tabs".into()));
            let shown = tabs.iter().filter(|e| e.bounds().right() <= px(width));
            if shown.count() != 4 {
                wrong.push(format!("the tabs at {width}, {text:?} x {scale}"));
            }
            for page in ["thread", "busy", "lanes", "team", "pipeline", "solo"] {
                go(page, window, cx);
                if page == "thread" && !can_answer(window, cx) {
                    wrong.push(format!("no answer at {width}, {text:?} x {scale}"));
                }
                let at = format!("{page} at {width}, {text:?} x {scale}");
                let field = cx
                    .update_window(window, |_, window, _| window.find("composer").bounds())
                    .unwrap();
                let mut row = pressable(window, cx);
                row.retain(|e| e.path().contains(&"toolbar".into()));
                let named = |part: &str| {
                    let mut row = row.iter().filter_map(|e| Some((e.label()?, e.bounds())));
                    row.find(|(label, _)| label.contains(part)).map(|(_, b)| b)
                };
                let model = row.iter().find(|e| e.path().contains(&"spec".into()));
                if named("Send").is_none() || model.is_none_or(|m| m.bounds().size.width < px(80.))
                {
                    wrong.push(format!("{at}: no room for Send or the model"));
                }
                if page == "busy" && (named("Interrupt").is_none() || named("To ").is_none()) {
                    wrong.push(format!("{at}: no way to stop or to choose who hears it"));
                }
                let plan = cx
                    .update_window(window, |_, window, _| window.find_all("plan-limits"))
                    .unwrap();
                if !plan.is_empty() {
                    plans.push((page, width as u32, text, scale));
                }
                let all: Vec<_> = row.iter().chain(&plan).map(|e| e.bounds()).collect();
                for (i, area) in all.iter().enumerate() {
                    let small = area.size.width < FINGER || area.size.height < FINGER;
                    let overlaps = all[..i].iter().any(|other| area.intersects(other));
                    if small
                        || overlaps
                        || area.left() < field.left()
                        || area.right() > field.right() - px(10.)
                        || area.top() < field.top()
                        || area.bottom() > field.bottom()
                    {
                        wrong.push(format!("{at}: {area:?} in {field:?}"));
                    }
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{}:\n{}", wrong.len(), wrong.join("\n"));
    assert!(plans.contains(&("busy", 480, TextSize::Normal, 1.)));
    assert!(!plans.contains(&("busy", 320, TextSize::Largest, 2.)));
}

fn activate(window: AnyWindowHandle, cx: &mut TestAppContext) {
    cx.update_window(window, |_, window, _| window.activate_window())
        .unwrap();
    draw(window, cx);
}

fn leave_for(seconds: u64, window: AnyWindowHandle, cx: &mut TestAppContext) {
    VisualTestContext::from_window(window, cx).deactivate_window();
    cx.run_until_parked();
    cx.executor().advance_clock(Duration::from_secs(seconds));
    draw(window, cx);
}

async fn saved_page(cx: &mut TestAppContext) -> String {
    let Route::Thread(thread) = now(cx) else {
        panic!("not a thread")
    };
    let read = Request::ReadPage {
        thread,
        revision: None,
    };
    let response = cx
        .update(|cx| cx.call(DaemonId::LOCAL, read))
        .await
        .unwrap();
    let Response::Page { page } = response else {
        panic!("not a page")
    };
    page.markdown
}

#[gpui_kit::test]
async fn a_long_absence_in_the_file_picker_keeps_the_picture_and_its_copy(cx: &mut TestAppContext) {
    let window = open(cx).await;
    activate(window, cx);
    go("solo", window, cx);
    click("view-page", window, cx);
    click("page-end", window, cx);
    click("insert", window, cx);
    press("Picture", window, cx);
    leave_for(25, window, cx);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("two.gif");
    let gif =
        b"GIF89a\x02\0\x01\0\x80\0\0\xff\0\0\0\0\xff,\0\0\0\0\x02\0\x01\0\0\x02\x02\x44\x0a\0;";
    std::fs::write(&path, gif).unwrap();
    cx.simulate_path_prompt_response(|_| Some(vec![path]));
    activate(window, cx);
    assert!(sees("thread-page", window, cx));
    cx.executor().advance_clock(Duration::from_secs(2));
    draw(window, cx);
    assert!(sees("picture", window, cx));
    let saved = saved_page(cx).await;
    assert!(saved.contains("![two.gif](hush-media:"), "{saved}");
    click("save-file", window, cx);
    leave_for(25, window, cx);
    let copy = dir.path().join("copy.gif");
    cx.simulate_new_path_selection(|_| Some(copy.clone()));
    activate(window, cx);
    assert!(sees("picture", window, cx));
    assert_eq!(std::fs::read(copy).unwrap(), gif);
    assert_eq!(saved_page(cx).await, saved);
}

fn notification_count(window: AnyWindowHandle, cx: &mut TestAppContext) -> usize {
    cx.update_window(window, |_, window, cx| window.notifications(cx).len())
        .unwrap()
}

#[gpui_kit::test]
async fn a_hidden_replacement_reports_the_disconnect_once(cx: &mut TestAppContext) {
    let window = open(cx).await;
    let (daemon, thread) = cx.update(|cx| {
        let fleet = cx.fleet();
        let away = fleet
            .threads()
            .find(|t| t.daemon != DaemonId::LOCAL)
            .unwrap();
        (away.daemon, away.id)
    });
    let save = Request::SavePage {
        thread,
        base: 0,
        markdown: "![Old](https://example.com/old.png)".into(),
        agent: None,
    };
    cx.update(|cx| cx.call(daemon, save)).await.unwrap();
    cx.update(|cx| nav::go(Route::Thread(thread), cx));
    draw(window, cx);
    click("view-page", window, cx);
    click("replace", window, cx);
    go("busy", window, cx);
    demo::heard();
    let _disconnect = cx.update(|cx| {
        cx.subscribe(&cx.daemons(), move |_, _: &Changed, cx| {
            if demo::heard()
                .iter()
                .any(|r| matches!(r, Request::StartPageUpload { .. }))
            {
                cx.daemons().update(cx, |d, cx| d.forget(daemon, cx));
            }
        })
    });
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("new.txt");
    std::fs::write(&file, b"new").unwrap();
    cx.simulate_path_prompt_response(|_| Some(vec![file]));
    draw(window, cx);
    assert_eq!(notification_count(window, cx), 1);
}

#[gpui_kit::test]
async fn a_repeated_failure_is_new_but_cancelling_a_picker_is_not(cx: &mut TestAppContext) {
    let window = open(cx).await;
    go("solo", window, cx);
    let Route::Thread(thread) = now(cx) else {
        unreachable!()
    };
    let save = Request::SavePage {
        thread,
        base: 0,
        markdown: "![Original](https://example.com/old.png)".into(),
        agent: None,
    };
    cx.update(|cx| cx.call(DaemonId::LOCAL, save))
        .await
        .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("missing.png");
    for choose in [false, true] {
        go("solo", window, cx);
        click("view-page", window, cx);
        click("replace", window, cx);
        cx.simulate_path_prompt_response(|_| Some(vec![missing.clone()]));
        draw(window, cx);
        assert!(sees("problem", window, cx));
        assert_eq!(notification_count(window, cx), 0);
        click("replace", window, cx);
        go("busy", window, cx);
        cx.simulate_path_prompt_response(|_| choose.then(|| vec![missing.clone()]));
        draw(window, cx);
        assert_eq!(notification_count(window, cx), usize::from(choose));
    }
}

#[gpui_kit::test]
async fn a_hidden_batch_reports_failed_additions_once(cx: &mut TestAppContext) {
    let window = open(cx).await;
    go("solo", window, cx);
    click("view-page", window, cx);
    click("page-end", window, cx);
    click("insert", window, cx);
    press("File", window, cx);
    go("busy", window, cx);
    let dir = tempfile::tempdir().unwrap();
    let files = ["one.txt", "two.txt"].map(|name| dir.path().join(name));
    cx.simulate_path_prompt_response(|_| Some(files.to_vec()));
    draw(window, cx);
    assert_eq!(notification_count(window, cx), 1);
    go("solo", window, cx);
    assert!(sees("transcript", window, cx));
}

#[gpui_kit::test]
async fn file_transfers_follow_their_page_across_phone_navigation(cx: &mut TestAppContext) {
    let window = open(cx).await;
    activate(window, cx);
    go("solo", window, cx);
    let home = now(cx);
    click("view-page", window, cx);
    click("page-end", window, cx);
    cx.update_window(window, |_, window, cx| window.input("My draft", cx))
        .unwrap();
    draw(window, cx);
    click("insert", window, cx);
    press("File", window, cx);
    go("busy", window, cx);
    let other = now(cx);
    go("solo", window, cx);
    assert!(sees("thread-page", window, cx));
    go("busy", window, cx);
    let dir = tempfile::tempdir().unwrap();
    let first = dir.path().join("old.txt");
    std::fs::write(&first, b"first").unwrap();
    cx.simulate_path_prompt_response(|_| Some(vec![first]));
    draw(window, cx);
    assert_eq!(now(cx), other);
    assert_eq!(notification_count(window, cx), 0);
    go("solo", window, cx);
    assert!(sees("transcript", window, cx));
    let saved = saved_page(cx).await;
    assert!(
        saved.contains("My draft") && saved.contains("[old.txt](hush-media:"),
        "{saved}"
    );
    click("view-page", window, cx);
    click("replace", window, cx);
    click("view-chat", window, cx);
    leave_for(25, window, cx);
    assert!(sees("transcript", window, cx));
    activate(window, cx);
    click("view-page", window, cx);
    go("busy", window, cx);
    go("solo", window, cx);
    assert!(sees("thread-page", window, cx));
    let second = dir.path().join("new.txt");
    std::fs::write(&second, vec![42; hush_protocol::page::CHUNK_BYTES + 1]).unwrap();
    demo::heard();
    let _switch = cx.update(|cx| {
        cx.subscribe(&cx.daemons(), move |_, _: &Changed, cx| {
            if demo::heard()
                .iter()
                .any(|r| matches!(r, Request::StartPageUpload { .. }))
            {
                assert_eq!(nav::current(cx), home);
                nav::go(other, cx);
            }
        })
    });
    cx.simulate_path_prompt_response(|_| Some(vec![second]));
    draw(window, cx);
    assert_eq!(now(cx), other);
    assert_eq!(notification_count(window, cx), 0);
    go("solo", window, cx);
    assert!(sees("transcript", window, cx));
    let saved = saved_page(cx).await;
    assert!(
        saved.contains("My draft")
            && saved.contains("[new.txt](hush-media:")
            && !saved.contains("old.txt"),
        "{saved}"
    );
}

#[gpui_kit::test]
async fn cancelling_or_removing_a_replacement_releases_the_page(cx: &mut TestAppContext) {
    let window = open(cx).await;
    go("solo", window, cx);
    let Route::Thread(thread) = now(cx) else {
        panic!("not a thread")
    };
    let original = "![Remote](https://example.com/old.png)";
    let save = Request::SavePage {
        thread,
        base: 0,
        markdown: original.into(),
        agent: None,
    };
    cx.update(|cx| cx.call(DaemonId::LOCAL, save))
        .await
        .unwrap();
    click("view-page", window, cx);
    click("replace", window, cx);
    go("busy", window, cx);
    cx.simulate_path_prompt_response(|_| None);
    draw(window, cx);
    assert_eq!(notification_count(window, cx), 0);
    go("solo", window, cx);
    assert!(sees("transcript", window, cx));
    assert_eq!(saved_page(cx).await, original);
    click("view-page", window, cx);
    click("replace", window, cx);
    click("remove", window, cx);
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("late.txt");
    std::fs::write(&file, b"late").unwrap();
    cx.simulate_path_prompt_response(|_| Some(vec![file]));
    draw(window, cx);
    cx.executor().advance_clock(Duration::from_secs(2));
    draw(window, cx);
    assert!(saved_page(cx).await.trim().is_empty());
    assert!(!sees("media", window, cx));
}

#[gpui_kit::test]
async fn a_long_absence_preserves_the_map_but_not_an_inactive_chat(cx: &mut TestAppContext) {
    let window = open(cx).await;
    activate(window, cx);
    go("solo", window, cx);
    let Route::Thread(thread) = now(cx) else {
        panic!("not a thread")
    };
    let lead = cx.update(|cx| cx.fleet().thread(thread).unwrap().lead);
    let card = ElementId::Uuid(lead.as_uuid());
    click("view-map", window, cx);
    click(card.clone(), window, cx);
    leave_for(25, window, cx);
    activate(window, cx);
    assert!(sees("map", window, cx));
    cx.update_window(window, |_, window, _| {
        assert_eq!(window.find(card).selected(), Some(true))
    })
    .unwrap();
    click("view-chat", window, cx);
    leave_for(19, window, cx);
    assert!(sees("transcript", window, cx));
    cx.executor().advance_clock(Duration::from_secs(2));
    draw(window, cx);
    assert!(!sees("transcript", window, cx));
    activate(window, cx);
    assert!(sees("transcript", window, cx));
}

#[gpui_kit::test]
async fn thread_views_go_back_through_chat(cx: &mut TestAppContext) {
    let window = open(cx).await;
    go("busy", window, cx);
    let thread = now(cx);
    assert!(sees("agents", window, cx));
    click("view-map", window, cx);
    assert!(sees("map", window, cx));
    assert!(!sees("agents", window, cx));
    click("details", window, cx);
    assert!(!sees("views", window, cx));
    back(window, cx);
    assert!(sees("map", window, cx));
    click("back", window, cx);
    assert!(sees("transcript", window, cx));
    click("view-page", window, cx);
    assert!(sees("thread-page", window, cx));
    assert!(!sees("agents", window, cx));
    click("page-more", window, cx);
    assert!(sees("page-popup", window, cx));
    back(window, cx);
    assert!(!sees("page-popup", window, cx));
    assert!(sees("thread-page", window, cx));
    back(window, cx);
    assert!(sees("agents", window, cx));
    assert_eq!(now(cx), thread);
    back(window, cx);
    assert_eq!(now(cx), Route::Threads);
}

#[gpui_kit::test]
async fn thread_views_dismiss_typing_without_losing_page_edits(cx: &mut TestAppContext) {
    let window = open(cx).await;
    go("solo", window, cx);
    click("view-page", window, cx);
    click("page-end", window, cx);
    cx.update_window(window, |_, window, cx| window.input("A draft", cx))
        .unwrap();
    draw(window, cx);
    cx.update_window(window, |_, window, cx| {
        assert!(window.has_focused_input(cx));
        window.press("alt-2", cx);
    })
    .unwrap();
    draw(window, cx);
    assert!(sees("map", window, cx));
    cx.update_window(window, |_, window, cx| {
        assert!(!window.has_focused_input(cx))
    })
    .unwrap();
    click("view-page", window, cx);
    click("page-end", window, cx);
    cx.update_window(window, |_, window, cx| window.input("Another line", cx))
        .unwrap();
    draw(window, cx);
    cx.update_window(window, |_, window, cx| window.press("secondary-s", cx))
        .unwrap();
    draw(window, cx);
    assert_eq!(saved_page(cx).await, "A draft\n\nAnother line");
}

#[gpui_kit::test]
async fn thread_views_yield_to_message_and_approval_links(cx: &mut TestAppContext) {
    let window = open(cx).await;
    go("thread", window, cx);
    let Route::Thread(thread) = now(cx) else {
        panic!("not a thread")
    };
    let (message, request) = cx.update(|cx| {
        let fleet = cx.fleet();
        let message = fleet.transcript(thread).unwrap().items[0].id;
        let request = fleet.thread_requests(thread).next().unwrap().id;
        (message, request)
    });
    click("view-map", window, cx);
    click("details", window, cx);
    cx.update(|cx| nav::go_to(thread, nav::Spot::Item(message), cx));
    draw(window, cx);
    assert!(sees(
        (ElementId::from("message"), message.to_string()),
        window,
        cx
    ));
    click("view-page", window, cx);
    assert!(sees("thread-page", window, cx));
    activate(window, cx);
    leave_for(25, window, cx);
    cx.update(|cx| nav::go_to(thread, nav::Spot::Request(request), cx));
    activate(window, cx);
    assert!(sees("transcript", window, cx));
    assert!(sees("request", window, cx));
    back(window, cx);
    assert_eq!(now(cx), Route::Threads);
}

#[gpui_kit::test]
async fn back_leads_out_one_step_at_a_time(cx: &mut TestAppContext) {
    let window = open(cx).await;
    let running = |cx: &mut TestAppContext| {
        cx.update(|cx| {
            let fleet = cx.fleet();
            fleet
                .threads()
                .filter(|thread| {
                    fleet
                        .thread_agents(thread.id)
                        .any(|agent| agent.status.is_active())
                })
                .count()
        })
    };
    let before = running(cx);
    assert!(before > 0);
    go("busy", window, cx);
    let thread = now(cx);
    let popup = |cx: &mut TestAppContext| {
        cx.update(|cx| gpui_kit::base::GlobalState::is_in_deferred_context(cx))
    };
    for control in ["target", "spec"] {
        press_where(control, window, cx, |e| {
            e.role() == Some(Role::Button) && e.path().contains(&control.into())
        });
        assert!(popup(cx), "{control} did not open");
        back(window, cx);
        assert_eq!(now(cx), thread);
        assert!(!popup(cx), "{control} stayed open");
        assert_eq!(running(cx), before);
    }
    click("details", window, cx);
    assert!(sees("delete", window, cx));
    back(window, cx);
    assert!(!sees("delete", window, cx));
    assert_eq!(now(cx), thread);
    let prompt = |e: &ElementSnapshot| e.role() == Some(Role::MultilineTextInput);
    press_where("composer", window, cx, prompt);
    back(window, cx);
    assert_eq!(now(cx), Route::Threads);
    assert_eq!(running(cx), before);

    press("Fleet", window, cx);
    click("add-machine", window, cx);
    back(window, cx);
    assert_eq!(now(cx), Route::Fleet);
    assert!(!sees("by-hand", window, cx));
    back(window, cx);
    assert_eq!(now(cx), Route::Threads);
}

#[gpui_kit::test]
async fn stopping_an_agent_leaves_the_keyboard_closed(cx: &mut TestAppContext) {
    let window = open(cx).await;
    let focus = |cx: &mut TestAppContext| {
        cx.update_window(window, |_, window, cx| window.focused(cx))
            .unwrap()
    };
    go("busy", window, cx);
    press("Interrupt", window, cx);
    let after = focus(cx);
    press_where("composer", window, cx, |e| {
        e.role() == Some(Role::MultilineTextInput)
    });
    assert!(focus(cx).is_some());
    assert!(after != focus(cx));
}

#[gpui_kit::test]
async fn a_thread_is_deleted_only_after_a_yes(cx: &mut TestAppContext) {
    let window = open(cx).await;
    go("thread", window, cx);
    let Route::Thread(thread) = now(cx) else {
        panic!("not a thread")
    };
    let there = |cx: &mut TestAppContext| cx.update(|cx| cx.fleet().thread(thread).is_some());
    click("details", window, cx);
    click("delete", window, cx);
    back(window, cx);
    assert!(there(cx));
    click("delete", window, cx);
    press("Delete thread", window, cx);
    assert!(!there(cx));
}

#[gpui_kit::test]
async fn threads_that_wait_for_the_user_come_first(cx: &mut TestAppContext) {
    let window = open(cx).await;
    let waiting = cx.update(|cx| {
        let fleet = cx.fleet();
        let waits = |thread| fleet.thread_requests(thread).next().is_some();
        let threads = fleet.threads().filter(|t| !t.archived && waits(t.id));
        threads.map(|t| t.title.clone()).collect::<Vec<_>>()
    });
    assert!(waiting.len() > 1);
    let first = cx.update_window(window, |_, window, _| {
        let mut rows = window.elements();
        rows.retain(|e| {
            let id = e.path().last().map(ToString::to_string);
            e.visible() && id.is_some_and(|id| id.starts_with("thread-"))
        });
        rows.sort_by(|a, b| a.bounds().top().partial_cmp(&b.bounds().top()).unwrap());
        rows.into_iter()
            .filter_map(|row| row.label().map(|l| l.to_string()))
            .collect::<Vec<_>>()
    });
    let first = first.unwrap();
    for title in &waiting {
        let at = first
            .iter()
            .position(|label| label.contains(title.as_str()));
        assert!(
            at.is_some_and(|at| at < waiting.len()),
            "{title}: {first:#?}"
        );
    }
}
