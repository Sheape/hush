//! The connection between hush daemons and their clients: WebSocket text frames, as
//! defined by [`hush_protocol`], over a Unix socket or TCP.
//!
//! [`client`] is what the app, the CLI, the Android viewer and the MCP bridge use.
//! [`server`], behind the feature of the same name, is what the daemon uses.
//!
//! # Encryption
//!
//! Frames are plain `ws`. On the tailnet that is fine, because WireGuard encrypts
//! everything between two machines, and loopback and Unix sockets never leave the
//! machine. On any other network a device's token would travel in the clear:
//! the server refuses public addresses and warns about private ones, and a client
//! reports such a link through [`client::Status::Online`].

mod address;
pub mod client;
mod link;
pub mod local;
#[cfg(feature = "server")]
pub mod server;

pub use address::{BadAddress, Endpoint, PairingUrl, Reach};
pub use link::Heartbeat;

/// The largest frame either side accepts from an authenticated peer.
pub const MAX_FRAME: usize = 32 << 20;
/// The largest frame a daemon accepts before the client has authenticated.
pub const MAX_GREETING: usize = 64 << 10;

/// Locks without caring about poisoning: every critical section in this crate
/// leaves its data usable at each step.
fn lock<T>(mutex: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}
