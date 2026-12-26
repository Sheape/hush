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

#[async_trait]
pub trait Harness: Send + Sync {
    fn kind(&self) -> HarnessKind;

    fn capabilities(&self) -> Capabilities;

    async fn probe(&self, program: &Path) -> HarnessStatus;

    async fn limits(&self, _program: &Path) -> Result<Option<PlanLimits>, HarnessError> {
        Ok(None)
    }

    async fn open(&self, launch: Launch) -> Result<Session, HarnessError>;
}

#[derive(Debug, Clone)]
pub struct Launch {
    pub program: PathBuf,
    pub cwd: PathBuf,
    pub spec: hush_core::agent::AgentSpec,
    pub resume: Option<String>,
    pub instructions: Option<String>,
    pub mcp: Vec<McpServer>,
    pub env: Vec<(String, String)>,
    pub wrapper: Vec<String>,
    pub scratch: PathBuf,
    pub helper: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpServer {
    pub name: String,
    pub command: String,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
    pub trusted: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PlanLimits {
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

pub fn all() -> Vec<Box<dyn Harness>> {
    adapters::all()
}
