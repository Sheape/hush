//! A page of the demo as a phone shows it, as a PNG, without opening a window:
//!
//!     cargo run -p hush-android --features shots --example phone -- <page> [light] out.png
//!
//! Pages are `threads`, `about` and `demo::ROUTES` of hush-app.

use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{prelude::*, *};
use hush_android::phone::Phone;
use hush_app::{demo, nav, shot::Stage, theme::Appearance, ui::Touch};
use std::{process::exit, rc::Rc};

/// A Pixel in portrait.
const SIZE: Size<Pixels> = size(px(411.), px(914.));

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (page, appearance, out) = match &args[..] {
        [page, out] => (page.as_str(), Appearance::Dark, out),
        [page, light, out] if light == "light" => (page.as_str(), Appearance::Light, out),
        _ => usage(),
    };
    let touch = |cx: &mut App| {
        cx.set_global(Touch {
            open_url: Rc::new(|_| {}),
            text_scale: 1.,
            notifications: Rc::new(|_| Empty.into_any_element()),
        })
    };
    let mut stage = Stage::open_after(touch, SIZE, appearance, |window, cx| {
        cx.new(|cx| Phone::new(window, cx))
    });
    let route = if page == "about" { "thread" } else { page };
    if page != "threads" {
        stage.act(|_, cx| match demo::route(route, cx) {
            Some(route) => nav::go(route, cx),
            None => usage(),
        });
    }
    if page == "about" {
        stage.act(|window, cx| window.click("details", cx));
    }
    stage.settle();
    if let Err(why) = stage.save(out) {
        eprintln!("{out}: {why:#}");
        exit(1);
    }
}

fn usage() -> ! {
    let pages = demo::ROUTES.join(", ");
    eprintln!("usage: phone <page> [light] out.png\npages: threads, about, {pages}");
    exit(2)
}
