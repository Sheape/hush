mod decode;
mod gate;
mod limits;
#[cfg(test)]
mod tests;
mod tools;

use crate::{
    Command, Event, Harness, HarnessError, Launch, PlanLimits, Session, SessionIo, TurnOutcome,
    process::{Captured, JsonProcess, capture},
    prompt::one_line,
    relay::{self, Asked},
};
use async_trait::async_trait;
use decode::{Decoder, Totals, explain, notice, split_model};
use gate::{Ask, Gate, Verdict};
use hush_core::{
    agent::AgentSpec,
    harness::{AuthState, Capabilities, Effort, HarnessKind, HarnessStatus, ModelInfo, Permission},
    request::{Answer, RequestBody},
    transcript::NoticeLevel,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    io::Write,
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::{
    sync::{mpsc, oneshot},
    task::JoinSet,
    time::{Instant, timeout, timeout_at},
};
use tools::Names;

const OLDEST: [u32; 3] = [1, 5, 30];
const QUICK: Duration = Duration::from_secs(30);
const PATIENCE_SECS: u32 = 7 * 24 * 3600;

pub struct Antigravity {
    stop_grace: Duration,
}

impl Default for Antigravity {
    fn default() -> Self {
        Self {
            stop_grace: Duration::from_secs(10),
        }
    }
}

#[async_trait]
impl Harness for Antigravity {
    fn kind(&self) -> HarnessKind {
        HarnessKind::Antigravity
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
            images: false,
            reports_cost: false,
            reports_limits: true,
        }
    }

    async fn probe(&self, program: &Path) -> HarnessStatus {
        let (version, login, models, default) = tokio::join!(
            capture(program, &["--version"], QUICK),
            capture(program, &["login", "--status"], QUICK),
            capture(program, &["models"], QUICK),
            default_model(program),
        );
        let mut problem = None;
        let version = match version {
            Ok(out) if out.code == Some(0) => Some(out.stdout),
            Ok(out) => {
                problem = Some(format!("Antigravity fails: {}", one_line(&out.stderr, 300)));
                None
            }
            Err(e) => {
                problem = Some(e.to_string());
                None
            }
        };
        if version.as_deref().is_some_and(is_too_old) {
            let [a, b, c] = OLDEST;
            problem = Some(format!(
                "Antigravity {a}.{b}.{c} or newer is needed; run `agy update`."
            ));
        }
        HarnessStatus {
            kind: self.kind(),
            path: Some(program.display().to_string()),
            version,
            auth: match login.map(|out| out.code) {
                Ok(Some(0)) => AuthState::SignedIn { method: None },
                Ok(Some(1)) => AuthState::SignedOut,
                _ => AuthState::Unknown,
            },
            capabilities: self.capabilities(),
            models: match models {
                Ok(out) if out.code == Some(0) => read_models(&out.stdout, default.as_deref()),
                _ => vec![],
            },
            problem,
        }
    }

    async fn limits(&self, program: &Path) -> Result<Option<PlanLimits>, HarnessError> {
        read_usage(capture(program, &["usage", "--json"], QUICK).await?)
    }

    async fn open(&self, mut launch: Launch) -> Result<Session, HarnessError> {
        std::fs::create_dir_all(&launch.scratch)?;
        launch.scratch = launch.scratch.canonicalize()?;
        launch.cwd = launch.cwd.canonicalize()?;
        let chosen = (launch.spec.model.clone(), launch.spec.effort);
        if launch.spec.model.is_none() {
            launch.spec.model = default_model(&launch.program).await;
        }
        let names = Names {
            cwd: launch.cwd.clone(),
            servers: launch.mcp.iter().map(|s| s.name.clone()).collect(),
        };
        let trusted = launch.mcp.iter().filter(|s| s.trusted);
        let gate = Gate::new(
            launch.spec.permission,
            names.clone(),
            folder(&launch),
            trusted.map(|s| s.name.clone()).collect(),
        );
        let resume = launch.resume.clone();
        let saved = resume
            .as_ref()
            .and_then(|id| Saved::load(&launch.scratch, id));
        let decoder = Decoder::new(names, launch.spec.model.clone(), resume, saved);

        let socket = Socket::new(&launch.scratch)?;
        let (process, asked) = start(&launch, &socket.path)?;
        let (session, io) = Session::channel();
        let driver = Driver {
            launch,
            stop_grace: self.stop_grace,
            io,
            socket,
            process: Some(process),
            asked: Some(asked),
            chosen,
            is_outdated: false,
            decoder,
            gate,
            waiting: HashMap::new(),
            hooks: JoinSet::new(),
            notices: 0,
        };
        tokio::spawn(driver.run());
        Ok(session)
    }
}

