//! The window: one page at a time, with tabs below the four that everything starts from.
//! What is on the pages comes from `hush-app`, which makes room for fingers by itself.

mod thread;
mod welcome;

use gpui_kit::{
    assets::IconName,
    component::{ActiveTheme as _, Icon, StyledExt as _, WindowExt as _, h_flex, v_flex},
    prelude::*,
    *,
};
use hush_app::{
    fleet::{self, FleetExt as _, Topic},
    nav::{self, Route},
    shell::{cached, page::Page},
    sidebar::Sidebar,
    theme::ActiveHush as _,
    toast,
    ui::ForFingers as _,
};
use std::time::Duration;
use thread::ThreadScreen;

const TABS: [(Route, &str, IconName); 4] = [
    (Route::Threads, "Threads", IconName::MessageSquare),
    (Route::Fleet, "Fleet", IconName::Cpu),
    (Route::Usage, "Usage", IconName::Gauge),
    (Route::Settings, "Settings", IconName::Settings),
];

/// Someone who only looked something up elsewhere comes back to the page as it was.
/// After this long nobody looks, and daemons need not send what it shows.
const AWAY: Duration = Duration::from_secs(20);

/// Android has no bar of its own that is as high as this.
const KEYBOARD: Pixels = px(120.);

pub struct Phone {
    /// The list of threads. It stays, for its place and its search.
    threads: Entity<Sidebar>,
    /// Anything else. `None` while the list is on screen or nobody looks.
    page: Option<Shown>,
    focus: FocusHandle,
    /// The keyboard covers the lower part.
    typing: bool,
    leaving: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

struct Shown {
    route: Route,
    view: AnyView,
    thread: Option<Entity<ThreadScreen>>,
}

impl Phone {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        // What was open yesterday is no place to start on a phone.
        nav::replace(Route::Threads, cx);
        let handle = window.window_handle();
        let this = cx.weak_entity();
        let _subscriptions = vec![
            cx.observe_in(&nav::navigator(cx), window, |this, _, window, cx| {
                this.show(window, cx);
            }),
            cx.observe_in(&toast::toasts(cx), window, |_, toasts, window, cx| {
                for toast in toasts.update(cx, |toasts, _| toasts.take()) {
                    window.push_notification(toast, cx);
                }
            }),
            fleet::on_change([Topic::Status, Topic::Machines], cx, |_, _, cx| cx.notify()),
            cx.observe_window_activation(window, |this, window, cx| {
                match window.is_window_active() {
                    true => this.come_back(window, cx),
                    false => this.leave(window, cx),
                }
            }),
            // Android's Back arrives as Escape. It is looked at before anything else,
            // because Escape in the composer interrupts the agent.
            cx.intercept_keystrokes(move |event, window, cx| {
                if event.keystroke.key != "escape" || window.window_handle() != handle {
                    return;
                }
                let done = this.update(cx, |this, cx| this.back(window, cx));
                if done.unwrap_or(false) {
                    cx.stop_propagation();
                }
            }),
        ];
        Self {
            threads: cx.new(|cx| Sidebar::new(window, cx)),
            page: None,
            focus: cx.focus_handle(),
            typing: false,
            leaving: None,
            _subscriptions,
        }
    }

    /// Follow the navigator.
    fn show(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let route = nav::current(cx);
        if self.page.as_ref().map(|page| page.route) != Some(route) {
            // Takes the focus from the last page, and the keyboard with it.
            self.focus.focus(window, cx);
            self.page = match route {
                Route::Threads | Route::Config => None,
                Route::Thread(id) => {
                    let page = Page::new(route, window, cx);
                    let view = cx.new(|cx| ThreadScreen::new(id, page, window, cx));
                    Some(Shown {
                        route,
                        view: view.clone().into(),
                        thread: Some(view),
                    })
                }
                _ => Some(Shown {
                    route,
                    view: Page::new(route, window, cx).main,
                    thread: None,
                }),
            };
            cx.notify();
        }
        if let Some(thread) = self.page.as_ref().and_then(|page| page.thread.clone()) {
            thread.update(cx, |thread, cx| thread.show_spot(cx));
        }
    }

