//! What every client relies on: any picture renders, is opaque, and survives
//! being cropped to a circle.

use hush_avatar::{Mascot, Mood, background, mascot, svg};
use proptest::prelude::*;
use resvg::{
    tiny_skia::{Pixmap, PremultipliedColorU8, Transform},
    usvg::{Options, Resolvers, Tree},
};

const SIZE: u32 = 80;

fn render(svg: &str) -> Pixmap {
    let tree = Tree::from_str(svg, &Options::default(), &Resolvers::default()).expect("valid SVG");
    assert_eq!(tree.size().width(), tree.size().height(), "not square");
    let scale = SIZE as f32 / tree.size().width();
    let mut image = Pixmap::new(SIZE, SIZE).unwrap();
    resvg::render(
        &tree,
        Transform::from_scale(scale, scale),
        &mut image.as_mut(),
    );
    image
}

/// Check that nothing above `floor` is lost to a circular crop, and that what is
/// left is a character and not a blank disc. Gives back the background colour.
fn check_crop(image: &Pixmap, floor: u32) -> PremultipliedColorU8 {
    let background = image.pixel(0, 0).unwrap();
    let radius = SIZE as f32 / 2.0;
    let mut drawn = 0;
    for (i, pixel) in image.pixels().iter().enumerate() {
        let (x, y) = (i as u32 % SIZE, i as u32 / SIZE);
        assert_eq!(pixel.alpha(), 255, "a hole at {x}, {y}");
        let (dx, dy) = (x as f32 + 0.5 - radius, y as f32 + 0.5 - radius);
        // Pixels the circle passes through count as inside.
        if (dx * dx + dy * dy).sqrt() < radius + 0.75 {
            drawn += u32::from(*pixel != background);
        } else if y < floor {
            assert_eq!(
                *pixel, background,
                "the crop cuts something off at {x}, {y}"
            );
        }
    }
    assert!(drawn > SIZE * SIZE / 5, "only {drawn} pixels drawn");
    background
}

proptest! {
    #![proptest_config(ProptestConfig {
        // Rendering is slow unoptimised, and the machine is shared.
        cases: if cfg!(debug_assertions) { 500 } else { 2_000 },
        // A seed has no smaller version of itself worth finding.
        max_shrink_iters: 0,
        failure_persistence: None,
        ..ProptestConfig::default()
    })]

    #[test]
    fn any_seed_draws_a_portrait(seed: u64) {
        let picture = svg(seed);
        prop_assert_eq!(&picture, &svg(seed));
        let shoulders = SIZE * 3 / 4;
        let colour = check_crop(&render(&picture), shoulders);
        prop_assert_eq!([colour.red(), colour.green(), colour.blue()], background(seed));
    }
}

#[test]
fn every_mascot_fits_the_crop_in_every_mood() {
    use {Mascot::*, Mood::*};
    let mut seen = std::collections::HashSet::new();
    for who in [Ferris, Penguin, HermitCrab] {
        for mood in [Idle, Happy, Asleep, Working, Worried] {
            let picture = mascot(who, mood);
            assert_eq!(picture, mascot(who, mood));
            let image = render(&picture);
            check_crop(&image, SIZE);
            assert!(
                seen.insert(image.data().to_vec()),
                "{who:?} looks the same {mood:?} as in another mood"
            );
        }
    }
}

/// hush stores seeds, not pictures. If this fails, people's agents have changed
/// faces: undo it, or update the hashes only for a change meant to be seen.
#[test]
fn known_seeds_keep_their_faces() {
    let faces = [
        (0, 0xB116_1922_1900_C345),
        (1, 0x3A11_CE32_3FD2_E141),
        (2, 0xA214_26C2_EAB6_FC19),
        (42, 0x937E_5994_342D_C8FE),
        (1_000, 0xD7E4_FBCB_34AA_C10C),
        (0xDEAD_BEEF, 0x8AD8_5601_8034_2DEE),
        (u64::MAX / 3, 0x7316_5263_D01D_1D93),
        (u64::MAX, 0x9CAE_E21B_3D67_2513),
    ];
    for (seed, hash) in faces {
        assert_eq!(
            fnv1a(svg(seed).as_bytes()),
            hash,
            "seed {seed} has a new face"
        );
    }
}

fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xCBF2_9CE4_8422_2325, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01B3)
    })
}
