use super::setting;
use crate::{
    prefs,
    ui::{Mascot, MascotKind, Mood, copy_button},
};
use gpui_kit::{
    component::{ActiveTheme as _, Size, StyledExt as _, h_flex, v_flex},
    prelude::*,
    *,
};

pub fn about(cx: &App) -> impl IntoElement {
    let file = prefs::default_file().display().to_string();
    v_flex()
        .child(
            h_flex()
                .gap_4()
                .pb_4()
                .child(Mascot::new(MascotKind::HermitCrab, Mood::Happy).size(px(72.)))
                .child(
                    v_flex()
                        .child(div().text_base().font_semibold().child("hush"))
                        .child(
                            div()
                                .text_color(cx.theme().muted_foreground)
                                .child("Runs your coding agents on all your machines."),
                        ),
                ),
        )
        .child(setting(
            "Version",
            env!("CARGO_PKG_VERSION"),
            copy_button("copy-version", Size::Medium, cx)
                .value(env!("CARGO_PKG_VERSION"))
                .tooltip("Copy the version"),
            cx,
        ))
        .child(setting(
            "Your logins",
            "hush starts the programs you installed, with their own sign-in. It never reads or \
             stores their passwords or keys.",
            div(),
            cx,
        ))
        .child(setting(
            "Settings of this app",
            file.clone(),
            copy_button("copy-settings-path", Size::Medium, cx)
                .value(file)
                .tooltip("Copy the path"),
            cx,
        ))
}
