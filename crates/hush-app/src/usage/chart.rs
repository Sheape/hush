//! A bar for every day, stacked. The kit's bar chart takes one value per bar and no
//! keys, so this draws its own; each day is a real element that can be clicked and read
//! aloud.

use super::{
    days,
    ledger::{Chart, Key, Measure, Sums},
    money,
    names::name,
};
use crate::{probe, theme::ActiveHush as _};
use gpui_kit::{
    component::{ActiveTheme as _, h_flex, v_flex},
    prelude::*,
    *,
};
use hush_core::harness::HarnessKind;
use jiff::civil::Date;
use std::rc::Rc;

pub const HEIGHT: Pixels = px(216.);
const AXIS: Pixels = px(48.);

pub struct Bars {
    shown: Rc<Shown>,
    selected: Option<usize>,
    hovered: Option<usize>,
    focus: FocusHandle,
}

/// A day was picked, or the picked one again to let go of it.
pub struct Picked(pub Option<usize>);
impl EventEmitter<Picked> for Bars {}

#[derive(Default)]
struct Shown {
    days: Vec<Date>,
    chart: Chart,
    measure: Option<Measure>,
    /// More than one kind of payer, so they are drawn apart.
    mixed: bool,
    /// Every day in words.
    words: Vec<SharedString>,
}

/// The colour of a series, the same one in chart and table. Providers keep theirs.
pub fn color(key: Option<&Key>, at: usize, cx: &App) -> Hsla {
    let hush = cx.hush();
    match key {
        None => hush.idle,
        Some(Key::Provider(harness)) => {
            let at = HarnessKind::ALL.iter().position(|h| h == harness);
            hush.accents[at.unwrap_or_default()]
        }
        Some(_) => hush.accents[at % hush.accents.len()],
    }
}

/// How a colour looks for what a plan covers, beside what was paid.
pub fn pale(color: Hsla) -> Hsla {
    color.opacity(0.55)
}

impl Bars {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            shown: Rc::default(),
            selected: None,
            hovered: None,
            focus: cx.focus_handle().tab_stop(true),
        }
    }

    pub fn show(
        &mut self,
        days: &[Date],
        chart: Chart,
        measure: Measure,
        mixed: bool,
        cx: &mut Context<Self>,
    ) {
        let names: Vec<SharedString> = chart
            .series
            .iter()
            .map(|key| match key {
                Some(key) => name(key, cx).title,
                None => "Others".into(),
            })
            .collect();
        let describe = |(at, day): (usize, &Date)| {
            let sums = chart.day(at);
            if sums == Sums::default() {
                return format!("{}: nothing", days::long(*day)).into();
            }
            let mut words = format!("{}: {}", days::long(*day), money::summary(&sums, measure));
            for (name, sums) in names.iter().zip(&chart.days[at]) {
                if *sums != Sums::default() {
                    words += &format!(". {name}: {}", money::summary(sums, measure));
                }
            }
            words.into()
        };
        if self.shown.days != days {
            self.hovered = None;
        }
        self.shown = Rc::new(Shown {
            words: days.iter().enumerate().map(describe).collect(),
            days: days.to_vec(),
            chart,
            measure: Some(measure),
            mixed,
        });
        cx.notify();
    }

    pub fn select(&mut self, day: Option<usize>, cx: &mut Context<Self>) {
        if self.selected != day {
            self.selected = day;
            cx.notify();
        }
    }

    /// The selected day and all its parts, for reading aloud.
    pub fn selected_in_words(&self) -> Option<SharedString> {
        Some(self.shown.words[self.selected?].clone())
    }

    fn column(&self, at: usize, cx: &Context<Self>) -> impl IntoElement + use<> {
        let count = self.shown.days.len() as f32;
        let selected = self.selected == Some(at);
        div()
            .id(("usage-day", at))
            .test_support()
            .role(Role::Button)
            .aria_label(self.shown.words[at].clone())
            .aria_selected(selected)
            .absolute()
            .top_0()
            .bottom_0()
            .left(relative(at as f32 / count))
            .w(relative(1. / count))
            .cursor_pointer()
            .on_hover(cx.listener(move |this, inside: &bool, _, cx| {
                let next = inside.then_some(at);
                if *inside || this.hovered == Some(at) {
                    this.hovered = next;
                    cx.notify();
                }
            }))
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.emit(Picked((this.selected != Some(at)).then_some(at)));
            }))
    }

    /// What the hovered day comes to, always at the same place.
    fn readout(&self, cx: &App) -> impl IntoElement {
        let hovered = self.hovered.and_then(|at| {
            let day = days::long(*self.shown.days.get(at)?);
            let sums = self.shown.chart.day(at);
            let words = money::summary(&sums, self.shown.measure?);
            Some(format!("{day}: {words}"))
        });
        let hint = if self.selected.is_none() {
            "Pick a day for its details"
        } else {
            ""
        };
        div()
            .min_w_0()
            .truncate()
            .when(hovered.is_none(), |this| this.text_color(cx.hush().faint))
            .child(hovered.unwrap_or(hint.into()))
    }
}

