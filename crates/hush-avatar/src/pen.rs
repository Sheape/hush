use crate::{
    curve::{Cubic, Node, Vec2, spline, v},
    palette::{Palette, Rgb, Tone, css},
    rng::Rng,
};
use std::fmt::Write;

const SIZE: f32 = 240.0;
const SCALE: f32 = 10.0;

const OUTLINE: f32 = 5.6;
const WOBBLE: f32 = 0.7;

type Path = &'static [Node];

pub enum Mark {
    Shape(Tone, Path),
    Fill(Tone, Path),
    Open(Tone, Path),
    Line(Tone, f32, Path),
    Curls(Tone, f32, Path),
    Braid(f32, Path),
    Lock(f32, Path),
    Dot(Tone, f32, f32, f32, f32),
    Ring(Tone, f32, f32, f32, f32, f32),
    Clip(Path, &'static [Mark]),
}

pub struct Pen<'a> {
    pub out: String,
    palette: &'a Palette,
    hand: Rng,
    seed: u64,
    clips: u32,
}

impl<'a> Pen<'a> {
    pub fn new(seed: u64, palette: &'a Palette, hand: Rng) -> Self {
        Self {
            out: String::with_capacity(32 * 1024),
            palette,
            hand,
            seed,
            clips: 0,
        }
    }

    pub fn begin(&mut self, background: Rgb) {
        let side = (SIZE * SCALE) as i32;
        let _ = write!(
            self.out,
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {side} {side}"><path d="M0 0H{side}V{side}H0Z" fill="{}"/>"#,
            css(background),
        );
    }

    pub fn finish(mut self) -> String {
        self.out.push_str("</svg>");
        self.out
    }

    pub fn draw(&mut self, marks: &[Mark]) {
        self.draw_at(marks, v(0.0, 0.0), false);
    }

    pub fn draw_at(&mut self, marks: &[Mark], origin: Vec2, flip: bool) {
        for mark in marks {
            self.mark(mark, origin, flip);
        }
    }

