//! The lines on the map, from who handed over work to who does it.

use gpui_kit::{prelude::*, *};
use std::time::Duration;

const WIDTH: Pixels = px(2.6);
/// Pieces a curve is cut into to lay dashes along it.
const PIECES: usize = 48;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// The work is done.
    Solid,
    /// Someone is at it: dashes that move towards them.
    Moving,
    /// It has not begun.
    Dots,
    /// It ended before it was done.
    Pale,
}

#[derive(Clone, Copy)]
pub struct Line {
    pub from: Point<Pixels>,
    pub to: Point<Pixels>,
    /// It leaves downwards, along a list.
    pub down: bool,
    pub color: Hsla,
    pub kind: Kind,
}

impl Line {
    fn bends(&self) -> (Point<Pixels>, Point<Pixels>) {
        if self.down {
            return (point(self.from.x, self.to.y), point(self.from.x, self.to.y));
        }
        let half = (self.to.x - self.from.x) * 0.55;
        (
            point(self.from.x + half, self.from.y),
            point(self.to.x - half, self.to.y),
        )
    }

    fn at(&self, t: f32) -> Point<Pixels> {
        let (a, b) = self.bends();
        let u = 1. - t;
        self.from * (u * u * u)
            + a * (3. * u * u * t)
            + b * (3. * u * t * t)
            + self.to * (t * t * t)
    }

    fn paint(&self, origin: Point<Pixels>, moved: f32, window: &mut Window) {
        let round = PathStyle::Stroke(StrokeOptions {
            line_width: WIDTH.into(),
            line_cap: LineCap::Round,
            line_join: LineJoin::Round,
            ..Default::default()
        });
        let mut pen = PathBuilder::default().with_style(round);
        match self.kind {
            Kind::Solid | Kind::Pale => {
                let (a, b) = self.bends();
                pen.move_to(origin + self.from);
                pen.cubic_bezier_to(origin + self.to, origin + a, origin + b);
            }
            Kind::Moving => self.dashes(&mut pen, origin, 13., 8., moved),
            Kind::Dots => self.dashes(&mut pen, origin, 1., 8., 0.),
        }
        let tip = origin + self.to;
        pen.move_to(tip + point(px(-8.), px(-6.)));
        pen.line_to(tip);
        pen.line_to(tip + point(px(-8.), px(6.)));
        let color = match self.kind {
            Kind::Pale => self.color.opacity(0.5),
            _ => self.color,
        };
        if let Ok(path) = pen.build() {
            window.paint_path(path, color);
        }
    }

    /// `moved` is how far they have gone, from 0 to 1 of a dash and its gap.
    fn dashes(&self, pen: &mut PathBuilder, origin: Point<Pixels>, on: f32, off: f32, moved: f32) {
        let period = on + off;
        let mut along = period * (1. - moved);
        let mut last = self.from;
        let mut drawing = false;
        for piece in 1..=PIECES {
            let next = self.at(piece as f32 / PIECES as f32);
            let step = (next - last).magnitude() as f32;
            // A piece can hold several ends of dashes.
            let mut done = 0.;
            while done < step {
                let phase = (along + done) % period;
                let inside = phase < on;
                let until = if inside { on - phase } else { period - phase };
                let to = (done + until.max(0.01)).min(step);
                let place = |at: f32| origin + last + (next - last) * (at / step);
                if inside {
                    if !drawing {
                        pen.move_to(place(done));
                    }
                    pen.line_to(place(to));
                }
                drawing = inside && to >= step;
                done = to;
            }
            along += step;
            last = next;
        }
    }
}

/// Draws them over the whole of its parent.
pub fn lines(lines: Vec<Line>) -> AnyElement {
    let moves = lines.iter().any(|line| line.kind == Kind::Moving);
    let board = div().absolute().inset_0();
    let draw = move |board: Div, moved: f32| {
        let lines = lines.clone();
        board.child(
            canvas(
                |_, _, _| {},
                move |area, _, window, _| {
                    for line in &lines {
                        line.paint(area.origin, moved, window);
                    }
                },
            )
            .size_full(),
        )
    };
    if !moves {
        return draw(board, 0.).into_any_element();
    }
    let march = Animation::new(Duration::from_millis(1200))
        .repeat_synced()
        .with_max_fps(12.);
    board
        .with_animation("lines", march, draw)
        .into_any_element()
}
