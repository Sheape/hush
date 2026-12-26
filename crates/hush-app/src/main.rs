use gpui_kit::prelude::*;
use hush_app::{
    Assets, demo, fleet, nav, prefs,
    shell::{Shell, notify},
};
use std::process::ExitCode;

const USAGE: &str = "\
usage: hush-app [--demo | --demo-still]

  --demo        show a made-up fleet at work, without a daemon
  --demo-still  the same, but nothing moves";

fn main() -> ExitCode {
    tracing_subscriber::fmt::init();
    let argument = std::env::args().nth(1);
    let demo = match argument.as_deref() {
        None => None,
        Some("--demo") => Some(true),
        Some("--demo-still") => Some(false),
        Some("--help" | "-h") => {
            println!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        Some(other) => {
            eprintln!("unknown argument {other}\n\n{USAGE}");
            return ExitCode::FAILURE;
        }
    };
    gpui_kit::application().with_assets(Assets).run(move |cx| {
        let prefs = match demo {
            // Playing with the demo must not change the real app's settings.
            Some(_) => prefs::Prefs::default(),
            None => prefs::Prefs::load(prefs::default_file()),
        };
        hush_app::init(prefs, cx);
        match demo {
            Some(moving) => {
                demo::showcase(cx);
                nav::go(demo::route("thread", cx).expect("demo thread"), cx);
                if moving {
                    demo::play(cx);
                }
            }
            None => fleet::connect(hush_net::local::socket(), fleet::Secrets::system(), cx),
        }
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        let options = hush_app::shell::window_options(cx);
        // What happens in the demo is no news.
        let system = demo.is_none().then(|| notify::desktop(cx));
        gpui_kit::open_window(options, cx, move |window, cx| {
            cx.new(|cx| {
                let mut shell = Shell::new(window, cx);
                if let Some(system) = system {
                    shell.notify_through(system, window, cx);
                }
                shell
            })
        })
        .detach_and_log_err(cx); // dropping this task cancels the window
        cx.activate(demo.is_none());
    });
    ExitCode::SUCCESS
}
