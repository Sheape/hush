//! A page of the demo as a PNG, without opening a window:
//!
//!     cargo run -p hush-app --features shots --example shots -- <page> <w>x<h> [light] out.png
//!
//! Pages are `demo::ROUTES`, `sheet` (the shared components) and `palette`.

use gpui_kit::{prelude::*, test::TestWindowExt as _, *};
use hush_app::{command_palette, demo, nav, shell::Shell, shot::Stage, theme::Appearance};
use std::{path::PathBuf, process::exit};

#[path = "shots/sheet.rs"]
mod sheet;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (page, wanted, appearance, out) = match &args[..] {
        [page, wanted, out] => (page, wanted, Appearance::Dark, out),
        [page, wanted, light, out] if light == "light" => (page, wanted, Appearance::Light, out),
        _ => usage(),
    };
    let Some((w, h)) = wanted
        .split_once('x')
        .and_then(|(w, h)| Some((w.parse::<f32>().ok()?, h.parse::<f32>().ok()?)))
    else {
        usage()
    };
    let size = size(px(w), px(h));
    let mut stage = if page == "sheet" {
        Stage::open(size, appearance, |_, cx| cx.new(|_| sheet::Sheet))
    } else {
        Stage::open(size, appearance, |window, cx| {
            demo::showcase(cx);
            cx.new(|cx| Shell::new(window, cx))
        })
    };
    match page.as_str() {
        "sheet" => {}
        "page" | "map" => {
            stage.act(|_, cx| nav::go(demo::route("thread", cx).expect("a demo thread"), cx));
            let tab = if page == "page" {
                "view-page"
            } else {
                "view-map"
            };
            stage.act(|window, cx| window.click(tab, cx));
        }
        "palette" => stage.act(|window, cx| {
            let route = demo::route("thread", cx).expect("a demo page");
            nav::go(route, cx);
            window.dispatch_action(Box::new(command_palette::OpenPalette), cx);
        }),
        page => stage.act(|_, cx| match demo::route(page, cx) {
            Some(route) => nav::go(route, cx),
            None => usage(),
        }),
    }
    stage.settle();
    let out = PathBuf::from(out);
    if let Err(why) = stage.save(&out) {
        eprintln!("{}: {why:#}", out.display());
        exit(1);
    }
}

fn usage() -> ! {
    eprintln!(
        "usage: shots <page> <w>x<h> [light] out.png\npages: {}, map, page, palette, sheet",
        demo::ROUTES.join(", ")
    );
    exit(2)
}
