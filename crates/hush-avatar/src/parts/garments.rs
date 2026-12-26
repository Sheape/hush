//! Clothes, from the collar down. The circle crop hides most of what is below
//! y 225, so the interest is at the neckline.

use crate::{
    curve::{Node, through},
    palette::Tone,
    pen::Mark::{self, *},
};

pub struct Garment {
    pub weight: u32,
    pub back: &'static [Mark],
    pub marks: &'static [Mark],
    /// Still looks right when a hijab or a long beard hides the collar.
    pub plain: bool,
}

const BODY: &[Node] = through![
    16 262 K, 26 228, 48 207, 86 193 K, 100 206, 120 211, 141 206, 155 191 K, 188 203, 212 224, 224 262 K
];
const LOW_BODY: &[Node] = through![
    16 262 K, 26 228, 48 207, 80 195 K, 92 214, 120 226, 148 214, 160 193 K, 188 203, 212 224, 224 262 K
];
const VEE_BODY: &[Node] = through![
    16 262 K, 26 228, 48 207, 86 193 K, 104 214, 124 232 K, 142 214, 155 191 K, 188 203, 212 224, 224 262 K
];

const RIB: Mark = Line(
    Tone::Ink,
    3.2,
    through![78 198, 96 214, 120 220, 145 214, 163 196],
);

