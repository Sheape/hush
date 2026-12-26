//! Before the first machine is paired.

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
    fleet_view::add_machine,
    ui::{ForFingers as _, Mascot, MascotKind, Mood},
};

pub fn welcome(cx: &App) -> impl IntoElement + use<> {
    v_flex()
        .id("welcome")
        .test_support()
        .size_full()
        .items_center()
        .justify_center()
        .p_6()
        .gap_2()
        .child(Mascot::new(MascotKind::HermitCrab, Mood::Happy).size(px(120.)))
        .child(
            div()
                .mt_2()
                .text_lg()
                .font_semibold()
                .child("Connect a machine"),
        )
        .child(
            div()
                .text_center()
                .text_color(cx.theme().muted_foreground)
                .child(
                    "Your agents run there, and this phone shows them. Turn on Tailscale here, \
                     then run this on that machine:",
                ),
        )
        .child(
            div()
                .font_family(cx.theme().mono_font_family.clone())
                .child("hush pair"),
        )
        .child(
            Button::new("pair")
                .primary()
                .mt_4()
                .icon(IconName::Plus)
                .label("Enter the code")
                .for_fingers(cx)
                .on_click(|_, window, cx| add_machine(window, cx)),
        )
}