async fn default_model(program: &Path) -> Option<String> {
    let args = ["-p", "/model", "--output-format", "json"];
    let out = capture(program, &args, QUICK).await.ok()?;
    let report: Value = serde_json::from_str(&out.stdout).ok()?;
    report["command"]["data"]["id"].as_str().map(Into::into)
}

fn is_too_old(version: &str) -> bool {
    let mut parts = version.split(['.', '-', ' ']).map(|p| p.parse().ok());
    match (parts.next(), parts.next(), parts.next()) {
        (Some(Some(a)), Some(Some(b)), Some(Some(c))) => [a, b, c] < OLDEST,
        _ => false,
    }
}

fn read_models(text: &str, default: Option<&str>) -> Vec<ModelInfo> {
    let default = default.map(split_model);
    let mut models: Vec<ModelInfo> = vec![];
    for (slug, label) in text.lines().filter_map(|l| l.split_once('\t')) {
        let (id, effort) = split_model(slug.trim());
        let at = models.iter().position(|m| m.id == id);
        let at = at.unwrap_or_else(|| {
            let label = match effort {
                Some(_) => label.rsplit_once(" (").map_or(label, |(name, _)| name),
                None => label,
            };
            let is_default = default.is_some_and(|(model, _)| model == id);
            models.push(ModelInfo {
                id: id.into(),
                label: label.trim().into(),
                efforts: vec![],
                default_effort: default.filter(|_| is_default).and_then(|(_, e)| e),
                context_window: None,
                is_default,
            });
            models.len() - 1
        });
        models[at].efforts.extend(effort);
        models[at].efforts.sort();
    }
    models
}

fn read_usage(out: Captured) -> Result<Option<PlanLimits>, HarnessError> {
    let report = serde_json::from_str::<Value>(&out.stdout).ok();
    if let Some(limits) = report.as_ref().and_then(limits::read) {
        return Ok(Some(limits));
    }
    let said = format!("{}\n{}", out.stdout, out.stderr);
    if said.contains("sign in") || said.contains("authentication") {
        return Err(HarnessError::SignedOut {
            login: "agy login".into(),
        });
    }
    Err(HarnessError::Protocol(
        "Antigravity did not report its limits.".into(),
    ))
}

fn arguments(spec: &AgentSpec, resume: Option<&str>, folder: &Path) -> Vec<String> {
    let mut args: Vec<String> = [
        "--input-format",
        "stream-json",
        "--output-format",
        "stream-json",
    ]
    .map(Into::into)
    .into();
    let mut flag = |name: &str, value: &str| args.extend([name.into(), value.into()]);
    if let Some(model) = &spec.model {
        match spec.effort {
            Some(_) => flag("--model", split_model(model).0),
            None => flag("--model", model),
        }
    }
    if let Some(effort) = spec.effort {
        let effort = match effort {
            Effort::None => "none",
            Effort::Minimal | Effort::Low => "low",
            Effort::Medium => "medium",
            Effort::High => "high",
            Effort::XHigh => "xhigh",
            Effort::Max => "max",
        };
        flag("--effort", effort);
    }
    if let Some(id) = resume {
        flag("--conversation", id);
    }
    let mut settings = json!({
        "toolPermission": "request-review",
        "allowNonWorkspaceAccess": false,
    });
    match spec.permission {
        Permission::Plan => flag("--mode", "plan"),
        _ => settings["agentMode"] = "".into(),
    }
    flag("--settings", &settings.to_string());
    flag("--add-dir", &folder.to_string_lossy());
    args
}

fn folder(launch: &Launch) -> PathBuf {
    launch.scratch.join("antigravity")
}

