//! Codex, driven through one `codex app-server` per session: JSON-RPC over stdio.
//! See `docs/research/codex.md`.
//!
//! Codex takes any model name and fails at the next turn if it does not know it, so
//! hush can report such a model only as a failed turn, not as refused.

mod decode;
mod limits;
mod requests;
#[cfg(test)]
mod tests;
mod tools;

use crate::{
    Command, Event, Harness, HarnessError, Launch, ModelChoice, PlanLimits, Session, SessionIo,
    TurnOutcome,
    process::{JsonProcess, capture},
    prompt::one_line,
};
use async_trait::async_trait;
use decode::Decoder;
use hush_core::{
    agent::AgentSpec,
    harness::{AuthState, Capabilities, Effort, HarnessKind, HarnessStatus, ModelInfo, Permission},
    request::Answer,
    transcript::NoticeLevel,
};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::time::{Instant, sleep_until, timeout};

const LOGIN: &str = "codex login";

pub struct Codex {
    /// How long a turn may take to stop once told to.
    stop_grace: Duration,
}

impl Default for Codex {
    fn default() -> Self {
        Self {
            stop_grace: Duration::from_secs(10),
        }
    }
}

#[async_trait]
impl Harness for Codex {
    fn kind(&self) -> HarnessKind {
        HarnessKind::Codex
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities {
            interrupt: true,
            steer: true,
            approvals: true,
            // From MCP servers. The model's own question tool exists only in Codex's
            // plan mode, which hush does not use.
            questions: true,
            native_subagents: true,
            mcp: true,
            resume: true,
            // Codex can, but a `Launch` cannot ask for it.
            fork: false,
            images: true,
            reports_cost: false,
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
                let version = out.stdout.trim_start_matches("codex-cli ");
                status.version = Some(version.into());
            }
            Ok(out) => {
                status.problem = Some(format!("Codex fails: {}", last_line(&out.stderr)));
                return status;
            }
            Err(e) => {
                status.problem = Some(e.to_string());
                return status;
            }
        }
        let asked = brief(program, async |client| {
            let account = client.call("account/read", json!({})).await?;
            Ok((read_account(&account), client.models().await?))
        });
        match asked.await {
            Ok((auth, models)) => (status.auth, status.models) = (auth, models),
            Err(e) => status.problem = Some(e.to_string()),
        }
        status
    }

    async fn limits(&self, program: &Path) -> Result<Option<PlanLimits>, HarnessError> {
        brief(program, async |client| {
            let account = client.call("account/read", json!({})).await?;
            match account["account"]["type"].as_str() {
                Some("chatgpt") => {}
                None if account["requiresOpenaiAuth"] == true => {
                    let login = LOGIN.into();
                    return Err(HarnessError::SignedOut { login });
                }
                // Only ChatGPT plans have these limits.
                _ => return Ok(None),
            }
            let answer = client.call("account/rateLimits/read", json!({})).await?;
            Ok(Some(limits::Limits::read(&answer).plan_limits()))
        })
        .await
    }

    async fn open(&self, launch: Launch) -> Result<Session, HarnessError> {
        let process = JsonProcess::spawn(&launch, &arguments())?;
        let trusted = launch.mcp.iter().filter(|s| s.trusted);
        let decoder = Decoder::new(
            launch.cwd.clone(),
            trusted.map(|s| s.name.clone()).collect(),
            launch.spec.permission,
        );
        let (session, io) = Session::channel();
        let driver = Driver {
            process,
            io,
            decoder,
            stop_grace: self.stop_grace,
            stop_by: None,
            open_by: Some(Instant::now() + Duration::from_secs(60)),
            next_id: 1,
            step: Step::Starting,
            defaults: (None, None),
            opened_as: None,
            keeps: ModelChoice::default(),
            prompt: None,
            steers: vec![],
            launch,
        };
        tokio::spawn(driver.run());
        Ok(session)
    }
}

fn arguments() -> Vec<String> {
    vec!["app-server".into()]
}

fn hello() -> Value {
    json!({
        "clientInfo": {"name": "hush", "title": "Hush", "version": env!("CARGO_PKG_VERSION")},
        // For `thread/backgroundTerminals`, without which an interrupted command cannot
        // be ended. Nothing else hush relies on is experimental.
        "capabilities": {"experimentalApi": true, "requestAttestation": false},
    })
}

