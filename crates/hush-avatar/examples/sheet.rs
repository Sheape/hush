//! Renders a contact sheet, to judge the drawings by eye: portraits as the app
//! crops them, the same ones at list size on dark and on light, and the mascots.
//!
//!     cargo run -p hush-avatar --example sheet -- out.png [first-seed] [columns] [rows] [size]

use hush_avatar::{Mascot, Mood};
use resvg::{
    tiny_skia::{Color, FillRule, Mask, Paint, PathBuilder, Pixmap, PixmapPaint, Rect, Transform},
    usvg::{Options, Resolvers, Tree},
};

const GAP: u32 = 12;
const SMALL: [u32; 2] = [24, 20];
const MASCOTS: [Mascot; 3] = [Mascot::Ferris, Mascot::Penguin, Mascot::HermitCrab];
const MOODS: [Mood; 5] = [
    Mood::Idle,
    Mood::Happy,
    Mood::Asleep,
    Mood::Working,
    Mood::Worried,
];

fn main() {
    let mut args = std::env::args().skip(1);
    let out = args.next().unwrap_or_else(|| "avatars.png".into());
    let mut number = |default: u32| {
        args.next()
            .map_or(default, |a| a.parse().expect("a number"))
    };
    let first = u64::from(number(0));
    let (columns, rows, size) = (number(12), number(8), number(128));

    let width = columns * (size + GAP) + GAP;
    let cell = |i: u32| GAP + i * (size + GAP);
    let strip = SMALL.iter().sum::<u32>() + 3 * GAP;
    let mascot_columns = (columns / 5 * 5).min(15);
    let mascot_rows = 15_u32.div_ceil(mascot_columns);
    let height = cell(rows) + 2 * strip + mascot_rows * (size + GAP) + GAP;
    let mut sheet = Pixmap::new(width, height).expect("a non-empty sheet");
    sheet.fill(Color::from_rgba8(0x1E, 0x1E, 0x2E, 0xFF)); // Catppuccin Mocha base

    for i in 0..columns * rows {
        let svg = hush_avatar::svg(first + u64::from(i));
        stamp(&mut sheet, &svg, size, cell(i % columns), cell(i / columns));
    }

    let mut y = cell(rows);
    let light = Rect::from_xywh(0.0, (y + strip) as f32, width as f32, strip as f32);
    sheet.fill_rect(
        light.expect("a non-empty strip"),
        &Paint {
            shader: resvg::tiny_skia::Shader::SolidColor(Color::WHITE),
            ..Paint::default()
        },
        Transform::identity(),
        None,
    );
    for _ in ["dark", "light"] {
        let mut row = y + GAP;
        for size in SMALL {
            for i in 0..(width - GAP) / (size + 10) {
                let svg = match i {
                    0..15 => mascot(i),
                    _ => hush_avatar::svg(first + u64::from(i) - 15),
                };
                stamp(&mut sheet, &svg, size, GAP + i * (size + 10), row);
            }
            row += size + GAP;
        }
        y += strip;
    }

    for i in 0..15 {
        let (column, row) = (i % mascot_columns, i / mascot_columns);
        let y = y + GAP + row * (size + GAP);
        stamp(&mut sheet, &mascot(i), size, cell(column), y);
    }
    sheet.save_png(&out).expect("the sheet is writable");
    println!(
        "{out}: seeds {first} to {}",
        first + u64::from(columns * rows) - 1
    );
}

fn mascot(i: u32) -> String {
    hush_avatar::mascot(MASCOTS[i as usize / 5], MOODS[i as usize % 5])
}

/// Draw one picture clipped to a circle, as the app does.
fn stamp(sheet: &mut Pixmap, svg: &str, size: u32, x: u32, y: u32) {
    let tree = Tree::from_str(svg, &Options::default(), &Resolvers::default()).expect("valid SVG");
    let mut face = Pixmap::new(size, size).expect("a non-empty face");
    let scale = size as f32 / tree.size().width();
    resvg::render(
        &tree,
        Transform::from_scale(scale, scale),
        &mut face.as_mut(),
    );

    let radius = size as f32 / 2.0;
    let circle = PathBuilder::from_circle(radius, radius, radius).expect("a circle");
    let mut mask = Mask::new(size, size).expect("a non-empty mask");
    mask.fill_path(&circle, FillRule::Winding, true, Transform::identity());
    face.apply_mask(&mask);
    let paint = PixmapPaint::default();
    sheet.draw_pixmap(
        x as i32,
        y as i32,
        face.as_ref(),
        &paint,
        Transform::identity(),
        None,
    );
}