fn write_folder(launch: &Launch, socket: &Path) -> std::io::Result<()> {
    let folder = folder(launch);
    let agents = folder.join(".agents");
    std::fs::create_dir_all(&agents)?;
    let write = |path: PathBuf, content: Option<String>| match content {
        Some(content) => {
            let mut options = std::fs::OpenOptions::new();
            options.write(true).create(true).truncate(true);
            options
                .mode(0o600)
                .open(path)?
                .write_all(content.as_bytes())
        }
        None => match std::fs::remove_file(path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        },
    };

    let quoted = [&launch.helper, socket].map(|p| quote(&p.to_string_lossy()));
    let hook = json!({
        "type": "command",
        "command": format!("{} relay {}", quoted[0], quoted[1]),
        "timeout": PATIENCE_SECS,
    });
    let hooks = json!({"hush": {"PreToolUse": [{"matcher": "*", "hooks": [hook]}]}});
    write(agents.join("hooks.json"), Some(hooks.to_string()))?;

    let servers: serde_json::Map<_, _> = launch
        .mcp
        .iter()
        .map(|s| {
            let env: serde_json::Map<_, _> =
                s.env.iter().map(|(k, v)| (k.clone(), json!(v))).collect();
            let mut server = json!({"command": s.command, "args": s.args, "env": env});
            if s.trusted {
                server["timeoutSeconds"] = json!(24 * 3600);
            }
            (s.name.clone(), server)
        })
        .collect();
    let mcp = (!servers.is_empty()).then(|| json!({"mcpServers": servers}).to_string());
    write(agents.join("mcp_config.json"), mcp)?;

    let instructions = launch.instructions.clone();
    write(
        folder.join("AGENTS.md"),
        instructions.filter(|t| !t.trim().is_empty()),
    )
}

fn quote(word: &str) -> String {
    format!("'{}'", word.replace('\'', r"'\''"))
}

struct Socket {
    path: PathBuf,
    dir: Option<PathBuf>,
}

impl Socket {
    fn new(scratch: &Path) -> std::io::Result<Self> {
        const MAX: usize = 100;
        let path = scratch.join("agy.sock");
        if path.as_os_str().len() <= MAX {
            return Ok(Self { path, dir: None });
        }
        let mut builder = std::fs::DirBuilder::new();
        builder.mode(0o700);
        let mut last = std::io::ErrorKind::InvalidFilename.into();
        for base in [std::env::temp_dir(), "/tmp".into()] {
            for n in 0..1000 {
                let dir = base.join(format!("hush-{}-{n}", std::process::id()));
                let path = dir.join("agy.sock");
                if path.as_os_str().len() > MAX {
                    break;
                }
                match builder.create(&dir) {
                    Ok(()) => {
                        return Ok(Self {
                            path,
                            dir: Some(dir),
                        });
                    }
                    Err(e) => last = e,
                }
            }
        }
        Err(last)
    }
}

impl Drop for Socket {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
        if let Some(dir) = &self.dir {
            let _ = std::fs::remove_dir(dir);
        }
    }
}

fn start(
    launch: &Launch,
    socket: &Path,
) -> Result<(JsonProcess, mpsc::Receiver<Asked>), HarnessError> {
    write_folder(launch, socket)?;
    let asked = relay::listen(socket)?;
    let args = arguments(&launch.spec, launch.resume.as_deref(), &folder(launch));
    Ok((JsonProcess::spawn(launch, &args)?, asked))
}

#[derive(Serialize, Deserialize)]
struct Saved {
    conversation: String,
    totals: Totals,
}

impl Saved {
    fn path(scratch: &Path) -> PathBuf {
        scratch.join("antigravity.json")
    }

    fn load(scratch: &Path, conversation: &str) -> Option<Totals> {
        let saved: Self = serde_json::from_slice(&std::fs::read(Self::path(scratch)).ok()?).ok()?;
        (saved.conversation == conversation).then_some(saved.totals)
    }

    fn save(&self, scratch: &Path) -> std::io::Result<()> {
        let path = Self::path(scratch);
        let new = path.with_extension("tmp");
        std::fs::write(&new, serde_json::to_vec(self)?)?;
        std::fs::rename(new, path)
    }
}

struct Waiting {
    body: RequestBody,
    grant: String,
    decision: oneshot::Sender<Value>,
}

type End = Option<String>;

struct Driver {
    launch: Launch,
    stop_grace: Duration,
    io: SessionIo,
    socket: Socket,
    process: Option<JsonProcess>,
    asked: Option<mpsc::Receiver<Asked>>,
    chosen: (Option<String>, Option<Effort>),
    is_outdated: bool,
    decoder: Decoder,
    gate: Gate,
    waiting: HashMap<String, Waiting>,
    hooks: JoinSet<String>,
    notices: u32,
}