/// The request that opens the thread, as method and parameters.
fn open_thread(launch: &Launch) -> (&'static str, Value) {
    let mut params = json!({
        "cwd": launch.cwd,
        "approvalPolicy": approval_policy(launch.spec.permission),
        "approvalsReviewer": "user",
        // Anything freer here makes Codex mark the project as trusted in the user's
        // config.toml. Each turn sets the sandbox it really gets.
        "sandbox": "read-only",
    });
    if let Some(model) = &launch.spec.model {
        params["model"] = json!(model);
    }
    if let Some(text) = &launch.instructions {
        params["developerInstructions"] = json!(text);
    }
    if !launch.mcp.is_empty() {
        let servers = launch.mcp.iter().map(|s| {
            let env: serde_json::Map<_, _> =
                s.env.iter().map(|(k, v)| (k.clone(), json!(v))).collect();
            let server = json!({"command": s.command, "args": s.args, "env": env});
            (s.name.clone(), server)
        });
        let servers: serde_json::Map<_, _> = servers.collect();
        params["config"] = json!({ "mcp_servers": servers });
    }
    match &launch.resume {
        None => ("thread/start", params),
        Some(id) => {
            params["threadId"] = json!(id);
            params["excludeTurns"] = json!(true);
            ("thread/resume", params)
        }
    }
}

/// What a turn runs with. Codex keeps these for later turns, so they are sent every
/// time to be sure of them.
fn turn_params(
    thread: &str,
    input: Value,
    permission: Permission,
    model: Option<&str>,
    effort: Option<&str>,
) -> Value {
    let mut params = json!({
        "threadId": thread,
        "input": input,
        "approvalPolicy": approval_policy(permission),
        "approvalsReviewer": "user",
        "sandboxPolicy": sandbox(permission),
    });
    if let Some(model) = model {
        params["model"] = json!(model);
    }
    if let Some(effort) = effort {
        params["effort"] = json!(effort);
    }
    params
}

/// Plan and Full must not bother the user, but `never` would also refuse MCP tools,
/// hush's own among them. The decoder answers for them instead.
fn approval_policy(permission: Permission) -> &'static str {
    match permission {
        Permission::Ask => "untrusted",
        Permission::Plan | Permission::AcceptEdits | Permission::Full => "on-request",
    }
}

fn sandbox(permission: Permission) -> Value {
    match permission {
        Permission::Plan => json!({"type": "readOnly", "networkAccess": false}),
        // Ask is not read-only either: "untrusted" asks before every edit and command
        // that is not known to be harmless, and a read-only sandbox would then fail what
        // the user just allowed and ask a second time.
        Permission::Ask | Permission::AcceptEdits => json!({
            "type": "workspaceWrite",
            "writableRoots": [],
            "networkAccess": false,
            "excludeTmpdirEnvVar": false,
            "excludeSlashTmp": false,
        }),
        Permission::Full => json!({"type": "dangerFullAccess"}),
    }
}

const EFFORTS: [(&str, Effort); 7] = [
    ("none", Effort::None),
    ("minimal", Effort::Minimal),
    ("low", Effort::Low),
    ("medium", Effort::Medium),
    ("high", Effort::High),
    ("xhigh", Effort::XHigh),
    ("max", Effort::Max),
];

fn effort_name(effort: Effort) -> &'static str {
    let found = EFFORTS.iter().find(|(_, e)| *e == effort);
    found.expect("every effort is listed").0
}

/// `None` for those hush has no name for, such as `ultra`.
fn effort(name: &Value) -> Option<Effort> {
    let found = EFFORTS.iter().find(|(n, _)| name == n);
    found.map(|(_, effort)| *effort)
}

fn text_input(text: &str) -> Value {
    json!({"type": "text", "text": text, "text_elements": []})
}

fn prompt_input(text: &str, images: &[PathBuf]) -> Value {
    let images = images
        .iter()
        .map(|path| json!({"type": "localImage", "path": path}));
    images.chain([text_input(text)]).collect()
}

/// The answer also holds an email address and ids, which must not leave here.
fn read_account(answer: &Value) -> AuthState {
    let account = &answer["account"];
    let method = match account["type"].as_str() {
        Some("chatgpt") => match account["planType"].as_str() {
            None | Some("unknown") => "ChatGPT".into(),
            Some(plan) => format!("ChatGPT {}", limits::plan(plan)),
        },
        Some("apiKey") => "API key".into(),
        Some("amazonBedrock") => "Amazon Bedrock".into(),
        Some(other) => other.into(),
        None if answer["requiresOpenaiAuth"] == true => return AuthState::SignedOut,
        None => return AuthState::Unknown,
    };
    AuthState::SignedIn {
        method: Some(method),
    }
}

