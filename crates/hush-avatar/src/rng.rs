//! Seeded choices. Each feature draws from its own stream, so adding a hat
//! doesn't reshuffle everyone's nose.

/// The independent streams of one seed. The discriminants are part of the
/// seed-to-face mapping: never renumber them.
#[derive(Clone, Copy)]
pub enum Stream {
    Scheme = 1,
    Skin = 2,
    HairColour = 3,
    Face = 4,
    Top = 5,
    Tucked = 6,
    Eyes = 7,
    Brows = 8,
    Nose = 9,
    Mouth = 10,
    Beard = 11,
    Glasses = 12,
    Earring = 13,
    Garment = 14,
    Mark = 15,
    Pose = 16,
    /// The wobble of the pen itself.
    Hand = 17,
}

/// SplitMix64.
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64, stream: Stream) -> Self {
        Self(mix(seed) ^ mix(stream as u64))
    }

    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        mix(self.0)
    }

    pub fn below(&mut self, n: u32) -> u32 {
        (self.next() % u64::from(n)) as u32
    }

    /// True `percent` times in a hundred.
    pub fn chance(&mut self, percent: u32) -> bool {
        self.below(100) < percent
    }

    /// Uniform in `-1.0..1.0`.
    pub fn signed(&mut self) -> f32 {
        (self.next() >> 40) as f32 / (1u32 << 23) as f32 - 1.0
    }

    /// A weighted choice. At least one item must have a non-zero weight.
    pub fn pick<'a, T>(&mut self, items: &'a [T], weight: impl Fn(&T) -> u32) -> &'a T {
        let total = items.iter().map(&weight).sum();
        let mut at = self.below(total);
        for item in items {
            let w = weight(item);
            if at < w {
                return item;
            }
            at -= w;
        }
        unreachable!("`at` starts below the total weight")
    }
}

fn mix(mut z: u64) -> u64 {
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}
