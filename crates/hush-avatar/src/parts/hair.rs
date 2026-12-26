//! Hairstyles, in up to three layers: behind the body, over the shoulders but
//! under the head, and in front of the face.

use crate::{
    curve::{Node, through},
    palette::Tone,
    pen::Mark::{self, *},
};

#[derive(Clone, Copy)]
pub struct Hair {
    pub weight: u32,
    pub back: &'static [Mark],
    pub mid: &'static [Mark],
    pub front: &'static [Mark],
    /// The near ear shows, so it can wear an earring.
    pub ear: bool,
    /// No hair hangs behind the ear, where a long earring would get lost.
    pub nape_clear: bool,
    /// Falls over the brows, so none are drawn.
    pub fringe: bool,
    /// Lies close enough to the skull for headphones.
    pub close: bool,
    /// May be worn with a beard.
    pub beard: bool,
}

const PLAIN: Hair = Hair {
    weight: 0,
    back: &[],
    mid: &[],
    front: &[],
    ear: true,
    nape_clear: true,
    fringe: false,
    close: false,
    beard: true,
};

const COVERED: Hair = Hair {
    ear: false,
    beard: false,
    ..PLAIN
};

/// Hair pulled back tight, under every bun, tail and puff.
const SLEEK: &[Node] = through![
    79 115 K, 67 98, 66 74, 82 51, 112 39, 144 42, 166 60, 173 88 K, 164 82, 148 71, 126 67, 106 72, 93 86, 88 108 K
];

/// What shows of loose hair behind the neck. The front layer draws its sides.
const NAPE: Mark = Shape(
    Tone::Hair,
    through![72 90 K, 68 154 K, 96 164, 122 166, 150 163, 176 152 K, 174 90 K],
);
const LONG_NAPE: Mark = Fill(
    Tone::Hair,
    through![72 90 K, 66 150, 62 214 K, 182 214 K, 180 150, 174 90 K],
);