fn read_model(model: &Value) -> Option<ModelInfo> {
    let id = model["model"].as_str().or(model["id"].as_str())?;
    let efforts = tools::list(&model["supportedReasoningEfforts"]).iter();
    Some(ModelInfo {
        id: id.into(),
        label: model["displayName"].as_str().unwrap_or(id).into(),
        efforts: efforts
            .filter_map(|e| effort(&e["reasoningEffort"]))
            .collect(),
        default_effort: effort(&model["defaultReasoningEffort"]),
        context_window: None,
        is_default: model["isDefault"] == true,
    })
}

/// The end of Codex's log without its colours.
fn last_line(stderr: &str) -> String {
    let line = stderr.lines().rfind(|l| !l.trim().is_empty());
    let mut plain = String::new();
    let mut rest = line.unwrap_or_default();
    while let Some((before, code)) = rest.split_once("\x1b[") {
        plain.push_str(before);
        let end = code.find(|c: char| c.is_ascii_alphabetic());
        rest = end.map_or("", |end| &code[end + 1..]);
    }
    plain.push_str(rest);
    one_line(&plain, 300)
}

/// A short-lived app-server that answers questions about the account. It opens no
/// thread, so it starts no MCP servers and spends nothing.
struct Client {
    process: JsonProcess,
    next_id: i64,
}

async fn brief<T>(
    program: &Path,
    ask: impl AsyncFnOnce(&mut Client) -> Result<T, HarnessError>,
) -> Result<T, HarnessError> {
    const LIMIT: Duration = Duration::from_secs(45);
    let launch = Launch {
        program: program.into(),
        cwd: std::env::temp_dir(),
        spec: AgentSpec {
            harness: HarnessKind::Codex,
            model: None,
            effort: None,
            permission: Permission::Plan,
        },
        resume: None,
        instructions: None,
        mcp: vec![],
        env: vec![],
        wrapper: vec![],
        scratch: std::env::temp_dir(),
        helper: PathBuf::new(),
    };
    let mut client = Client {
        process: JsonProcess::spawn(&launch, &arguments())?,
        next_id: 1,
    };
    let answer = timeout(LIMIT, async {
        client.call("initialize", hello()).await?;
        client
            .process
            .send(&json!({"method": "initialized"}))
            .await?;
        ask(&mut client).await
    })
    .await;
    client.process.shutdown(Duration::from_secs(3)).await;
    answer.map_err(|_| HarnessError::Timeout(LIMIT))?
}

impl Client {
    async fn call(&mut self, method: &str, params: Value) -> Result<Value, HarnessError> {
        let id = self.next_id;
        self.next_id += 1;
        let request = json!({"id": id, "method": method, "params": params});
        self.process.send(&request).await?;
        while let Some(mut message) = self.process.next().await? {
            if message["id"] != id || message.get("method").is_some() {
                continue;
            }
            return match message["error"]["message"].as_str() {
                Some(error) => Err(HarnessError::Protocol(format!("Codex: {error}"))),
                None => Ok(message["result"].take()),
            };
        }
        let (_, stderr) = self.process.wait().await;
        Err(HarnessError::Protocol(format!(
            "Codex ended without an answer: {}",
            last_line(&stderr)
        )))
    }

    async fn models(&mut self) -> Result<Vec<ModelInfo>, HarnessError> {
        let mut models = vec![];
        let mut cursor = Value::Null;
        loop {
            let page = self.call("model/list", json!({"cursor": cursor})).await?;
            let shown = tools::list(&page["data"]).iter();
            models.extend(shown.filter(|m| m["hidden"] != true).filter_map(read_model));
            if page["nextCursor"].is_null() || page["nextCursor"] == cursor {
                return Ok(models);
            }
            cursor = page["nextCursor"].clone();
        }
    }
}

#[derive(PartialEq)]
enum Step {
    Starting,
    Opening,
    Open,
}

/// Why a session ends.
enum End {
    Asked,
    Died,
    /// Codex did not react in time, or cannot go on.
    Broken(String),
}

struct Driver {
    process: JsonProcess,
    io: SessionIo,
    decoder: Decoder,
    launch: Launch,
    stop_grace: Duration,
    stop_by: Option<Instant>,
    open_by: Option<Instant>,
    next_id: i64,
    step: Step,
    /// Model and effort Codex chose itself, to go back to when the user's choice is
    /// withdrawn. Unknown if the session started with a choice.
    defaults: (Option<String>, Option<String>),
    /// The model the thread was opened with.
    opened_as: Option<String>,
    /// The choice Codex last heard. It has no way back to its defaults, so it stays
    /// with this when it is not told anything else.
    keeps: ModelChoice,
    /// A prompt that arrived before the thread was open.
    prompt: Option<Value>,
    /// Messages for the running turn, held until Codex has said its id.
    steers: Vec<Value>,
}

