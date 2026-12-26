//! DeepSeek Harness (`dsh`), driven through its `sdk` profile: JSON-RPC on stdio, one
//! process per session.
//!
//! The protocol cannot cancel a turn, switch model or change permissions, so all
//! three replace the process and resume the stored session. A choice that dsh rejects
//! ends the session, and a model it does not know fails the turn; neither goes on with
//! the old choice.

mod decode;
mod probe;
mod session;
#[cfg(test)]
mod tests;

use crate::{Event, Harness, HarnessError, Launch, McpServer, Session};
use async_trait::async_trait;
use hush_core::{
    harness::{Capabilities, Effort, HarnessKind, HarnessStatus, Permission},
    transcript::NoticeLevel,
};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

/// The version the fixtures were recorded from. dsh is a developer preview that
/// promises no compatibility between versions.
const TESTED: &str = "0.3.0-rc.4";
const API_KEY_PROVIDER: &str = "deepseek-official";
const DEFAULT_MODEL: &str = "deepseek-flash";
const SIGN_IN: &str = "Run `dsh web` and add a key or sign in under Settings, Models";

#[derive(Default)]
pub struct DeepSeek {
    known: Arc<Mutex<Known>>,
}

/// What the last probe found out and a session needs.
#[derive(Default, Clone)]
struct Known {
    version: Option<String>,
    default_model: Option<String>,
}

#[async_trait]
impl Harness for DeepSeek {
    fn kind(&self) -> HarnessKind {
        HarnessKind::DeepSeek
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities {
            interrupt: true,
            steer: false,
            approvals: true,
            questions: true,
            native_subagents: true,
            mcp: true,
            resume: true,
            fork: false,
            images: true,
            reports_cost: false,
            reports_limits: false,
        }
    }

    async fn probe(&self, program: &Path) -> HarnessStatus {
        let status = probe::probe(program, self.capabilities()).await;
        let default = status.models.iter().find(|m| m.is_default);
        *self.known.lock().expect("never poisoned") = Known {
            version: status.version.clone(),
            default_model: default.map(|m| m.id.clone()),
        };
        status
    }

    async fn open(&self, launch: Launch) -> Result<Session, HarnessError> {
        let known = self.known.lock().expect("never poisoned").clone();
        session::open(launch, known)
    }
}

fn untested(version: &str) -> Option<String> {
    (version != TESTED).then(|| {
        format!(
            "dsh {version} is not the version hush was tested with ({TESTED}). It is a developer \
             preview, so parts of this session may not work."
        )
    })
}

/// A model id is `provider/model`, or the bare model for the API-key provider.
fn route(model: &str) -> (&str, &str) {
    model.split_once('/').unwrap_or((API_KEY_PROVIDER, model))
}

fn effort(effort: Effort) -> &'static str {
    match effort {
        Effort::None => "off",
        Effort::Minimal | Effort::Low => "low",
        Effort::Medium | Effort::High => "high",
        Effort::XHigh | Effort::Max => "max",
    }
}

/// dsh's permission preset: its file sandbox and whether it asks to leave it.
fn preset(permission: Permission) -> &'static str {
    match permission {
        Permission::Plan | Permission::Ask => "read-only",
        Permission::AcceptEdits => "workspace-write",
        Permission::Full => "danger-full-access",
    }
}

/// How dsh's sandbox differs from what the permission promises.
fn permission_notice(permission: Permission, mcp: &[McpServer]) -> Option<String> {
    let mut text = match permission {
        Permission::Full => return None,
        Permission::Plan | Permission::Ask => {
            "dsh guards files, not single commands. Commands run without asking in a sandbox that \
             cannot write files but can use the network. You are asked before one may write."
        }
        Permission::AcceptEdits => {
            "dsh guards files, not single commands. Commands run without asking in a sandbox that \
             can write inside the project and use the network. You are asked before one may write \
             elsewhere."
        }
    }
    .to_string();
    let unguarded: Vec<&str> = mcp
        .iter()
        .filter(|s| !s.trusted)
        .map(|s| s.name.as_str())
        .collect();
    if !unguarded.is_empty() {
        text += " It never asks before MCP tools; these servers are unguarded: ";
        text += &unguarded.join(", ");
        text += ".";
    }
    Some(text)
}

/// Said once, when the session opens.
fn notice_items(launch: &Launch, known: &Known) -> Vec<Event> {
    let mut out = vec![];
    if let Some(text) = known.version.as_deref().and_then(untested) {
        out.push(decode::notice(
            "dsh:version".into(),
            None,
            NoticeLevel::Warning,
            text,
        ));
    }
    if let Some(text) = permission_notice(launch.spec.permission, &launch.mcp) {
        out.push(decode::notice(
            "dsh:permission".into(),
            None,
            NoticeLevel::Info,
            text,
        ));
    }
    out
}

fn arguments(overlay: &Path) -> Vec<String> {
    let overlay = overlay.display().to_string();
    ["--profile", "sdk", "--patch", &overlay]
        .map(str::to_string)
        .to_vec()
}

/// Settings for this session alone. dsh applies a `--patch` after the user's own
/// profile, so theirs is neither edited nor able to loosen what was asked for.
fn overlay(launch: &Launch) -> Value {
    let policy = match launch.spec.permission {
        Permission::Full => "never",
        _ => "ask",
    };
    let mut rows = vec![
        // On by default, it sends the whole session log to DeepSeek with every request.
        json!({"id": "session-log-deepseek", "config": {"enabled": false}}),
        json!({"id": "sandbox-policy", "config": {
            "mode": preset(launch.spec.permission),
            "workspaceRoot": launch.cwd,
        }}),
        json!({"id": "approval", "config": {"policy": policy}}),
    ];
    if !launch.mcp.is_empty() {
        let servers: Vec<Value> = launch.mcp.iter().map(mcp_row).collect();
        rows.push(json!({"insert": servers}));
    }
    Value::Array(rows)
}

fn mcp_row(server: &McpServer) -> Value {
    let env: serde_json::Map<String, Value> = server
        .env
        .iter()
        .map(|(k, v)| (k.clone(), json!(v)))
        .collect();
    json!({
        "id": format!("hush-mcp-{}", server.name),
        "name": "@deepseek-ai/dsh-mcp-manager/server",
        "config": {
            "serverName": server.name,
            "transport": "stdio",
            "command": server.command,
            "args": server.args,
            "env": env,
        },
    })
}

/// Write the overlay. JSON is valid YAML, which spares us the quoting.
fn write_overlay(launch: &Launch) -> std::io::Result<PathBuf> {
    let path = launch.scratch.join("dsh-overlay.yml");
    write_private(&path, &overlay(launch))?;
    Ok(path)
}

/// For the owner's eyes only: MCP environments can hold secrets.
fn write_private(path: &Path, value: &Value) -> std::io::Result<()> {
    use std::{io::Write, os::unix::fs::OpenOptionsExt};
    let _ = std::fs::remove_file(path);
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?
        .write_all(value.to_string().as_bytes())
}
