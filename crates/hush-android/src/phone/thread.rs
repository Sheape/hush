//! A thread, and on a second page all that stands around it on a large screen.

use super::{Phone, bar};
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, StyledExt as _, WindowExt as _,
        button::{Button, ButtonVariants as _},
        v_flex,
    },
    prelude::*,
    *,
};
use hush_app::{
    fleet::{self, FleetExt as _, Topic},
    shell::{cached, page::Page},
    sidebar::{archive_thread, delete_thread, is_large_text},
    theme::ActiveHush as _,
    thread::{Header, StopEverything, ThreadView},
    ui::ForFingers as _,
};
use hush_core::ids::ThreadId;

pub struct ThreadScreen {
    thread: ThreadId,
    page: Page,
    phone: WeakEntity<Phone>,
    /// The title, the links and the mode, for the second page.
    header: Entity<Header>,
    details: bool,
    _subscriptions: [Subscription; 1],
}

impl ThreadScreen {
    pub fn new(
        thread: ThreadId,
        page: Page,
        phone: WeakEntity<Phone>,
        cx: &mut Context<Self>,
    ) -> Self {
        let focused = page.focused.clone().expect("a thread's page");
        Self {
            thread,
            header: cx.new(|cx| Header::details(thread, focused, cx)),
            page,
            phone,
            details: false,
            _subscriptions: [fleet::repaint_on(
                [Topic::Threads, Topic::Agents, Topic::Status],
                cx,
            )],
        }
    }

    /// Show what one came for.
    pub fn show_spot(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.page.show_spot(cx) {
            self.details = false;
            if window.has_focused_input(cx) {
                window.blur(cx);
            }
            cx.notify();
        }
    }

    /// Whether there was something of its own to go back from.
    pub fn back(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if std::mem::take(&mut self.details) {
            cx.notify();
            return true;
        }
        let thread = self
            .page
            .main
            .clone()
            .downcast::<ThreadView>()
            .expect("a thread's view");
        thread.update(cx, |thread, cx| thread.touch_back(window, cx))
    }

    fn back_button(&self) -> impl Fn(&mut Window, &mut App) + use<> {
        let phone = self.phone.clone();
        move |window, cx| {
            let _ = phone.update(cx, |phone, cx| phone.back(window, cx));
        }
    }

    fn talk(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let back = self.back_button();
        let (title, place, running) = {
            let fleet = cx.fleet();
            let Some(thread) = fleet.thread(self.thread) else {
                drop(fleet);
                return bar("", back, [], cx);
            };
            let project = fleet.project(thread.project).map(|p| p.name.clone());
            let machine = fleet.machine_of(thread.daemon).map(|m| m.name.clone());
            let place = project.into_iter().chain(machine).collect::<Vec<_>>();
            let agents = fleet.thread_agents(self.thread);
            let running = agents.filter(|a| a.online && a.status.is_active()).count();
            (thread.title.clone(), place.join(" on "), running)
        };
        let safe = window.insets().effective();
        let height = window.viewport_size().height - safe.top - safe.bottom;
        let short = height < window.rem_size() * 16.;
        let quiet = cx.theme().muted_foreground;
        let words = v_flex()
            .id("about")
            .test_support()
            .role(Role::Button)
            .aria_label(if place.is_empty() {
                title.to_string()
            } else {
                format!("{title}, {place}")
            })
            .for_fingers(cx)
            .justify_center()
            .line_height(relative(1.3))
            .child(
                div()
                    .id("title")
                    .test_support()
                    .font_semibold()
                    .line_clamp(if short { 1 } else { 2 })
                    .text_ellipsis()
                    .child(title),
            )
            .when(!short, |this| {
                this.child(div().truncate().text_xs().text_color(quiet).child(place))
            })
            .on_click(cx.listener(|this, _, _, cx| this.open_details(cx)));
        let stop = (running > 0).then(|| {
            Button::new("stop")
                .ghost()
                .icon(IconName::CircleStop)
                .for_fingers(cx)
                .accessibility_label(if running == 1 { "Stop" } else { "Stop all" })
                .on_click(|_, window, cx| window.dispatch_action(Box::new(StopEverything), cx))
                .into_any_element()
        });
        let details = Button::new("details")
            .ghost()
            .icon(IconName::Info)
            .for_fingers(cx)
            .accessibility_label("Agents, links and what it spent")
            .on_click(cx.listener(|this, _, _, cx| this.open_details(cx)))
            .into_any_element();
        let actions = stop.into_iter().chain([details]);
        if !is_large_text(window, cx) {
            return bar(words, back, actions, cx);
        }
        v_flex()
            .flex_none()
            .w_full()
            .border_b_1()
            .border_color(cx.hush().hairline)
            .child(bar("", back, actions, cx).border_b_0())
            .child(words.px(px(16.)).pb(px(8.)))
    }

