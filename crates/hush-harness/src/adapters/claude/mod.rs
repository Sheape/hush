//! Claude Code, driven through `claude -p` with JSON on both streams.
//!
//! One process holds one conversation and stays up between turns. The login is
//! whatever the installed program already has; hush never sees it.
//!
//! Claude Code refuses a model it does not know, but accepts any effort. It does not
//! say when the model has no such level, so hush cannot either.

mod decode;
mod limits;
#[cfg(test)]
mod tests;
mod tools;
mod usage;

use crate::{
    Command, Event, Harness, HarnessError, Launch, McpServer, ModelChoice, PlanLimits, Session,
    SessionIo,
    process::{self, JsonProcess},
};
use async_trait::async_trait;
use decode::{Decoder, INITIALIZE, INTERRUPT, SETTING};
use hush_core::{
    agent::AgentSpec,
    harness::{AuthState, Capabilities, Effort, HarnessKind, HarnessStatus, ModelInfo, Permission},
    ids::TurnId,
    transcript::{ItemBody, NoticeLevel},
};
use serde_json::{Value, json};
use std::{
    io::Write,
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::time::{Instant, timeout};

const LOGIN: &str = "claude auth login";
/// How long an interrupt may go unanswered.
const PATIENCE: Duration = Duration::from_secs(10);
/// How long the process may take to exit once its input is closed. With background
/// work it would wait for minutes.
const GRACE: Duration = Duration::from_secs(3);

pub struct ClaudeCode;

#[async_trait]
impl Harness for ClaudeCode {
    fn kind(&self) -> HarnessKind {
        HarnessKind::ClaudeCode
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
            // The program can, but a `Launch` cannot ask for it.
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
        let wait = Duration::from_secs(20);
        match process::capture(program, &["--version"], wait).await {
            Ok(out) if out.code == Some(0) => {
                status.version = out.stdout.split_whitespace().next().map(Into::into);
            }
            Ok(out) => {
                let reason = last_line(&out.stderr).unwrap_or("it exited with an error");
                status.problem = Some(format!("`claude --version` failed: {reason}"));
                return status;
            }
            Err(error) => {
                status.problem = Some(error.to_string());
                return status;
            }
        }
        status.auth = sign_in(program).await;
        match Helper::start(program).await {
            Ok((helper, about)) => {
                status.models = models(&about["models"]);
                helper.stop().await;
            }
            Err(error) => tracing::debug!(%error, "could not list Claude Code's models"),
        }
        status
    }

    async fn limits(&self, program: &Path) -> Result<Option<PlanLimits>, HarnessError> {
        let (mut helper, about) = Helper::start(program).await?;
        let usage = helper.usage().await;
        helper.stop().await;
        let limits = plan_limits(&usage?, &about["account"]);
        if limits.is_none() && sign_in(program).await == AuthState::SignedOut {
            return Err(HarnessError::SignedOut {
                login: LOGIN.into(),
            });
        }
        Ok(limits)
    }

    async fn open(&self, launch: Launch) -> Result<Session, HarnessError> {
        open(launch, PATIENCE)
    }
}

// --- Starting --------------------------------------------------------------------

fn open(mut launch: Launch, patience: Duration) -> Result<Session, HarnessError> {
    let mcp = write_mcp_config(&launch)?;
    let args = arguments(&launch, mcp.as_deref());
    identify(&mut launch.env);
    let process = JsonProcess::spawn(&launch, &args)?;
    let (session, io) = Session::channel();
    let mut decoder = Decoder::new(&launch);
    decoder.read = Some(crate::approval::read_file);
    tokio::spawn(run(process, decoder, io, patience));
    Ok(session)
}

/// Documented variables only: the first names hush in the User-Agent, the second
/// has startup errors reported as a result instead of only on stderr.
fn identify(env: &mut Vec<(String, String)>) {
    let client = format!("hush/{}", env!("CARGO_PKG_VERSION"));
    env.push(("CLAUDE_AGENT_SDK_CLIENT_APP".into(), client));
    env.push(("CLAUDE_CODE_STARTUP_FAILURE_RESULTS".into(), "1".into()));
}

fn arguments(launch: &Launch, mcp: Option<&Path>) -> Vec<String> {
    let mut args: Vec<String> = [
        "-p",
        "--input-format=stream-json",
        "--output-format=stream-json",
        "--verbose",
        "--include-partial-messages",
        "--forward-subagent-text",
        "--permission-prompt-tool=stdio",
    ]
    .map(Into::into)
    .into();
    let mut flag = |name: &str, value: &str| args.push(format!("--{name}={value}"));

    let AgentSpec {
        model,
        effort,
        permission,
        ..
    } = &launch.spec;
    // Always given: the user's settings may choose a freer default.
    flag("permission-mode", permission_mode(*permission));
    if let Some(model) = model {
        flag("model", model);
    }
    if let Some(effort) = effort {
        flag("effort", effort_level(*effort));
    }
    if let Some(session) = &launch.resume {
        flag("resume", session);
    }
    let instructions = launch.instructions.as_deref().map(str::trim);
    if let Some(text) = instructions.filter(|t| !t.is_empty()) {
        flag("append-system-prompt", text);
    }
    if let Some(path) = mcp {
        flag("mcp-config", &path.display().to_string());
    }
    let trusted = launch.mcp.iter().filter(|s| s.trusted);
    let rules: Vec<_> = trusted
        .map(|s| format!("mcp__{}__*", decode::tool_name(&s.name)))
        .collect();
    if !rules.is_empty() {
        flag("allowedTools", &rules.join(","));
    }
    args
}

fn permission_mode(permission: Permission) -> &'static str {
    match permission {
        Permission::Plan => "plan",
        Permission::Ask => "default",
        Permission::AcceptEdits => "acceptEdits",
        Permission::Full => "bypassPermissions",
    }
}

