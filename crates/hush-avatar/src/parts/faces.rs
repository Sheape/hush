//! Head shapes, the ear and the neck. Only the jaw differs between shapes, so
//! every hairstyle and hat fits every head.

use crate::{
    curve::{Node, through},
    palette::Tone,
    pen::Mark::{self, *},
};

pub struct Face {
    pub weight: u32,
    pub outline: &'static [Node],
    pub head: &'static [Mark],
}

/// The shared skull, then the jaw from the far temple round to the near ear.
macro_rules! face {
    ($name:ident, $weight:literal, $($jaw:tt)+) => {
        Face {
            weight: $weight,
            outline: through![75 122, 71 104, 73 82, 86 60, 112 48, 141 50, 160 66, 167 88, $($jaw)+],
            head: &[Shape(
                Tone::Skin,
                through![75 122, 71 104, 73 82, 86 60, 112 48, 141 50, 160 66, 167 88, $($jaw)+],
            )],
        }
    };
}

pub static FACES: &[Face] = &[
    face!(oval, 5, 166 108, 168 124, 164 144, 152 163, 134 173, 116 171, 97 159, 82 142),
    face!(round, 4, 166 108, 171 128, 169 148, 156 164, 134 171, 112 170, 92 160, 79 143),
    face!(square, 3, 166 108, 167 126, 167 148, 160 165, 141 173, 116 173, 95 164, 82 146),
    face!(pointed, 3, 166 107, 168 122, 161 142, 148 161, 134 174, 120 171, 100 156, 83 139),
    face!(long, 3, 166 108, 166 126, 164 150, 154 171, 137 181, 119 179, 99 165, 82 146),
    face!(chubby, 3, 167 108, 174 127, 175 149, 161 167, 134 173, 108 172, 86 162, 76 144),
    face!(chin, 2, 165 107, 168 122, 163 140, 158 154, 150 172, 132 177, 116 170, 97 157, 81 141),
];

pub static EAR: &[Mark] = &[
    Open(
        Tone::Skin,
        through![83 104, 74 97, 63 100, 59 111, 63 124, 72 132, 82 129],
    ),
    Line(Tone::Ink, 3.4, through![74 108, 67 110, 69 117, 74 121]),
];

pub static NECK: &[Mark] = &[
    Fill(
        Tone::Skin,
        through![96 150 K, 98 176, 86 200 K, 104 226, 124 240, 144 224, 156 198 K, 145 178, 145 150 K],
    ),
    Fill(
        Tone::Shade,
        through![96 150 K, 98 168, 112 183, 130 188, 145 182, 146 150 K],
    ),
    Line(Tone::Ink, 5.6, through![97 158, 98 176, 93 190, 84 197]),
    Line(Tone::Ink, 5.6, through![145 166, 145 178, 149 190, 158 196]),
];
