//! OpenCode, driven through a private `opencode serve` per session: requests over
//! HTTP, events over a stream. See `docs/research/opencode.md`.
//!
//! OpenCode takes any model name and fails the next turn if it does not know it, so
//! hush can report such a model only as a failed turn, not as refused.

mod catalog;
mod decode;
mod http;
mod rules;
mod server;
mod session;
#[cfg(test)]
mod tests;
mod tools;

use crate::{Harness, HarnessError, Launch, PlanLimits, Session, process::capture};
use async_trait::async_trait;
use catalog::{Catalog, check_version, limits, location, major};
use http::Client;
use hush_core::{
    agent::AgentSpec,
    harness::{AuthState, Capabilities, HarnessKind, HarnessStatus, Permission},
};
use server::Server;
use std::{
    path::{Path, PathBuf},
    time::Duration,
};

pub struct OpenCode {
    /// How long an interrupted turn may take to end.
    patience: Duration,
}

impl Default for OpenCode {
    fn default() -> Self {
        Self {
            patience: Duration::from_secs(10),
        }
    }
}

#[async_trait]
impl Harness for OpenCode {
    fn kind(&self) -> HarnessKind {
        HarnessKind::OpenCode
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities {
            interrupt: true,
            steer: true,
            approvals: true,
            questions: true,
            native_subagents: true,
            mcp: true,
            resume: true,
            fork: false,
            images: true,
            reports_cost: true,
            reports_limits: true,
        }
    }

    async fn probe(&self, program: &Path) -> HarnessStatus {
        let mut status = HarnessStatus {
            kind: self.kind(),
            path: Some(program.display().to_string()),
            version: None,
            auth: AuthState::Unknown,
            capabilities: self.capabilities(),
            models: vec![],
            problem: None,
        };
        match capture(program, &["--version"], Duration::from_secs(20)).await {
            Ok(out) if out.code == Some(0) => {
                let version = out.stdout.trim_start_matches("opencode ");
                status.version = Some(version.trim_start_matches('v').into());
            }
            Ok(_) => status.problem = Some("`opencode --version` failed.".into()),
            Err(HarnessError::NotInstalled { .. }) => status.path = None,
            Err(e) => status.problem = Some(e.to_string()),
        }
        let Some(version) = &status.version else {
            return status;
        };
        if major(version).is_some_and(|v| v < 2) {
            // Starting version 2 would convert the user's sessions for good, so that
            // step stays with the user.
            status.problem =
                Some("hush needs OpenCode 2 or newer; update it with `opencode upgrade`.".into());
            return status;
        }
        let catalog = ask(program, async |client, folder| {
            Catalog::load(&client, &folder, None).await
        });
        match catalog.await {
            Ok(catalog) => {
                status.auth = catalog.auth();
                status.models = catalog.models();
            }
            Err(e) => status.problem = Some(e.to_string()),
        }
        status
    }

    async fn limits(&self, program: &Path) -> Result<Option<PlanLimits>, HarnessError> {
        ask(program, async |client, folder| {
            let path = format!("/api/experimental/usage/limits?{}", location(&folder));
            Ok(limits(&client.call("GET", &path, None).await?))
        })
        .await
    }

    async fn open(&self, mut launch: Launch) -> Result<Session, HarnessError> {
        // OpenCode refuses relative folders.
        launch.cwd = std::path::absolute(&launch.cwd)?;
        server::prepare(&mut launch)?;
        let server = Server::spawn(&launch)?;
        let (session, io) = Session::channel();
        tokio::spawn(session::run(launch, server, io, self.patience));
        Ok(session)
    }
}

/// Ask a server started only for this, outside any project.
async fn ask<T>(
    program: &Path,
    question: impl AsyncFnOnce(Client, PathBuf) -> Result<T, HarnessError>,
) -> Result<T, HarnessError> {
    let folder = std::env::temp_dir();
    let mut launch = Launch {
        program: program.into(),
        cwd: folder.clone(),
        spec: AgentSpec {
            harness: HarnessKind::OpenCode,
            model: None,
            effort: None,
            permission: Permission::Plan,
        },
        resume: None,
        instructions: None,
        mcp: vec![],
        env: vec![],
        wrapper: vec![],
        scratch: folder.clone(),
        helper: PathBuf::new(),
    };
    server::prepare(&mut launch)?;
    let mut server = Server::spawn(&launch)?;
    let answer = async {
        let client = server.connect(&launch).await?;
        check_version(&client).await?;
        question(client, folder).await
    };
    let answer = answer.await;
    server.stop().await;
    answer
}
