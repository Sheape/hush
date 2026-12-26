mod assets;
pub mod command_palette;
pub mod composer;
#[cfg(not(target_os = "android"))]
pub mod config;
pub mod demo;
pub mod fleet;
pub mod fleet_view;
pub mod nav;
pub mod new_thread;
pub mod prefs;
pub mod probe;
pub mod settings;
pub mod shell;
#[cfg(feature = "shots")]
pub mod shot;
pub mod sidebar;
pub mod theme;
pub mod thread;
pub mod toast;
pub mod ui;
pub mod usage;
pub mod workspace;

pub use assets::Assets;

use gpui_kit::{Action, App, KeyBinding, KeyBindingContextPredicate};

pub fn init(prefs: prefs::Prefs, cx: &mut App) {
    gpui_kit::init(cx);
    ui::time::init(cx);
    prefs::init(prefs, cx);
    theme::init(cx);
    toast::init(cx);
    command_palette::init(cx);
    nav::init(cx);
    workspace::init(cx);
    shell::init(cx);

    sidebar::init(cx);
    thread::init(cx);
    composer::init(cx);
    new_thread::init(cx);
    fleet_view::init(cx);
    usage::init(cx);
    #[cfg(not(target_os = "android"))]
    config::init(cx);
    settings::init(cx);
}

pub fn bind(keys: &str, action: impl Action, context: Option<&str>, cx: &mut App) {
    let context = context.map(|c| {
        KeyBindingContextPredicate::parse(c)
            .expect("valid context")
            .into()
    });
    let binding = KeyBinding::load(keys, Box::new(action), context, false, None, cx)
        .expect("valid keystroke");
    cx.bind_keys([binding]);
}
