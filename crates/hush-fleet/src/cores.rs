//! Claiming cores for an agent.
//!
//! [`choose`] picks them. [`Scopes`] puts an agent's processes in a named scope, so they
//! can be told apart, and binds the scope to its cores where the system can: Linux yes,
//! macOS no. [`Jobserver`] and [`build_env`] tell build tools how many jobs to run,
//! which is all a claim can do on macOS.

mod choose;
mod jobserver;
mod scope;

pub use choose::{NoCores, choose};
pub use jobserver::{Jobserver, build_env, make_reads_fifo};
pub use scope::{Hold, Scope, Scopes};