fn effort_level(effort: Effort) -> &'static str {
    match effort {
        // Its lowest. `probe` offers neither of the first two.
        Effort::None | Effort::Minimal | Effort::Low => "low",
        Effort::Medium => "medium",
        Effort::High => "high",
        Effort::XHigh => "xhigh",
        Effort::Max => "max",
    }
}

/// Servers go into a private file, because their environment may hold secrets and
/// arguments are visible to every process.
fn write_mcp_config(launch: &Launch) -> std::io::Result<Option<PathBuf>> {
    use std::os::unix::fs::OpenOptionsExt;
    if launch.mcp.is_empty() {
        return Ok(None);
    }
    std::fs::create_dir_all(&launch.scratch)?;
    let path = launch.scratch.join("claude-mcp.json");
    // The mode applies only to a new file.
    let _ = std::fs::remove_file(&path);
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)?;
    file.write_all(mcp_config(&launch.mcp).to_string().as_bytes())?;
    Ok(Some(path))
}

fn mcp_config(servers: &[McpServer]) -> Value {
    let entry = |s: &McpServer| {
        let env = s.env.iter().map(|(k, v)| (k.clone(), json!(v)));
        let mut server = json!({
            "type": "stdio",
            "command": s.command,
            "args": s.args,
            "env": Value::Object(env.collect()),
        });
        if s.trusted {
            // Otherwise the model has to search for the tools before it can use them.
            server["alwaysLoad"] = true.into();
        }
        (s.name.clone(), server)
    };
    json!({ "mcpServers": Value::Object(servers.iter().map(entry).collect()) })
}

// --- The session ---------------------------------------------------------------------

enum End {
    /// hush closed the session, or stopped listening.
    Asked,
    Exited(Option<std::io::Error>),
    Unresponsive,
}

