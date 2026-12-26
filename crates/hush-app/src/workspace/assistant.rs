//! Conversations without a project: what was asked lately, and a place to ask.

pub(super) mod rail;
pub(super) mod scratch;
pub(super) mod start;

use crate::{
    nav::Route,
    shell::chrome::Glass as _,
    ui::{ForFingers as _, is_touch},
};
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Sizable as _,
        button::{Button, ButtonVariants as _},
        h_flex, v_flex,
    },
    prelude::*,
    *,
};
use hush_core::project::WorkspaceKind;
use rail::{Picked, Rail};
use start::Start;

/// In less room than this the list lies over the page.
const BESIDE: Pixels = px(900.);
const GAP: Pixels = px(10.);

pub(crate) struct Assistant {
    start: Entity<Start>,
    rail: Entity<Rail>,
    /// The list lies over the page.
    over: bool,
    _subscriptions: [Subscription; 2],
}

impl Assistant {
    pub(crate) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let kind = WorkspaceKind::Conversation;
        let start = cx.new(|cx| Start::new(Route::Assistant, kind, window, cx));
        let rail = cx.new(|cx| Rail::new(kind, cx));
        Self {
            _subscriptions: [
                cx.observe(&start, |this, start, cx| {
                    let folder = start.read(cx).folder();
                    this.rail.update(cx, |rail, cx| rail.hide(folder, cx));
                }),
                cx.subscribe_in(&rail, window, |this, _, picked: &Picked, window, cx| {
                    let (project, daemon) = (picked.project, picked.daemon);
                    this.start
                        .update(cx, |start, cx| start.go_on_in(project, daemon, window, cx));
                    this.over = false;
                    cx.notify();
                }),
            ],
            start,
            rail,
            over: false,
        }
    }
}

impl Render for Assistant {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let toggle = cx.listener(|this, _: &ClickEvent, _, cx| {
            this.over = !this.over;
            cx.notify();
        });
        beside(
            &self.rail,
            self.start.clone().into_any_element(),
            "Conversations",
            self.over,
            toggle,
            window,
            cx,
        )
    }
}

/// A page with its list: at its side, or over it behind a button.
pub(super) fn beside(
    rail: &Entity<Rail>,
    page: AnyElement,
    label: &'static str,
    over: bool,
    toggle: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    window: &Window,
    cx: &App,
) -> Div {
    let page = div().flex_1().min_w_0().h_full().child(page);
    if window.viewport_size().width >= BESIDE {
        let rail = div()
            .flex_none()
            .w(rail::WIDTH + GAP)
            .h_full()
            .pl(GAP)
            .pb(GAP)
            .child(rail.clone());
        return h_flex().size_full().items_start().child(rail).child(page);
    }
    let toggle = std::rc::Rc::new(toggle);
    let shut = toggle.clone();
    let bar = h_flex().flex_none().px(GAP).child(
        Button::new("show-list")
            .ghost()
            .small()
            .for_fingers(cx)
            .icon(IconName::PanelLeft)
            .map(|button| match is_touch(cx) {
                true => button
                    .max_w_full()
                    .h_auto()
                    .py_1()
                    .accessibility_label(label)
                    .child(div().min_w_0().whitespace_normal().child(label)),
                false => button.label(label),
            })
            .on_click(move |event, window, cx| toggle(event, window, cx)),
    );
    let list = over.then(|| {
        let back = div()
            .id("list-back")
            .absolute()
            .inset_0()
            .occlude()
            .bg(cx.theme().overlay)
            .on_click(move |event, window, cx| shut(event, window, cx));
        let list = div()
            .occlude()
            .absolute()
            .top_0()
            .left(GAP)
            .bottom(GAP)
            .w(rail::WIDTH)
            .max_w_full()
            .glass_float(cx)
            .rounded(px(20.))
            .child(rail.clone());
        deferred(div().absolute().inset_0().child(back).child(list)).with_priority(1)
    });
    v_flex()
        .relative()
        .size_full()
        .child(bar)
        .child(
            div()
                .id("workspace-page")
                .flex_1()
                .min_h_0()
                .w_full()
                .when(is_touch(cx), |body| body.overflow_y_scroll())
                .test_support()
                .child(page.when(is_touch(cx), |page| page.h_auto().min_h_full())),
        )
        .children(list)
}
