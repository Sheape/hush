//! Smooth curves through hand-placed points.
//!
//! Only `+ - * / sqrt` are used here and in the pen. IEEE 754 defines those
//! exactly, so every platform draws the same bytes; `sin` and friends vary.

use std::ops::{Add, Mul, Sub};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Vec2 {
    pub x: f32,
    pub y: f32,
}

pub const fn v(x: f32, y: f32) -> Vec2 {
    Vec2 { x, y }
}

impl Vec2 {
    pub fn len(self) -> f32 {
        (self.x * self.x + self.y * self.y).sqrt()
    }

    pub fn unit(self) -> Vec2 {
        self * (1.0 / self.len().max(1e-3))
    }

    /// A quarter turn: the side a stroke's left edge falls on.
    pub fn normal(self) -> Vec2 {
        v(-self.y, self.x)
    }
}

impl Add for Vec2 {
    type Output = Vec2;
    fn add(self, o: Vec2) -> Vec2 {
        v(self.x + o.x, self.y + o.y)
    }
}
impl Sub for Vec2 {
    type Output = Vec2;
    fn sub(self, o: Vec2) -> Vec2 {
        v(self.x - o.x, self.y - o.y)
    }
}
impl Mul<f32> for Vec2 {
    type Output = Vec2;
    fn mul(self, k: f32) -> Vec2 {
        v(self.x * k, self.y * k)
    }
}

/// A point the curve passes through, smoothly unless it is a corner.
#[derive(Debug, Clone, Copy)]
pub struct Node {
    pub at: Vec2,
    pub corner: bool,
}

/// `through![0 0, 10 5, 20 0 K]`: points a curve passes through; `K` makes a corner.
macro_rules! through {
    (@corner) => { false };
    (@corner K) => { true };
    ($($x:literal $y:literal $($corner:ident)?),+ $(,)?) => {
        &[$($crate::curve::Node {
            at: $crate::curve::Vec2 { x: $x as f32, y: $y as f32 },
            corner: through!(@corner $($corner)?),
        }),+]
    };
}
pub(crate) use through;

#[derive(Debug, Clone, Copy)]
pub struct Cubic(pub [Vec2; 4]);

impl Cubic {
    pub fn at(&self, t: f32) -> Vec2 {
        let [a, b, c, d] = self.0;
        let s = 1.0 - t;
        a * (s * s * s) + b * (3.0 * s * s * t) + c * (3.0 * s * t * t) + d * (t * t * t)
    }

    pub fn rough_len(&self) -> f32 {
        let [a, b, c, d] = self.0;
        (b - a).len() + (c - b).len() + (d - c).len()
    }
}

/// The curve through `nodes`, split into one run per stretch between corners.
/// A closed curve without corners is a single run that ends where it starts.
pub fn spline(nodes: &[Node], closed: bool) -> Vec<Vec<Cubic>> {
    let n = nodes.len();
    if !closed {
        return split_at_corners(nodes);
    }
    match nodes.iter().position(|node| node.corner) {
        Some(first) => {
            let turned: Vec<Node> = (0..=n).map(|i| nodes[(first + i) % n]).collect();
            split_at_corners(&turned)
        }
        None => {
            let at = |i: usize| nodes[i % n].at;
            vec![
                (0..n)
                    .map(|i| segment(at(i + n - 1), at(i), at(i + 1), at(i + 2)))
                    .collect(),
            ]
        }
    }
}

fn split_at_corners(nodes: &[Node]) -> Vec<Vec<Cubic>> {
    let mut runs = vec![];
    let mut start = 0;
    for end in 1..nodes.len() {
        if nodes[end].corner || end == nodes.len() - 1 {
            runs.push(open_run(&nodes[start..=end]));
            start = end;
        }
    }
    runs
}

fn open_run(nodes: &[Node]) -> Vec<Cubic> {
    let p: Vec<Vec2> = nodes.iter().map(|n| n.at).collect();
    let last = p.len() - 1;
    if last == 1 {
        return vec![segment(p[0] * 2.0 - p[1], p[0], p[1], p[1] * 2.0 - p[0])];
    }
    // Continue the bend past each end, so ends curve instead of going flat.
    let beyond = |a: Vec2, b: Vec2, c: Vec2| a * 2.5 - b * 2.0 + c * 0.5;
    let before = beyond(p[0], p[1], p[2]);
    let after = beyond(p[last], p[last - 1], p[last - 2]);
    (0..last)
        .map(|i| {
            let prev = if i == 0 { before } else { p[i - 1] };
            let next = if i + 1 == last { after } else { p[i + 2] };
            segment(prev, p[i], p[i + 1], next)
        })
        .collect()
}

/// Centripetal Catmull-Rom from `b` to `c`, which never loops or overshoots
/// however unevenly the points are spaced.
fn segment(a: Vec2, b: Vec2, c: Vec2, d: Vec2) -> Cubic {
    let step = |p: Vec2, q: Vec2| (q - p).len().sqrt().max(1e-3);
    let (d1, d2, d3) = (step(a, b), step(b, c), step(c, d));
    let control = |near: f32, before: Vec2, from: Vec2, to: Vec2| {
        (to * (near * near) - before * (d2 * d2)
            + from * (2.0 * near * near + 3.0 * near * d2 + d2 * d2))
            * (1.0 / (3.0 * near * (near + d2)))
    };
    Cubic([b, control(d1, a, b, c), control(d3, d, c, b), c])
}
