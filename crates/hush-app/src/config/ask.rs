//! The step between seeing the plan and changing machines.

use super::{model, name_of};
use crate::ui::fmt;
use gpui_kit::{
    component::{ActiveTheme as _, WindowExt as _, h_flex, v_flex},
    prelude::*,
    *,
};

/// Say what goes where, and apply only when that is confirmed.
pub fn ask(window: &mut Window, cx: &mut App) {
    if window.has_active_dialog(cx) {
        return;
    }
    let config = model::get(cx);
    let config = config.read(cx);
    if !config.can_apply() {
        return;
    }
    let Some(accepted) = config.review.as_ref().map(|review| review.accept()) else {
        return;
    };
    let edited = config.is_edited();
    let config = model::get(cx);
    let title = format!(
        "Apply {} to {}?",
        fmt::plural(accepted.total(), "change"),
        fmt::plural(accepted.counts.len(), "machine")
    );
    window.open_alert_dialog(cx, move |alert, _, cx| {
        let (config, agreed) = (config.clone(), accepted.clone());
        let muted = cx.theme().muted_foreground;
        let counts = accepted.counts.iter().map(|(machine, count)| {
            h_flex()
                .justify_between()
                .gap_4()
                .child(div().min_w_0().truncate().child(name_of(*machine, cx)))
                .child(
                    div()
                        .flex_none()
                        .text_color(muted)
                        .child(fmt::plural(*count, "change")),
                )
        });
        let kept = match accepted.kept {
            0 => None,
            1 => Some("1 change you did not choose is left out.".to_owned()),
            n => Some(format!("{n} changes you did not choose are left out.")),
        };
        let edited = edited.then(|| "Your unsaved edits are not part of it.".to_owned());
        let last = Some("This goes on if you close hush.".to_owned());
        let notes = kept.into_iter().chain(edited).chain(last);
        alert
            .title(title.clone())
            .child(
                v_flex()
                    .gap_2()
                    .child(
                        v_flex()
                            .id("apply-counts")
                            .max_h(px(220.))
                            .overflow_y_scroll()
                            .gap_1()
                            .children(counts),
                    )
                    .child(
                        v_flex()
                            .text_sm()
                            .text_color(muted)
                            .children(notes.map(|line| div().child(line))),
                    ),
            )
            .confirm()
            .ok_text("Apply")
            .on_ok(move |_, _, cx| {
                let agreed = agreed.clone();
                config.update(cx, |config, cx| config.apply(agreed, cx));
                true
            })
    });
}
