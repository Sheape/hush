//! A face for every agent.
//!
//! Each `u64` seed is one hand-drawn character: black ink on a soft flat
//! background, the same bytes on every platform, with no assets and no network.
//!
//! **The mapping from seed to face is a compatibility surface.** hush stores only
//! the seed, so any change to a part, a weight, a colour or the order of a table
//! changes the faces people already know. The pinned hashes in this crate's tests
//! fail when that happens; update them only for a change meant to be seen.
//!
//! The mascots are drawn by the same hand but come from no seed.

mod curve;
mod mascots;
mod palette;
mod parts;
mod pen;
mod portrait;
mod rng;

pub use mascots::{Mascot, Mood};

use portrait::Portrait;

/// The portrait for `seed`: a complete square SVG, coloured edge to edge.
///
/// Clip it to the inscribed circle: everything above the shoulders, hats and hair
/// included, stays inside.
pub fn svg(seed: u64) -> String {
    Portrait::new(seed).svg()
}

/// The background colour of [`svg`], to show while the portrait is loading.
pub fn background(seed: u64) -> [u8; 3] {
    Portrait::new(seed).background()
}

/// A mascot, for empty states, machine icons and waiting. The same kind of picture
/// as [`svg`], and the whole animal stays inside the inscribed circle.
pub fn mascot(who: Mascot, mood: Mood) -> String {
    mascots::svg(who, mood)
}
