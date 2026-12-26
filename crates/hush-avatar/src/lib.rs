mod curve;
mod mascots;
mod palette;
mod parts;
mod pen;
mod portrait;
mod rng;

pub use mascots::{Mascot, Mood};

use portrait::Portrait;

pub fn svg(seed: u64) -> String {
    Portrait::new(seed).svg()
}

pub fn background(seed: u64) -> [u8; 3] {
    Portrait::new(seed).background()
}

pub fn mascot(who: Mascot, mood: Mood) -> String {
    mascots::svg(who, mood)
}
