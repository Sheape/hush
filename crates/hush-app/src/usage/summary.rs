//! Above the table: which days, the totals with what they mean, and the bars.

use super::{
    chart, days,
    ledger::{Measure, Sums},
    money,
    spending::SpendingTab,
    table,
};
use crate::{
    shell::cached,
    theme::ActiveHush as _,
    ui::{ForFingers as _, fmt},
};
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Sizable as _, StyledExt as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        live_region::LiveRegion,
        v_flex,
    },
    prelude::*,
    *,
};
use hush_core::usage::UsageTotal;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Paid,
    Covered,
    Unclear,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Paid => "Paid",
            Self::Covered => "Covered by plans",
            Self::Unclear => "Paid or covered",
        }
    }

    pub fn meaning(self) -> &'static str {
        match self {
            Self::Paid => "Billed for each token.",
            Self::Covered => "At API prices. You did not pay this.",
            Self::Unclear => "The harness does not say which.",
        }
    }

    pub fn of(self, sums: &Sums) -> &UsageTotal {
        match self {
            Self::Paid => &sums.paid,
            Self::Covered => &sums.covered,
            Self::Unclear => &sums.unclear,
        }
    }
}

/// The kinds there is any usage of.
pub fn kinds(sums: &Sums) -> impl Iterator<Item = Kind> + use<> {
    let sums = *sums;
    [Kind::Paid, Kind::Covered, Kind::Unclear]
        .into_iter()
        .filter(move |kind| *kind.of(&sums) != UsageTotal::default())
}

fn figure(label: &str, value: String, detail: String, widest: f32, cx: &App) -> AnyElement {
    v_flex()
        .id(SharedString::from(label.to_string()))
        .test_support()
        .role(Role::Group)
        .aria_label(format!("{label}: {value}. {detail}"))
        .flex_1()
        .min_w(px(104.))
        .max_w(px(widest))
        .child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(label.to_string()),
        )
        .child(
            div()
                .text_size(px(24.))
                .line_height(px(32.))
                .font_semibold()
                .font_features(super::tabular())
                .child(value),
        )
        .child(div().text_xs().text_color(cx.hush().faint).child(detail))
        .into_any_element()
}

fn costs(tab: &SpendingTab, cx: &App) -> Vec<AnyElement> {
    let mut shown: Vec<Kind> = kinds(&tab.whole.total).collect();
    if !shown.contains(&Kind::Paid) {
        shown.insert(0, Kind::Paid); // "nothing" is good to know
    }
    let figure = |kind: Kind| {
        let total = kind.of(&tab.shown.total);
        let value = money::cost(total).unwrap_or("$0".into());
        figure(kind.label(), value, kind.meaning().into(), 200., cx)
    };
    shown.into_iter().map(figure).collect()
}

fn tokens(tab: &SpendingTab, cx: &App) -> Vec<AnyElement> {
    let tokens = tab.shown.total.tokens();
    let part = |label, n: u64, detail: &str| figure(label, fmt::tokens(n), detail.into(), 132., cx);
    let reasoning = match tokens.reasoning {
        0 => "Written by the model".to_string(),
        n => format!("{} of it reasoning", fmt::tokens(n)),
    };
    vec![
        part("All tokens", tokens.total(), "The four together"),
        part("Input", tokens.input, "Read for the first time"),
        part("Cache read", tokens.cache_read, "Read again, cheaper"),
        part("Cache write", tokens.cache_write, "Kept to read again"),
        part("Output", tokens.output, &reasoning),
    ]
}

/// Only what is on screen gets explained.
pub fn explanation(total: &Sums) -> Option<String> {
    let all = [total.paid, total.covered, total.unclear];
    let mut parts = Vec::new();
    if all.iter().any(|t| t.estimated) {
        parts.push("≈ is worked out by hush from tokens and published API prices.");
    }
    if all.iter().any(|t| t.unpriced) {
        parts.push("+ means some of it has no known price and is left out.");
    }
    (!parts.is_empty()).then(|| parts.join(" "))
}

