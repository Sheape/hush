//! A thread, and on a second page all that stands around it on a large screen.

use super::{bar, go_back};
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, StyledExt as _,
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
    thread::{Header, StopEverything},
    ui::ForFingers as _,
};
use hush_core::ids::ThreadId;

pub struct ThreadScreen {
    thread: ThreadId,
    page: Page,
    /// The title, the links and the mode, for the second page.
    header: Entity<Header>,
    details: bool,
    _subscriptions: [Subscription; 1],
}

impl ThreadScreen {
    pub fn new(thread: ThreadId, page: Page, _: &mut Window, cx: &mut Context<Self>) -> Self {
        let focused = page.focused.clone().expect("a thread's page");
        Self {
            thread,
            header: cx.new(|cx| Header::new(thread, focused, cx)),
            page,
            details: false,
            _subscriptions: [fleet::repaint_on(
                [Topic::Threads, Topic::Agents, Topic::Status],
                cx,
            )],
        }
    }

    /// Show what one came for.
    pub fn show_spot(&mut self, cx: &mut Context<Self>) {
        self.page.show_spot(cx);
    }

    /// Whether there was something of its own to go back from.
    pub fn back(&mut self, cx: &mut Context<Self>) -> bool {
        let was = std::mem::take(&mut self.details);
        cx.notify();
        was
    }

    fn talk(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let back = |_: &mut Window, cx: &mut App| {
            go_back(cx);
        };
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
                    .line_clamp(2)
                    .text_ellipsis()
                    .child(title),
            )
            .child(div().truncate().text_xs().text_color(quiet).child(place))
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
        let this = cx.weak_entity();
        let back = move |_: &mut Window, cx: &mut App| {
            let _ = this.update(cx, |this, cx| this.back(cx));
        };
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
                assert!(about.bounds().bottom() <= window.find("agents").bounds().top());
                for control in ["back", "stop", "details"] {
                    assert!(window.find(control).bounds().bottom() <= title.top());
                }
            })
            .unwrap();
        }
    }
}
