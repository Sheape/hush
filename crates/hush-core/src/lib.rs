//! Domain types and pure logic shared by the daemon and every client.
//!
//! Nothing here does I/O, spawns a process, or knows about a UI toolkit, so the
//! same crate serves the macOS app, the Linux daemon and future clients.
//!
//! State is replicated by *entity upserts*: the daemon emits an [`event::Event`]
//! holding the whole new value, and [`state::State::apply`] folds it in. Applying
//! an event twice changes nothing, so reconnect and replay need no special cases.

pub mod agent;
pub mod event;
pub mod fleet;
pub mod harness;
pub mod ids;
pub mod limits;
pub mod orchestration;
pub mod prices;
pub mod project;
pub mod request;
pub mod state;
pub mod sync;
pub mod terms;
pub mod time;
pub mod transcript;
pub mod usage;
pub mod watch;
