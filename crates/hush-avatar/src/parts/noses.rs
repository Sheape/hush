use crate::{
    curve::through,
    palette::Tone,
    pen::Mark::{self, *},
};

pub struct Nose {
    pub weight: u32,
    pub low: bool,
    pub marks: &'static [Mark],
}

pub static NOSES: &[Nose] = &[
    Nose {
        weight: 5,
        low: false,
        marks: &[Line(
            Tone::Ink,
            4.8,
            through![126 106, 130 119, 138 129, 134 136, 126 135],
        )],
    },
    Nose {
        weight: 4,
        low: true,
        marks: &[Line(
            Tone::Ink,
            4.6,
            through![122 128, 126 135, 134 135, 138 128],
        )],
    },
    Nose {
        weight: 4,
        low: false,
        marks: &[Line(
            Tone::Ink,
            4.8,
            through![127 105, 132 119, 140 132 K, 127 134],
        )],
    },
    Nose {
        weight: 3,
        low: true,
        marks: &[Open(
            Tone::Skin,
            through![131 118, 141 121, 143 130, 135 136, 125 134, 123 127],
        )],
    },
    Nose {
        weight: 3,
        low: false,
        marks: &[Line(
            Tone::Ink,
            4.8,
            through![126 101, 133 111, 135 121, 142 131, 135 136, 128 133],
        )],
    },
    Nose {
        weight: 3,
        low: true,
        marks: &[
            Line(Tone::Ink, 4.4, through![117 131, 120 126]),
            Line(Tone::Ink, 4.8, through![121 134, 129 137, 138 134]),
            Line(Tone::Ink, 4.4, through![142 131, 139 125]),
        ],
    },
    Nose {
        weight: 3,
        low: true,
        marks: &[Line(Tone::Ink, 4.6, through![130 119, 137 132, 127 134])],
    },
    Nose {
        weight: 1,
        low: true,
        marks: &[
            Line(Tone::Ink, 4.0, through![122 132, 126 131]),
            Line(Tone::Ink, 4.0, through![134 131, 138 132]),
        ],
    },
];
