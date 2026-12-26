//! The totals by provider, model, project or thread. The colours are the bars'.

use super::{
    chart,
    choice::Choice,
    ledger::{Group, Key, Measure, SERIES, Sums},
    money,
    names::name,
    spending::SpendingTab,
    summary,
};
use crate::{
    nav::{self, Route},
    theme::ActiveHush as _,
    ui::{HarnessGlyph, fmt, hairline},
};
use gpui_kit::{
    component::{
        ActiveTheme as _, Sizable as _, h_flex,
        tab::{Tab as Button, TabBar},
        v_flex,
    },
    prelude::*,
    *,
};

pub const ROW: Pixels = px(34.);
const COLUMN: Pixels = px(66.);
const WIDE: Pixels = px(96.);

/// Name, width and content of the columns after the first.
fn columns(tab: &SpendingTab) -> Vec<(&'static str, Pixels)> {
    match tab.measure() {
        Measure::Cost => summary::kinds(&tab.whole.total)
            .map(|kind| (kind.label(), WIDE))
            .chain([("Tokens", COLUMN)])
            .collect(),
        Measure::Tokens => ["Input", "Cache read", "Cache write", "Output", "All"]
            .map(|label| (label, COLUMN))
            .into(),
    }
}

fn cells(tab: &SpendingTab, sums: &Sums) -> Vec<Option<String>> {
    let tokens = sums.tokens();
    let count = |n: u64| (n > 0).then(|| fmt::tokens(n));
    match tab.measure() {
        Measure::Cost => summary::kinds(&tab.whole.total)
            .map(|kind| money::cost(kind.of(sums)))
            .chain([count(tokens.total())])
            .collect(),
        Measure::Tokens => [
            tokens.input,
            tokens.cache_read,
            tokens.cache_write,
            tokens.output,
            tokens.total(),
        ]
        .map(count)
        .into(),
    }
}

pub fn head(tab: &SpendingTab, cx: &mut Context<SpendingTab>) -> impl IntoElement + use<> {
    h_flex()
        .h(px(32.))
        .mt_4()
        .gap_2()
        .text_xs()
        .text_color(cx.hush().faint)
        .child(div().flex_1().min_w_0().child(tab.choice.group.label()))
        .children(
            columns(tab)
                .into_iter()
                .map(|(label, width)| div().flex_none().w(width).text_right().child(label)),
        )
}

/// What bars and table tell apart.
pub fn groups(tab: &SpendingTab) -> impl IntoElement + use<> {
    let selected = Group::ALL.iter().position(|g| *g == tab.choice.group);
    h_flex().child(
        TabBar::new("usage-group")
            .segmented()
            .small()
            .selected_index(selected.unwrap_or_default())
            .children(Group::ALL.map(|group| Button::new().label(group.label())))
            .on_click(|at, _, cx| {
                let group = Group::ALL[*at];
                Choice::edit(cx, |choice| choice.group = group);
            }),
    )
}

pub fn line(tab: &SpendingTab, at: usize, cx: &mut Context<SpendingTab>) -> AnyElement {
    let Some((key, sums)) = tab.shown.lines.get(at) else {
        return v_flex()
            .child(hairline(cx))
            .child(
                div()
                    .py_3()
                    .text_color(cx.theme().muted_foreground)
                    .child("Nothing spent on this day."),
            )
            .into_any_element();
    };
    let series = tab.whole.lines.iter().take(SERIES);
    let series = series.map(|(key, _)| key).position(|k| k == key);
    let color = match series {
        Some(at) => chart::color(Some(key), at, cx),
        None => chart::color(None, 0, cx),
    };
    let name = name(key, cx);
    let cells = cells(tab, sums);
    let words = columns(tab)
        .iter()
        .zip(&cells)
        .filter_map(|((column, _), cell)| Some(format!(", {column} {}", cell.as_ref()?)))
        .collect::<String>();
    let thread = match key {
        Key::Thread(Some(thread)) => Some(*thread),
        _ => None,
    };
    let columns = columns(tab);
    let row = h_flex()
        .id(("usage-line", at))
        .test_support()
        .role(if thread.is_some() {
            Role::Link
        } else {
            Role::Row
        })
        .aria_label(format!("{}{words}", name.title))
        .h(ROW - px(1.))
        .mx(px(-8.))
        .px_2()
        .gap_2()
        .rounded(cx.theme().radius)
        .child(
            h_flex()
                .flex_1()
                .min_w_0()
                .gap_2()
                .child(div().flex_none().size(px(8.)).rounded_full().bg(color))
                .children(
                    name.glyph
                        .map(|harness| HarnessGlyph::new(harness).size(px(14.))),
                )
                .child(div().min_w_0().truncate().child(name.title))
                .children(name.detail.map(|detail| {
                    div()
                        .min_w_0()
                        .flex_shrink(1000.) // gives way before the name does
                        .truncate()
                        .text_xs()
                        .text_color(cx.hush().faint)
                        .child(detail)
                })),
        )
        .children(cells.into_iter().zip(columns).map(|(cell, (_, width))| {
            div()
                .flex_none()
                .w(width)
                .text_right()
                .font_features(super::tabular())
                .when(cell.is_none(), |this| this.text_color(cx.hush().faint))
                .child(cell.unwrap_or("–".into()))
        }));
    let row = match thread {
        Some(thread) => row
            .cursor_pointer()
            .tab_index(0)
            .hover(|this| this.bg(cx.theme().list_hover))
            .focus_visible(|this| this.bg(cx.theme().list_active))
            .on_click(move |_, _, cx| nav::go(Route::Thread(thread), cx)),
        None => row,
    };
    v_flex().child(hairline(cx)).child(row).into_any_element()
}
