//! Mouths.

use crate::{
    curve::through,
    palette::Tone,
    pen::Mark::{self, *},
};

pub struct Mouth {
    pub weight: u32,
    pub marks: &'static [Mark],
    /// Goes with a beard: fits x 112 to 146, y 146 to 160: the gap a beard and moustache leave.
    pub small: bool,
}

const GRIN: &[crate::curve::Node] =
    through![107 145 K, 128 149, 149 143 K, 146 157, 131 166, 114 160];

pub static MOUTHS: &[Mouth] = &[
    // smile
    Mouth {
        weight: 6,
        marks: &[Line(
            Tone::Ink,
            5.0,
            through![111 148, 120 156, 134 157, 146 147],
        )],
        small: true,
    },
    // smirk
    Mouth {
        weight: 5,
        marks: &[
            Line(Tone::Ink, 5.0, through![114 154, 130 155, 145 147]),
            Line(Tone::Ink, 3.4, through![144 143, 149 148]),
        ],
        small: true,
    },
    // flat
    Mouth {
        weight: 3,
        marks: &[Line(Tone::Ink, 5.0, through![115 152, 128 151, 142 152])],
        small: true,
    },
    // grin
    Mouth {
        weight: 5,
        marks: &[
            Fill(Tone::Ink, GRIN),
            Clip(
                GRIN,
                &[
                    Fill(
                        Tone::Paper,
                        through![104 138 K, 152 136 K, 150 150, 129 155, 108 151],
                    ),
                    Dot(Tone::Lip, 131.0, 166.0, 11.0, 6.0),
                ],
            ),
            Shape(Tone::Ink, through![107 145 K, 128 149, 149 143 K, 128 149]),
            Line(
                Tone::Ink,
                4.6,
                through![149 143, 146 157, 131 166, 114 160, 107 145],
            ),
        ],
        small: false,
    },
    // teeth
    Mouth {
        weight: 3,
        marks: &[
            Shape(
                Tone::Paper,
                through![108 147 K, 128 149, 148 145 K, 143 158, 128 162, 113 158],
            ),
            Line(Tone::Ink, 2.6, through![111 153, 128 155, 146 152]),
        ],
        small: false,
    },
    // oh
    Mouth {
        weight: 2,
        marks: &[
            Shape(Tone::Ink, through![122 152, 129 146, 136 152, 129 160]),
            Dot(Tone::Lip, 129.0, 157.0, 4.0, 2.4),
        ],
        small: true,
    },
    // lips
    Mouth {
        weight: 4,
        marks: &[
            Shape(
                Tone::Lip,
                through![112 152 K, 122 145, 129 147, 136 144, 146 151 K, 137 160, 121 160],
            ),
            Line(
                Tone::Ink,
                3.2,
                through![113 152, 122 152, 129 154, 137 152, 145 151],
            ),
        ],
        small: false,
    },
    // pout
    Mouth {
        weight: 2,
        marks: &[
            Line(Tone::Ink, 4.8, through![116 154, 128 149, 141 153]),
            Line(Tone::Ink, 3.2, through![123 160, 129 161, 135 159]),
        ],
        small: true,
    },
    // tongue
    Mouth {
        weight: 2,
        marks: &[
            Shape(
                Tone::Lip,
                through![126 152 K, 126 162, 133 167, 140 161, 140 150 K],
            ),
            Line(Tone::Ink, 2.6, through![133 154, 133 160]),
            Line(Tone::Ink, 5.0, through![110 147, 120 154, 134 154, 147 146]),
        ],
        small: false,
    },
    // tiny
    Mouth {
        weight: 3,
        marks: &[Line(Tone::Ink, 5.0, through![121 151, 128 155, 136 150])],
        small: true,
    },
    // wobble
    Mouth {
        weight: 1,
        marks: &[Line(
            Tone::Ink,
            4.8,
            through![112 153, 119 149, 127 154, 135 149, 143 153],
        )],
        small: true,
    },
];