async fn run(
    mut process: JsonProcess,
    mut decoder: Decoder,
    mut io: SessionIo,
    patience: Duration,
) {
    let started = Event::Process { pid: process.pid };
    let _ = io.events.send(started).await;
    let mut link = Link::default();
    let initialize = link.request(INITIALIZE, json!({"subtype": "initialize"}));
    send(&mut process, &initialize).await;

    // When to give up on an interrupt.
    let mut deadline: Option<Instant> = None;
    let end = loop {
        let mut out = vec![];
        let events = tokio::select! {
            command = io.commands.recv() => match command {
                None | Some(Command::Close) => break End::Asked,
                Some(Command::Prompt { text, images }) => {
                    out.extend(link.settings(&mut decoder));
                    let (message, uuid, problems) = user_message(&text, &images);
                    out.push(message);
                    let mut events = decoder.sent(&uuid);
                    events.extend(problems);
                    events
                }
                Some(Command::Steer { text }) => {
                    let (message, uuid, _) = user_message(&text, &[]);
                    out.push(message);
                    decoder.sent(&uuid)
                }
                Some(Command::Interrupt) => {
                    let request = json!({"subtype": "interrupt", "cancel_queued": true});
                    let request = link.request(INTERRUPT, request);
                    decoder.interrupt(&request);
                    if decoder.in_turn() {
                        deadline.get_or_insert_with(|| Instant::now() + patience);
                    }
                    out.push(request);
                    vec![]
                }
                Some(Command::Answer { request, answer }) => decoder.answer(&request, answer),
                Some(Command::SetModel { model, effort }) => {
                    link.choice = Some(ModelChoice { model, effort });
                    if !decoder.in_turn() {
                        out.extend(link.settings(&mut decoder));
                    }
                    vec![]
                }
            },
            line = process.next() => match line {
                Ok(Some(line)) => decoder.decode(&line),
                Ok(None) => break End::Exited(None),
                Err(error) => break End::Exited(Some(error)),
            },
            () = tokio::time::sleep_until(deadline.unwrap_or_else(Instant::now)),
                if deadline.is_some() => break End::Unresponsive,
        };
        out.extend(decoder.take_replies());
        for message in &out {
            send(&mut process, message).await;
        }
        if !decoder.in_turn() {
            deadline = None;
        }
        if !forward(&io, events).await {
            break End::Asked;
        }
    };

    let error = match end {
        End::Asked => {
            if decoder.in_turn() {
                // Lets the harness store the conversation in a state it can resume.
                let request = json!({"subtype": "interrupt", "cancel_queued": true});
                let request = link.request(INTERRUPT, request);
                decoder.interrupt(&request);
                send(&mut process, &request).await;
                let _ = timeout(GRACE, async {
                    while decoder.in_turn() {
                        let Ok(Some(line)) = process.next().await else {
                            break;
                        };
                        forward(&io, decoder.decode(&line)).await;
                    }
                })
                .await;
            }
            process.shutdown(GRACE).await;
            None
        }
        End::Exited(error) => {
            // Its output can end before it does.
            let (code, stderr) = timeout(GRACE, process.wait()).await.unwrap_or_default();
            process.shutdown(Duration::ZERO).await;
            Some(match (error, last_line(&stderr), code) {
                (Some(error), _, _) => format!("Lost contact with Claude Code: {error}"),
                (None, Some(line), _) => line.to_string(),
                (None, None, Some(code)) => format!("Claude Code exited with code {code}"),
                (None, None, None) => "Claude Code was killed".to_string(),
            })
        }
        End::Unresponsive => {
            process.shutdown(Duration::ZERO).await;
            Some("Claude Code did not react to an interrupt, so hush ended it".to_string())
        }
    };
    forward(&io, decoder.finish(error)).await;
}

/// False once nobody listens.
async fn forward(io: &SessionIo, events: Vec<Event>) -> bool {
    for event in events {
        if io.events.send(event).await.is_err() {
            return false;
        }
    }
    true
}

/// A failed write means the process is going away, which reading reports with a
/// better reason.
async fn send(process: &mut JsonProcess, message: &Value) {
    if let Err(error) = process.send(message).await {
        tracing::debug!(%error, "could not write to Claude Code");
    }
}

/// Numbers our requests and holds a choice of model back until a turn has ended.
#[derive(Default)]
struct Link {
    count: u32,
    choice: Option<ModelChoice>,
}

impl Link {
    fn request(&mut self, kind: &str, request: Value) -> Value {
        self.count += 1;
        let id = format!("{kind}-{}", self.count);
        json!({"type": "control_request", "request_id": id, "request": request})
    }

    /// The requests that make the last choice, if it has not been sent yet.
    fn settings(&mut self, decoder: &mut Decoder) -> Vec<Value> {
        let Some(choice) = self.choice.take() else {
            return vec![];
        };
        let model = choice.model.as_deref().unwrap_or("default");
        // Null returns to the user's own setting.
        let effort = json!({"effortLevel": choice.effort.map(effort_level)});
        let model = self.request(SETTING, json!({"subtype": "set_model", "model": model}));
        let effort = json!({"subtype": "apply_flag_settings", "settings": effort});
        let effort = self.request(SETTING, effort);
        let id = |request: &Value| request["request_id"].as_str().unwrap_or_default().into();
        decoder.choosing(choice, [id(&model), id(&effort)]);
        vec![model, effort]
    }
}

