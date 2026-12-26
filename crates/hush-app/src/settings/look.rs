//! Appearance and notifications: choices that take effect at once.

use super::setting;
use crate::{
    shell::notify::Wanted,
    theme::{self, Appearance, Motion, TextSize},
    ui::{ForFingers as _, is_touch, switch},
};
use gpui_kit::{
    component::{
        radio::{Radio, RadioGroup},
        switch::Switch,
        v_flex,
    },
    prelude::*,
    *,
};

/// One of several, side by side.
fn choice<T: Copy + PartialEq + 'static, const N: usize>(
    id: &'static str,
    options: [(T, &'static str); N],
    now: T,
    set: fn(T, &mut App),
    cx: &App,
) -> RadioGroup {
    RadioGroup::horizontal(id)
        .selected_index(options.iter().position(|(option, _)| *option == now))
        .children(options.map(|(_, label)| {
            let radio = Radio::new(SharedString::from(format!("{id}-{label}")));
            let radio = radio.label(label).for_fingers(cx);
            radio.when(is_touch(cx), |radio| radio.items_center())
        }))
        .on_change(move |at: &usize, _, cx| set(options[*at].0, cx))
}

pub fn appearance(cx: &App) -> impl IntoElement {
    let colours = choice(
        "appearance",
        [
            (Appearance::Dark, "Dark"),
            (Appearance::Light, "Light"),
            (Appearance::System, "System"),
        ],
        theme::appearance(cx),
        theme::set,
        cx,
    );
    let size = choice(
        "text-size",
        [
            (TextSize::Small, "Small"),
            (TextSize::Normal, "Normal"),
            (TextSize::Large, "Large"),
            (TextSize::Largest, "Largest"),
        ],
        theme::text_size(cx),
        theme::set_text_size,
        cx,
    );
    let motion = choice(
        "motion",
        [
            (Motion::System, "System"),
            (Motion::Reduced, "Reduced"),
            (Motion::Full, "Full"),
        ],
        theme::motion(cx),
        theme::set_motion,
        cx,
    );
    v_flex()
        .child(setting(
            "Colours",
            "System changes with this device, also while hush is open.",
            colours,
            cx,
        ))
        .child(setting(
            "Text size",
            "For everything you read, code included.",
            size,
            cx,
        ))
        .child(setting(
            "Motion",
            "Reduced shows still pictures instead of animations.",
            motion,
            cx,
        ))
}

pub fn notifications(cx: &App) -> impl IntoElement {
    let now = Wanted::get(cx);
    let switch = |id: &'static str, title: &'static str, detail: &'static str, pick: Pick| {
        let mut picked = now;
        let on = *pick(&mut picked);
        let change = move |on: &bool, _: &mut Window, cx: &mut App| {
            let mut wanted = Wanted::get(cx);
            *pick(&mut wanted) = *on;
            wanted.set(cx);
            cx.refresh_windows();
        };
        let control = Switch::new(id).accessibility_label(title);
        let control = switch(control, on, true, change, cx);
        setting(title, detail, control, cx)
    };
    v_flex()
        .child(switch(
            "notify-needs-you",
            "A thread needs you",
            "An agent asks a question or wants to be allowed something.",
            |wanted| &mut wanted.needs_you,
        ))
        .child(switch(
            "notify-finished",
            "A thread is finished",
            "All its agents are done.",
            |wanted| &mut wanted.finished,
        ))
        .child(switch(
            "notify-failed",
            "An agent failed",
            "It stopped with an error, or its plan ran out.",
            |wanted| &mut wanted.failed,
        ))
        .child(switch(
            "notify-badge",
            "Number on the app's icon",
            "How many threads need you.",
            |wanted| &mut wanted.badge,
        ))
}

type Pick = fn(&mut Wanted) -> &mut bool;