/// Everything the painting needs, worked out before it.
struct Painter {
    shown: Rc<Shown>,
    colors: Vec<Hsla>,
    selected: Option<usize>,
    hovered: Option<usize>,
    top: u64,
    step: u64,
    line: Hsla,
    ground: Hsla,
    band: Hsla,
}

impl Painter {
    fn paint(&self, bounds: Bounds<Pixels>, window: &mut Window) {
        let Some(measure) = self.shown.measure else {
            return;
        };
        let (width, height) = (bounds.size.width, bounds.size.height);
        let column = width / self.shown.days.len().max(1) as f32;
        let bar = (column * 0.72).clamp(px(2.), px(28.));
        let scale = window.scale_factor();
        let hatch = |color: Hsla| pattern_slash(color, 1.5 * scale, 2.5 * scale);

        for at in [self.selected, self.hovered].into_iter().flatten() {
            let origin = bounds.origin + point(column * at as f32, px(0.));
            let band = Bounds::new(origin, size(column, height));
            window.paint_quad(fill(band, self.band).corner_radii(px(4.)));
        }
        for value in (0..=self.top).step_by(self.step as usize) {
            let y = height * (1. - value as f32 / self.top as f32);
            let line = Bounds::new(bounds.origin + point(px(0.), y), size(width, px(1.)));
            window.paint_quad(fill(line, self.line));
        }
        for (at, day) in self.shown.chart.days.iter().enumerate() {
            let left = bounds.origin.x + column * at as f32 + (column - bar) / 2.;
            let dim = self.selected.is_some_and(|selected| selected != at);
            let mut below: u64 = 0;
            let parts = day.iter().zip(&self.colors).flat_map(|(sums, color)| {
                let color = if dim { color.opacity(0.35) } else { *color };
                if !self.shown.mixed {
                    return vec![(sums.size(measure), color.into())];
                }
                let part = |total, paint: Background| {
                    let sums = Sums {
                        paid: total,
                        ..Sums::default()
                    };
                    (sums.size(measure), paint)
                };
                vec![
                    part(sums.paid, color.into()),
                    part(sums.covered, pale(color).into()),
                    part(sums.unclear, hatch(color)),
                ]
            });
            let parts: Vec<_> = parts.filter(|(value, _)| *value > 0).collect();
            let last = parts.len().saturating_sub(1);
            for (i, (value, paint)) in parts.into_iter().enumerate() {
                let y =
                    |value: u64| bounds.bottom() - height * (value as f64 / self.top as f64) as f32;
                let (bottom, top) = (y(below), y(below + value));
                below += value;
                // A gap tells neighbours apart, unless it would swallow the part.
                let gap = if i > 0 && bottom - top > px(3.) {
                    px(1.)
                } else {
                    px(0.)
                };
                let origin = point(left, top.min(bottom - px(1.)));
                let part = size(bar, (bottom - gap - top).max(px(1.)));
                let part = Bounds::new(origin, part);
                let round = if i == last {
                    bar.min(px(6.)) / 2.
                } else {
                    px(0.)
                };
                let corners = Corners {
                    top_left: round,
                    top_right: round,
                    ..Corners::default()
                };
                // Or the lines would show through the pale ones.
                window.paint_quad(fill(part, self.ground).corner_radii(corners));
                window.paint_quad(fill(part, paint).corner_radii(corners));
            }
        }
    }
}

