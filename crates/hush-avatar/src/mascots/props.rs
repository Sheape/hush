//! What the animals share: eyes, crab mouths, and things that show a mood.

use super::Mood;
use crate::{
    curve::through,
    palette::Tone,
    pen::Mark::{self, *},
};

pub struct Eyes {
    /// The same on both sides, so highlights fall from one light.
    pub both: &'static [Mark],
    /// Mirrored for the far eye.
    pub mirrored: &'static [Mark],
}

const GLOSSY: &[Mark] = &[
    Dot(Tone::Ink, 0.0, 0.0, 9.6, 12.0),
    Dot(Tone::Paper, 2.8, -4.8, 3.6, 4.0),
    Dot(Tone::Paper, -3.2, 5.0, 1.8, 1.8),
];

pub fn eyes(mood: Mood) -> Eyes {
    let (both, mirrored): (&[Mark], &[Mark]) = match mood {
        Mood::Idle => (GLOSSY, &[]),
        Mood::Happy => (
            &[Line(Tone::Ink, 5.8, through![-11 5, -5 -6, 5 -6, 11 5])],
            &[],
        ),
        Mood::Asleep => (
            &[Line(Tone::Ink, 5.4, through![-11 0, -5 6, 5 6, 11 0])],
            &[],
        ),
        Mood::Working => (
            &[
                Ring(Tone::Paint(0xFFF4E6), 4.4, 0.0, 0.0, 16.0, 16.0),
                Dot(Tone::Ink, 0.0, 3.5, 7.0, 8.4),
                Dot(Tone::Paper, 2.4, 0.4, 2.6, 2.8),
            ],
            &[],
        ),
        Mood::Worried => (
            &[
                Dot(Tone::Ink, 0.0, 1.0, 8.0, 10.0),
                Dot(Tone::Paper, 2.4, -3.0, 3.0, 3.4),
            ],
            &[Line(Tone::Ink, 5.0, through![-12 - 13, -3 - 17, 7 - 23])],
        ),
    };
    Eyes { both, mirrored }
}

/// A crab's mouth, measured from between its eyes.
pub fn mouth(mood: Mood) -> &'static [Mark] {
    match mood {
        Mood::Idle => &[Line(Tone::Ink, 5.0, through![-8 9, -3 14, 4 14, 9 8])],
        Mood::Happy => &[
            Shape(Tone::Ink, through![-13 6 K, 0 9, 13 6 K, 9 18, 0 22, -9 18]),
            Dot(Tone::Paint(0xEB7A8B), 0.5, 18.0, 6.0, 3.4),
        ],
        Mood::Asleep => &[Shape(Tone::Ink, through![-3 14, 1 11, 5 14, 1 18])],
        Mood::Working => &[Line(Tone::Ink, 4.8, through![-6 21, 1 22, 7 20])],
        Mood::Worried => &[Line(
            Tone::Ink,
            4.8,
            through![-13 15, -7 11, 0 15, 7 11, 13 15],
        )],
    }
}

const SLATE: Tone = Tone::Paint(0x7F849C);

/// The back of a laptop, wide enough to hide whatever is typing.
pub const LAPTOP: [Mark; 4] = [
    Shape(
        SLATE,
        through![82 162 K, 120 160, 158 162 K, 163 204 K, 77 204 K],
    ),
    Shape(
        Tone::Paint(0xA6ADC8),
        through![62 204 K, 178 204 K, 174 213, 120 215, 66 213],
    ),
    Line(Tone::Paper, 5.0, through![106 175, 116 182 K, 106 190]),
    Line(Tone::Paper, 5.0, through![121 191, 134 191]),
];

/// Letters breathed out by a sleeper, up and to the right.
pub const ZS: [Mark; 2] = [
    Line(Tone::Ink, 5.0, through![168 62, 186 60 K, 171 80 K, 190 78]),
    Line(Tone::Ink, 4.2, through![152 40, 165 38 K, 154 53 K, 167 51]),
];

pub const SWEAT: Mark = Shape(
    Tone::Paint(0xEAF8FD),
    through![174 70 K, 184 86, 179 95, 169 94, 165 85],
);