impl Driver {
    async fn run(mut self) {
        let pid = self.process.pid;
        self.emit(vec![Event::Process { pid }]).await;
        let end = match self.request("initialize", hello()).await {
            Ok(()) => self.serve().await,
            Err(_) => End::Died,
        };
        let failed = |message: &str| TurnOutcome::Failed {
            message: message.into(),
        };
        let (outcome, error) = match end {
            End::Asked => {
                self.process.shutdown(Duration::from_secs(5)).await;
                (TurnOutcome::Interrupted, None)
            }
            End::Broken(error) => {
                self.process.shutdown(Duration::ZERO).await;
                (failed(&error), Some(error))
            }
            End::Died => {
                // It may have said more before hush found that it no longer listens.
                let rest = async {
                    while let Ok(Some(message)) = self.process.next().await {
                        let events = self.decoder.decode(&message);
                        self.emit(events).await;
                    }
                };
                let _ = timeout(Duration::from_secs(5), rest).await;
                let wait = timeout(Duration::from_secs(5), self.process.wait()).await;
                self.process.shutdown(Duration::ZERO).await;
                let (code, stderr) = wait.unwrap_or_default();
                let code = code.map(|c| format!(" with code {c}")).unwrap_or_default();
                let error = format!("Codex ended unexpectedly{code}. {}", last_line(&stderr));
                let error = error.trim_end().to_string();
                (failed(&error), Some(error))
            }
        };
        let last = self.decoder.close(outcome, error);
        self.emit(last).await;
    }

    async fn serve(&mut self) -> End {
        loop {
            let deadline = self.stop_by.or(self.open_by);
            let done = tokio::select! {
                message = self.process.next() => match message {
                    Ok(Some(message)) => {
                        let events = self.decoder.decode(&message);
                        self.emit(events).await;
                        Ok(())
                    }
                    Ok(None) => return End::Died,
                    Err(e) => return End::Broken(format!("Codex cannot be read: {e}")),
                },
                command = self.io.commands.recv() => match command {
                    None | Some(Command::Close) => return End::Asked,
                    Some(command) => self.command(command).await,
                },
                () = sleep_until(deadline.unwrap_or_else(Instant::now)), if deadline.is_some() => {
                    return End::Broken(match self.stop_by {
                        Some(_) => "Codex did not stop when told to, so hush ended it".into(),
                        None => "Codex did not start in time".into(),
                    });
                }
            };
            let done = match done {
                Ok(()) => self.follow_up().await,
                failed => failed,
            };
            if let Some(error) = self.decoder.fatal.take() {
                return End::Broken(error);
            }
            // Codex no longer reads, so it is about to end or already has.
            if done.is_err() {
                return End::Died;
            }
        }
    }

    async fn command(&mut self, command: Command) -> std::io::Result<()> {
        match command {
            Command::Prompt { text, images } => {
                let input = prompt_input(&text, &images);
                if self.step == Step::Open {
                    return self.start_turn(input).await;
                }
                self.prompt = Some(input);
                let events = self.decoder.begin();
                self.emit(events).await;
            }
            Command::Steer { text } => self.steers.push(json!([text_input(&text)])),
            Command::Interrupt => {
                self.steers.clear();
                if self.prompt.take().is_some() {
                    let events = self.decoder.end_turn(TurnOutcome::Interrupted);
                    self.emit(events).await;
                } else if self.decoder.in_turn() {
                    self.decoder.stop();
                    self.stop_by = Some(Instant::now() + self.stop_grace);
                }
            }
            Command::Answer { request, answer } => {
                let Some((reply, by_main)) = self.decoder.answer(&request, &answer) else {
                    tracing::debug!(request, "answer to a request that is closed");
                    return Ok(());
                };
                self.send(reply).await?;
                // Codex takes no reason with a refusal, so it follows as a message.
                if let Answer::Deny { reason: Some(why) } = answer
                    && by_main
                    && !why.trim().is_empty()
                {
                    let text = format!("I declined that request: {why}");
                    self.steers.push(json!([text_input(&text)]));
                }
            }
            Command::SetModel { model, effort } => {
                let asked = ModelChoice { model, effort };
                let using = self.possible(asked.clone());
                self.launch.spec.model = using.model.clone();
                self.launch.spec.effort = using.effort;
                if let Some(text) = super::kept("Codex", &asked, &using) {
                    let mut events = self.decoder.notice(NoticeLevel::Info, text);
                    events.push(Event::Refused { asked, using });
                    self.emit(events).await;
                }
            }
            Command::Close => unreachable!("handled by the caller"),
        }
        Ok(())
    }

