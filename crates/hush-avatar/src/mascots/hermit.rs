//! The hermit crab, at home in a shell with a prompt on it.

use super::{Mood, Pose, props::mouth};
use crate::{
    curve::{through, v},
    palette::Tone,
    pen::Mark::{self, *},
};

const CORAL: Tone = Tone::Paint(0xF2857B);
const DEEP: Tone = Tone::Paint(0xD9645F);
const BLUSH: Tone = Tone::Paint(0xE4565C);
const SHELL: Tone = Tone::Paint(0xFBE3C0);
const BAND: Tone = Tone::Paint(0xF3BE8E);
// The screen is Catppuccin Mocha.
const SCREEN: Tone = Tone::Paint(0x1E1E2E);
const TEXT: Tone = Tone::Paint(0xA6E3A1);
const YELLOW: Tone = Tone::Paint(0xF9E2AF);
const BLUE: Tone = Tone::Paint(0x89B4FA);
const RED: Tone = Tone::Paint(0xF38BA8);

const LEGS: [Mark; 2] = [
    Shape(DEEP, through![74 176 K, 56 186, 50 203 K, 66 200, 88 190 K]),
    Shape(
        DEEP,
        through![92 184 K, 80 198, 80 214 K, 94 207, 108 193 K],
    ),
];

const BODY: [Mark; 10] = [
    Shape(
        SHELL,
        through![
            64 162 K, 43 136, 42 102, 58 76, 84 63 K, 88 48, 104 39, 116 38 K, 122 27, 134 20, 152 15 K,
            158 26, 156 35 K, 170 40, 176 52 K, 194 68, 201 100, 197 136, 176 162 K
        ],
    ),
    Fill(
        BAND,
        through![90 60 K, 94 48, 118 41 K, 136 44, 154 37 K, 167 43, 173 53 K, 150 66, 120 69],
    ),
    Line(Tone::Ink, 4.6, through![84 63, 116 71, 150 68, 176 52]),
    Line(Tone::Ink, 4.0, through![116 38, 136 45, 156 35]),
    Line(BAND, 5.0, through![55 98, 53 116, 58 134]),
    Line(BAND, 5.0, through![187 92, 189 112, 184 132]),
    Shape(
        SCREEN,
        through![72 92, 84 82, 120 80, 158 82, 170 92, 172 108, 169 128, 158 137, 120 139, 84 137, 73 128, 70 108],
    ),
    Shape(
        CORAL,
        through![68 172, 74 154, 94 146, 120 144, 146 146, 166 154, 172 172, 162 190, 120 199, 78 190],
    ),
    Dot(BLUSH, 81.0, 181.0, 6.5, 4.4),
    Dot(BLUSH, 159.0, 181.0, 6.5, 4.4),
];

/// What the screen says, and anything else about.
fn props(mood: Mood) -> &'static [Mark] {
    match mood {
        Mood::Idle => &[
            Line(TEXT, 7.0, through![88 94, 103 107 K, 88 121]),
            Line(TEXT, 7.0, through![114 121, 138 121]),
        ],
        Mood::Happy => &[
            Line(TEXT, 7.0, through![92 112, 100 98 K, 108 112]),
            Line(TEXT, 7.0, through![132 112, 140 98 K, 148 112]),
            Line(TEXT, 6.0, through![112 118, 120 123, 128 118]),
        ],
        Mood::Asleep => &[
            Line(TEXT, 6.4, through![92 92, 112 91 K, 93 120 K, 114 119]),
            Line(TEXT, 5.6, through![126 102, 140 101 K, 127 120 K, 142 119]),
        ],
        Mood::Working => &[
            Line(TEXT, 6.0, through![88 94, 118 94]),
            Line(YELLOW, 6.0, through![128 94, 152 94]),
            Line(BLUE, 6.0, through![98 108, 140 108]),
            Line(TEXT, 6.0, through![98 122, 114 122]),
            Line(Tone::Paper, 6.0, through![124 122, 134 122]),
            Shape(
                Tone::Paint(0xA6ADC8),
                through![60 196 K, 180 196 K, 188 211 K, 52 211 K],
            ),
            Line(Tone::Ink, 3.0, through![70 201, 170 201]),
            Line(Tone::Ink, 3.0, through![67 206, 173 206]),
        ],
        Mood::Worried => &[
            Line(RED, 8.0, through![120 88, 120 109]),
            Dot(RED, 120.0, 123.0, 4.6, 4.6),
        ],
    }
}

const RESTING: [Mark; 1] = [Shape(
    CORAL,
    through![74 178, 60 190, 40 186, 28 170, 32 150, 46 140 K, 46 153, 52 160 K, 57 151, 67 148 K, 70 164],
)];
const WAVING: [Mark; 1] = [Shape(
    CORAL,
    through![76 176, 56 172, 36 160, 20 144, 16 124, 26 108 K, 30 120, 37 125 K, 40 114, 50 109 K, 56 126, 52 144, 72 158],
)];
const TUCKED: [Mark; 1] = [Shape(
    CORAL,
    through![72 196, 62 186, 68 176, 86 176, 104 184 K, 94 189, 92 194 K, 100 198, 104 204 K, 88 206],
)];
const FRETTING: [Mark; 1] = [Shape(
    CORAL,
    through![72 200, 60 188, 62 174, 78 166 K, 77 176, 83 181 K, 88 175, 97 175 K, 98 188, 88 200],
)];

pub fn pose(mood: Mood) -> Pose {
    let limbs_in_front: &[Mark] = match mood {
        Mood::Idle => &RESTING,
        Mood::Happy => &WAVING,
        Mood::Asleep | Mood::Working => &TUCKED,
        Mood::Worried => &FRETTING,
    };
    Pose {
        background: [0xD3, 0xB6, 0xF5],
        limbs_behind: [&LEGS, &[]],
        body: &BODY,
        face: v(120.0, 168.0),
        eye_gap: 19.0,
        mouth: mouth(mood),
        props: props(mood),
        limbs_in_front,
    }
}
