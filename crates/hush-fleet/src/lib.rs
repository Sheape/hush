//! What hush knows about and does on machines, with or without a daemon there.
//!
//! - [`sample`]: cores, memory and what each agent uses, natively here and by a probe
//!   script over ssh elsewhere.
//! - [`cores`]: choosing cores for a claim and binding processes to them.
//! - [`job`]: running one command on a machine with the project's files.
//! - [`tailnet`]: finding machines to add.

pub mod cores;
pub mod job;
pub mod sample;
pub mod ssh;
pub mod tailnet;
