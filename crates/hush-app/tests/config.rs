//! The config and settings pages: what they show agrees with the plan, only what the
//! user agreed to is sent, and a slow or broken answer is dealt with.
//! Import kit types by name: `use gpui_kit::*` shadows Rust's `#[test]`.

#[path = "config/daemon.rs"]
mod daemon;
#[path = "config/pages.rs"]
mod pages;
#[path = "config/plans.rs"]
mod plans;
#[path = "config/runs.rs"]
mod runs;
#[path = "config/slow.rs"]
mod slow;
mod support;