    pub fn draw_inside(&mut self, path: &[Node], marks: &[Mark]) {
        let id = format!("a{:x}-{}", self.seed, self.clips);
        self.clips += 1;
        let _ = write!(self.out, r#"<clipPath id="{id}"><path d=""#);
        self.cubics(&spline(path, true));
        let _ = write!(self.out, r#""/></clipPath><g clip-path="url(#{id})">"#);
        self.draw(marks);
        self.out.push_str("</g>");
    }

    fn mark(&mut self, mark: &Mark, origin: Vec2, flip: bool) {
        let side = if flip { -1.0 } else { 1.0 };
        match *mark {
            Mark::Shape(tone, path) => {
                let runs = spline(&self.place(path, origin, side), true);
                self.fill(tone, &runs);
                self.outline(&runs);
            }
            Mark::Fill(tone, path) => {
                let runs = spline(&self.place(path, origin, side), true);
                self.fill(tone, &runs);
            }
            Mark::Open(tone, path) => {
                let runs = spline(&self.place(path, origin, side), false);
                self.fill(tone, &runs);
                for run in &runs {
                    self.stroke(Tone::Ink, OUTLINE, Taper::Ends, run);
                }
            }
            Mark::Line(tone, weight, path) => {
                for run in spline(&self.place(path, origin, side), false) {
                    self.stroke(tone, weight, Taper::Ends, &run);
                }
            }
            Mark::Curls(tone, size, path) => {
                let guide = spline(&self.place(path, origin, side), true);
                let runs = spline(&self.curl(&guide, size), true);
                for run in &runs {
                    self.stroke(Tone::Ink, OUTLINE * 1.7, Taper::None, run);
                }
                self.fill(tone, &runs);
            }
            Mark::Braid(width, path) => {
                let guide = spline(&self.place(path, origin, side), false);
                self.braid(&guide, width);
            }
            Mark::Lock(width, path) => {
                let runs = spline(&self.place(path, origin, side), false);
                for run in &runs {
                    self.stroke(Tone::Ink, width + 4.5, Taper::None, run);
                    self.stroke(Tone::Hair, width - 4.5, Taper::None, run);
                }
                let beads = walk(&runs, width * 1.6);
                for pair in beads.windows(2).skip(1) {
                    let along = (pair[1] - pair[0]).unit();
                    let across = along.normal() * (width * 0.3);
                    let bow = along * (width * 0.22);
                    let (a, m, b) = (pair[0] - across, pair[0] + bow, pair[0] + across);
                    let rung = spline(&[smooth(a), smooth(m), smooth(b)], false);
                    self.stroke(Tone::Strand, 2.6, Taper::Ends, &rung[0]);
                }
            }
            Mark::Dot(tone, x, y, rx, ry) => {
                let runs = spline(&self.ellipse(origin + v(x * side, y), rx, ry), true);
                self.fill(tone, &runs);
            }
            Mark::Ring(tone, weight, x, y, rx, ry) => {
                let runs = spline(&self.ellipse(origin + v(x * side, y), rx, ry), true);
                self.fill(tone, &runs);
                self.stroke(Tone::Ink, weight, Taper::None, &runs[0]);
            }
            Mark::Clip(path, marks) => {
                self.draw_inside(path, marks);
            }
        }
    }

    fn place(&mut self, path: &[Node], origin: Vec2, side: f32) -> Vec<Node> {
        path.iter()
            .map(|node| Node {
                at: origin
                    + v(
                        node.at.x * side + self.hand.signed() * WOBBLE,
                        node.at.y + self.hand.signed() * WOBBLE,
                    ),
                corner: node.corner,
            })
            .collect()
    }

    fn curl(&mut self, guide: &[Vec<Cubic>], size: f32) -> Vec<Node> {
        let points = walk(guide, size);
        let n = points.len() - 1;
        let area: f32 = points
            .windows(2)
            .map(|p| p[0].x * p[1].y - p[1].x * p[0].y)
            .sum();
        let outward = if area > 0.0 { -1.0 } else { 1.0 };
        let mut nodes = Vec::with_capacity(n * 4);
        for i in 0..n {
            let (a, b) = (points[i], points[(i + 1) % n]);
            let bulge = (b - a).normal() * (outward * (0.46 + 0.12 * self.hand.signed()));
            nodes.push(Node {
                at: a,
                corner: true,
            });
            for (along, height) in [(0.06, 0.62), (0.5, 1.0), (0.94, 0.62)] {
                nodes.push(smooth(a + (b - a) * along + bulge * height));
            }
        }
        nodes
    }

    fn braid(&mut self, guide: &[Vec<Cubic>], width: f32) {
        let points = walk(guide, width * 0.72);
        let lobes: Vec<[Node; 6]> = points
            .windows(2)
            .enumerate()
            .map(|(i, pair)| {
                let along = (pair[1] - pair[0]).unit();
                let lean = if i % 2 == 0 { 1.0 } else { -1.0 };
                let across = along.normal() * lean;
                let centre = (pair[0] + pair[1]) * 0.5 + across * (width * 0.15);
                [
                    (-0.44, 0.44),
                    (-0.32, -0.12),
                    (0.08, -0.50),
                    (0.44, -0.30),
                    (0.38, 0.18),
                    (0.0, 0.50),
                ]
                .map(|(a, b)| smooth(centre + across * (a * width) + along * (b * width)))
            })
            .collect();
        for lobe in &lobes {
            self.outline(&spline(lobe, true));
        }
        for lobe in lobes.iter().rev() {
            self.fill(Tone::Hair, &spline(lobe, true));
            let centre = (lobe[1].at + lobe[4].at) * 0.5;
            let edge = [lobe[3], lobe[4], lobe[5], lobe[0]]
                .map(|node| smooth(centre + (node.at - centre) * 0.8));
            self.stroke(Tone::Crease, 3.0, Taper::Ends, &spline(&edge, false)[0]);
        }
    }

    fn ellipse(&mut self, c: Vec2, rx: f32, ry: f32) -> [Node; 8] {
        const D: f32 = std::f32::consts::FRAC_1_SQRT_2;
        const RING: [(f32, f32); 8] = [
            (1.0, 0.0),
            (D, D),
            (0.0, 1.0),
            (-D, D),
            (-1.0, 0.0),
            (-D, -D),
            (0.0, -1.0),
            (D, -D),
        ];
        RING.map(|(x, y)| {
            let off = 1.0 + 0.035 * self.hand.signed();
            smooth(c + v(x * rx, y * ry) * off)
        })
    }

    fn fill(&mut self, tone: Tone, runs: &[Vec<Cubic>]) {
        self.out.push_str("<path d=\"");
        self.cubics(runs);
        let _ = write!(self.out, "\" fill=\"{}\"/>", self.palette.get(tone));
    }

    fn cubics(&mut self, runs: &[Vec<Cubic>]) {
        let mut first = true;
        for Cubic([a, b, c, d]) in runs.iter().flatten() {
            if first {
                self.out.push('M');
                self.point(*a);
                first = false;
            }
            self.out.push('C');
            self.point(*b);
            self.point(*c);
            self.point(*d);
        }
        self.out.push('Z');
    }

    fn point(&mut self, p: Vec2) {
        let (x, y) = ((p.x * SCALE).round() as i32, (p.y * SCALE).round() as i32);
        let _ = write!(self.out, "{x} {y} ");
    }

    fn outline(&mut self, runs: &[Vec<Cubic>]) {
        for run in runs {
            self.stroke(Tone::Ink, OUTLINE, Taper::None, run);
        }
    }

    fn stroke(&mut self, tone: Tone, weight: f32, taper: Taper, run: &[Cubic]) {
        let points = walk(std::slice::from_ref(&run.to_vec()), 4.0);
        let last = points.len() - 1;
        let drift: [f32; 4] = std::array::from_fn(|_| 1.0 + 0.09 * self.hand.signed());

        let mut left = Vec::with_capacity(points.len() + 2);
        let mut right = Vec::with_capacity(points.len() + 2);
        for (i, &p) in points.iter().enumerate() {
            let dir = (points[(i + 1).min(last)] - points[i.saturating_sub(1)]).unit();
            let t = i as f32 / last as f32;
            let nib = 0.84 + 0.3 * dir.y * dir.y;
            let half = weight * 0.5 * nib * blend(&drift, t) * taper.at(t);
            let mut edge = |at: Vec2| {
                left.push(at + dir.normal() * half);
                right.push(at - dir.normal() * half);
            };
            if i == 0 {
                edge(p - dir * half);
            }
            edge(p);
            if i == last {
                edge(p + dir * half);
            }
        }
        left.extend(right.into_iter().rev());

        self.out.push_str("<path d=\"M");
        let n = left.len();
        self.point((left[n - 1] + left[0]) * 0.5);
        for i in 0..n {
            self.out.push('Q');
            self.point(left[i]);
            self.point((left[i] + left[(i + 1) % n]) * 0.5);
        }
        let _ = write!(self.out, "Z\" fill=\"{}\"/>", self.palette.get(tone));
    }
}

#[derive(Clone, Copy)]
enum Taper {
    None,
    Ends,
}

impl Taper {
    fn at(self, t: f32) -> f32 {
        match self {
            Self::None => 1.0,
            Self::Ends => {
                let rise = (0.72 + t * 1.6).min(1.0);
                let fall = (0.55 + (1.0 - t) * 1.3).min(1.0);
                rise * fall
            }
        }
    }
}

fn smooth(at: Vec2) -> Node {
    Node { at, corner: false }
}

fn blend(knots: &[f32; 4], t: f32) -> f32 {
    let x = t * 3.0;
    let i = (x as usize).min(2);
    let f = x - i as f32;
    let f = f * f * (3.0 - 2.0 * f);
    knots[i] * (1.0 - f) + knots[i + 1] * f
}

fn walk(runs: &[Vec<Cubic>], step: f32) -> Vec<Vec2> {
    let mut fine = vec![];
    for cubic in runs.iter().flatten() {
        if fine.is_empty() {
            fine.push(cubic.at(0.0));
        }
        let n = (cubic.rough_len() / 1.5).ceil().max(2.0) as usize;
        fine.extend((1..=n).map(|i| cubic.at(i as f32 / n as f32)));
    }
    let total: f32 = fine.windows(2).map(|p| (p[1] - p[0]).len()).sum();
    let count = (total / step).round().max(5.0) as usize;

    let mut points = Vec::with_capacity(count + 1);
    points.push(fine[0]);
    let mut travelled = 0.0;
    for p in fine.windows(2) {
        let len = (p[1] - p[0]).len();
        while points.len() < count {
            let goal = total * points.len() as f32 / count as f32;
            if travelled + len < goal {
                break;
            }
            points.push(p[0] + (p[1] - p[0]) * ((goal - travelled) / len));
        }
        travelled += len;
    }
    points.push(fine[fine.len() - 1]);
    points
}
