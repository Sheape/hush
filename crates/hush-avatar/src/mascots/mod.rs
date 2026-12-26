//! The animals: a crab for Rust, a penguin for Linux, a hermit crab whose shell
//! is a shell. Each is drawn for five moods from shared eyes, mouths and props.

mod ferris;
mod hermit;
mod penguin;
mod props;

use crate::{
    curve::{Vec2, v},
    palette::{EASEL, Rgb},
    pen::{Mark, Pen},
    rng::{Rng, Stream},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Mascot {
    /// The Rust crab.
    Ferris,
    /// Linux.
    Penguin,
    /// Shells and terminals: there is a prompt on its back.
    HermitCrab,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Mood {
    Idle,
    /// Waving: a welcome, or good news.
    Happy,
    Asleep,
    Working,
    Worried,
}

/// One animal in one mood, back to front.
struct Pose {
    background: Rgb,
    /// Left limbs; the right ones mirror them.
    limbs_behind: [&'static [Mark]; 2],
    body: &'static [Mark],
    /// Between the eyes, at eye level.
    face: Vec2,
    /// From there to each eye.
    eye_gap: f32,
    mouth: &'static [Mark],
    props: &'static [Mark],
    limbs_in_front: &'static [Mark],
}

pub fn svg(who: Mascot, mood: Mood) -> String {
    let pose = match who {
        Mascot::Ferris => ferris::pose(mood),
        Mascot::Penguin => penguin::pose(mood),
        Mascot::HermitCrab => hermit::pose(mood),
    };
    // Any fixed number will do: it only settles how the pen wobbles.
    let seed = 0xFE_0000 + (who as u64) * 16 + mood as u64;
    let mut pen = Pen::new(seed, &EASEL, Rng::new(seed, Stream::Hand));
    pen.begin(pose.background);
    for limbs in pose.limbs_behind {
        pair(&mut pen, limbs);
    }
    pen.draw(pose.body);
    let eyes = props::eyes(mood);
    let (near, far) = (v(-pose.eye_gap, 0.0), v(pose.eye_gap, 0.0));
    pen.draw_at(eyes.both, pose.face + near, false);
    pen.draw_at(eyes.both, pose.face + far, false);
    pen.draw_at(eyes.mirrored, pose.face + near, false);
    pen.draw_at(eyes.mirrored, pose.face + far, true);
    pen.draw_at(pose.mouth, pose.face, false);
    pen.draw(pose.props);
    pair(&mut pen, pose.limbs_in_front);
    pen.finish()
}

/// A left limb and its mirror image.
fn pair(pen: &mut Pen, marks: &[Mark]) {
    pen.draw(marks);
    pen.draw_at(marks, v(240.0, 0.0), true);
}