impl Driver {
    async fn run(mut self) {
        if let Some(process) = &self.process {
            let pid = process.pid;
            self.emit(vec![Event::Process { pid }]).await;
        }
        let error = loop {
            tokio::select! {
                command = self.io.commands.recv() => match command {
                    Some(command) => {
                        if let Err(end) = self.command(command).await {
                            break end;
                        }
                    }
                    None => break self.close().await,
                },
                line = next_line(&mut self.process) => match line {
                    Ok(Some(line)) => self.line(&line).await,
                    Ok(None) => break Some(self.cause_of_death(None).await),
                    Err(e) => break Some(self.cause_of_death(Some(e.to_string())).await),
                },
                Some(asked) = next_question(&mut self.asked) => self.hook(asked).await,
                Some(key) = self.hooks.join_next() => {
                    if let Ok(key) = key {
                        let closed = self.decoder.close_request(&key);
                        self.emit(closed.into_iter().collect()).await;
                    }
                }
            }
        };
        let message = error
            .clone()
            .unwrap_or_else(|| "The session was closed.".into());
        let failed = TurnOutcome::Failed { message };
        let mut events = self.decoder.end(failed.clone());
        self.io.commands.close();
        while let Ok(command) = self.io.commands.try_recv() {
            if matches!(command, Command::Prompt { .. }) {
                events.extend([Event::TurnStarted, Event::TurnEnded(failed.clone())]);
            }
        }
        events.push(Event::Closed { error });
        self.emit(events).await;
    }

    async fn emit(&mut self, events: Vec<Event>) {
        for event in events {
            let _ = self.io.events.send(event).await;
        }
        self.waiting.retain(|key, _| self.decoder.is_open(key));
    }

    async fn notice(&mut self, level: NoticeLevel, text: String) {
        self.notices += 1;
        let conversation = self.decoder.conversation.as_deref().unwrap_or_default();
        let key = format!("{conversation}/notice/{}", self.notices);
        self.emit(vec![notice(key, level, text)]).await;
    }

    async fn line(&mut self, line: &Value) {
        let events = self.decoder.decode(line);
        if line["event"] == "result"
            && let (Some(conversation), Some(totals)) =
                (self.decoder.conversation.clone(), self.decoder.totals)
        {
            let saved = Saved {
                conversation,
                totals,
            };
            if let Err(e) = saved.save(&self.launch.scratch) {
                tracing::warn!("could not save the usage of an Antigravity session: {e}");
            }
        }
        self.emit(events).await;
    }

    async fn command(&mut self, command: Command) -> Result<(), End> {
        match command {
            Command::Prompt { text, images } => self.prompt(&text, images.len()).await,
            Command::Interrupt if self.decoder.in_turn() => {
                if self.interrupt().await {
                    return Ok(());
                }
                return Err(Some(
                    "Antigravity did not stop when asked, so hush ended it.".into(),
                ));
            }
            Command::Answer { request, answer } => {
                if let Some(waiting) = self.waiting.remove(&request) {
                    if answer == (Answer::Allow { always: true }) {
                        self.gate.grant(waiting.grant);
                    }
                    let _ = waiting.decision.send(gate::reply(&waiting.body, &answer));
                    let closed = self.decoder.close_request(&request);
                    self.emit(closed.into_iter().collect()).await;
                }
            }
            Command::SetModel { model, effort } => {
                let chosen = (model, effort);
                self.is_outdated |= self.chosen != chosen;
                self.chosen = chosen;
            }
            Command::Close => return Err(self.close().await),
            Command::Steer { .. } | Command::Interrupt => {
                tracing::debug!("ignored a command that does not apply now");
            }
        }
        Ok(())
    }

    async fn prompt(&mut self, text: &str, images: usize) {
        let events = self.decoder.begin();
        self.emit(events).await;
        if self.is_outdated
            && let Some(mut process) = self.process.take()
        {
            process.shutdown(self.stop_grace).await;
        }
        if self.process.is_none()
            && let Err(e) = self.restart().await
        {
            let message = e.to_string();
            let events = self.decoder.end(TurnOutcome::Failed { message });
            return self.emit(events).await;
        }
        if images > 0 {
            let text = "Antigravity takes no images in headless mode, so they were left out.";
            self.notice(NoticeLevel::Warning, text.into()).await;
        }
        let message = json!({"event": "user", "message": {"content": text}});
        if let Some(process) = &mut self.process {
            let _ = timeout(QUICK, process.send(&message)).await;
        }
    }

    async fn restart(&mut self) -> Result<(), HarnessError> {
        self.launch.resume = self.decoder.conversation.clone();
        if self.is_outdated {
            let (model, effort) = self.chosen.clone();
            let model = match model {
                Some(model) => Some(model),
                None => default_model(&self.launch.program).await,
            };
            (self.launch.spec.model, self.launch.spec.effort) = (model, effort);
        }
        self.decoder.set_model(self.launch.spec.model.as_deref());
        let (process, asked) = start(&self.launch, &self.socket.path)?;
        let pid = process.pid;
        self.process = Some(process);
        self.asked = Some(asked);
        self.is_outdated = false;
        self.emit(vec![Event::Process { pid }]).await;
        Ok(())
    }

