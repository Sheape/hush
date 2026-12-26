//! The penguin: round, pear-shaped and pleased with itself.

use super::{
    Mood, Pose,
    props::{LAPTOP, SWEAT},
};
use crate::{
    curve::{through, v},
    palette::Tone,
    pen::Mark::{self, *},
};

/// A shade off ink, so the outline and flippers still show.
const COAT: Tone = Tone::Paint(0x3D405B);
const BEAK: Tone = Tone::Paint(0xF9B44E);
const BLUSH: Tone = Tone::Paint(0xF7B5B5);
const CUFF: Tone = Tone::Paint(0xDCCBF7);
const CAP: Tone = Tone::Paint(0x9C82D4);

const FOOT: Mark = Shape(
    BEAK,
    through![112 200, 98 194, 80 200, 72 212, 84 217, 106 216],
);

const BODY: [Mark; 4] = [
    Shape(
        COAT,
        through![120 30, 92 38, 74 62, 72 94, 60 124, 54 160, 66 192, 96 206, 144 206, 174 192, 186 160, 180 124, 168 94, 166 62, 148 38],
    ),
    Shape(
        Tone::Paper,
        through![
            120 70 K, 106 58, 90 62, 82 80, 86 102, 78 126, 72 154, 80 184, 104 199, 136 199, 160 184, 168 154,
            162 126, 154 102, 158 80, 150 62, 134 58
        ],
    ),
    Dot(BLUSH, 90.0, 108.0, 7.0, 4.6),
    Dot(BLUSH, 150.0, 108.0, 7.0, 4.6),
];

const RESTING: [Mark; 1] = [Shape(
    COAT,
    through![67 112 K, 48 132, 36 164 K, 54 162, 70 148 K],
)];
const FLAPPING: [Mark; 1] = [Shape(
    COAT,
    through![74 144 K, 42 122, 22 90 K, 48 91, 82 108 K],
)];
const TYPING: [Mark; 1] = [Shape(
    COAT,
    through![62 134 K, 54 158, 66 184, 90 186 K, 84 168, 78 142 K],
)];
const FRETTING: [Mark; 1] = [Shape(
    COAT,
    through![62 150 K, 70 170, 92 158, 108 132 K, 92 130, 74 128 K],
)];

const SHUT: &[Mark] = &[
    Shape(
        BEAK,
        through![-16 13, -7 7, 0 5, 7 7, 16 13, 8 20, 0 23, -8 20],
    ),
    Line(Tone::Ink, 3.4, through![-14 13, 0 15, 14 13]),
];
const OPEN: &[Mark] = &[
    Shape(
        Tone::Paint(0xD95F6E),
        through![-12 13 K, 12 13 K, 7 27, 0 30, -7 27],
    ),
    Shape(
        BEAK,
        through![-17 13, -7 6, 0 4, 7 6, 17 13, 8 17, 0 18, -8 17],
    ),
];

const NIGHTCAP: [Mark; 7] = [
    Shape(
        CAP,
        through![74 62 K, 82 36, 108 20, 142 24, 172 48, 180 80 K, 166 66, 156 60 K, 120 50],
    ),
    Curls(BEAK, 9.0, through![172 82, 180 76, 188 82, 186 92, 176 93]),
    Line(CUFF, 5.0, through![95 43, 116 36, 140 38]),
    Line(CUFF, 5.0, through![116 26, 142 32, 162 50]),
    Shape(
        CUFF,
        through![72 58, 94 48, 120 45, 146 48, 168 58, 170 70, 160 71, 120 60, 80 71, 70 70],
    ),
    Line(Tone::Ink, 5.0, through![194 46, 210 45 K, 197 62 K, 213 61]),
    Line(Tone::Ink, 4.2, through![178 26, 190 25 K, 180 38 K, 192 37]),
];

pub fn pose(mood: Mood) -> Pose {
    let (flippers_behind, flippers_in_front, props): (&[Mark], &[Mark], &[Mark]) = match mood {
        Mood::Idle => (&[], &RESTING, &[]),
        Mood::Happy => (&FLAPPING, &[], &[]),
        Mood::Asleep => (&[], &RESTING, &NIGHTCAP),
        Mood::Working => (&[], &TYPING, &LAPTOP),
        Mood::Worried => (&[], &FRETTING, &[SWEAT]),
    };
    Pose {
        background: [0xF9, 0xE2, 0xAF],
        limbs_behind: [&[FOOT], flippers_behind],
        body: &BODY,
        face: v(120.0, 90.0),
        eye_gap: 18.0,
        mouth: if mood == Mood::Happy { OPEN } else { SHUT },
        props,
        limbs_in_front: flippers_in_front,
    }
}
