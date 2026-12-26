use super::{accounts, days};
use crate::{
    theme::ActiveHush as _,
    ui::{Meter, fmt, status},
};
use gpui_kit::{
    assets::IconName,
    component::{ActiveTheme as _, Icon, StyledExt as _, h_flex, v_flex},
    prelude::*,
    *,
};
use hush_core::{
    limits::{LimitWindow, Pace},
    time::Timestamp,
};
use jiff::tz::TimeZone;

/// One window of a plan. `old` when the reading is too old to rely on. Every card has
/// the same lines, so that cards in a row match.
pub fn card(
    id: (usize, usize),
    window: &LimitWindow,
    old: bool,
    now: Timestamp,
    zone: &TimeZone,
    cx: &App,
) -> impl IntoElement {
    let muted = cx.theme().muted_foreground;
    let left = window.left_percent(now);
    let percent = fmt::percent(left);
    let unconfirmed = accounts::is_unconfirmed(window, now);
    let (icon, color, words) = if unconfirmed {
        let words = "Reset, not yet confirmed".to_string();
        (IconName::RefreshCw, cx.hush().idle, words)
    } else if let Some((pace, words)) = accounts::pace(window, now) {
        let icon = match pace {
            Pace::Under => IconName::TrendingDown,
            Pace::OnPace => IconName::Equal,
            Pace::Ahead => IconName::TrendingUp,
            Pace::Exhausted => IconName::Hourglass,
        };
        (icon, status::pace(pace).0.color(cx), words)
    } else {
        let words = "The length of this window is not known".to_string();
        (IconName::Gauge, cx.hush().done, words)
    };
    let (reset, clock) = match window.resets_in(now) {
        Some(_) if unconfirmed => {
            let ago = window.resets_at.map(|at| fmt::ago(now.since(at)));
            let ago = ago.filter(|ago| ago != "now");
            let reset = ago.map_or("It reset just now".into(), |ago| {
                format!("It reset {ago} ago")
            });
            (reset, "Refresh to check".into())
        }
        Some(left) => (
            format!("Resets in {}", fmt::countdown(left)),
            window
                .resets_at
                .map(|at| days::clock(at, now, zone))
                .unwrap_or_default(),
        ),
        None => ("No reset time reported".into(), String::new()),
    };
    let label = format!("{}: {percent} left. {words}. {reset} {clock}", window.label);
    v_flex()
        .id(ElementId::Name(format!("window-{}-{}", id.0, id.1).into()))
        .test_support()
        .role(Role::Group)
        .aria_label(label)
        .min_w_0()
        .p_4()
        .rounded(cx.theme().radius_lg)
        .border_1()
        .border_color(cx.hush().hairline)
        .bg(cx.theme().sidebar)
        .child(
            div()
                .truncate()
                .text_color(muted)
                .child(window.label.clone()),
        )
        .child(
            h_flex()
                .mt_1()
                .gap(px(6.))
                .items_end()
                .text_color(if old || unconfirmed {
                    muted
                } else {
                    cx.theme().foreground
                })
                .child(
                    div()
                        .text_size(px(28.))
                        .line_height(px(34.))
                        .font_semibold()
                        .font_features(super::tabular())
                        .child(percent),
                )
                .child(div().mb(px(3.)).text_color(muted).child("left")),
        )
        .child(
            div().mt_3().child(
                Meter::new(("left", id.0 * 100 + id.1), window.label.clone(), left)
                    .color(if old { color.opacity(0.5) } else { color })
                    .tick(window.time_left_percent(now).filter(|_| !unconfirmed))
                    .height(px(12.)),
            ),
        )
        .child(
            h_flex()
                .mt_3()
                .gap(px(6.))
                .text_xs()
                .child(Icon::new(icon).flex_none().size(px(13.)).text_color(color))
                .child(div().min_w_0().truncate().child(words)),
        )
        .child(
            h_flex()
                .mt_1()
                .gap_2()
                .justify_between()
                .text_xs()
                .text_color(muted)
                .child(div().flex_none().child(reset))
                .child(div().min_w_0().truncate().child(clock)),
        )
}
