mod address;
pub mod client;
mod link;
pub mod local;
#[cfg(feature = "server")]
pub mod server;

pub use address::{BadAddress, Endpoint, PairingUrl, Reach};
pub use link::Heartbeat;

pub const MAX_FRAME: usize = 32 << 20;
pub const MAX_GREETING: usize = 64 << 10;

fn lock<T>(mutex: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}