pub fn summary(
    tab: &SpendingTab,
    window: &mut Window,
    cx: &mut Context<SpendingTab>,
) -> impl IntoElement + use<> {
    let measure = tab.measure();
    let title: SharedString = match tab.day {
        Some(day) => days::long(day).into(),
        // While a new choice is being asked for, the old one is still what is shown.
        None => format!("Last {} days", tab.days().len()).into(),
    };
    let button = |id, icon, tooltip, action: &dyn Action| {
        Button::new(id)
            .for_fingers(cx)
            .ghost()
            .small()
            .icon(icon)
            .tooltip_with_action(tooltip, action, Some("Usage"))
    };
    let figures = match measure {
        Measure::Cost => costs(tab, cx),
        Measure::Tokens => tokens(tab, cx),
    };
    let explanation = match measure {
        Measure::Cost => explanation(&tab.whole.total),
        Measure::Tokens => None,
    };
    let legend = measure == Measure::Cost && kinds(&tab.whole.total).count() > 1;
    v_flex()
        .w_full()
        .pt_2()
        .gap_4()
        .children(tab.notes(cx))
        .child(
            h_flex()
                .gap_1()
                .ml(px(-6.))
                .child(
                    button(
                        "previous-day",
                        IconName::ChevronLeft,
                        "Day before",
                        &super::PreviousDay,
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.step(-1, cx))),
                )
                .child(
                    button(
                        "next-day",
                        IconName::ChevronRight,
                        "Day after",
                        &super::NextDay,
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.step(1, cx))),
                )
                .child(
                    div()
                        .id("usage-title")
                        .test_support()
                        .role(Role::Heading)
                        .aria_label(title.clone())
                        .ml_1()
                        .text_base()
                        .font_semibold()
                        .child(title),
                )
                .child(
                    LiveRegion::new("usage-spoken", tab.spoken.clone())
                        .absolute()
                        .size_0()
                        .overflow_hidden(),
                )
                .when(tab.day.is_some(), |this| {
                    this.child(
                        Button::new("all-days")
                            .for_fingers(cx)
                            .ghost()
                            .small()
                            .label("Show all days")
                            .tooltip_with_action(
                                "Let go of the day",
                                &super::AllDays,
                                Some("Usage"),
                            )
                            .on_click(cx.listener(|this, _, _, cx| this.pick(None, cx))),
                    )
                }),
        )
        .child(
            h_flex()
                .w_full()
                .flex_wrap()
                .items_start()
                .gap_x(px(36.))
                .gap_y_3()
                .children(figures),
        )
        .children(explanation.map(|words| {
            div()
                .id("usage-explanation")
                .role(Role::Note)
                .aria_label(words.clone())
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(words)
        }))
        .child(table::groups(tab))
        .child(
            div()
                .w_full()
                .h(chart::HEIGHT)
                .child(cached(tab.bars.clone(), window)),
        )
        .when(legend, |this| {
            this.child(kinds_legend(&tab.whole.total, cx))
        })
}

/// How the bars tell apart who pays.
fn kinds_legend(total: &Sums, cx: &App) -> impl IntoElement {
    let color = cx.theme().muted_foreground;
    h_flex()
        .w_full()
        .gap_4()
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .children(kinds(total).map(|kind| {
            h_flex()
                .gap(px(6.))
                .child(
                    canvas(
                        |_, _, _| (),
                        move |bounds, _, window, _| {
                            let scale = window.scale_factor();
                            let paint: Background = match kind {
                                Kind::Paid => color.into(),
                                Kind::Covered => chart::pale(color).into(),
                                Kind::Unclear => pattern_slash(color, 1.5 * scale, 2.5 * scale),
                            };
                            window.paint_quad(fill(bounds, paint).corner_radii(px(3.)));
                        },
                    )
                    .flex_none()
                    .size(px(10.)),
                )
                .child(kind.label())
        }))
}
