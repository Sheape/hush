//! What a vendor's terms say about running its program from hush, shown once, the first
//! time a harness is chosen. It informs and never stands in the way.

use crate::{
    prefs,
    theme::ActiveHush as _,
    ui::{ForFingers as _, HarnessGlyph, open_link},
};
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Icon, Sizable as _, StyledExt as _,
        button::{Button, ButtonVariants as _},
        h_flex, v_flex,
    },
    prelude::*,
    *,
};
use hush_core::{harness::HarnessKind, terms};

/// The harnesses whose note the user has seen.
const SEEN: &str = "terms_seen";

pub fn unseen(kinds: impl IntoIterator<Item = HarnessKind>, cx: &App) -> Vec<HarnessKind> {
    let seen: Vec<HarnessKind> = prefs::get(SEEN, cx);
    let kinds = kinds.into_iter();
    kinds.filter(|kind| !seen.contains(kind)).collect()
}

pub fn mark_seen(kinds: &[HarnessKind], cx: &mut App) {
    let mut seen: Vec<HarnessKind> = prefs::get(SEEN, cx);
    seen.extend(kinds);
    seen.sort_unstable();
    seen.dedup();
    prefs::set(SEEN, &seen, cx);
}

/// `on_seen` is called when the user puts it away.
pub fn note(
    kind: HarnessKind,
    on_seen: impl Fn(&mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let note = terms::note(kind);
    let host = note.url.split('/').nth(2).unwrap_or(note.url);
    v_flex()
        .id(("terms", kind as usize))
        .py_2()
        .gap_1()
        .child(
            h_flex()
                .flex_wrap()
                .gap_2()
                .child(HarnessGlyph::new(kind))
                .child(
                    div()
                        .font_semibold()
                        .child(format!("Before you use {}", kind.label())),
                )
                .when(note.caution, |this| {
                    let icon = Icon::new(IconName::TriangleAlert).small();
                    this.child(icon.text_color(cx.hush().waiting))
                })
                .child(
                    div()
                        .flex_1()
                        .text_xs()
                        .text_color(cx.hush().faint)
                        .child(format!("Checked {}", terms::CHECKED)),
                )
                .child(
                    Button::new(("terms-link", kind as usize))
                        .for_fingers(cx)
                        .xsmall()
                        .ghost()
                        .icon(IconName::ExternalLink)
                        .map(|button| super::caption(button, "Read the terms", cx))
                        .tooltip(format!("Opens {host}"))
                        .on_click(move |_, _, cx| open_link(note.url, cx)),
                )
                .child(
                    Button::new(("terms-seen", kind as usize))
                        .for_fingers(cx)
                        .xsmall()
                        .outline()
                        .label("Got it")
                        .on_click(move |_, window, cx| {
                            mark_seen(&[kind], cx);
                            on_seen(window, cx);
                        }),
                ),
        )
        .child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(format!("{} {}", note.says, note.advice)),
        )
        .test_support()
        .into_any_element()
}