    fn come_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.leaving = None;
        cx.daemons().read(cx).wake();
        self.show(window, cx);
    }

    fn leave(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.leaving = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(AWAY).await;
            let _ = this.update(cx, |this, cx| {
                this.page = None;
                cx.notify();
            });
        }));
    }

    /// One step back. `false` if whatever is open does that itself or there is nowhere to
    /// go: then Android closes the app.
    fn back(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.typing {
            // Android puts the keyboard away and still sends this.
            self.focus.focus(window, cx);
            return true;
        }
        let menu = |context: &KeyContext| {
            context.contains("PopupMenu") || context.contains("PopoverContent")
        };
        let open = window.context_stack().iter().any(menu);
        if open || window.has_active_dialog(cx) || window.has_active_sheet(cx) {
            return false;
        }
        if let Some(thread) = self.page.as_ref().and_then(|page| page.thread.clone())
            && thread.update(cx, |thread, cx| thread.back(cx))
        {
            return true;
        }
        go_back(cx)
    }

    fn tabs(&self, cx: &App) -> impl IntoElement + use<> {
        let now = nav::current(cx);
        let waiting = self.threads.read(cx).waiting();
        let (strong, quiet) = (cx.theme().primary, cx.theme().muted_foreground);
        // All four fit the narrowest phone, however large its text is.
        let label_size = (cx.theme().font_size * 0.75).min(px(17.));
        let tab = |(route, label, icon): (Route, &'static str, IconName)| {
            let color = if route == now { strong } else { quiet };
            let dot = (route == Route::Threads && waiting > 0).then(|| {
                let dot = div().absolute().top(px(-2.)).right(px(-5.)).size(px(8.));
                dot.rounded_full().bg(cx.hush().waiting)
            });
            v_flex()
                .id(label)
                .test_support()
                .role(Role::Tab)
                .aria_label(match (route, waiting) {
                    (Route::Threads, 1) => format!("{label}, 1 needs you"),
                    (Route::Threads, 2..) => format!("{label}, {waiting} need you"),
                    _ => label.into(),
                })
                .aria_selected(route == now)
                .flex_1()
                .min_w_0()
                .h(px(56.))
                .items_center()
                .justify_center()
                .gap(px(3.))
                .text_size(label_size)
                .text_color(color)
                .child(
                    div()
                        .relative()
                        .child(Icon::new(icon).size(px(20.)))
                        .children(dot),
                )
                .child(label)
                .on_click(move |_, _, cx| nav::replace(route, cx))
        };
        h_flex()
            .id("tabs")
            .role(Role::TabList)
            .flex_none()
            .w_full()
            .border_t_1()
            .border_color(cx.hush().hairline)
            .children(TABS.map(tab))
    }
}

/// `false` if this is where everything starts.
fn go_back(cx: &mut App) -> bool {
    let (back, _) = nav::history(cx);
    match nav::current(cx) {
        _ if back => nav::back(cx),
        Route::Threads => return false,
        _ => nav::replace(Route::Threads, cx),
    }
    true
}

/// The top of a page that is not on a tab: the way back, what it is, what can be done.
fn bar(
    title: impl IntoElement,
    back: impl Fn(&mut Window, &mut App) + 'static,
    actions: impl IntoIterator<Item = AnyElement>,
    cx: &App,
) -> Div {
    use gpui_kit::component::button::{Button, ButtonVariants as _};
    h_flex()
        .flex_none()
        .w_full()
        .min_h(px(56.))
        .px_1()
        .border_b_1()
        .border_color(cx.hush().hairline)
        .child(
            Button::new("back")
                .ghost()
                .icon(IconName::ArrowLeft)
                .for_fingers(cx)
                .accessibility_label("Back")
                .on_click(move |_, window, cx| back(window, cx)),
        )
        .child(div().flex_1().min_w_0().child(title))
        .children(actions)
}

impl Render for Phone {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let route = nav::current(cx);
        let on_tab = TABS.iter().any(|(tab, ..)| *tab == route);
        let alone = cx.daemons().read(cx).list().is_empty();
        let page = match &self.page {
            _ if alone && route == Route::Threads => welcome::welcome(cx).into_any_element(),
            // It caches its own parts, which a cache around them would redraw.
            Some(page) if page.thread.is_some() => page.view.clone().into_any_element(),
            Some(page) => cached(page.view.clone(), window),
            None if route == Route::Threads => cached(self.threads.clone(), window),
            None => div().into_any_element(),
        };
        let new_thread = matches!(route, Route::NewThread | Route::NewThreadIn(_));
        let safe = window.insets().effective();
        let typing = safe.bottom > KEYBOARD;
        if std::mem::replace(&mut self.typing, typing) && !typing {
            // The keyboard comes only when a field gets the focus, so one that the user
            // put away needs the field to lose it.
            cx.defer_in(window, |this, window, cx| {
                if window.has_focused_input(cx) {
                    this.focus.focus(window, cx);
                }
            });
        }
        let theme = cx.theme();
        v_flex()
            .key_context("Phone")
            .track_focus(&self.focus)
            .size_full()
            .pt(safe.top)
            .pr(safe.right)
            .pb(safe.bottom)
            .pl(safe.left)
            .text_sm()
            // The list has the colour of a sidebar, and so has what is around it.
            .bg(match route {
                Route::Threads => theme.sidebar,
                _ => theme.background,
            })
            .text_color(theme.foreground)
            .when(new_thread, |this| {
                let title = div().font_semibold().child("New thread");
                this.child(bar(
                    title,
                    |_, cx| {
                        go_back(cx);
                    },
                    [],
                    cx,
                ))
            })
            .child(div().flex_1().min_h_0().w_full().child(page))
            .when(on_tab && !typing, |this| this.child(self.tabs(cx)))
    }
}
