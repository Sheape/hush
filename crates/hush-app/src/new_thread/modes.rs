//! The six ways to divide work, each as a card with a drawing of who talks to whom.

use super::setup::Mode;
use crate::{
    theme::ActiveHush as _,
    ui::{AgentAvatar, AvatarSize},
};
use gpui_kit::{
    component::{ActiveTheme as _, StyledExt as _, v_flex},
    prelude::*,
    *,
};
use std::rc::Rc;

/// The drawings' own coordinates.
const WIDTH: f32 = 184.;
const HEIGHT: f32 = 64.;

type Choose = Rc<dyn Fn(&mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct ModeCard {
    mode: Mode,
    chosen: bool,
    on_choose: Choose,
}

impl ModeCard {
    pub fn new(
        mode: Mode,
        chosen: bool,
        on_choose: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            mode,
            chosen,
            on_choose: Rc::new(on_choose),
        }
    }
}

impl RenderOnce for ModeCard {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let (accent, ring, hover) = (theme.primary, theme.ring, theme.list_hover);
        let edge = if self.chosen {
            accent
        } else {
            cx.hush().hairline
        };
        v_flex()
            .id(("mode", self.mode as usize))
            .role(Role::RadioButton)
            .aria_label(format!("{}. {}", self.mode.title(), self.mode.when()))
            .aria_selected(self.chosen)
            .tab_index(0)
            .flex_1()
            .min_w(px(208.))
            .p_3()
            .gap_2()
            .rounded(theme.radius_lg)
            .border_1()
            .border_color(edge)
            .cursor_pointer()
            .when(self.chosen, |this| this.bg(accent.opacity(0.08)))
            .when(!self.chosen, |this| this.hover(|this| this.bg(hover)))
            .focus_visible(|this| this.border_color(ring))
            .child(drawing(self.mode, self.chosen, cx))
            .child(
                v_flex()
                    .gap(px(2.))
                    .child(div().font_semibold().child(self.mode.title()))
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(self.mode.when()),
                    ),
            )
            .on_click({
                let choose = self.on_choose;
                move |_, window, cx| choose(window, cx)
            })
            .test_support()
    }
}

/// A face at a point, and how wide it is.
type Face = (u64, (f32, f32), AvatarSize);

enum Line {
    /// Between two faces, with an arrow at its end, or at both.
    Straight(usize, usize, bool),
    /// The same, bent upwards or downwards by so much.
    Bent(usize, usize, f32),
    /// From a face to a result of its own.
    Out(usize, (f32, f32)),
}

const LEAD: u64 = 101;

fn sketch(mode: Mode) -> (Vec<Face>, Vec<Line>) {
    use AvatarSize::{Large, Medium, Small};
    match mode {
        Mode::Solo => (vec![(LEAD, (92., 32.), Large)], vec![]),
        Mode::Orchestrator => (
            vec![
                (LEAD, (40., 32.), Medium),
                (102, (144., 10.), Small),
                (103, (144., 32.), Small),
                (104, (144., 54.), Small),
            ],
            (1..4).map(|to| Line::Straight(0, to, false)).collect(),
        ),
        Mode::Lanes => (
            vec![
                (LEAD, (40., 10.), Small),
                (102, (40., 32.), Small),
                (103, (40., 54.), Small),
            ],
            [10., 32., 54.]
                .into_iter()
                .enumerate()
                .map(|(at, y)| Line::Out(at, (144., y)))
                .collect(),
        ),
        Mode::Team => (
            vec![
                (LEAD, (92., 14.), Medium),
                (102, (40., 50.), Medium),
                (103, (144., 50.), Medium),
            ],
            vec![
                Line::Straight(0, 1, true),
                Line::Straight(0, 2, true),
                Line::Straight(1, 2, true),
            ],
        ),
        Mode::Pipeline => (
            vec![
                (LEAD, (28., 32.), Medium),
                (102, (92., 32.), Medium),
                (103, (156., 32.), Medium),
            ],
            vec![Line::Straight(0, 1, false), Line::Straight(1, 2, false)],
        ),
        Mode::Review => (
            vec![(LEAD, (44., 32.), Medium), (102, (140., 32.), Medium)],
            vec![Line::Bent(0, 1, -20.), Line::Bent(1, 0, 20.)],
        ),
    }
}

