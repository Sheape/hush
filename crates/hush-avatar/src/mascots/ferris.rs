//! Ferris: a wide, soft-spined orange crab.

use super::{
    Mood, Pose,
    props::{LAPTOP, SWEAT, ZS, mouth},
};
use crate::{
    curve::{through, v},
    palette::Tone,
    pen::Mark::{self, *},
};

const ORANGE: Tone = Tone::Paint(0xF4854B);
const DEEP: Tone = Tone::Paint(0xDB6532);
const PALE: Tone = Tone::Paint(0xFBAE7C);
const BLUSH: Tone = Tone::Paint(0xF2645A);

const LEGS: [Mark; 3] = [
    Shape(DEEP, through![62 156 K, 40 162, 28 178 K, 46 178, 74 174 K]),
    Shape(DEEP, through![70 168 K, 50 180, 43 197 K, 60 193, 84 184 K]),
    Shape(
        DEEP,
        through![88 178 K, 74 192, 72 208 K, 88 202, 104 188 K],
    ),
];

const BODY: [Mark; 6] = [
    Shape(
        ORANGE,
        through![
            48 146 K, 60 132, 60 117 K, 75 114, 81 99 K, 96 102, 106 89 K, 120 96, 134 89 K, 144 102, 159 99 K,
            165 114, 180 117 K, 180 132, 192 146 K, 184 168, 158 186, 120 191, 82 186, 56 168
        ],
    ),
    Fill(
        PALE,
        through![76 172 K, 120 180, 164 172 K, 146 184, 120 187, 94 184],
    ),
    Dot(BLUSH, 76.0, 153.0, 8.5, 5.5),
    Dot(BLUSH, 164.0, 153.0, 8.5, 5.5),
    Line(DEEP, 3.4, through![98 110, 103 106]),
    Line(DEEP, 3.4, through![137 106, 142 110]),
];

/// Held up beside the head, open.
const RAISED: [Mark; 2] = [
    Shape(
        ORANGE,
        through![82 150 K, 48 138, 36 118, 47 108, 58 122, 82 132 K],
    ),
    Shape(
        ORANGE,
        through![46 118, 27 112, 16 94, 21 74, 38 62 K, 37 77, 42 87 K, 48 76, 59 69 K, 65 88, 59 108],
    ),
];

/// Thrown as high as they go.
const CHEERING: [Mark; 2] = [
    Shape(
        ORANGE,
        through![82 146 K, 48 124, 44 98, 56 92, 64 112, 84 124 K],
    ),
    Shape(
        ORANGE,
        through![54 98, 36 90, 28 70, 36 51, 54 42 K, 51 57, 55 67 K, 63 57, 75 52 K, 78 71, 70 90],
    ),
];

/// Tucked under the chin.
const FOLDED: [Mark; 1] = [Shape(
    ORANGE,
    through![58 172, 62 158, 80 154, 100 160, 114 171 K, 102 173, 96 177 K, 104 182, 108 189 K, 88 192, 68 186],
)];

/// On the keys, showing either side of the lid.
const TYPING: [Mark; 1] = [Shape(
    ORANGE,
    through![56 192, 48 176, 58 162, 76 160, 90 168 K, 80 173, 76 180 K, 86 183, 92 192 K, 74 200],
)];

/// Pressed to the cheeks.
const FRETTING: [Mark; 1] = [Shape(
    ORANGE,
    through![52 178, 46 160, 56 144, 74 138 K, 71 149, 76 155 K, 82 149, 92 149 K, 92 164, 82 178, 66 184],
)];

pub fn pose(mood: Mood) -> Pose {
    let (arms_behind, arms_in_front, props): (&[Mark], &[Mark], &[Mark]) = match mood {
        Mood::Idle => (&RAISED, &[], &[]),
        Mood::Happy => (&CHEERING, &[], &[]),
        Mood::Asleep => (&[], &FOLDED, &ZS),
        Mood::Working => (&[], &TYPING, &LAPTOP),
        Mood::Worried => (&[], &FRETTING, &[SWEAT]),
    };
    Pose {
        background: [0xA9, 0xDF, 0xEE],
        limbs_behind: [&LEGS, arms_behind],
        body: &BODY,
        face: v(120.0, 136.0),
        eye_gap: 21.0,
        mouth: mouth(mood),
        props,
        limbs_in_front: arms_in_front,
    }
}
