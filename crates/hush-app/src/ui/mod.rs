//! Shared components. Conventions:
//!
//! - Text is 13 px (`text_sm`, what the shell sets) and 11 px (`text_xs`) for quiet
//!   lines. Spacing uses the rem helpers (`gap_2`, `p_3`).
//! - Every icon-only button has a tooltip; one with a shortcut uses
//!   `.tooltip_with_action(..)`. Tooltips say what will happen or what is meant, never
//!   repeat a visible label.

pub mod agent_spec;
mod avatar;
mod code;
mod diff;
mod empty;
pub mod fmt;
mod harness;
mod markdown;
mod meter;
mod parts;
pub mod status;
pub(crate) mod time;
mod touch;

pub use avatar::{
    AgentAvatar, AvatarCluster, AvatarSize, AvatarStack, Mascot, MascotKind, Mood, face,
};
pub use code::CodeBlock;
pub(crate) use code::without_escapes;
pub use diff::{DiffView, changed_lines, is_only_diff};
pub use empty::Empty;
pub use harness::HarnessGlyph;
pub use markdown::{Markdown, open_link};
pub use meter::Meter;
pub use parts::{Chip, SectionHeader, hairline};
pub use time::{Ago, Elapsed};
pub use touch::{
    Answers, FINGER, ForFingers, Touch, copy_button, is_touch, keyboard_visible, margin, menu_item,
    switch,
};
