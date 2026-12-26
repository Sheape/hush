//! Ink and Latte, the embedded fonts, and the colours that mean something in hush.

use crate::{prefs, ui::Touch};
use gpui_kit::base::{ReduceMotionPreference, set_reduce_motion_preference};
use gpui_kit::component::{ActiveTheme as _, Root, Theme, ThemeMode, ThemeRegistry};
use gpui_kit::*;
use serde::{Deserialize, Serialize};
use std::{borrow::Cow, rc::Rc};

const FONTS: [&[u8]; 5] = [
    include_bytes!("../assets/fonts/IBMPlexSans-Regular.ttf"),
    include_bytes!("../assets/fonts/IBMPlexSans-Medium.ttf"),
    include_bytes!("../assets/fonts/IBMPlexSans-SemiBold.ttf"),
    include_bytes!("../assets/fonts/IBMPlexSans-Italic.ttf"),
    include_bytes!("../assets/fonts/JetBrainsMono-Regular.ttf"),
];

/// Stored under the preference `appearance`.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Appearance {
    #[default]
    Dark,
    Light,
    /// Whatever the system shows, also when it changes at sunset.
    System,
}

/// Stored under the preference `text_size`. Everything measured in rems grows with it.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TextSize {
    Small,
    #[default]
    Normal,
    Large,
    Largest,
}

impl TextSize {
    fn scale(self) -> f32 {
        match self {
            Self::Small => 0.92,
            Self::Normal => 1.,
            Self::Large => 1.1,
            Self::Largest => 1.25,
        }
    }
}

/// Stored under the preference `motion`.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Motion {
    /// As the system's accessibility settings say.
    #[default]
    System,
    /// Animations show one still picture and ask for no frames.
    Reduced,
    Full,
}

pub fn init(cx: &mut App) {
    cx.text_system()
        .add_fonts(FONTS.map(Cow::Borrowed).to_vec())
        .expect("embedded fonts load");

    let registry = ThemeRegistry::global_mut(cx);
    registry
        .load_themes_from_str(include_str!("../assets/themes/hush.json"))
        .expect("hush.json parses");
    fit_text(cx);
    apply(appearance(cx), cx);
    // Asked again when a window opens, because on Linux only a window knows.
    cx.observe_new(|_: &mut Root, window, cx| {
        let Some(window) = window else { return };
        follow_system(window, cx);
        window.observe_window_appearance(follow_system).detach();
    })
    .detach();
    if motion(cx) != Motion::System {
        set_motion(motion(cx), cx);
    }
}

fn follow_system(window: &mut Window, cx: &mut App) {
    let mode = ThemeMode::from(window.appearance());
    if appearance(cx) == Appearance::System && cx.theme().mode != mode {
        Theme::change(mode, None, cx);
    }
}

pub fn appearance(cx: &App) -> Appearance {
    prefs::get("appearance", cx)
}

/// Change the appearance and remember it.
pub fn set(appearance: Appearance, cx: &mut App) {
    prefs::set("appearance", &appearance, cx);
    apply(appearance, cx);
    // On Linux and Android only a window knows. This may run inside one of them.
    cx.defer(|cx| {
        for window in cx.windows() {
            let _ = window.update(cx, |_, window, cx| follow_system(window, cx));
        }
    });
}

pub fn text_size(cx: &App) -> TextSize {
    prefs::get("text_size", cx)
}

pub fn set_text_size(size: TextSize, cx: &mut App) {
    prefs::set("text_size", &size, cx);
    fit_text(cx);
    Theme::change(cx.theme().mode, None, cx);
}

/// Puts the size into both themes, so that switching between them keeps it.
fn fit_text(cx: &mut App) {
    // A phone is held further away than its pixels are made for.
    let touch = cx
        .try_global::<Touch>()
        .map(|touch| touch.text_scale * 1.08);
    let scale = text_size(cx).scale() * touch.unwrap_or(1.);
    let sized = |name: &str, cx: &App| {
        let mut theme = (*ThemeRegistry::global(cx).themes()[name]).clone();
        theme.name = format!("{name}, sized").into();
        for size in [&mut theme.font_size, &mut theme.mono_font_size] {
            *size = size.map(|points| points * scale);
        }
        Rc::new(theme)
    };
    let (light, dark) = (sized("Hush Latte", cx), sized("Hush Ink", cx));
    let theme = Theme::global_mut(cx);
    theme.light_theme = light;
    theme.dark_theme = dark;
}

pub fn motion(cx: &App) -> Motion {
    prefs::get("motion", cx)
}

