//! Drives the official coding-agent CLIs and normalises what they report.
//!
//! # Rules every adapter follows
//!
//! 1. Start only the vendor's own installed program, through an interface the
//!    vendor documents. Never read, copy or replay its credentials, and never
//!    call a vendor API directly.
//! 2. Never claim to be another client. Where a protocol asks who is calling, the
//!    answer is `hush`.
//! 3. Keep decoding pure. A `Decoder` turns one line of harness output into
//!    [`Event`]s without I/O, so recorded fixtures test it exactly.
//! 4. Unknown messages are skipped with a `tracing::debug!`, never an error:
//!    harnesses add message types without notice.
//! 5. Report usage under a stable key and as absolute values for that key. The
//!    store replaces a record with the same key, so nothing is counted twice.
//!
//! The daemon owns ids, storage and orchestration. Adapters speak in the harness's
//! own string keys and know nothing about threads.

pub mod adapters;
pub mod approval;
pub mod process;
pub mod prompt;
pub mod relay;
pub mod session;
#[cfg(test)]
pub(crate) mod testing;

pub use session::*;

use async_trait::async_trait;
use hush_core::{
    harness::{Capabilities, HarnessKind, HarnessStatus},
    limits::LimitWindow,
};
use std::path::{Path, PathBuf};

/// One supported harness.
#[async_trait]
pub trait Harness: Send + Sync {
    fn kind(&self) -> HarnessKind;

    fn capabilities(&self) -> Capabilities;

    /// Version, sign-in state and models of the program at `program`. Must not
    /// spend tokens, and must not log or return anything secret.
    async fn probe(&self, program: &Path) -> HarnessStatus;

    /// Plan limits, if the harness has a documented way to ask. `Ok(None)` means
    /// it has none.
    async fn limits(&self, _program: &Path) -> Result<Option<PlanLimits>, HarnessError> {
        Ok(None)
    }

    /// Start or resume a session. Returns once the process is up; the harness's own
    /// readiness is reported through the session's events.
    async fn open(&self, launch: Launch) -> Result<Session, HarnessError>;
}

/// Everything needed to start a session.
#[derive(Debug, Clone)]
pub struct Launch {
    pub program: PathBuf,
    pub cwd: PathBuf,
    pub spec: hush_core::agent::AgentSpec,
    /// The harness's session id, to continue an earlier conversation.
    pub resume: Option<String>,
    /// Added to the harness's own system prompt, never replacing it. Adapters
    /// without such a setting put it in front of the first prompt.
    pub instructions: Option<String>,
    /// Extra MCP servers for this session only; the user's own stay available.
    pub mcp: Vec<McpServer>,
    pub env: Vec<(String, String)>,
    /// A command that runs the harness, such as `taskset -c 0-3`. Empty for none.
    pub wrapper: Vec<String>,
    /// A private directory for generated files. It outlives the session, so
    /// resuming finds it again.
    pub scratch: PathBuf,
    /// The `hush` program. Harnesses that ask for approval by running a command are
    /// given `<helper> relay <socket>`, see [`relay`].
    pub helper: PathBuf,
}

/// A stdio MCP server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpServer {
    pub name: String,
    pub command: String,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
    /// Its tools need no approval. True only for hush's own server.
    pub trusted: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PlanLimits {
    /// Equal for the same account on two machines. Hash anything identifying.
    pub account: Option<String>,
    pub plan: Option<String>,
    pub windows: Vec<LimitWindow>,
    pub credits: Vec<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum HarnessError {
    #[error("{program} is not installed")]
    NotInstalled { program: String },
    #[error("could not start {program}: {source}")]
    Spawn {
        program: String,
        source: std::io::Error,
    },
    #[error("signed out; run `{login}` in a terminal")]
    SignedOut { login: String },
    #[error("{0}")]
    Protocol(String),
    #[error("no answer within {0:?}")]
    Timeout(std::time::Duration),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

/// Every adapter, in display order.
pub fn all() -> Vec<Box<dyn Harness>> {
    adapters::all()
}
