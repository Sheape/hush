//! Glasses. The lenses sit in y 99 to 131, clear of brows, fringe and moustache.

use crate::{
    curve::through,
    palette::Tone,
    pen::Mark::{self, *},
};

pub struct Glasses {
    pub weight: u32,
    /// Drawn behind the eyes: a lens catches light, so eyes read on any skin.
    pub lenses: &'static [Mark],
    pub marks: &'static [Mark],
    /// Dark lenses: no eyes are drawn behind them.
    pub opaque: bool,
}

/// From the near lens to the ear.
const ARM: Mark = Line(Tone::Ink, 4.4, through![91 110, 82 107, 73 106]);
const CLEAR: &[Mark] = &[
    Dot(Tone::Lens, 107.0, 114.0, 14.5, 14.5),
    Dot(Tone::Lens, 147.5, 114.0, 14.5, 14.5),
];
const CLEAR_SQUARE: &[Mark] = &[
    Fill(
        Tone::Lens,
        through![91 102 K, 121 102 K, 118 127, 106 129, 94 127],
    ),
    Fill(
        Tone::Lens,
        through![133 102 K, 163 102 K, 160 127, 148 129, 136 127],
    ),
];
const CLEAR_CAT: &[Mark] = &[
    Fill(
        Tone::Lens,
        through![87 97 K, 104 100, 121 104 K, 120 121, 108 129, 95 124, 91 111],
    ),
    Fill(
        Tone::Lens,
        through![167 97 K, 150 100, 133 104 K, 134 121, 146 129, 159 124, 163 111],
    ),
];
const BRIDGE: Mark = Line(Tone::Ink, 4.4, through![121 112, 127 109, 133 112]);

pub static GLASSES: &[Glasses] = &[
    // round
    Glasses {
        weight: 5,
        lenses: CLEAR,
        marks: &[
            Line(
                Tone::Ink,
                4.6,
                through![91 114, 96 101, 107 97, 119 102, 123 114, 118 126, 107 130, 95 126, 91 113],
            ),
            Line(
                Tone::Ink,
                4.6,
                through![131 114, 136 101, 147 97, 159 102, 163 114, 158 126, 147 130, 135 126, 131 113],
            ),
            Line(Tone::Ink, 4.2, through![122 112, 127 109, 132 112]),
            ARM,
        ],
        opaque: false,
    },
    // square
    Glasses {
        weight: 4,
        lenses: CLEAR_SQUARE,
        marks: &[
            Line(
                Tone::Ink,
                5.0,
                through![90 101 K, 106 99, 122 101 K, 121 115, 118 128 K, 106 129, 94 128 K, 91 115, 90 101 K],
            ),
            Line(
                Tone::Ink,
                5.0,
                through![132 101 K, 148 99, 164 101 K, 163 115, 160 128 K, 148 129, 136 128 K, 133 115, 132 101 K],
            ),
            Line(Tone::Ink, 5.0, through![121 107, 127 105, 133 107]),
            ARM,
        ],
        opaque: false,
    },
    // cat-eye
    Glasses {
        weight: 3,
        lenses: CLEAR_CAT,
        marks: &[
            Line(
                Tone::Ink,
                5.6,
                through![87 97 K, 104 100, 121 104 K, 120 121, 108 129, 95 124, 91 111, 87 97 K],
            ),
            Line(
                Tone::Ink,
                5.6,
                through![167 97 K, 150 100, 133 104 K, 134 121, 146 129, 159 124, 163 111, 167 97 K],
            ),
            BRIDGE,
        ],
        opaque: false,
    },
    // half-rim
    Glasses {
        weight: 3,
        lenses: CLEAR_SQUARE,
        marks: &[
            Line(
                Tone::Ink,
                6.0,
                through![90 112, 91 102 K, 106 100, 122 102 K, 122 111],
            ),
            Line(
                Tone::Ink,
                6.0,
                through![132 111, 132 102 K, 148 100, 163 102 K, 164 112],
            ),
            Line(
                Tone::Ink,
                2.4,
                through![91 112, 96 126, 107 129, 118 125, 122 111],
            ),
            Line(
                Tone::Ink,
                2.4,
                through![132 111, 136 125, 147 129, 158 126, 163 112],
            ),
            BRIDGE,
            ARM,
        ],
        opaque: false,
    },
    // shades
    Glasses {
        weight: 2,
        lenses: &[],
        marks: &[
            Shape(
                Tone::Glass,
                through![89 102 K, 106 99, 122 102 K, 120 120, 107 130, 94 122],
            ),
            Shape(
                Tone::Glass,
                through![132 102 K, 148 99, 165 102 K, 160 122, 147 130, 134 120],
            ),
            Line(Tone::Paper, 3.4, through![97 113, 103 106]),
            Line(Tone::Paper, 3.4, through![140 113, 146 106]),
            Line(Tone::Ink, 5.4, through![121 105, 127 103, 133 105]),
            ARM,
        ],
        opaque: true,
    },
    // round-shades
    Glasses {
        weight: 1,
        lenses: &[],
        marks: &[
            Ring(Tone::Glass, 5.0, 107.0, 114.0, 15.0, 15.0),
            Ring(Tone::Glass, 5.0, 147.5, 114.0, 15.0, 15.0),
            Line(Tone::Paper, 3.4, through![99 113, 104 106]),
            Line(Tone::Paper, 3.4, through![139 113, 144 106]),
            BRIDGE,
            ARM,
        ],
        opaque: true,
    },
];
