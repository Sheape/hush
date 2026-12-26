//! The hush daemon.
//!
//! [`hub::Hub`] is the only place state changes. It runs on one thread, owns the
//! database and the replicated state, and handles one [`hub::Msg`] at a time.
//! Anything slow (a harness, git, ssh) runs in a task that reports back with
//! another message, so there are no locks and no half-applied changes to see.

pub mod git;
pub mod hub;
pub mod machine;
pub mod service;
