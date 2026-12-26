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
    sidebar::{archive_thread, delete_thread},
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

    fn talk(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (title, place, running) = {
            let fleet = cx.fleet();
            let Some(thread) = fleet.thread(self.thread) else {
                drop(fleet);
                return bar(
                    "",
                    |_, cx| {
                        go_back(cx);
                    },
                    [],
                    cx,
                );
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
            .min_w_0()
            .child(div().truncate().font_semibold().child(title))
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
        bar(
            words,
            |_, cx| {
                go_back(cx);
            },
            actions,
            cx,
        )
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
            .child(self.talk(cx))
            .child(div().flex_1().min_h_0().child(self.page.main.clone()))
            .into_any_element()
    }
}