pub static HAIR: &[Hair] = &[
    // bald
    Hair {
        weight: 4,
        front: &[Line(Tone::Shine, 5.0, through![90 72, 100 62, 113 58])],
        close: true,
        ..PLAIN
    },
    // buzz
    Hair {
        weight: 4,
        front: &[Shape(
            Tone::Buzz,
            through![
                79 114 K, 69 98, 70 76, 85 55, 112 44, 143 46, 163 63, 170 90 K,
                161 82, 146 73, 124 72, 104 77, 93 88, 88 110 K
            ],
        )],
        close: true,
        ..PLAIN
    },
    // crop
    Hair {
        weight: 5,
        front: &[
            Shape(
                Tone::Hair,
                through![
                    78 117 K, 66 98, 65 72, 82 48, 112 36, 145 38, 168 58, 175 90 K,
                    165 82, 156 86, 148 76, 136 82, 126 75, 114 82, 102 78, 94 90, 89 112 K
                ],
            ),
            Line(Tone::Strand, 3.0, through![104 52, 98 62, 97 70]),
            Line(Tone::Strand, 3.0, through![128 48, 124 58, 125 66]),
            Line(Tone::Strand, 3.0, through![150 54, 148 62, 151 70]),
        ],
        close: true,
        ..PLAIN
    },
    // side-part
    Hair {
        weight: 5,
        front: &[
            Shape(
                Tone::Hair,
                through![
                    78 117 K, 64 98, 62 70, 76 47, 98 38, 128 27, 160 36, 180 62, 175 94 K,
                    168 82, 152 78, 130 77, 110 69, 99 56 K, 98 74, 92 90, 88 112 K
                ],
            ),
            Line(Tone::Strand, 3.0, through![106 53, 124 44, 146 47, 162 60]),
            Line(Tone::Strand, 3.0, through![114 63, 132 59, 152 65]),
        ],
        ..PLAIN
    },
    // quiff
    Hair {
        weight: 5,
        front: &[
            Shape(
                Tone::Hair,
                through![
                    78 117 K, 65 98, 65 74, 78 56, 90 36, 116 18, 150 14, 176 28, 182 50, 171 62, 174 92 K,
                    164 82, 150 74, 126 75, 106 78, 94 90, 88 112 K
                ],
            ),
            Line(Tone::Strand, 3.0, through![104 66, 108 46, 126 34, 152 32]),
            Line(Tone::Strand, 3.0, through![124 66, 130 52, 146 45, 166 46]),
        ],
        ..PLAIN
    },
    // messy
    Hair {
        weight: 5,
        front: &[
            Shape(
                Tone::Hair,
                through![
                    79 118 K, 66 108, 57 106 K, 64 94, 50 84 K, 62 74, 54 54 K, 72 54, 76 32 K, 94 40,
                    106 18 K, 120 34, 143 18 K, 148 36, 172 32 K, 168 50, 188 60 K, 176 74, 180 96 K,
                    168 84, 160 89 K, 150 77, 138 87 K, 126 75, 112 88 K, 104 79, 97 91 K, 94 100, 89 113 K
                ],
            ),
            Line(Tone::Strand, 3.0, through![100 52, 96 62, 98 72]),
            Line(Tone::Strand, 3.0, through![128 46, 126 58, 130 68]),
            Line(Tone::Strand, 3.0, through![152 52, 152 62, 158 72]),
        ],
        ..PLAIN
    },
    // slick
    Hair {
        weight: 4,
        front: &[
            Shape(
                Tone::Hair,
                through![
                    78 118 K, 62 108, 56 88, 62 62, 82 42, 112 33, 144 38, 166 56, 173 86 K,
                    160 68, 144 64, 131 74 K, 118 63, 102 70, 94 88, 88 112 K
                ],
            ),
            Line(Tone::Strand, 3.0, through![128 62, 108 50, 84 56, 70 74]),
            Line(Tone::Strand, 3.0, through![150 58, 130 45, 108 42]),
            Line(Tone::Strand, 3.0, through![98 74, 84 78, 74 92]),
        ],
        close: true,
        ..PLAIN
    },
    // curly-top
    Hair {
        weight: 5,
        front: &[
            Curls(
                Tone::Hair,
                17.0,
                through![
                    78 110, 65 97, 62 74, 76 50, 102 36, 134 32, 160 44, 176 66, 175 88,
                    158 77, 132 74, 106 76, 88 90
                ],
            ),
            Line(Tone::Strand, 3.0, through![92 62, 100 56, 105 64, 98 68]),
            Line(Tone::Strand, 3.0, through![122 52, 130 46, 136 54, 129 59]),
            Line(Tone::Strand, 3.0, through![148 66, 156 61, 161 69]),
        ],
        ..PLAIN
    },
    // afro
    Hair {
        weight: 5,
        front: &[
            Curls(
                Tone::Hair,
                21.0,
                through![
                    78 114, 58 120, 43 102, 42 74, 58 44, 88 24, 122 16, 158 26, 184 50, 194 82, 188 110, 176 110,
                    172 90, 152 73, 126 69, 102 74, 86 92
                ],
            ),
            Line(Tone::Strand, 3.2, through![72 66, 80 58, 87 66, 80 72]),
            Line(Tone::Strand, 3.2, through![112 42, 121 36, 127 45, 119 50]),
            Line(Tone::Strand, 3.2, through![152 56, 161 51, 166 60, 158 65]),
            Line(Tone::Strand, 3.2, through![62 96, 68 90, 74 97]),
        ],
        ..PLAIN
    },
    // mop
    Hair {
        weight: 5,
        front: &[
            Shape(
                Tone::Hair,
                through![
                    82 124 K, 66 118, 57 96, 60 64, 82 38, 118 27, 154 34, 178 58, 184 90, 176 108 K,
                    165 95, 150 93, 138 97 K, 122 92, 108 97 K, 98 96, 92 106, 90 120 K
                ],
            ),
            Line(Tone::Strand, 3.0, through![116 38, 96 52, 84 76]),
            Line(Tone::Strand, 3.0, through![122 40, 118 60, 122 80]),
            Line(Tone::Strand, 3.0, through![130 40, 150 54, 160 78]),
        ],
        ear: false,
        fringe: true,
        ..PLAIN
    },
    // high-top
    Hair {
        weight: 3,
        front: &[
            Curls(
                Tone::Hair,
                15.0,
                through![
                    82 112, 70 100, 67 78, 63 48, 70 27, 98 18, 134 16, 162 23, 173 44, 172 70, 171 90, 158 82,
                    128 77, 104 80, 92 92
                ],
            ),
            Line(Tone::Strand, 3.0, through![84 40, 90 35, 95 42]),
            Line(Tone::Strand, 3.0, through![114 34, 120 29, 126 36]),
            Line(Tone::Strand, 3.0, through![144 42, 150 37, 156 44]),
            Line(Tone::Strand, 3.0, through![98 60, 104 55, 109 62]),
            Line(Tone::Strand, 3.0, through![132 60, 138 55, 144 62]),
        ],
        ..PLAIN
    },
    // mohawk
    Hair {
        weight: 2,
        front: &[
            Fill(
                Tone::Buzz,
                through![80 112 K, 73 96, 75 78, 88 60, 112 50, 140 52, 158 66, 165 88 K, 154 78, 126 74, 104 78, 94 90, 88 108 K],
            ),
            Shape(
                Tone::Hair,
                through![
                    112 77 K, 98 62, 92 44, 78 26 K, 98 30, 102 8 K, 118 24, 132 4 K, 138 24, 162 12 K, 156 32,
                    174 36 K, 160 50, 150 62, 146 80 K, 130 74
                ],
            ),
            Line(Tone::Strand, 3.0, through![116 64, 112 48, 114 36]),
            Line(Tone::Strand, 3.0, through![134 64, 136 48, 144 36]),
        ],
        ..PLAIN
    },
    // receding
    Hair {
        weight: 3,
        front: &[
            Curls(
                Tone::Hair,
                12.0,
                through![84 112, 72 112, 63 102, 62 88, 70 79, 80 84, 87 98],
            ),
            Curls(
                Tone::Hair,
                9.0,
                through![168 84, 174 88, 176 98, 172 106, 168 98],
            ),
            Line(Tone::Ink, 3.6, through![116 47, 112 36, 118 28]),
            Line(Tone::Ink, 3.6, through![124 46, 126 34, 134 29]),
            Line(Tone::Ink, 3.6, through![108 49, 100 40, 100 32]),
        ],
        ..PLAIN
    },
    // pixie
    Hair {
        weight: 4,
        front: &[
            Shape(
                Tone::Hair,
                through![
                    80 124 K, 76 112, 62 110 K, 60 86, 66 58, 90 36, 124 28, 158 38, 178 64, 180 88, 177 106 K,
                    171 90, 162 78, 153 88 K, 128 82, 104 66, 96 82, 91 100, 80 124 K
                ],
            ),
            Line(Tone::Strand, 3.0, through![98 56, 116 48, 142 54, 160 70]),
            Line(Tone::Strand, 3.0, through![110 62, 126 64, 142 76]),
        ],
        beard: false,
        ..PLAIN
    },
    // undercut
    Hair {
        weight: 3,
        front: &[
            Fill(
                Tone::Buzz,
                through![80 114 K, 71 98, 73 78, 86 60, 112 50, 120 62, 100 78, 93 92, 88 110 K],
            ),
            Shape(
                Tone::Hair,
                through![
                    84 60 K, 92 38, 122 26, 158 32, 182 58, 190 96, 184 128, 172 140 K, 176 118, 170 90,
                    152 78, 128 72, 106 66
                ],
            ),
            Line(Tone::Strand, 3.0, through![102 54, 128 44, 156 54, 172 80]),
            Line(Tone::Strand, 3.0, through![122 62, 146 64, 164 78]),
        ],
        beard: false,
        ..PLAIN
    },
    // mullet
    Hair {
        weight: 2,
        back: &[Shape(
            Tone::Hair,
            through![70 92 K, 58 128, 54 164, 42 190 K, 64 186, 68 200 K, 90 184, 104 150 K],
        )],
        front: &[
            Shape(
                Tone::Hair,
                through![
                    78 116 K, 64 104, 58 80, 70 52 K, 88 42, 96 28 K, 112 34, 128 22 K, 142 34, 162 32 K, 174 54,
                    176 92 K, 166 80, 156 92 K, 144 78, 132 90 K, 120 78, 108 92 K, 98 86, 90 112 K
                ],
            ),
            Line(Tone::Strand, 3.0, through![100 52, 98 64, 104 76]),
            Line(Tone::Strand, 3.0, through![136 48, 138 60, 146 70]),
        ],
        nape_clear: false,
        ..PLAIN
    },
    // bob
    Hair {
        weight: 5,
        back: &[NAPE],
        front: &[
            Shape(
                Tone::Hair,
                through![
                    91 164 K, 74 170, 53 162 K, 50 128, 54 84, 76 46, 118 29, 160 40, 183 76, 189 124, 187 160 K,
                    172 164 K, 174 132, 170 99 K, 150 94, 128 97, 106 93, 90 97 K, 88 130
                ],
            ),
            Line(Tone::Strand, 3.0, through![116 40, 92 58, 78 90]),
            Line(Tone::Strand, 3.0, through![124 42, 122 60, 126 82]),
            Line(Tone::Strand, 3.0, through![134 42, 156 58, 168 84]),
            Line(Tone::Strand, 3.0, through![70 118, 68 136, 70 152]),
        ],
        fringe: true,
        ..COVERED
    },
    // long-fringe
    Hair {
        weight: 4,
        back: &[LONG_NAPE],
        front: &[
            Shape(
                Tone::Hair,
                through![
                    88 150, 84 206 K, 62 212, 46 202 K, 50 150, 52 92, 76 46, 118 29, 160 40, 184 80, 190 140,
                    196 198 K, 182 208, 168 202 K, 173 150, 170 100 K, 152 95, 130 98, 108 94, 90 99 K
                ],
            ),
            Line(Tone::Strand, 3.0, through![116 40, 92 58, 78 90]),
            Line(Tone::Strand, 3.0, through![124 42, 122 60, 126 82]),
            Line(Tone::Strand, 3.0, through![134 42, 156 58, 168 84]),
            Line(Tone::Strand, 3.0, through![68 122, 66 150, 64 184]),
        ],
        fringe: true,
        ..COVERED
    },
    // flip
    Hair {
        weight: 4,
        back: &[NAPE],
        front: &[
            Shape(
                Tone::Hair,
                through![
                    106 60 K, 98 84, 88 104, 89 138, 80 166, 60 178, 34 170 K, 48 156, 53 126, 54 88, 74 47, 118 30,
                    162 43, 184 80, 187 122, 192 148, 208 164 K, 190 174, 174 160, 174 122, 171 96, 150 82, 124 76
                ],
            ),
            Line(
                Tone::Ink,
                14.0,
                through![57 86, 76 53, 118 37, 160 49, 182 82],
            ),
            Line(
                Tone::Trim,
                6.0,
                through![58 84, 77 54, 118 37, 159 49, 181 80],
            ),
            Line(Tone::Strand, 3.0, through![70 110, 70 136, 62 156]),
        ],
        ..COVERED
    },
    // long
    Hair {
        weight: 5,
        back: &[LONG_NAPE],
        front: &[
            Shape(
                Tone::Hair,
                through![
                    123 58 K, 106 70, 94 92, 87 130, 86 172, 80 208 K, 58 210, 44 200 K, 48 150, 52 96, 74 50, 118 30,
                    162 44, 184 84, 191 140, 200 196 K, 184 208, 170 204 K, 175 160, 173 116, 160 84, 142 66
                ],
            ),
            Line(Tone::Strand, 3.0, through![112 44, 86 66, 72 108, 66 156]),
            Line(
                Tone::Strand,
                3.0,
                through![134 44, 162 66, 178 104, 184 150],
            ),
        ],
        ..COVERED
    },
    // waves
    Hair {
        weight: 5,
        back: &[LONG_NAPE],
        front: &[
            Shape(
                Tone::Hair,
                through![
                    104 57 K, 98 82, 88 100, 92 124, 80 146, 88 168, 74 190, 78 208 K, 56 206, 42 190, 52 168, 40 146,
                    52 120, 52 86, 74 46, 118 28, 162 42, 184 78, 186 112, 198 140, 188 164, 202 188, 188 208,
                    170 206 K, 178 186, 170 164, 178 142, 173 116, 170 94, 150 80, 124 72
                ],
            ),
            Line(Tone::Strand, 3.0, through![116 50, 144 58, 166 78, 176 104]),
            Line(Tone::Strand, 3.0, through![92 52, 72 74, 72 100, 62 124]),
        ],
        ..COVERED
    },
    // ponytail
    Hair {
        weight: 5,
        back: &[
            Shape(
                Tone::Hair,
                through![76 58, 56 40, 36 50, 24 84, 33 120, 28 154 K, 48 146, 58 118, 54 90, 72 78],
            ),
            Line(Tone::Strand, 3.0, through![56 54, 41 73, 42 106]),
        ],
        front: &[
            Shape(Tone::Hair, SLEEK),
            Line(Tone::Strand, 3.0, through![140 60, 110 52, 84 64]),
            Line(Tone::Strand, 3.0, through![98 74, 86 74, 76 82]),
            Shape(
                Tone::Trim,
                through![76 46, 84 54, 74 72, 62 74, 60 64, 66 52],
            ),
        ],
        close: false,
        beard: false,
        ..PLAIN
    },
    // top-knot
    Hair {
        weight: 4,
        back: &[Shape(
            Tone::Hair,
            through![93 36, 91 20, 106 10, 126 10, 138 22, 133 39, 114 46],
        )],
        front: &[
            Shape(Tone::Hair, SLEEK),
            Line(Tone::Strand, 3.0, through![104 64, 108 52, 114 46]),
            Line(Tone::Strand, 3.0, through![146 62, 138 52, 126 46]),
            Line(Tone::Strand, 3.0, through![80 82, 88 62, 102 48]),
            Line(
                Tone::Strand,
                3.0,
                through![106 31, 106 20, 117 17, 125 25, 118 31],
            ),
        ],
        ..PLAIN
    },
    // space-buns
    Hair {
        weight: 3,
        back: &[
            Shape(
                Tone::Hair,
                through![52 62, 44 42, 56 26, 76 24, 92 38, 86 58, 68 70],
            ),
            Shape(
                Tone::Hair,
                through![146 40, 158 22, 178 24, 190 40, 184 60, 166 66],
            ),
        ],
        front: &[
            Shape(
                Tone::Hair,
                through![
                    80 128 K, 76 112, 65 98, 66 72, 84 50, 114 39, 146 42, 168 60, 176 88, 175 114 K, 166 92,
                    150 80, 124 62 K, 106 76, 94 92, 88 112
                ],
            ),
            Line(Tone::Strand, 3.0, through![124 60, 122 50, 121 42]),
            Line(Tone::Strand, 3.0, through![60 46, 66 36, 76 40, 72 50]),
            Line(Tone::Strand, 3.0, through![164 36, 174 34, 178 44, 170 50]),
        ],
        beard: false,
        ..PLAIN
    },
    // puffs
    Hair {
        weight: 3,
        back: &[
            Curls(
                Tone::Hair,
                17.0,
                through![84 62, 70 74, 53 72, 45 57, 53 41, 70 35, 86 44],
            ),
            Curls(
                Tone::Hair,
                17.0,
                through![150 44, 160 34, 177 34, 188 48, 186 65, 172 74, 160 62],
            ),
        ],
        front: &[
            Shape(Tone::Hair, SLEEK),
            Line(Tone::Strand, 3.0, through![122 66, 120 54, 120 42]),
            Line(Tone::Strand, 3.0, through![106 68, 92 58, 82 54]),
            Line(Tone::Strand, 3.0, through![142 66, 154 58, 160 54]),
            Line(Tone::Trim, 7.0, through![70 66, 74 54, 84 44]),
            Line(Tone::Trim, 7.0, through![154 44, 164 50, 170 62]),
        ],
        beard: false,
        ..PLAIN
    },
    // low-bun
    Hair {
        weight: 3,
        back: &[
            Shape(
                Tone::Hair,
                through![74 132, 54 128, 38 142, 38 164, 54 176, 74 172, 84 152],
            ),
            Line(
                Tone::Strand,
                3.0,
                through![52 154, 54 142, 66 142, 68 154, 58 160],
            ),
        ],
        front: &[
            Shape(
                Tone::Hair,
                through![
                    78 118 K, 63 104, 62 76, 80 50, 114 37, 148 41, 170 62, 179 94, 173 112 K, 164 88, 146 72,
                    122 58 K, 108 74, 96 90, 88 110 K
                ],
            ),
            Line(Tone::Strand, 3.0, through![120 52, 98 60, 80 78, 74 96]),
            Line(Tone::Strand, 3.0, through![132 52, 152 62, 166 78]),
        ],
        beard: false,
        nape_clear: false,
        ..PLAIN
    },
    // cornrows
    Hair {
        weight: 3,
        back: &[
            Lock(12.0, through![74 100, 62 128, 58 156, 52 184]),
            Lock(12.0, through![80 110, 76 140, 76 168, 72 192]),
        ],
        front: &[
            Shape(
                Tone::Hair,
                through![
                    78 114 K, 68 98, 68 74, 84 53, 112 42, 143 45, 163 62, 171 90 K, 161 80, 146 71, 124 69,
                    104 74, 93 86, 88 110 K
                ],
            ),
            Line(Tone::Strand, 3.2, through![148 68, 132 54, 110 48]),
            Line(Tone::Strand, 3.2, through![130 66, 112 57, 92 58]),
            Line(Tone::Strand, 3.2, through![112 70, 96 67, 79 74]),
            Line(Tone::Strand, 3.2, through![98 79, 86 80, 73 90]),
        ],
        close: true,
        nape_clear: false,
        ..PLAIN
    },
    // braids
    Hair {
        weight: 4,
        mid: &[
            Braid(25.0, through![70 120, 62 146, 58 176, 62 206]),
            Braid(25.0, through![172 122, 180 146, 184 176, 180 206]),
            Line(Tone::Trim, 7.0, through![50 206, 62 209, 74 206]),
            Line(Tone::Trim, 7.0, through![168 206, 180 209, 192 206]),
        ],
        front: &[
            Shape(
                Tone::Hair,
                through![
                    82 136 K, 62 134, 54 110, 60 74, 82 46, 116 35, 152 42, 174 64, 184 100, 180 132, 169 136 K,
                    172 108, 160 84, 124 58 K, 104 76, 92 96, 90 118
                ],
            ),
            Line(Tone::Strand, 3.0, through![116 52, 90 68, 74 100]),
            Line(Tone::Strand, 3.0, through![134 52, 158 68, 172 96]),
        ],
        ..COVERED
    },
    // side-braid
    Hair {
        weight: 3,
        mid: &[
            Braid(32.0, through![72 126, 64 152, 70 184, 86 214]),
            Line(Tone::Trim, 8.0, through![74 218, 86 216, 98 208]),
        ],
        front: &[
            Shape(
                Tone::Hair,
                through![
                    88 134 K, 72 146, 56 134, 52 104, 58 70, 82 42, 118 31, 156 40, 178 66, 178 98 K,
                    166 84, 150 66, 138 56 K, 122 76, 102 88, 92 108
                ],
            ),
            Line(Tone::Strand, 3.0, through![130 52, 104 62, 82 82, 74 110]),
            Line(Tone::Strand, 3.0, through![110 44, 84 58, 68 84]),
        ],
        ..COVERED
    },
    // big-curls
    Hair {
        weight: 5,
        back: &[Curls(
            Tone::Hair,
            25.0,
            through![62 60, 42 90, 34 126, 34 164, 48 196, 80 206, 160 206, 194 194, 208 162, 204 122, 192 86, 172 56],
        )],
        front: &[
            Curls(
                Tone::Hair,
                21.0,
                through![
                    76 130, 60 136, 46 118, 44 88, 58 56, 86 34, 122 25, 158 34, 184 60, 196 92, 194 124, 182 130,
                    178 104, 162 76, 130 64, 102 72, 84 96
                ],
            ),
            Line(Tone::Strand, 3.2, through![76 70, 84 62, 91 70, 84 76]),
            Line(Tone::Strand, 3.2, through![116 46, 125 40, 131 49, 123 54]),
            Line(Tone::Strand, 3.2, through![156 62, 165 57, 170 66, 162 71]),
            Line(Tone::Strand, 3.2, through![62 102, 68 96, 75 103]),
        ],
        ..COVERED
    },
    // locs
    Hair {
        weight: 4,
        back: &[
            Lock(15.0, through![70 80, 52 110, 48 150, 44 190]),
            Lock(15.0, through![176 80, 190 112, 194 150, 200 188]),
            Lock(15.0, through![74 80, 66 120, 64 160, 62 200]),
            Lock(15.0, through![172 80, 178 120, 180 160, 182 198]),
        ],
        front: &[
            Lock(14.0, through![84 62, 66 82, 62 112, 56 142]),
            Lock(14.0, through![90 66, 80 88, 78 114, 74 150]),
            Lock(14.0, through![164 64, 180 84, 184 116, 188 146]),
            Shape(
                Tone::Hair,
                through![
                    92 98 K, 74 104, 62 88, 68 58, 90 38, 120 30, 152 38, 176 60, 183 88, 172 96 K, 160 80,
                    146 72, 122 70, 102 80
                ],
            ),
            Line(Tone::Strand, 3.0, through![118 38, 96 50, 80 74]),
            Line(Tone::Strand, 3.0, through![122 40, 116 52, 112 66]),
            Line(Tone::Strand, 3.0, through![128 40, 136 52, 140 64]),
            Line(Tone::Strand, 3.0, through![134 40, 156 52, 166 72]),
        ],
        ear: false,
        ..PLAIN
    },
    // side-swept
    Hair {
        weight: 4,
        back: &[Shape(
            Tone::Hair,
            through![64 80, 50 120, 46 158, 60 184 K, 100 180, 176 176 K, 192 160, 188 120, 176 80],
        )],
        front: &[
            Shape(
                Tone::Hair,
                through![
                    90 176 K, 66 188, 46 172, 46 130, 50 84, 72 46, 110 28, 148 30, 178 56, 184 92, 190 130, 186 168,
                    176 178 K, 172 150, 174 116, 164 90 K, 148 76, 138 52 K, 128 78, 100 92, 90 118, 94 150
                ],
            ),
            Line(Tone::Strand, 3.0, through![130 46, 106 58, 80 76, 70 112]),
            Line(Tone::Strand, 3.0, through![68 132, 66 152, 72 168]),
            Line(Tone::Strand, 3.0, through![146 46, 164 62, 172 86]),
        ],
        ..COVERED
    },
];

