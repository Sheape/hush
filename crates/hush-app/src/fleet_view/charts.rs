//! The small drawings beside the core grid: history, memory, and the whole fleet at a
//! glance.

use super::marks::Mark;
use crate::theme::ActiveHush as _;
use gpui_kit::{component::ActiveTheme as _, prelude::*, *};
use hush_core::{fleet::MachineSample, ids::AgentId};
use std::collections::VecDeque;

/// Seconds shown. The client keeps no more.
const HISTORY: i64 = 120;

/// What a level fills. Seen on every surface, unlike `muted`, which is the colour of a
/// card in the light theme.
pub fn empty(cx: &App) -> Hsla {
    cx.theme().foreground.opacity(0.12)
}

/// How busy a machine has been. The newest reading is at the right; a machine watched
/// only for a moment fills just that much of the width.
pub fn history(samples: &VecDeque<MachineSample>, cx: &App) -> impl IntoElement + use<> {
    let newest = samples.back().map_or(0, |s| s.at.0);
    let points: Vec<(f32, f32)> = samples
        .iter()
        .map(|s| {
            let ago = (newest - s.at.0) as f32 / 1000. / HISTORY as f32;
            (1. - ago, (s.cpu_percent / 100.).clamp(0., 1.))
        })
        .filter(|(x, _)| *x >= 0.)
        .collect();
    let (color, base) = (cx.hush().load[1], cx.hush().hairline);
    canvas(
        |_, _, _| (),
        move |area, _, window, _| {
            let floor = Bounds::new(
                area.bottom_left() - point(px(0.), px(1.)),
                size(area.size.width, px(1.)),
            );
            window.paint_quad(fill(floor, base));
            if points.len() < 2 {
                return;
            }
            let at = |(x, y): (f32, f32)| {
                // Half the line's width stays inside at 0 and 100 percent.
                let height = area.size.height - px(2.);
                area.origin + point(area.size.width * x, px(1.) + height * (1. - y))
            };
            let mut shade = PathBuilder::fill();
            let mut line = PathBuilder::stroke(px(1.5));
            shade.move_to(point(at(points[0]).x, area.bottom()));
            line.move_to(at(points[0]));
            shade.line_to(at(points[0]));
            for next in &points[1..] {
                shade.line_to(at(*next));
                line.line_to(at(*next));
            }
            shade.line_to(point(at(points[points.len() - 1]).x, area.bottom()));
            shade.close();
            if let Ok(shade) = shade.build() {
                window.paint_path(shade, color.opacity(0.16));
            }
            if let Ok(line) = line.build() {
                window.paint_path(line, color);
            }
        },
    )
    .flex_none()
    .w(px(112.))
    .h(px(28.))
}

/// Memory by agent, then everything else, then what is free, hatched.
pub fn memory(sample: &MachineSample, order: &[AgentId], cx: &App) -> impl IntoElement + use<> {
    let total = sample.memory_total.max(1) as f32;
    let used = (sample.memory_used as f32 / total).min(1.);
    let of = |agent: &AgentId| {
        let loads = sample.agents.iter().filter(|a| a.agent == *agent);
        loads.map(|a| a.memory_bytes).sum::<u64>() as f32 / total
    };
    let agents: Vec<(Mark, f32)> = order.iter().map(|a| (Mark::of(*a, cx), of(a))).collect();
    let sum: f32 = agents.iter().map(|(_, share)| share).sum();
    // Memory that programs share is counted for each of them, but not in the total.
    let fit = if sum > used { used / sum } else { 1. };
    let (others, free) = (cx.hush().load[0], empty(cx));
    let label = format!("Memory, {:.0}% used", used * 100.);
    div()
        .id("memory")
        .role(Role::ProgressIndicator)
        .aria_label(label)
        .aria_min_numeric_value(0.)
        .aria_max_numeric_value(100.)
        .aria_numeric_value(f64::from(used * 100.))
        .w_full()
        .h(px(10.))
        .child(
            canvas(
                |_, _, _| (),
                move |area, _, window, _| {
                    let scale = window.scale_factor(); // the hatching counts device pixels
                    let round = px(3.);
                    let hatch = pattern_slash(others.opacity(0.7), 1. * scale, 3. * scale);
                    window.paint_quad(fill(area, free).corner_radii(round));
                    window.paint_quad(fill(area, hatch).corner_radii(round));
                    let mut from = px(0.);
                    let parts = agents
                        .iter()
                        .map(|(mark, share)| (Some(*mark), share * fit));
                    for (mark, share) in parts.chain([(None, (used - sum * fit).max(0.))]) {
                        let width = area.size.width * share;
                        if width < px(1.) {
                            continue;
                        }
                        // A hair of the surface keeps neighbours apart.
                        let shown = (width - px(1.)).max(px(1.));
                        let part = Bounds::new(
                            area.origin + point(from, px(0.)),
                            size(shown, area.size.height),
                        );
                        let left = if from == px(0.) { round } else { px(1.) };
                        let corners = Corners {
                            top_left: left,
                            bottom_left: left,
                            top_right: px(1.),
                            bottom_right: px(1.),
                        };
                        match mark {
                            Some(mark) => mark.paint(part, corners, window),
                            None => {
                                window.paint_quad(fill(part, others).corner_radii(corners));
                            }
                        }
                        from += width;
                    }
                },
            )
            .size_full(),
        )
}

/// One line per core, as high as its load, in the colour of the agent that holds it.
pub fn skyline(cores: Vec<(f32, Option<Hsla>)>, cx: &App) -> impl IntoElement + use<> {
    let (track, free) = (empty(cx), cx.hush().load[0]);
    canvas(
        |_, _, _| (),
        move |area, _, window, _| {
            let each = area.size.width / cores.len().max(1) as f32;
            let gap = if each >= px(4.) { px(1.) } else { px(0.) };
            for (i, (load, holder)) in cores.iter().enumerate() {
                let x = area.left() + each * i as f32;
                let column = |height: Pixels| {
                    Bounds::new(point(x, area.bottom() - height), size(each - gap, height))
                };
                let back = holder.map_or(track, |color| color.opacity(0.28));
                window.paint_quad(fill(column(area.size.height), back));
                let height = area.size.height * (load / 100.).clamp(0., 1.);
                window.paint_quad(fill(column(height), holder.unwrap_or(free)));
            }
        },
    )
    .w_full()
    .h(px(20.))
}
