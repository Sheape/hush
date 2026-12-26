//! Counts renders, so tests can show that an update wakes only what shows it.

use gpui_kit::*;
use std::collections::HashMap;

#[derive(Default)]
struct Renders(HashMap<&'static str, usize>);
impl Global for Renders {}

/// Call first thing in the `render` of a view whose wake-ups matter.
pub fn rendered(view: &'static str, cx: &mut App) {
    if cfg!(feature = "shots") {
        *cx.default_global::<Renders>().0.entry(view).or_default() += 1;
    }
}

/// How often `view` has rendered so far.
pub fn renders(view: &'static str, cx: &App) -> usize {
    cx.try_global::<Renders>()
        .and_then(|r| r.0.get(view).copied())
        .unwrap_or_default()
}