impl Render for Bars {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        probe::rendered("usage_chart", cx);
        let shown = self.shown.clone();
        let measure = shown.measure.unwrap_or(Measure::Tokens);
        let count = shown.days.len();
        let sizes: Vec<u64> = (0..count)
            .map(|at| shown.chart.day(at).size(measure))
            .collect();
        let max = sizes.iter().copied().max().unwrap_or(0).max(1);
        let step = money::step(max);
        let top = max.div_ceil(step) * step;
        let faint = cx.hush().faint;
        let most = sizes.iter().position(|size| *size == max);
        let label = match (shown.days.first(), shown.days.last(), most) {
            (Some(first), Some(last), Some(most)) => format!(
                "Usage per day from {} to {}. Left and right arrows pick a day. The most: {}",
                days::long(*first),
                days::long(*last),
                shown.words[most],
            ),
            _ => "No usage".into(),
        };
        let series = shown.chart.series.iter().enumerate();
        let painter = Painter {
            colors: series
                .map(|(at, key)| color(key.as_ref(), at, cx))
                .collect(),
            shown: shown.clone(),
            selected: self.selected,
            hovered: self.hovered,
            top,
            step,
            line: cx.hush().hairline,
            ground: cx.theme().background,
            band: cx.theme().muted.opacity(0.6),
        };
        let caption = match measure {
            Measure::Cost => "Per day, at API prices",
            Measure::Tokens => "Tokens per day",
        };
        // Few enough labels to read, and today is one of them.
        let every = count.div_ceil(7).max(1);
        let labelled = (0..count).filter(|at| (count - 1 - at).is_multiple_of(every));
        v_flex()
            .size_full()
            .text_xs()
            .child(
                h_flex()
                    .h(px(24.))
                    .flex_none()
                    .justify_between()
                    .gap_4()
                    .child(div().flex_none().text_color(faint).child(caption))
                    .child(self.readout(cx)),
            )
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .items_stretch()
                    .child(
                        div()
                            .relative()
                            .flex_none()
                            .w(AXIS)
                            .mt_2()
                            .mb(px(20.))
                            .children((0..=top).step_by(step as usize).map(|value| {
                                div()
                                    .absolute()
                                    .right(px(10.))
                                    .bottom(relative(value as f32 / top as f32))
                                    .mb(px(-8.))
                                    .line_height(px(16.))
                                    .text_color(faint)
                                    .font_features(super::tabular())
                                    .child(money::mark(value, measure))
                            })),
                    )
                    .child(
                        div()
                            .id("usage-chart")
                            .test_support()
                            .track_focus(&self.focus)
                            .role(Role::Group)
                            .aria_label(label)
                            .relative()
                            .flex_1()
                            .min_w_0()
                            .rounded(cx.theme().radius)
                            .border_1()
                            .border_color(transparent_black())
                            .focus_visible(|this| this.border_color(cx.theme().ring))
                            .child(
                                div()
                                    .absolute()
                                    .top_2()
                                    .bottom(px(20.))
                                    .left_0()
                                    .right_0()
                                    .child(
                                        canvas(
                                            |_, _, _| (),
                                            move |bounds, _, window, _| {
                                                painter.paint(bounds, window)
                                            },
                                        )
                                        .absolute()
                                        .size_full(),
                                    )
                                    .children((0..count).map(|at| self.column(at, cx))),
                            )
                            .children(labelled.map(|at| {
                                div()
                                    .absolute()
                                    .bottom_0()
                                    .w(px(60.))
                                    .map(|this| match at + 1 == count && count > 14 {
                                        // Centred, it would stick out.
                                        true => this.right_0().text_right(),
                                        false => this
                                            .left(relative((at as f32 + 0.5) / count as f32))
                                            .ml(px(-30.))
                                            .text_center(),
                                    })
                                    .line_height(px(16.))
                                    .text_color(faint)
                                    .child(days::short(shown.days[at]))
                            })),
                    ),
            )
    }
}
