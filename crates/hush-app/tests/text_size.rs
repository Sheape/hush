//! The text has its size from the first frame on.

use gpui_kit::{
    AnyWindowHandle, AppContext as _, BorrowAppContext as _, Context, Empty, IntoElement, Pixels,
    Render, TestAppContext, Window, WindowOptions,
    component::{ActiveTheme as _, ThemeRegistry},
    px,
    test::TestWindowExt as _,
};
use hush_app::{
    prefs::Prefs,
    theme::{self, Appearance, TextSize},
    ui::Touch,
};
use std::{cell::RefCell, rc::Rc};

type Seen = Rc<RefCell<Vec<Pixels>>>;

struct Watch(Seen);

impl Render for Watch {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        self.0.borrow_mut().push(window.rem_size());
        Empty
    }
}

async fn start(
    saved: &str,
    touch: Option<f32>,
    cx: &mut TestAppContext,
) -> (AnyWindowHandle, Seen) {
    let home = tempfile::tempdir().unwrap();
    let file = home.path().join("app.json");
    std::fs::write(&file, saved).unwrap();
    let seen = Seen::default();
    let opened = cx.update(|cx| {
        if let Some(text_scale) = touch {
            cx.set_global(Touch {
                open_url: Rc::new(|_| {}),
                text_scale,
                notifications: Rc::new(|_| Empty.into_any_element()),
            });
        }
        hush_app::init(Prefs::load(file.clone()), cx);
        let watch = Watch(seen.clone());
        gpui_kit::open_window(WindowOptions::default(), cx, |_, cx| cx.new(|_| watch))
    });
    let window = opened.await.expect("the window opens").0;
    draw(window, cx);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), saved);
    (window, seen)
}

fn draw(window: AnyWindowHandle, cx: &mut TestAppContext) {
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| window.render_frame(cx))
        .unwrap();
    cx.run_until_parked();
}

fn near(a: Pixels, b: f32) -> bool {
    (a - px(b)).abs() < px(0.01)
}

async fn opens_at(saved: &str, touch: Option<f32>, expected: f32, cx: &mut TestAppContext) {
    let (_, seen) = start(saved, touch, cx).await;
    let seen = seen.borrow();
    assert!(!seen.is_empty());
    assert!(
        seen.iter().all(|size| near(*size, expected)),
        "{saved} {touch:?}: {seen:?}, not {expected}"
    );
}

#[gpui_kit::test]
async fn a_desktop_opens_at_the_usual_size(cx: &mut TestAppContext) {
    opens_at("{}", None, 16., cx).await;
}

#[gpui_kit::test]
async fn a_desktop_opens_at_the_saved_size(cx: &mut TestAppContext) {
    opens_at(r#"{"text_size":"largest"}"#, None, 20., cx).await;
}

#[gpui_kit::test]
async fn a_light_desktop_opens_at_the_saved_size(cx: &mut TestAppContext) {
    let saved = r#"{"appearance":"light","text_size":"small"}"#;
    opens_at(saved, None, 16. * 0.92, cx).await;
}

#[gpui_kit::test]
async fn a_phone_opens_at_the_size_its_system_asks_for(cx: &mut TestAppContext) {
    opens_at("{}", Some(1.3), 16. * 1.08 * 1.3, cx).await;
}

#[gpui_kit::test]
async fn a_phone_adds_the_saved_size_to_its_systems(cx: &mut TestAppContext) {
    let saved = r#"{"text_size":"large"}"#;
    opens_at(saved, Some(2.), 16. * 1.08 * 2. * 1.1, cx).await;
}

#[gpui_kit::test]
async fn the_size_outlives_a_reload_and_a_change_of_appearance(cx: &mut TestAppContext) {
    let (window, _) = start(r#"{"text_size":"largest"}"#, None, cx).await;
    let check = |expected: f32, dark: bool, cx: &mut TestAppContext| {
        draw(window, cx);
        cx.update(|cx| {
            let theme = cx.theme();
            assert!(near(theme.font_size, expected), "{:?}", theme.font_size);
            assert_eq!(theme.is_dark(), dark);
        });
    };
    cx.update(|cx| cx.update_global(|_: &mut ThemeRegistry, _| ()));
    check(20., true, cx);
    cx.update(|cx| theme::set(Appearance::Light, cx));
    check(20., false, cx);
    cx.update(|cx| theme::set_text_size(TextSize::Normal, cx));
    check(16., false, cx);
    cx.update(|cx| cx.update_global(|_: &mut ThemeRegistry, _| ()));
    check(16., false, cx);
}