    fn open_details(&mut self, cx: &mut Context<Self>) {
        self.details = true;
        cx.notify();
    }

    fn details(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let back = self.back_button();
        let id = self.thread;
        let archived = cx.fleet().thread(id).is_some_and(|t| t.archived);
        let (archive, icon) = match archived {
            true => ("Restore", IconName::ArchiveRestore),
            false => ("Archive", IconName::Archive),
        };
        let button = |id: &'static str, icon, label: &'static str| {
            let button = Button::new(id).ghost().icon(icon).for_fingers(cx);
            button.accessibility_label(label)
        };
        let actions = [
            button("archive", icon, archive)
                .on_click(move |_, _, cx| archive_thread(id, !archived, cx))
                .into_any_element(),
            button("delete", IconName::Trash, "Delete")
                .on_click(move |_, window, cx| delete_thread(id, window, cx))
                .into_any_element(),
        ];
        let title = div().font_semibold().child("About this thread");
        let side = self.page.side.clone();
        v_flex()
            .size_full()
            .child(bar(title, back, actions, cx))
            .child(div().flex_none().w_full().py_2().child(self.header.clone()))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .children(side.map(|side| cached(side, window))),
            )
            .into_any_element()
    }
}

impl Render for ThreadScreen {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.details {
            return self.details(window, cx);
        }
        v_flex()
            .size_full()
            .child(self.talk(window, cx))
            .child(div().flex_1().min_h_0().child(self.page.main.clone()))
            .into_any_element()
    }
}

#[cfg(all(test, feature = "shots"))]
mod tests {
    use gpui_kit::{
        AppContext as _, Empty, IntoElement as _, TestAppContext, WindowOptions, px, size,
        test::TestWindowExt as _,
    };
    use hush_app::{
        demo, nav,
        prefs::Prefs,
        theme::{self, TextSize},
        ui::Touch,
    };
    use std::rc::Rc;

    #[gpui_kit::test]
    async fn the_thread_title_has_room_below_the_controls_at_large_sizes(cx: &mut TestAppContext) {
        let opened = cx.update(|cx| {
            cx.set_global(Touch {
                open_url: Rc::new(|_| {}),
                text_scale: 2.,
                notifications: Rc::new(|_| Empty.into_any_element()),
            });
            hush_app::init(Prefs::default(), cx);
            demo::install(cx);
            theme::set_text_size(TextSize::Largest, cx);
            gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                cx.new(|cx| crate::phone::Phone::new(window, cx))
            })
        });
        let window = opened.await.unwrap().0;
        cx.update(|cx| nav::go(demo::route("thread", cx).unwrap(), cx));
        for width in [320., 360.] {
            cx.simulate_window_resize(window, size(px(width), px(800.)));
            cx.run_until_parked();
            cx.update_window(window, |_, window, cx| {
                window.render_frame(cx);
                let title = window.find("title").bounds();
                let about = window.find("about");
                assert!(about.label().unwrap().contains("Stream texture uploads"));
                assert!(title.size.width >= px(width - 32.));
                assert!(title.size.height > window.rem_size());
                let views = window.find("views").bounds();
                assert!(about.bounds().bottom() <= views.top());
                assert_eq!(views.size.height, px(48.));
                assert!(views.bottom() <= window.find("agents").bounds().top());
                let mut left = px(0.);
                for (id, name) in [
                    ("view-chat", "Chat"),
                    ("view-map", "Map"),
                    ("view-page", "Page"),
                ] {
                    let tab = window.find(id);
                    let area = tab.bounds();
                    assert!(tab.visible() && tab.label().unwrap().starts_with(name));
                    assert_eq!(tab.selected(), Some(name == "Chat"));
                    assert_eq!(area.left(), left);
                    assert!((area.size.width - px(width / 3.)).abs() <= px(1.));
                    assert_eq!(area.size.height, views.size.height);
                    left = area.right();
                }
                assert_eq!(left, px(width));
                for control in ["back", "stop", "details"] {
                    assert!(window.find(control).bounds().bottom() <= title.top());
                }
            })
            .unwrap();
        }
    }
}
