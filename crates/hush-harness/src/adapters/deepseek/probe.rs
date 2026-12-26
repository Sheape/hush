//! What is installed, whether it has a credential, and which models it offers.

use super::{API_KEY_PROVIDER, DEFAULT_MODEL, SIGN_IN, arguments, untested, write_private};
use crate::{HarnessError, Launch, process};
use hush_core::{
    agent::AgentSpec,
    harness::{AuthState, Capabilities, Effort, HarnessKind, HarnessStatus, ModelInfo, Permission},
};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};

/// A cold start takes about five seconds on an idle machine.
const CATALOGUE_TIMEOUT: Duration = Duration::from_secs(45);

pub async fn probe(program: &Path, capabilities: Capabilities) -> HarnessStatus {
    let mut status = HarnessStatus {
        kind: HarnessKind::DeepSeek,
        path: Some(program.display().to_string()),
        version: None,
        auth: AuthState::Unknown,
        capabilities,
        models: vec![],
        problem: None,
    };
    match process::capture(program, &["--version"], Duration::from_secs(20)).await {
        Ok(out) if out.code == Some(0) => status.version = Some(out.stdout),
        Ok(out) => {
            // Usually a Node.js older than dsh needs.
            let why = out.stderr.lines().next_back().unwrap_or("no error message");
            status.problem = Some(format!("`dsh --version` failed: {why}"));
            return status;
        }
        Err(error) => {
            if matches!(error, HarnessError::NotInstalled { .. }) {
                status.path = None;
            }
            status.problem = Some(error.to_string());
            return status;
        }
    }
    if let Some(warning) = status.version.as_deref().and_then(untested) {
        tracing::warn!("{warning}");
    }
    let asked = tokio::time::timeout(CATALOGUE_TIMEOUT, ask_catalogue(program)).await;
    match asked.map_err(|_| HarnessError::Timeout(CATALOGUE_TIMEOUT)) {
        Ok(Ok(options)) => (status.auth, status.models) = read_catalogue(&options),
        Ok(Err(error)) | Err(error) => {
            tracing::warn!(%error, "dsh did not list its models");
            status.models = builtin_models();
        }
    }
    if status.auth == AuthState::SignedOut {
        status.problem = Some(format!("dsh has no DeepSeek key or account. {SIGN_IN}."));
        status.models = builtin_models();
    }
    status
}

/// dsh lists models only through its ACP profile, on a new session. That session is
/// stored in a directory of our own, not among the user's.
async fn ask_catalogue(program: &Path) -> Result<Value, HarnessError> {
    let dir = TempDir::new()?;
    let overlay = dir.0.join("overlay.yml");
    let sessions = json!({"root": dir.0.join("sessions")});
    write_private(
        &overlay,
        &json!([{"id": "session-persistence-jsonl", "config": sessions}]),
    )?;
    let launch = Launch {
        program: program.into(),
        cwd: dir.0.clone(),
        spec: AgentSpec {
            harness: HarnessKind::DeepSeek,
            model: None,
            effort: None,
            permission: Permission::Plan,
        },
        resume: None,
        instructions: None,
        mcp: vec![],
        env: vec![],
        wrapper: vec![],
        scratch: dir.0.clone(),
        helper: PathBuf::new(),
    };
    let mut args = arguments(&overlay);
    args[1] = "acp".into();
    let mut process = process::JsonProcess::spawn(&launch, &args)?;
    let hello = json!({
        "protocolVersion": 1,
        "clientCapabilities": {},
        "clientInfo": {"name": "hush", "version": env!("CARGO_PKG_VERSION")},
    });
    call(&mut process, 1, "initialize", hello).await?;
    let new = json!({"cwd": dir.0, "mcpServers": []});
    let session = call(&mut process, 2, "session/new", new).await;
    process.shutdown(Duration::from_secs(5)).await;
    Ok(session?["configOptions"].take())
}

