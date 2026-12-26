//! Hats and wraps. Each covers the skull above the brow line completely.

use crate::{
    curve::through,
    palette::Tone,
    pen::Mark::{self, *},
};

pub struct Headwear {
    pub weight: u32,
    pub mid: &'static [Mark],
    pub front: &'static [Mark],
    /// Hair may show below it. If not, neither do the ears.
    pub hair: bool,
    pub ear: bool,
    pub beard: bool,
}

const HAT: Headwear = Headwear {
    weight: 0,
    mid: &[],
    front: &[],
    hair: true,
    ear: true,
    beard: true,
};

pub static HEADWEAR: &[Headwear] = &[
    // beanie
    Headwear {
        weight: 5,
        front: &[
            Shape(
                Tone::Accent,
                through![63 80 K, 62 52, 82 28, 118 17, 154 25, 176 50, 178 80 K, 120 70],
            ),
            Line(Tone::Ink, 3.4, through![92 34, 84 50, 82 64]),
            Line(Tone::Ink, 3.4, through![119 28, 118 44, 118 60]),
            Line(Tone::Ink, 3.4, through![146 34, 154 48, 156 62]),
            Shape(
                Tone::Accent,
                through![59 74, 80 67, 120 62, 160 66, 181 74, 183 90, 176 95, 150 87, 120 84, 88 88, 64 97, 57 88],
            ),
        ],
        ..HAT
    },
    // bobble
    Headwear {
        weight: 3,
        front: &[
            Curls(
                Tone::Linen,
                11.0,
                through![104 22, 111 13, 124 12, 133 21, 130 34, 108 35],
            ),
            Shape(
                Tone::Accent,
                through![63 82 K, 63 58, 82 38, 118 30, 154 36, 175 57, 178 82 K, 120 72],
            ),
            Line(
                Tone::Trim,
                7.0,
                through![70 61, 94 50, 120 47, 148 50, 170 60],
            ),
            Shape(
                Tone::Trim,
                through![59 75, 80 68, 120 63, 160 67, 181 75, 183 90, 176 95, 150 87, 120 84, 88 88, 64 97, 57 88],
            ),
            Line(Tone::Ink, 3.0, through![82 74, 80 83]),
            Line(Tone::Ink, 3.0, through![106 70, 105 79]),
            Line(Tone::Ink, 3.0, through![132 69, 133 78]),
            Line(Tone::Ink, 3.0, through![157 72, 159 82]),
        ],
        ..HAT
    },
    // cap
    Headwear {
        weight: 5,
        front: &[
            Shape(
                Tone::Accent,
                through![64 90 K, 61 62, 78 36, 114 24, 150 32, 172 56, 175 80 K, 130 74, 92 82],
            ),
            Line(Tone::Ink, 3.4, through![116 26, 104 44, 101 76]),
            Shape(
                Tone::Accent,
                through![98 83 K, 118 70, 152 66, 188 73, 212 86, 210 94, 186 91, 156 87, 124 90],
            ),
            Shape(Tone::Trim, through![134 42, 148 44, 154 56, 142 62, 130 54]),
        ],
        ..HAT
    },
    // cap-back
    Headwear {
        weight: 3,
        front: &[
            Shape(
                Tone::Accent,
                through![70 66 K, 46 78, 28 98 K, 48 102, 74 92 K],
            ),
            Shape(
                Tone::Accent,
                through![66 90 K, 61 62, 78 36, 114 24, 150 32, 172 56, 176 88 K, 150 78, 120 75, 90 80],
            ),
            Shape(
                Tone::Skin,
                through![108 74 K, 112 60, 128 53, 144 60, 149 75 K, 128 71],
            ),
            Line(Tone::Ink, 3.4, through![126 52, 122 38, 112 26]),
        ],
        ..HAT
    },
    // straw
    Headwear {
        weight: 3,
        front: &[
            Shape(
                Tone::Accent,
                through![70 74 K, 74 40, 88 26, 120 20, 152 27, 166 42, 171 74 K, 120 68],
            ),
            Shape(
                Tone::Trim,
                through![71 60 K, 120 52, 169 60 K, 171 76 K, 120 70, 69 76 K],
            ),
            Shape(
                Tone::Accent,
                through![24 92, 44 76, 80 70, 120 68, 160 70, 196 76, 216 92, 196 97, 160 90, 120 86, 80 90, 44 97],
            ),
        ],
        ..HAT
    },
    // bucket
    Headwear {
        weight: 3,
        front: &[
            Shape(
                Tone::Accent,
                through![72 70 K, 78 36, 90 25, 120 21, 150 26, 162 38, 170 70 K, 120 66],
            ),
            Shape(
                Tone::Accent,
                through![73 62 K, 96 57, 120 55, 146 57, 169 62 K, 184 78, 198 95 K, 160 88, 120 85, 80 90, 44 98 K, 58 80],
            ),
            Line(
                Tone::Ink,
                2.8,
                through![62 86, 90 78, 120 75, 150 77, 182 84],
            ),
        ],
        ..HAT
    },
    // beret
    Headwear {
        weight: 3,
        front: &[
            Line(Tone::Ink, 6.0, through![112 22, 110 13, 115 8]),
            Shape(
                Tone::Accent,
                through![70 86 K, 44 80, 36 58, 56 34, 96 21, 138 22, 168 38, 177 62, 173 82 K, 146 74, 106 76],
            ),
            Line(Tone::Ink, 3.4, through![58 72, 82 64, 110 62]),
        ],
        ..HAT
    },
    // turban
    Headwear {
        weight: 3,
        front: &[
            Shape(
                Tone::Accent,
                through![74 106 K, 56 92, 48 64, 62 34, 96 16, 134 14, 170 30, 188 60, 182 88, 170 98 K, 158 84, 128 68, 102 82, 88 98],
            ),
            Line(Tone::Ink, 3.6, through![128 70, 104 66, 76 78, 62 94]),
            Line(Tone::Ink, 3.6, through![124 58, 98 50, 70 58, 54 74]),
            Line(Tone::Ink, 3.6, through![118 46, 96 36, 74 38]),
            Line(Tone::Ink, 3.6, through![128 70, 120 48, 138 26, 160 26]),
            Line(Tone::Ink, 3.6, through![136 64, 156 58, 180 74]),
            Line(Tone::Ink, 3.6, through![136 50, 156 42, 178 50]),
        ],
        hair: false,
        ..HAT
    },
    // headwrap
    Headwear {
        weight: 3,
        front: &[
            Shape(
                Tone::Accent,
                through![118 42, 98 32, 94 16, 110 12, 124 25, 138 11, 154 14, 152 30, 134 42],
            ),
            Shape(
                Tone::Accent,
                through![76 104 K, 60 88, 60 60, 78 38, 112 28, 146 32, 170 52, 178 80, 171 94 K, 154 80, 126 72, 102 80, 88 96],
            ),
            Line(Tone::Ink, 3.6, through![124 38, 100 48, 76 72]),
            Line(Tone::Ink, 3.6, through![128 40, 122 56, 104 74]),
            Line(Tone::Ink, 3.6, through![132 40, 154 54, 170 78]),
            Shape(Tone::Trim, through![116 34, 126 28, 137 34, 134 45, 120 46]),
        ],
        hair: false,
        beard: false,
        ..HAT
    },
    // hijab
    Headwear {
        weight: 8,
        mid: &[
            Shape(
                Tone::Accent,
                through![
                    56 90, 48 134, 52 166, 34 196, 26 250, 214 250, 204 200, 184 172, 186 134, 180 90, 120 40
                ],
            ),
            Line(Tone::Ink, 3.6, through![74 176, 104 198, 140 200, 172 180]),
            Line(Tone::Ink, 3.6, through![60 192, 84 214, 112 226]),
            Line(Tone::Ink, 3.6, through![186 196, 170 214, 146 226]),
        ],
        front: &[
            Shape(
                Tone::Accent,
                through![
                    90 160 K, 72 156, 56 134, 50 98, 58 58, 84 30, 120 21, 156 31, 180 60, 186 100, 184 138, 172 156 K,
                    174 128, 170 100, 156 78, 128 69, 102 76, 87 98, 83 130
                ],
            ),
            Line(Tone::Ink, 3.6, through![74 134, 66 104, 74 68, 98 46]),
        ],
        hair: false,
        ear: false,
        beard: false,
    },
];
