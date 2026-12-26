//! The hush desktop app: a GPUI client for hush daemons.
//!
//! `docs/design/app-dev.md` is the guide for feature authors. In short:
//!
//! - [`fleet`] holds the daemons' state. Read it with `cx.fleet()`, repaint with
//!   [`fleet::repaint_on`], change it with `cx.send(daemon, request)`.
//! - [`nav`] says what is on screen, [`palette`] what cmd-k offers, [`toast`] what
//!   just happened, [`prefs`] what the app remembers.
//! - [`ui`] has the shared components.
//! - Every other module is one feature: its folder is its author's.

mod assets;
pub mod command_palette;
pub mod composer;
#[cfg(not(target_os = "android"))] // it plans changes to files, which a phone does not have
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

/// Everything that must run once, before the first window. The app, the screenshots
/// and the tests share it, so all three see the same thing.
pub fn init(prefs: prefs::Prefs, cx: &mut App) {
    gpui_kit::init(cx); // first: installs component globals and key bindings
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

/// Bind keys to an action. `secondary` is cmd on macOS and ctrl elsewhere. `context`
/// is the `.key_context(..)` it works in; `None` is everywhere.
pub fn bind(keys: &str, action: impl Action, context: Option<&str>, cx: &mut App) {
    let context = context.map(|c| {
        KeyBindingContextPredicate::parse(c)
            .expect("valid context")
            .into()
    });
    // `KeyBinding::new` panics on `secondary`.
    let binding = KeyBinding::load(keys, Box::new(action), context, false, None, cx)
        .expect("valid keystroke");
    cx.bind_keys([binding]);
}