    async fn interrupt(&mut self) -> bool {
        self.decoder.interrupt();
        self.asked = None;
        let Some(mut process) = self.process.take() else {
            let events = self.decoder.end(TurnOutcome::Interrupted);
            self.emit(events).await;
            return true;
        };
        process.signal(libc::SIGINT);
        let mut deadline = Instant::now() + self.stop_grace;
        let stopped = loop {
            match timeout_at(deadline, process.next()).await {
                Ok(Ok(Some(line))) if self.decoder.in_turn() => {
                    self.line(&line).await;
                    if !self.decoder.in_turn() {
                        deadline = deadline.min(Instant::now() + Duration::from_secs(3));
                    }
                }
                Ok(Ok(Some(_))) => {}
                Ok(Ok(None)) => break true,
                Ok(Err(_)) => break false,
                Err(_) => break !self.decoder.in_turn(),
            }
        };
        let events = self.decoder.end(TurnOutcome::Interrupted);
        self.emit(events).await;
        let grace = match stopped {
            true => Duration::from_secs(1),
            false => Duration::ZERO,
        };
        process.shutdown(grace).await;
        stopped
    }

    async fn close(&mut self) -> End {
        if self.decoder.in_turn() {
            self.interrupt().await;
        }
        if let Some(mut process) = self.process.take() {
            process.shutdown(self.stop_grace).await;
        }
        None
    }

    async fn cause_of_death(&mut self, broken: Option<String>) -> String {
        let Some(mut process) = self.process.take() else {
            return "Antigravity is not running.".into();
        };
        let exit = match broken {
            Some(_) => None,
            None => timeout(self.stop_grace, process.wait()).await.ok(),
        };
        process.shutdown(Duration::ZERO).await;
        if let Some(why) = broken.or(self.decoder.complaint.take()) {
            return why;
        }
        let (code, stderr) = exit.unwrap_or_default();
        let error = stderr.lines().rev().find_map(|l| l.strip_prefix("error: "));
        match (error, code) {
            (Some(error), _) => explain(error),
            (None, Some(code)) => format!("Antigravity exited with code {code}."),
            (None, None) => "Antigravity was killed.".into(),
        }
    }

    async fn hook(&mut self, asked: Asked) {
        let Ok(ask) = serde_json::from_slice::<Ask>(&asked.input) else {
            tracing::warn!("Antigravity's hook sent something unexpected");
            return;
        };
        if self.decoder.conversation.as_ref() != Some(&ask.root_conversation_id) {
            tracing::warn!("ignored a hook of a conversation that is not hush's");
            return;
        }
        let call = &ask.tool_call;
        let names = &self.gate.names;
        let preview = tools::is_edit(&call.name)
            .then(|| names.preview(&call.name, &call.args))
            .flatten();
        let verdict = self.gate.judge(&ask, preview.as_deref());
        let events = self.decoder.hook(&ask, preview);
        self.emit(events).await;
        let decision = match verdict {
            Verdict::Approve => gate::approve(),
            Verdict::Refuse(why) => gate::refuse(&why),
            Verdict::Ask { body, grant } => {
                let key = ask.key();
                let (decision, decided) = oneshot::channel::<Value>();
                let request = self.decoder.request(&ask, body.clone());
                self.emit(vec![request]).await;
                self.waiting.insert(
                    key.clone(),
                    Waiting {
                        body,
                        grant,
                        decision,
                    },
                );
                self.hooks.spawn(async move {
                    let decision = tokio::select! {
                        decision = decided => decision.ok(),
                        () = asked.gone() => None,
                    };
                    if let Some(decision) = decision {
                        let _ = asked.answer(decision.to_string().as_bytes()).await;
                    }
                    key
                });
                return;
            }
        };
        let _ = asked.answer(decision.to_string().as_bytes()).await;
    }
}

async fn next_line(process: &mut Option<JsonProcess>) -> std::io::Result<Option<Value>> {
    match process {
        Some(process) => process.next().await,
        None => std::future::pending().await,
    }
}

async fn next_question(asked: &mut Option<mpsc::Receiver<Asked>>) -> Option<Asked> {
    asked.as_mut()?.recv().await
}
