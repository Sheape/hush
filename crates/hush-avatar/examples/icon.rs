//! Draws the app's icon: the hermit crab on a rounded square, as macOS lays icons out.
//!
//!     cargo run -p hush-avatar --example icon -- icon.png

use hush_avatar::{Mascot, Mood};
use resvg::{
    tiny_skia::{FillRule, Mask, PathBuilder, Pixmap, Rect, Transform},
    usvg::{Options, Resolvers, Tree},
};

const CANVAS: f32 = 1024.0;
/// Apple's grid: the square leaves room around it for the shadow the Dock draws.
const SQUARE: f32 = 824.0;
const CORNER: f32 = 186.0;

fn main() {
    let out = std::env::args().nth(1).expect("usage: icon OUT.png");
    let svg = hush_avatar::mascot(Mascot::HermitCrab, Mood::Happy);
    let tree =
        Tree::from_str(&svg, &Options::default(), &Resolvers::default()).expect("a valid picture");

    let mut icon = Pixmap::new(CANVAS as u32, CANVAS as u32).expect("a non-empty icon");
    let scale = SQUARE / tree.size().width();
    let margin = (CANVAS - SQUARE) / 2.0;
    let place = Transform::from_scale(scale, scale).post_translate(margin, margin);
    resvg::render(&tree, place, &mut icon.as_mut());

    let mut shape = Mask::new(icon.width(), icon.height()).expect("a non-empty mask");
    shape.fill_path(
        &rounded_square(margin),
        FillRule::Winding,
        true,
        Transform::identity(),
    );
    icon.apply_mask(&shape);
    icon.save_png(&out).expect("the icon can be written");
}

fn rounded_square(margin: f32) -> resvg::tiny_skia::Path {
    // How far a curve's handles reach to look like a quarter of a circle.
    const ROUND: f32 = 0.5523;
    let square = Rect::from_xywh(margin, margin, SQUARE, SQUARE).expect("a non-empty square");
    let (l, t, r, b) = (square.left(), square.top(), square.right(), square.bottom());
    let k = CORNER * (1.0 - ROUND);
    let mut path = PathBuilder::new();
    path.move_to(l + CORNER, t);
    path.line_to(r - CORNER, t);
    path.cubic_to(r - k, t, r, t + k, r, t + CORNER);
    path.line_to(r, b - CORNER);
    path.cubic_to(r, b - k, r - k, b, r - CORNER, b);
    path.line_to(l + CORNER, b);
    path.cubic_to(l + k, b, l, b - k, l, b - CORNER);
    path.line_to(l, t + CORNER);
    path.cubic_to(l, t + k, l + k, t, l + CORNER, t);
    path.close();
    path.finish().expect("a closed path")
}