pub static GARMENTS: &[Garment] = &[
    // tee
    Garment {
        weight: 5,
        back: &[],
        marks: &[Shape(Tone::Cloth, BODY), RIB],
        plain: true,
    },
    // stripes
    Garment {
        weight: 5,
        back: &[],
        marks: &[
            Fill(Tone::Linen, BODY),
            Clip(
                BODY,
                &[
                    Line(
                        Tone::Accent,
                        7.0,
                        through![20 214, 70 214, 120 224, 172 213, 222 212],
                    ),
                    Line(
                        Tone::Accent,
                        7.0,
                        through![10 230, 66 229, 120 239, 176 228, 230 228],
                    ),
                    Line(
                        Tone::Accent,
                        7.0,
                        through![10 246, 66 245, 120 254, 176 244, 230 244],
                    ),
                ],
            ),
            Shape(
                Tone::Linen,
                through![86 193 K, 100 206, 120 211, 141 206, 155 191 K, 160 196, 143 214, 120 219, 98 214, 80 197],
            ),
            Line(Tone::Ink, 5.6, through![16 262, 26 228, 48 207, 84 194]),
            Line(Tone::Ink, 5.6, through![157 192, 188 203, 212 224, 224 262]),
        ],
        plain: true,
    },
    // turtleneck
    Garment {
        weight: 4,
        back: &[],
        marks: &[
            Shape(Tone::Cloth, BODY),
            Shape(
                Tone::Cloth,
                through![92 178 K, 106 186, 122 189, 138 186, 150 177 K, 156 192, 158 205 K, 140 214, 120 217, 100 214, 84 206 K, 87 192],
            ),
            Line(Tone::Ink, 3.0, through![104 194, 103 205]),
            Line(Tone::Ink, 3.0, through![121 197, 121 208]),
            Line(Tone::Ink, 3.0, through![138 194, 140 205]),
        ],
        plain: true,
    },
    // shirt
    Garment {
        weight: 5,
        back: &[],
        marks: &[
            Shape(Tone::Cloth, VEE_BODY),
            Shape(
                Tone::Cloth,
                through![88 184 K, 78 194, 84 222 K, 104 214, 122 212 K, 102 202],
            ),
            Shape(
                Tone::Cloth,
                through![152 183 K, 164 193, 160 222 K, 142 214, 123 212 K, 142 200],
            ),
            Line(Tone::Ink, 3.6, through![123 216, 124 250]),
            Dot(Tone::Ink, 130.0, 226.0, 2.4, 2.4),
        ],
        plain: false,
    },
    // bow-tie
    Garment {
        weight: 2,
        back: &[],
        marks: &[
            Shape(Tone::Linen, VEE_BODY),
            Shape(
                Tone::Linen,
                through![88 184 K, 78 194, 84 218 K, 104 212, 122 208 K, 102 200],
            ),
            Shape(
                Tone::Linen,
                through![152 183 K, 164 193, 160 218 K, 142 212, 123 208 K, 142 198],
            ),
            Shape(
                Tone::Trim,
                through![121 209 K, 98 200, 95 212, 100 224, 121 215 K],
            ),
            Shape(
                Tone::Trim,
                through![125 209 K, 147 200, 151 212, 146 224, 125 215 K],
            ),
            Shape(Tone::Trim, through![117 211, 123 205, 129 211, 123 219]),
        ],
        plain: false,
    },
    // hoodie
    Garment {
        weight: 5,
        back: &[Shape(
            Tone::Cloth,
            through![62 214, 58 190, 78 172, 120 166, 164 172, 184 190, 180 214],
        )],
        marks: &[
            Shape(
                Tone::Cloth,
                through![16 262 K, 26 230, 46 210, 72 196, 84 186 K, 98 206, 122 222 K, 146 204, 158 184 K, 172 196, 192 206, 212 226, 224 262 K],
            ),
            Line(Tone::Ink, 3.6, through![122 222, 122 250]),
            Line(Tone::Linen, 5.0, through![104 214, 102 226, 104 238]),
            Line(Tone::Linen, 5.0, through![141 212, 144 224, 142 236]),
        ],
        plain: true,
    },
    // blazer
    Garment {
        weight: 3,
        back: &[],
        marks: &[
            Shape(Tone::Linen, BODY),
            Shape(
                Tone::Cloth,
                through![16 262 K, 26 228, 48 207, 82 190 K, 96 222, 116 262 K],
            ),
            Shape(
                Tone::Cloth,
                through![224 262 K, 212 226, 190 205, 160 188 K, 148 220, 130 262 K],
            ),
            Shape(
                Tone::Cloth,
                through![82 190 K, 64 212 K, 76 217 K, 70 227 K, 116 262 K, 97 222],
            ),
            Shape(
                Tone::Cloth,
                through![160 188 K, 178 210 K, 166 216 K, 172 226 K, 130 262 K, 147 220],
            ),
        ],
        plain: false,
    },
    // overalls
    Garment {
        weight: 3,
        back: &[],
        marks: &[
            Shape(Tone::Linen, BODY),
            RIB,
            Shape(
                Tone::Accent,
                through![58 201 K, 74 196 K, 84 226, 88 262 K, 66 262 K, 66 228],
            ),
            Shape(
                Tone::Accent,
                through![168 195 K, 184 201 K, 178 228, 176 262 K, 154 262 K, 160 226],
            ),
            Dot(Tone::Trim, 76.0, 228.0, 4.6, 4.6),
            Dot(Tone::Trim, 168.0, 228.0, 4.6, 4.6),
        ],
        plain: false,
    },
    // scarf
    Garment {
        weight: 3,
        back: &[],
        marks: &[
            Shape(Tone::Cloth, BODY),
            Shape(
                Tone::Accent,
                through![136 200 K, 164 196 K, 172 224, 170 262 K, 140 262 K, 142 226],
            ),
            Shape(
                Tone::Accent,
                through![84 178, 100 186, 122 190, 144 185, 158 176, 168 188, 164 204, 144 214, 118 217, 92 212, 76 200, 76 186],
            ),
            Line(Tone::Ink, 3.2, through![92 196, 106 202, 122 203]),
            Line(Tone::Ink, 3.2, through![140 200, 152 195]),
        ],
        plain: false,
    },
    // scoop
    Garment {
        weight: 3,
        back: &[],
        marks: &[
            Shape(Tone::Cloth, LOW_BODY),
            Line(
                Tone::Ink,
                3.0,
                through![95 196, 108 208, 122 212, 136 208, 148 194],
            ),
            Ring(Tone::Trim, 4.0, 122.0, 217.0, 5.4, 6.0),
        ],
        plain: false,
    },
    // knit
    Garment {
        weight: 4,
        back: &[],
        marks: &[
            Shape(Tone::Cloth, BODY),
            Clip(
                BODY,
                &[Line(
                    Tone::Accent,
                    6.0,
                    through![30 226 K, 44 214 K, 56 228 K, 70 216 K, 84 232 K, 100 222 K, 120 236 K, 140 222 K, 156 232 K, 172 216 K, 186 228 K, 200 214 K, 214 228 K],
                )],
            ),
            RIB,
        ],
        plain: true,
    },
    // beads
    Garment {
        weight: 2,
        back: &[],
        marks: &[
            Shape(Tone::Cloth, BODY),
            Ring(Tone::Trim, 4.0, 82.0, 203.0, 5.6, 5.6),
            Ring(Tone::Trim, 4.0, 95.0, 213.0, 5.6, 5.6),
            Ring(Tone::Trim, 4.0, 111.0, 219.0, 5.6, 5.6),
            Ring(Tone::Trim, 4.0, 128.0, 219.0, 5.6, 5.6),
            Ring(Tone::Trim, 4.0, 144.0, 214.0, 5.6, 5.6),
            Ring(Tone::Trim, 4.0, 158.0, 204.0, 5.6, 5.6),
        ],
        plain: false,
    },
];
