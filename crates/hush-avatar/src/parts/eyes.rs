//! Eyes and brows, drawn around the origin and placed twice. The far one is
//! mirrored when `mirror` is set.

use crate::{
    curve::through,
    palette::Tone,
    pen::Mark::{self, *},
};

pub struct Eyes {
    pub weight: u32,
    pub near: &'static [Mark],
    /// `None` repeats the near eye.
    pub far: Option<&'static [Mark]>,
    pub mirror: bool,
    /// Has eye whites, so it still reads against deep skin at 20 px.
    pub whites: bool,
    /// Lashes, wings and other things that crowd a pair of glasses.
    pub ornate: bool,
}

const PLAIN: Eyes = Eyes {
    weight: 0,
    near: &[],
    far: None,
    mirror: false,
    whites: false,
    ornate: false,
};

pub static EYES: &[Eyes] = &[
    // dot
    Eyes {
        weight: 6,
        near: &[Dot(Tone::Ink, 0.0, 0.0, 5.0, 6.6)],
        ..PLAIN
    },
    // tall
    Eyes {
        weight: 4,
        near: &[
            Dot(Tone::Ink, 0.0, 0.0, 5.4, 8.6),
            Dot(Tone::Paper, 1.6, -3.6, 1.9, 2.3),
        ],
        ..PLAIN
    },
    // wide
    Eyes {
        weight: 5,
        near: &[
            Ring(Tone::Paper, 3.8, 0.0, 0.0, 9.6, 10.2),
            Dot(Tone::Ink, 2.5, 0.5, 4.8, 5.4),
        ],
        whites: true,
        ornate: true,
        ..PLAIN
    },
    // almond
    Eyes {
        weight: 5,
        near: &[
            Fill(
                Tone::Paper,
                through![-12 2 K, -4 -6, 5 -6, 12 1 K, 5 6, -5 6],
            ),
            Dot(Tone::Ink, 1.0, -0.4, 5.0, 6.0),
            Line(Tone::Ink, 4.6, through![-13 3, -5 -6, 5 -7, 13 1]),
        ],
        whites: true,
        ..PLAIN
    },
    // glance
    Eyes {
        weight: 4,
        near: &[
            Fill(Tone::Paper, through![-11 0, -5 -7, 5 -7, 11 0, 5 7, -5 7]),
            Dot(Tone::Ink, 5.0, 0.6, 5.0, 6.0),
            Line(Tone::Ink, 4.6, through![-12 0, -6 -7, 4 -8, 12 -2]),
        ],
        whites: true,
        ..PLAIN
    },
    // sleepy
    Eyes {
        weight: 3,
        near: &[
            Fill(Tone::Paper, through![-11 -1 K, 11 -1 K, 6 7, -6 7]),
            Fill(Tone::Ink, through![-4 -1 K, 7 -1 K, 5 6, -2 6]),
            Line(Tone::Ink, 4.8, through![-13 0, 0 -2, 13 0]),
            Line(Tone::Ink, 2.4, through![-7 - 8, 1 - 10, 9 - 8]),
        ],
        whites: true,
        ..PLAIN
    },
    // happy
    Eyes {
        weight: 4,
        near: &[Line(Tone::Ink, 5.0, through![-10 4, -4 -5, 4 -5, 10 4])],
        ..PLAIN
    },
    // serene
    Eyes {
        weight: 3,
        near: &[
            Line(Tone::Ink, 4.8, through![-11 -2, -4 5, 4 5, 11 -2]),
            Line(Tone::Ink, 3.0, through![-8 4, -11 8]),
            Line(Tone::Ink, 3.0, through![0 6, 0 11]),
            Line(Tone::Ink, 3.0, through![8 4, 11 8]),
        ],
        ornate: true,
        ..PLAIN
    },
    // lashes
    Eyes {
        weight: 5,
        near: &[
            Dot(Tone::Ink, 1.0, 1.0, 5.2, 7.0),
            Line(Tone::Ink, 4.6, through![-11 0, -5 -7, 4 -8, 10 -2]),
            Line(Tone::Ink, 3.4, through![-10 - 1, -16 - 4]),
            Line(Tone::Ink, 3.4, through![-6 - 6, -11 - 11]),
        ],
        mirror: true,
        ornate: true,
        ..PLAIN
    },
    // wink
    Eyes {
        weight: 2,
        near: &[Dot(Tone::Ink, 0.0, 0.0, 5.2, 7.4)],
        far: Some(&[Line(Tone::Ink, 5.0, through![-10 3, -3 -3, 4 -3, 10 3])]),
        ..PLAIN
    },
];

pub struct Brows {
    pub weight: u32,
    pub near: &'static [Mark],
    pub far: &'static [Mark],
}

pub static BROWS: &[Brows] = &[
    // soft
    Brows {
        weight: 5,
        near: &[Line(Tone::Ink, 4.6, through![-12 2, -3 -4, 9 -1])],
        far: &[Line(Tone::Ink, 4.6, through![-9 -1, 2 -4, 12 2])],
    },
    // straight
    Brows {
        weight: 4,
        near: &[Line(Tone::Ink, 6.0, through![-12 0, 0 -2, 10 0])],
        far: &[Line(Tone::Ink, 6.0, through![-10 0, 1 -2, 11 0])],
    },
    // bushy
    Brows {
        weight: 3,
        near: &[Fill(
            Tone::Ink,
            through![-14 4, -9 -4, 2 -6, 11 -2, 10 4, 0 2, -9 5],
        )],
        far: &[Fill(
            Tone::Ink,
            through![13 4, 9 -4, -2 -6, -10 -2, -9 4, 0 2, 8 5],
        )],
    },
    // raised
    Brows {
        weight: 3,
        near: &[Line(Tone::Ink, 4.8, through![-11 1, 0 0, 10 3])],
        far: &[Line(Tone::Ink, 4.8, through![-10 - 4, 1 - 10, 11 - 4])],
    },
    // worried
    Brows {
        weight: 2,
        near: &[Line(Tone::Ink, 4.6, through![-11 3, 0 0, 9 -6])],
        far: &[Line(Tone::Ink, 4.6, through![-9 -6, 0 0, 11 3])],
    },
    // stern
    Brows {
        weight: 3,
        near: &[Line(Tone::Ink, 5.8, through![-12 -4, 0 -2, 10 3])],
        far: &[Line(Tone::Ink, 5.8, through![-10 3, 0 -2, 11 -4])],
    },
    // short
    Brows {
        weight: 2,
        near: &[Line(Tone::Ink, 5.6, through![-5 - 2, 5 - 3])],
        far: &[Line(Tone::Ink, 5.6, through![-5 - 3, 5 - 2])],
    },
];