/// Everything that repeats or eases asks GPUI's `App::reduce_motion`, which this sets.
pub fn set_motion(motion: Motion, cx: &mut App) {
    prefs::set("motion", &motion, cx);
    let preference = match motion {
        Motion::System => ReduceMotionPreference::System,
        Motion::Reduced => ReduceMotionPreference::Reduce,
        Motion::Full => ReduceMotionPreference::Allow,
    };
    set_reduce_motion_preference(preference, cx);
}

pub fn toggle(cx: &mut App) {
    let next = if cx.theme().is_dark() {
        Appearance::Light
    } else {
        Appearance::Dark
    };
    set(next, cx);
}

fn apply(appearance: Appearance, cx: &mut App) {
    let mode = match appearance {
        Appearance::Dark => ThemeMode::Dark,
        Appearance::Light => ThemeMode::Light,
        Appearance::System => cx.window_appearance().into(),
    };
    Theme::change(mode, None, cx); // refreshes every window
}

/// Colours the component theme has no role for. For what they stand for, see
/// `ui::status`.
#[derive(Clone, Copy)]
pub struct HushColors {
    pub working: Hsla,
    pub waiting: Hsla,
    pub failed: Hsla,
    pub done: Hsla,
    pub idle: Hsla,
    /// Low, mid and high load.
    pub load: [Hsla; 3],
    pub added: Hsla,
    pub removed: Hsla,
    /// Text one step quieter than `muted_foreground`.
    pub faint: Hsla,
    /// Lines between things on the same surface.
    pub hairline: Hsla,
    /// To tell apart things that have no colour of their own, such as the agents that
    /// hold cores. Never green, yellow or red, which mean a status.
    pub accents: [Hsla; 8],
    /// What stands on the page: a card, a field, a floating control.
    pub card: Hsla,
    /// Buttons, and what stands on a card.
    pub raise: Hsla,
    pub raise_hover: Hsla,
    /// Under the pointer.
    pub wash: Hsla,
    pub wash_strong: Hsla,
    /// The user's own words, with `paper_ink` on it.
    pub paper: Hsla,
    pub paper_ink: Hsla,
    /// The second light on the page, across from the primary colour.
    pub second: Hsla,
    /// Light on the upper edge of glass, and the rim around it.
    pub gleam: Hsla,
    pub rim: Hsla,
}

/// `cx.hush()` beside the kit's `cx.theme()`.
pub trait ActiveHush {
    fn hush(&self) -> HushColors;
}

impl ActiveHush for App {
    // Derived from the mode, not stored, so nothing that changes the theme can leave
    // it behind.
    fn hush(&self) -> HushColors {
        let c = |hex: u32| Hsla::from(rgb(hex));
        if self.theme().is_dark() {
            HushColors {
                working: c(0x8ed9c0),
                waiting: c(0xebc98b),
                failed: c(0xffa99f),
                done: c(0x9fc9ff),
                idle: c(0x7b808b),
                load: [c(0x4d5059), c(0x8ed9c0), c(0xffa99f)],
                added: c(0x8ed9c0),
                removed: c(0xffa99f),
                faint: c(0xaaafb9),
                hairline: c(0x25272d),
                accents: [
                    0xd5c9e0, 0x9fc9ff, 0xb9d3cd, 0xd6a596, 0xe6c3bb, 0xb5c6d6, 0xc6d2b2, 0xcfcfcf,
                ]
                .map(c),
                card: c(0x191a1e),
                raise: c(0x25272d),
                raise_hover: c(0x35373e),
                wash: c(0xf2f3f6).opacity(0.09),
                wash_strong: c(0xf2f3f6).opacity(0.16),
                paper: c(0xe1e5f0),
                paper_ink: c(0x181b21),
                second: c(0xd5c9e0),
                gleam: white().opacity(0.19),
                rim: c(0xf2f3f6).opacity(0.13),
            }
        } else {
            HushColors {
                working: c(0x40a02b),
                waiting: c(0xdf8e1d),
                failed: c(0xd20f39),
                done: c(0x1e66f5),
                idle: c(0x9ca0b0),
                load: [c(0xacb0be), c(0x40a02b), c(0xd20f39)],
                added: c(0x40a02b),
                removed: c(0xd20f39),
                faint: c(0x7c7f93),
                hairline: c(0xccd0da),
                accents: [
                    0x8839ef, 0x1e66f5, 0x179299, 0xfe640b, 0xea76cb, 0x209fb5, 0x7287fd, 0xdd7878,
                ]
                .map(c),
                card: c(0xf9fafc),
                raise: c(0xdce0e8),
                raise_hover: c(0xccd0da),
                wash: c(0x4c4f69).opacity(0.08),
                wash_strong: c(0x4c4f69).opacity(0.15),
                paper: c(0x4c4f69),
                paper_ink: c(0xeff1f5),
                second: c(0xea76cb),
                gleam: white().opacity(0.9),
                rim: c(0x4c4f69).opacity(0.16),
            }
        }
    }
}
