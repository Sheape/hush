//! Whether agents may read and change the page by themselves. They may not until the user
//! says so, for each thread.

use super::ThreadPage;
use crate::{
    fleet::FleetExt as _,
    shell::chrome::Glass as _,
    toast,
    ui::{ForFingers as _, switch},
};
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Sizable as _, StyledExt as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        popover::Popover,
        switch::Switch,
        v_flex,
    },
    prelude::*,
    *,
};
use hush_protocol::Request;

impl ThreadPage {
    pub(super) fn is_shared(&self, cx: &App) -> bool {
        cx.fleet()
            .thread(self.thread)
            .is_some_and(|thread| thread.page_shared)
    }

    fn share(&mut self, enabled: bool, cx: &mut Context<Self>) {
        let Some(daemon) = self.daemon(cx) else {
            return toast::failed("Its machine is out of reach.", cx);
        };
        let thread = self.thread;
        let answer = cx.call(daemon, Request::SetPageSharing { thread, enabled });
        self.sharing = Some(cx.spawn(async move |this, cx| {
            let answer = answer.await;
            let _ = this.update(cx, |this, cx| {
                this.sharing = None;
                if let Err(failure) = answer {
                    toast::failed(failure.message, cx);
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(super) fn sharing(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let shared = self.is_shared(cx);
        let says = match shared {
            true => "Agents of this thread can change the page",
            false => "Agents cannot change the page",
        };
        let button = Button::new("agents")
            .ghost()
            .small()
            .h(px(35.))
            .rounded_full()
            .for_fingers(cx)
            .icon(match shared {
                true => IconName::Bot,
                false => IconName::BotOff,
            })
            .when(shared, |this| this.text_color(cx.theme().primary))
            .map(|this| match self.has_room_for_names() {
                true => this
                    .px(px(11.))
                    .label(if shared { "Agents can edit" } else { "Agents" }),
                false => this.w(px(35.)).px_0(),
            })
            .accessibility_label(says)
            .tooltip(says);
        let page = cx.weak_entity();
        Popover::new("agent-editing")
            .anchor(Anchor::TopRight)
            .appearance(false)
            .trigger(button)
            .content(move |_, _, cx| {
                let card = page.update(cx, |page, cx| page.sharing_card(cx).into_any_element());
                card.unwrap_or_else(|_| div().into_any_element())
            })
    }

    pub(super) fn sharing_card(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let shared = self.is_shared(cx);
        let quiet = cx.theme().muted_foreground;
        let works = self.sharing.is_none() && self.daemon(cx).is_some();
        let control = switch(
            Switch::new("share-page").accessibility_label("Agent editing"),
            shared,
            works,
            cx.listener(|this, on: &bool, _, cx| this.share(*on, cx)),
            cx,
        );
        let line = |words: &'static str| div().text_color(quiet).child(words);
        v_flex()
            .id("sharing")
            .test_support()
            .role(Role::Group)
            .aria_label("Agent editing")
            .w(px(310.))
            .when(crate::ui::is_touch(cx), |card| card.w_full())
            .p_4()
            .gap_2()
            .glass_float(cx)
            .rounded(px(20.))
            .text_sm()
            .line_height(relative(1.45))
            .child(
                h_flex()
                    .justify_between()
                    .child(div().font_semibold().child("Agent editing"))
                    .child(control),
            )
            .child(line(match shared {
                true => {
                    "Every agent of this thread can read the whole page and change it, until you \
                     turn this off. Agents that only plan can read it."
                }
                false => {
                    "Agents see only the passages you ask them about. Turn this on to let every \
                     agent of this thread read the whole page and change it."
                }
            }))
            .child(line(
                "Each change is a revision in the history, so you can go back.",
            ))
    }
}
