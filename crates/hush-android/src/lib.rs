//! hush on a phone: a viewer for the fleet and its threads, from which agents can be
//! written to, stopped and answered. It runs no daemon and no agents.
//!
//! - [`phone`] has the layouts. What they show comes from `hush-app`'s views.
//! - [`link`] keeps the connections, for the window and for the notifications. It knows
//!   nothing of GPUI, because Android's service runs it when there is no window.
//! - `android` is the way to and from Java, whose half is in `android/java`.
//!
//! Everything but `android` runs on a computer too, which is how it is tested.

#[cfg(target_os = "android")]
mod android;
pub mod link;
pub mod phone;