fn drawing(mode: Mode, chosen: bool, cx: &App) -> impl IntoElement {
    let (faces, lines) = sketch(mode);
    let color = if chosen {
        cx.theme().primary
    } else {
        cx.hush().faint
    };
    let ends: Vec<((f32, f32), f32)> = faces
        .iter()
        .map(|(_, at, size)| (*at, f32::from(size.px()) / 2.))
        .collect();
    div().w_full().flex().justify_center().child(
        div()
            .relative()
            .flex_none()
            .w(px(WIDTH))
            .h(px(HEIGHT))
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, _| {
                        for line in &lines {
                            draw(line, &ends, bounds.origin, color, window);
                        }
                    },
                )
                .absolute()
                .size_full(),
            )
            .children(faces.into_iter().map(|(seed, (x, y), size)| {
                let half = f32::from(size.px()) / 2.;
                div()
                    .absolute()
                    .left(px(x - half))
                    .top(px(y - half))
                    .child(AgentAvatar::from_seed(seed).size(size))
            })),
    )
}

fn draw(
    line: &Line,
    faces: &[((f32, f32), f32)],
    origin: Point<Pixels>,
    color: Hsla,
    window: &mut Window,
) {
    /// Between a face and the line.
    const GAP: f32 = 5.;
    let at = |(x, y): (f32, f32)| origin + point(px(x), px(y));
    let mut path = PathBuilder::stroke(px(1.5));
    match *line {
        Line::Straight(from, to, both) => {
            let ((a, ra), (b, rb)) = (faces[from], faces[to]);
            let way = unit(a, b);
            let start = along(a, way, ra + GAP);
            let end = along(b, way, -(rb + GAP));
            path.move_to(at(start));
            path.line_to(at(end));
            tip(&mut path, end, way, &at);
            if both {
                tip(&mut path, start, (-way.0, -way.1), &at);
            }
        }
        Line::Bent(from, to, by) => {
            let ((a, ra), (b, rb)) = (faces[from], faces[to]);
            let bend = ((a.0 + b.0) / 2., (a.1 + b.1) / 2. + by * 1.6);
            let start = along(a, unit(a, bend), ra + GAP);
            let way = unit(bend, b);
            let end = along(b, way, -(rb + GAP));
            path.move_to(at(start));
            path.curve_to(at(end), at(bend));
            tip(&mut path, end, way, &at);
        }
        Line::Out(from, end) => {
            let (a, ra) = faces[from];
            path.move_to(at(along(a, (1., 0.), ra + GAP)));
            path.line_to(at((end.0 - 9., end.1)));
            let dot = Bounds::centered_at(at(end), size(px(9.), px(9.)));
            window.paint_quad(quad(
                dot,
                px(4.5),
                transparent_black(),
                px(1.5),
                color,
                BorderStyle::Solid,
            ));
            tip(&mut path, (end.0 - 9., end.1), (1., 0.), &at);
        }
    }
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
}

fn tip(
    path: &mut PathBuilder,
    end: (f32, f32),
    way: (f32, f32),
    at: &impl Fn((f32, f32)) -> Point<Pixels>,
) {
    const LENGTH: f32 = 5.;
    let back = along(end, way, -LENGTH);
    let side = (-way.1 * LENGTH * 0.7, way.0 * LENGTH * 0.7);
    path.move_to(at((back.0 + side.0, back.1 + side.1)));
    path.line_to(at(end));
    path.line_to(at((back.0 - side.0, back.1 - side.1)));
}

fn unit(from: (f32, f32), to: (f32, f32)) -> (f32, f32) {
    let (x, y) = (to.0 - from.0, to.1 - from.1);
    let length = x.hypot(y).max(1.);
    (x / length, y / length)
}

fn along(from: (f32, f32), way: (f32, f32), by: f32) -> (f32, f32) {
    (from.0 + way.0 * by, from.1 + way.1 * by)
}