async fn call(
    process: &mut process::JsonProcess,
    id: u64,
    method: &str,
    params: Value,
) -> Result<Value, HarnessError> {
    let request = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
    process.send(&request).await?;
    while let Some(mut message) = process.next().await? {
        if message["id"] != id || message.get("method").is_some() {
            continue;
        }
        return match message["error"]["message"].as_str() {
            Some(error) => Err(HarnessError::Protocol(error.into())),
            None => Ok(message["result"].take()),
        };
    }
    let (_, stderr) = process.wait().await;
    Err(HarnessError::Protocol(format!("dsh exited: {stderr}")))
}

/// dsh offers a provider's models only when it has a credential for that provider.
/// Without any, one entry is left: its default model, under its bare id.
pub fn read_catalogue(options: &Value) -> (AuthState, Vec<ModelInfo>) {
    let find = |id: &str| options.as_array()?.iter().find(|o| o["id"] == id);
    let Some(catalogue) = find("model") else {
        return (AuthState::Unknown, builtin_models());
    };
    let reasoning = find("reasoning_effort");
    let efforts: Vec<Effort> = reasoning
        .and_then(|r| r["options"].as_array())
        .into_iter()
        .flatten()
        .filter_map(|o| effort_named(&o["value"]))
        .collect();
    let mut models = vec![];
    let mut providers = vec![];
    for group in catalogue["options"].as_array().into_iter().flatten() {
        let before = models.len();
        for option in group["options"].as_array().into_iter().flatten() {
            let route = option["value"].as_str().unwrap_or_default();
            let Ok((provider, model)) = serde_json::from_str::<(String, String)>(route) else {
                continue;
            };
            let label = option["name"].as_str().unwrap_or(&model);
            let bare_default = label == model && option["value"] == catalogue["currentValue"];
            if bare_default && provider.starts_with("deepseek-") {
                continue;
            }
            models.push(ModelInfo {
                label: label.to_string(),
                id: match provider.as_str() {
                    API_KEY_PROVIDER => model,
                    _ => format!("{provider}/{model}"),
                },
                efforts: efforts.clone(),
                default_effort: reasoning.and_then(|r| effort_named(&r["currentValue"])),
                context_window: None,
                is_default: false,
            });
        }
        if models.len() > before {
            providers.extend(group["name"].as_str());
        }
    }
    if models.is_empty() {
        return (AuthState::SignedOut, vec![]);
    }
    let default = models
        .iter()
        .position(|m| m.id.rsplit('/').next() == Some(DEFAULT_MODEL));
    models[default.unwrap_or(0)].is_default = true;
    let method = Some(providers.join(", "));
    (AuthState::SignedIn { method }, models)
}

fn effort_named(value: &Value) -> Option<Effort> {
    match value.as_str()? {
        "off" => Some(Effort::None),
        "low" => Some(Effort::Low),
        "high" => Some(Effort::High),
        "max" => Some(Effort::Max),
        _ => None,
    }
}

/// The models dsh ships with, for when it cannot be asked.
fn builtin_models() -> Vec<ModelInfo> {
    let models = [
        (DEFAULT_MODEL, "DeepSeek-V4.1-Flash"),
        ("deepseek-v4-pro", "DeepSeek-V4-Pro"),
    ];
    let info = |(id, label): (&str, &str)| ModelInfo {
        id: id.into(),
        label: label.into(),
        efforts: vec![Effort::None, Effort::Low, Effort::High, Effort::Max],
        default_effort: Some(Effort::High),
        context_window: None,
        is_default: id == DEFAULT_MODEL,
    };
    models.map(info).to_vec()
}

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> std::io::Result<Self> {
        let path = std::env::temp_dir().join(format!("hush-dsh-{}", super::session::unique()));
        std::fs::create_dir(&path)?;
        // macOS links its temp directory; dsh compares resolved paths.
        path.canonicalize().map(Self)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
