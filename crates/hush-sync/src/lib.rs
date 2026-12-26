//! One manifest for harness versions, skills, MCP servers, instructions and other tools,
//! applied to every machine.
//!
//! [`Source::load`] reads the manifest and the files beside it. [`plan`] compares it with
//! a machine and with what hush last wrote there, and writes nothing. [`apply`] carries
//! out what the user saw, and [`Agreement::record`] notes what needs no change.
//! [`Source::hand_over`] and [`Source::receive`] take the manifest and its files to another
//! daemon. [`import`] makes a first manifest out of an existing setup.
//!
//! hush edits single entries inside files that belong to other programs and to the user,
//! never whole files, and never one that changed under it.

mod apply;
mod edit;
mod import;
mod manifest;
mod mcp;
mod places;
mod plan;
mod secret;
mod slot;
mod source;
mod state;
mod target;
mod tree;
mod versions;

pub use apply::apply;
pub use import::{Import, import};
pub use manifest::{Manifest, ManifestError};
pub use plan::{Agreement, Prepared, plan};
pub use source::Source;
pub use target::Target;
