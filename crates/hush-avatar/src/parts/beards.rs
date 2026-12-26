//! Facial hair. Anything here leaves the gap that `small` mouths fit in.

use crate::{
    curve::through,
    palette::Tone,
    pen::Mark::{self, *},
};

pub struct Beard {
    pub weight: u32,
    pub marks: &'static [Mark],
    /// Drawn only inside the face, so it follows any jaw.
    pub on_skin: bool,
    /// Hides the collar.
    pub long: bool,
}

const MOUSTACHE: Mark = Shape(
    Tone::Hair,
    through![129 138 K, 139 137, 147 143, 152 152 K, 141 150, 129 146, 117 150, 106 153 K, 111 143, 119 138],
);

pub static BEARDS: &[Beard] = &[
    // stubble
    Beard {
        weight: 4,
        marks: &[
            Fill(
                Tone::Stubble,
                through![66 122 K, 84 128, 94 142, 110 142, 128 139, 146 141, 158 140, 180 126 K, 184 190, 60 190],
            ),
            Dot(Tone::Skin, 129.0, 152.0, 19.0, 8.5),
        ],
        on_skin: true,
        long: false,
    },
    // moustache
    Beard {
        weight: 4,
        marks: &[MOUSTACHE],
        on_skin: false,
        long: false,
    },
    // handlebar
    Beard {
        weight: 2,
        marks: &[Shape(
            Tone::Hair,
            through![129 139 K, 140 137, 152 145, 162 139 K, 160 151, 147 152, 129 146, 112 153, 98 152, 95 140 K, 106 146, 118 138],
        )],
        on_skin: false,
        long: false,
    },
    // goatee
    Beard {
        weight: 3,
        marks: &[
            Shape(
                Tone::Hair,
                through![113 163 K, 129 165, 145 162 K, 144 176, 131 190, 117 178],
            ),
            Line(Tone::Strand, 2.6, through![130 172, 130 182]),
        ],
        on_skin: false,
        long: false,
    },
    // full
    Beard {
        weight: 5,
        marks: &[
            Shape(
                Tone::Hair,
                through![
                    76 116 K, 76 140, 84 162, 102 180, 130 189, 156 180, 173 160, 178 138, 171 118 K,
                    164 134, 152 140, 138 137, 129 141, 118 137, 104 141, 92 134, 86 114 K
                ],
            ),
            Shape(
                Tone::Skin,
                through![108 151, 118 147, 129 149, 140 146, 150 150, 143 161, 129 164, 115 161],
            ),
            Line(Tone::Strand, 2.8, through![104 168, 110 175]),
            Line(Tone::Strand, 2.8, through![128 173, 129 181]),
            Line(Tone::Strand, 2.8, through![152 166, 148 173]),
        ],
        on_skin: false,
        long: false,
    },
    // long
    Beard {
        weight: 2,
        marks: &[
            Shape(
                Tone::Hair,
                through![
                    76 116 K, 74 142, 80 170, 92 196, 108 214, 124 224 K, 144 212, 164 188, 175 162, 178 138, 171 118 K,
                    164 134, 152 140, 138 137, 129 141, 118 137, 104 141, 92 134, 86 114 K
                ],
            ),
            Shape(
                Tone::Skin,
                through![108 151, 118 147, 129 149, 140 146, 150 150, 143 161, 129 164, 115 161],
            ),
            Line(Tone::Strand, 3.0, through![100 170, 106 188, 116 202]),
            Line(Tone::Strand, 3.0, through![128 174, 128 192, 125 208]),
            Line(Tone::Strand, 3.0, through![155 168, 150 184, 140 198]),
        ],
        on_skin: false,
        long: true,
    },
    // curly
    Beard {
        weight: 2,
        marks: &[
            Curls(
                Tone::Hair,
                15.0,
                through![
                    78 120, 78 146, 90 168, 110 182, 134 186, 158 174, 172 152, 174 126,
                    164 138, 148 140, 129 142, 108 141, 90 134
                ],
            ),
            Shape(
                Tone::Skin,
                through![108 151, 118 147, 129 149, 140 146, 150 150, 143 161, 129 164, 115 161],
            ),
        ],
        on_skin: false,
        long: false,
    },
    // patch
    Beard {
        weight: 2,
        marks: &[Fill(
            Tone::Ink,
            through![124 164, 129 162, 135 164, 133 172, 129 175, 126 172],
        )],
        on_skin: false,
        long: false,
    },
];