    /// What Codex will run with when asked for `choice`: a default that hush does not
    /// know cannot be asked for.
    fn possible(&self, mut choice: ModelChoice) -> ModelChoice {
        if choice.model.is_none() && self.opened_as.is_some() {
            choice.model = self.keeps.model.clone();
        }
        if choice.effort.is_none() && self.default_effort(choice.model.as_ref()).is_none() {
            choice.effort = self.keeps.effort;
        }
        choice
    }

    /// The default effort belongs to the model the thread was opened with.
    fn default_effort(&self, model: Option<&String>) -> Option<&str> {
        let default = self.defaults.1.as_deref();
        default.filter(|_| model == self.opened_as.as_ref())
    }

    /// Send what the last message or command made possible.
    async fn follow_up(&mut self) -> std::io::Result<()> {
        for reply in std::mem::take(&mut self.decoder.replies) {
            self.send(reply).await?;
        }
        if self.step == Step::Starting && self.decoder.initialized {
            self.step = Step::Opening;
            self.send(json!({"method": "initialized"})).await?;
            self.opened_as = self.launch.spec.model.clone();
            self.keeps.model = self.opened_as.clone();
            let (method, params) = open_thread(&self.launch);
            self.request(method, params).await?;
        }
        if self.step == Step::Opening && self.decoder.thread().is_some() {
            self.step = Step::Open;
            self.open_by = None;
            if let Some((model, effort)) = self.decoder.opened_with.take() {
                // A new thread was given no effort. One that is resumed has its last one.
                let is_default = self.launch.resume.is_none() || self.launch.spec.effort.is_none();
                self.defaults = (
                    self.opened_as.is_none().then_some(model),
                    effort.filter(|_| is_default),
                );
            }
            // Live updates leave most fields out, so they need something to add to.
            self.request("account/rateLimits/read", json!({})).await?;
            if let Some(input) = self.prompt.take() {
                self.start_turn(input).await?;
            }
        }
        for (thread, turn) in std::mem::take(&mut self.decoder.to_stop) {
            let params = json!({"threadId": thread, "turnId": turn});
            self.request("turn/interrupt", params).await?;
        }
        for thread in std::mem::take(&mut self.decoder.to_list) {
            let params = json!({"threadId": thread});
            self.request("thread/backgroundTerminals/list", params)
                .await?;
        }
        for (thread, process) in std::mem::take(&mut self.decoder.to_end) {
            let params = json!({"threadId": thread, "processId": process});
            self.request("thread/backgroundTerminals/terminate", params)
                .await?;
        }
        if self.step == Step::Open && !self.steers.is_empty() {
            let turn = self.decoder.turn().map(String::from);
            if let Some(turn) = turn {
                for input in std::mem::take(&mut self.steers) {
                    let thread = self.decoder.thread();
                    let params = json!({
                        "threadId": thread, "expectedTurnId": turn, "input": input,
                    });
                    self.request("turn/steer", params).await?;
                }
            } else if !self.decoder.in_turn() {
                self.decoder.refused.append(&mut self.steers);
            }
        }
        // The turn ended just before, or takes no steering. `turn/start` begins a new
        // turn or joins the running one, so the message is not lost.
        for input in std::mem::take(&mut self.decoder.refused) {
            self.start_turn(input).await?;
        }
        if !self.decoder.in_turn() {
            self.stop_by = None;
        }
        Ok(())
    }

    async fn start_turn(&mut self, input: Value) -> std::io::Result<()> {
        let spec = &self.launch.spec;
        let model = spec.model.as_deref().or(self.defaults.0.as_deref());
        let default = self.default_effort(spec.model.as_ref());
        let effort = spec.effort.map(effort_name).or(default);
        let thread = self.decoder.thread().unwrap_or_default();
        let params = turn_params(thread, input, spec.permission, model, effort);
        self.keeps = ModelChoice {
            model: spec.model.clone(),
            effort: spec.effort,
        };
        self.request("turn/start", params).await
    }

    async fn request(&mut self, method: &str, params: Value) -> std::io::Result<()> {
        let id = self.next_id;
        self.next_id += 1;
        self.send(json!({"id": id, "method": method, "params": params}))
            .await
    }

    async fn send(&mut self, message: Value) -> std::io::Result<()> {
        let events = self.decoder.sent(&message);
        self.emit(events).await;
        self.process.send(&message).await
    }

    async fn emit(&self, events: Vec<Event>) {
        for event in events {
            // The daemon going away also closes `commands`, which ends the session.
            let _ = self.io.events.send(event).await;
        }
    }
}
