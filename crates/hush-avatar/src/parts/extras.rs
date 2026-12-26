//! Small personal touches: marks on the skin, earrings, headphones.

use crate::{
    curve::through,
    palette::Tone,
    pen::Mark::{self, *},
};

pub struct Extra {
    pub weight: u32,
    pub marks: &'static [Mark],
    /// Sits where a beard would grow.
    pub on_cheek: bool,
    /// Sits where long hair falls.
    pub near_ear: bool,
    /// Hangs below the ear.
    pub dangles: bool,
}

pub static SKIN_MARKS: &[Extra] = &[
    // none
    Extra {
        weight: 12,
        marks: &[],
        on_cheek: false,
        near_ear: false,
        dangles: false,
    },
    // blush
    Extra {
        weight: 7,
        marks: &[
            Dot(Tone::Blush, 98.0, 137.0, 10.0, 6.0),
            Dot(Tone::Blush, 156.0, 136.0, 7.5, 6.0),
        ],
        on_cheek: true,
        near_ear: false,
        dangles: false,
    },
    // freckles
    Extra {
        weight: 4,
        marks: &[
            Dot(Tone::Shade, 94.0, 132.0, 2.4, 2.2),
            Dot(Tone::Shade, 102.0, 135.0, 2.4, 2.2),
            Dot(Tone::Shade, 96.0, 140.0, 2.2, 2.2),
            Dot(Tone::Shade, 109.0, 133.0, 2.2, 2.0),
            Dot(Tone::Shade, 151.0, 134.0, 2.4, 2.2),
            Dot(Tone::Shade, 159.0, 131.0, 2.2, 2.0),
            Dot(Tone::Shade, 157.0, 139.0, 2.4, 2.2),
        ],
        on_cheek: true,
        near_ear: false,
        dangles: false,
    },
    // mole
    Extra {
        weight: 3,
        marks: &[Dot(Tone::Ink, 154.0, 142.0, 2.6, 2.6)],
        on_cheek: true,
        near_ear: false,
        dangles: false,
    },
    // plaster
    Extra {
        weight: 1,
        marks: &[
            Shape(
                Tone::Paper,
                through![83 133, 87 127, 101 133, 104 138, 100 142, 86 137],
            ),
            Line(Tone::Ink, 2.4, through![92 131, 90 138]),
            Line(Tone::Ink, 2.4, through![98 133, 96 140]),
        ],
        on_cheek: true,
        near_ear: true,
        dangles: false,
    },
];

pub static EARRINGS: &[Extra] = &[
    // none
    Extra {
        weight: 9,
        marks: &[],
        on_cheek: false,
        near_ear: false,
        dangles: false,
    },
    // stud
    Extra {
        weight: 3,
        marks: &[Ring(Tone::Trim, 4.0, 70.0, 132.0, 4.4, 4.4)],
        on_cheek: false,
        near_ear: false,
        dangles: false,
    },
    // hoop
    Extra {
        weight: 3,
        marks: &[Line(
            Tone::Ink,
            4.0,
            through![70 129, 61 136, 62 147, 71 150, 77 142, 71 130],
        )],
        on_cheek: false,
        near_ear: false,
        dangles: true,
    },
    // drop
    Extra {
        weight: 2,
        marks: &[
            Line(Tone::Ink, 3.4, through![69 130, 69 138]),
            Shape(Tone::Trim, through![69 137 K, 76 149, 69 154, 62 149]),
        ],
        on_cheek: false,
        near_ear: false,
        dangles: true,
    },
];

/// Worn over close hair in place of an earring.
pub static HEADPHONES: &[Mark] = &[
    Line(
        Tone::Ink,
        13.0,
        through![66 104, 58 76, 74 44, 116 27, 158 38, 176 68, 175 100],
    ),
    Line(
        Tone::Trim,
        4.6,
        through![64 100, 58 76, 74 44, 116 27, 158 38, 176 68, 175 98],
    ),
    Shape(
        Tone::Accent,
        through![56 98, 72 92, 82 104, 82 124, 72 136, 56 130, 50 114],
    ),
    Line(Tone::Ink, 3.4, through![66 104, 72 114, 67 124]),
    Shape(
        Tone::Accent,
        through![167 98, 176 95, 182 112, 177 129, 168 128],
    ),
];