/// The message, its id, and notices about images that could not be attached.
fn user_message(text: &str, images: &[PathBuf]) -> (Value, String, Vec<Event>) {
    let mut problems = vec![];
    let mut blocks = vec![];
    for path in images {
        match image(path) {
            Ok(block) => blocks.push(block),
            Err(reason) => problems.push(Event::Item {
                key: format!("notice/{}", TurnId::new()),
                agent: None,
                body: ItemBody::Notice {
                    level: NoticeLevel::Warning,
                    text: format!("{} was not sent: {reason}", path.display()),
                },
                streaming: false,
            }),
        }
    }
    let content = if blocks.is_empty() {
        json!(text)
    } else {
        blocks.push(json!({"type": "text", "text": text}));
        json!(blocks)
    };
    let uuid = TurnId::new().to_string();
    let message = json!({
        "type": "user",
        "uuid": uuid,
        "message": {"role": "user", "content": content},
        "parent_tool_use_id": null,
    });
    (message, uuid, problems)
}

fn image(path: &Path) -> Result<Value, String> {
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    let media_type = match bytes.as_slice() {
        [0x89, b'P', b'N', b'G', ..] => "image/png",
        [0xff, 0xd8, 0xff, ..] => "image/jpeg",
        [b'G', b'I', b'F', b'8', ..] => "image/gif",
        [
            b'R',
            b'I',
            b'F',
            b'F',
            _,
            _,
            _,
            _,
            b'W',
            b'E',
            b'B',
            b'P',
            ..,
        ] => "image/webp",
        _ => return Err("only PNG, JPEG, GIF and WebP work".into()),
    };
    let source = json!({"type": "base64", "media_type": media_type, "data": base64(&bytes)});
    Ok(json!({"type": "image", "source": source}))
}

fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let byte = |i: usize| u32::from(chunk.get(i).copied().unwrap_or(0));
        let group = byte(0) << 16 | byte(1) << 8 | byte(2);
        for i in 0..4 {
            let digit = ALPHABET[(group >> (18 - 6 * i)) as usize & 63];
            out.push(if i <= chunk.len() { digit as char } else { '=' });
        }
    }
    out
}

fn last_line(text: &str) -> Option<&str> {
    text.lines().map(str::trim).rfind(|l| !l.is_empty())
}

// --- Asking without a conversation -----------------------------------------------------

/// A process that only answers control requests, which costs no tokens.
struct Helper {
    process: JsonProcess,
    link: Link,
}

