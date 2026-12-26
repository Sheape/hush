//! Standalone macOS material study. No daemon, account, persistence or real sends.
//! mise exec -- cargo run -p hush-app --example glass_composer
#[cfg(target_os = "macos")]
mod native;
#[cfg(target_os = "macos")]
mod palette;
#[cfg(target_os = "macos")]
mod transcript;

#[cfg(target_os = "macos")]
fn main() {
    use gpui_kit::*;
    if !objc2::available!(macos = 26.0) {
        eprintln!("This example needs macOS 26 or newer.");
        return;
    }
    gpui_kit::application()
        .with_assets(hush_app::Assets)
        .run(|cx| {
            hush_app::init(Default::default(), cx);
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();
            // A fixed narrow window is useful under tiling window managers.
            let compact = std::env::args().any(|s| s == "--compact");
            let initial = if compact {
                size(px(530.), px(680.))
            } else {
                size(px(890.), px(750.))
            };
            let options = WindowOptions {
                is_resizable: !compact,
                window_bounds: Some(WindowBounds::centered(None, initial, cx)),
                window_min_size: Some(size(px(490.), px(410.))),
                titlebar: Some(TitlebarOptions {
                    title: Some("hush · Glass composer".into()),
                    ..Default::default()
                }),
                ..Default::default()
            };
            gpui_kit::open_window(options, cx, |window, cx| {
                cx.new(|cx| transcript::Thread::new(window, cx))
            })
            .detach_and_log_err(cx);
        });
}

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("This example needs macOS 26 or newer.");
}