/// What shows beneath a hat. Everything stays below y 80 or inside the skull.
pub static TUCKED: &[Hair] = &[
    // tucked-short
    Hair {
        weight: 5,
        front: &[Shape(
            Tone::Hair,
            through![79 117 K, 69 104, 68 84, 76 72, 92 72, 93 92, 88 113 K],
        )],
        close: true,
        ..PLAIN
    },
    // tucked-none
    Hair {
        weight: 3,
        close: true,
        ..PLAIN
    },
    // tucked-curls
    Hair {
        weight: 3,
        front: &[
            Curls(
                Tone::Hair,
                15.0,
                through![86 112, 72 116, 58 104, 56 86, 70 74, 90 74, 92 94],
            ),
            Curls(
                Tone::Hair,
                13.0,
                through![166 76, 180 82, 183 98, 174 108, 167 98],
            ),
        ],
        ..PLAIN
    },
    // tucked-long
    Hair {
        weight: 4,
        back: &[LONG_NAPE],
        front: &[
            Shape(
                Tone::Hair,
                through![92 80 K, 90 120, 88 166, 80 206 K, 60 208, 46 198 K, 52 150, 58 104, 68 76 K],
            ),
            Shape(
                Tone::Hair,
                through![166 78 K, 172 118, 174 160, 170 202 K, 184 206, 198 194 K, 190 146, 184 104, 174 76 K],
            ),
            Line(Tone::Strand, 3.0, through![74 102, 70 140, 66 176]),
        ],
        ..COVERED
    },
    // tucked-bob
    Hair {
        weight: 4,
        back: &[NAPE],
        front: &[
            Shape(
                Tone::Hair,
                through![92 80 K, 88 120, 93 156 K, 74 166, 52 156 K, 54 116, 66 76 K],
            ),
            Shape(
                Tone::Hair,
                through![166 78 K, 172 116, 171 156 K, 180 160, 190 152 K, 186 112, 174 76 K],
            ),
            Line(Tone::Strand, 3.0, through![74 104, 70 126, 72 146]),
        ],
        ..COVERED
    },
    // tucked-braids
    Hair {
        weight: 3,
        mid: &[
            Braid(25.0, through![72 112, 64 142, 60 174, 64 206]),
            Braid(25.0, through![172 116, 180 144, 184 174, 180 206]),
            Line(Tone::Trim, 7.0, through![52 206, 64 209, 76 206]),
            Line(Tone::Trim, 7.0, through![168 206, 180 209, 192 206]),
        ],
        front: &[
            Shape(
                Tone::Hair,
                through![93 80 K, 90 106, 84 128 K, 66 124, 62 100, 68 76 K],
            ),
            Shape(
                Tone::Hair,
                through![166 78 K, 170 104, 170 126 K, 180 122, 182 100, 174 76 K],
            ),
        ],
        ..COVERED
    },
];