impl Helper {
    /// Also returns the reply to `initialize`. It holds an email address: never log it.
    async fn start(program: &Path) -> Result<(Self, Value), HarnessError> {
        let mut launch = Launch {
            program: program.into(),
            // Not a project, so that no project's settings or servers load.
            cwd: std::env::temp_dir(),
            spec: AgentSpec {
                harness: HarnessKind::ClaudeCode,
                model: None,
                effort: None,
                permission: Permission::Ask,
            },
            resume: None,
            instructions: None,
            mcp: vec![],
            env: vec![],
            wrapper: vec![],
            scratch: std::env::temp_dir(),
            helper: PathBuf::new(),
        };
        identify(&mut launch.env);
        let mut args = arguments(&launch, None);
        // The user's settings still load: they may say how to sign in.
        args.push("--setting-sources=user".into());
        args.push("--strict-mcp-config".into());
        args.push(r#"--settings={"disableAllHooks":true}"#.into());
        let process = JsonProcess::spawn(&launch, &args)?;
        let link = Link::default();
        let mut helper = Self { process, link };
        let reply = helper.ask(json!({"subtype": "initialize"})).await?;
        Ok((helper, reply["response"].clone()))
    }

    async fn ask(&mut self, request: Value) -> Result<Value, HarnessError> {
        let request = self.link.request("ask", request);
        self.process.send(&request).await?;
        let id = request["request_id"].clone();
        let answers =
            |m: &Value| m["type"] == "control_response" && m["response"]["request_id"] == id;
        let reply = self.wait_for(Duration::from_secs(30), answers).await?;
        Ok(reply["response"].clone())
    }

    async fn wait_for(
        &mut self,
        limit: Duration,
        wanted: impl Fn(&Value) -> bool,
    ) -> Result<Value, HarnessError> {
        let search = async {
            while let Some(message) = self.process.next().await? {
                if wanted(&message) {
                    return Ok(message);
                }
            }
            let (_, stderr) = self.process.wait().await;
            let reason = last_line(&stderr).unwrap_or("Claude Code exited without an answer");
            Err(HarnessError::Protocol(reason.into()))
        };
        let found = timeout(limit, search).await;
        found.map_err(|_| HarnessError::Timeout(limit))?
    }

    /// Plan meters in the shape `get_usage` answers with.
    async fn usage(&mut self) -> Result<Value, HarnessError> {
        // Without `skip_behaviors` it reads a week of transcripts first.
        let request = json!({"subtype": "get_usage", "skip_behaviors": true});
        let reply = self.ask(request).await?;
        if reply["subtype"] == "success" {
            return Ok(reply["response"].clone());
        }
        if reply["error_code"] != "unsupported_request" {
            let error = reply["error"].as_str().unwrap_or("no reason given");
            return Err(HarnessError::Protocol(format!(
                "could not read limits: {error}"
            )));
        }
        // The documented way, which takes most of a minute but no tokens.
        let (message, ..) = user_message("/usage", &[]);
        self.process.send(&message).await?;
        let done = |m: &Value| m["usage_report"].is_object() || m["type"] == "result";
        let found = self.wait_for(Duration::from_secs(120), done).await?;
        Ok(found["usage_report"].clone())
    }

    async fn stop(mut self) {
        self.process.shutdown(GRACE).await;
    }
}

/// `None` without a plan, as with an API key.
fn plan_limits(usage: &Value, account: &Value) -> Option<PlanLimits> {
    let limits = &usage["rate_limits"];
    let windows = limits::from_report(limits);
    if usage["rate_limits_available"] == false || windows.is_empty() {
        return None;
    }
    let plan = limits::plan_name(&account["subscriptionType"]);
    Some(PlanLimits {
        account: limits::account_key(account),
        plan: plan.or_else(|| limits::plan_name(&usage["subscription_type"])),
        windows,
        credits: limits::credits(limits),
    })
}

/// The output also names the user and their organisation: keep only what is needed.
async fn sign_in(program: &Path) -> AuthState {
    let args = ["auth", "status"];
    match process::capture(program, &args, Duration::from_secs(20)).await {
        Ok(out) => auth_state(&serde_json::from_str(&out.stdout).unwrap_or_default()),
        Err(_) => AuthState::Unknown,
    }
}

fn auth_state(status: &Value) -> AuthState {
    match status["loggedIn"].as_bool() {
        None => AuthState::Unknown,
        Some(false) => AuthState::SignedOut,
        Some(true) => {
            let plan = limits::plan_name(&status["subscriptionType"]);
            let method = match status["authMethod"].as_str() {
                Some("claude.ai" | "oauth_token") => Some(match plan {
                    Some(plan) => format!("Claude {plan} plan"),
                    None => "Claude account".into(),
                }),
                Some("api_key" | "api_key_helper") => Some("API key".into()),
                Some("third_party") => Some("Cloud provider".into()),
                other => other.map(limits::words),
            };
            AuthState::SignedIn { method }
        }
    }
}

/// Without the entry `default`, as hush offers a default itself. The model behind it is
/// marked instead.
fn models(list: &Value) -> Vec<ModelInfo> {
    let list = list.as_array().map(Vec::as_slice).unwrap_or_default();
    let is_choice = |m: &&Value| m["value"] != "default";
    let default = list.iter().find(|m| !is_choice(m));
    let default = default.and_then(|m| m["resolvedModel"].as_str());
    // An older name can lead to the same model, so only the first counts.
    let mut choices = list.iter().filter(is_choice);
    let default = default.and_then(|d| choices.find(|m| m["resolvedModel"] == d));
    let effort = |level: &Value| {
        Some(match level.as_str()? {
            "low" => Effort::Low,
            "medium" => Effort::Medium,
            "high" => Effort::High,
            "xhigh" => Effort::XHigh,
            "max" => Effort::Max,
            _ => return None,
        })
    };
    let model = |m: &Value| {
        let id = m["value"].as_str()?;
        let efforts = m["supportedEffortLevels"].as_array().into_iter().flatten();
        Some(ModelInfo {
            id: id.into(),
            label: m["displayName"].as_str().unwrap_or(id).into(),
            efforts: efforts.filter_map(effort).collect(),
            default_effort: None,
            context_window: None,
            is_default: default.is_some_and(|d| d["value"] == id),
        })
    };
    list.iter().filter(is_choice).filter_map(model).collect()
}
