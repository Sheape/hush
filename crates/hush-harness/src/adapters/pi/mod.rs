//! pi, driven through `pi --mode rpc`: one process per session.
//!
//! pi runs every tool without asking. `extension.ts` makes it ask, and no prompt is
//! sent until that extension has reported for duty.
//!
//! pi cannot go back to its default model or thinking level, so it keeps the last ones.

mod decode;
mod provider;
#[cfg(test)]
mod tests;

use crate::{
    Command, Event, Harness, HarnessError, Launch, ModelChoice, Session, SessionIo, TurnOutcome,
    process::{JsonProcess, capture},
    prompt::one_line,
};
use async_trait::async_trait;
use base64::{Engine, prelude::BASE64_STANDARD};
use decode::Decoder;
use hush_core::{
    agent::AgentSpec,
    harness::{AuthState, Capabilities, Effort, HarnessKind, HarnessStatus, ModelInfo, Permission},
    transcript::NoticeLevel,
};
use provider::Risk;
use serde_json::{Value, json};
use std::{
    collections::{BTreeSet, VecDeque},
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::time::{Instant, sleep_until, timeout, timeout_at};

/// How long pi gets to exit by itself. It may be saving a renewed login, and killing
/// it then would sign the user out.
const GRACE: Duration = Duration::from_secs(10);
/// The user's extensions and MCP servers load before the first answer.
const STARTUP: Duration = Duration::from_secs(90);
const ANSWER: Duration = Duration::from_secs(20);
const INTERRUPT: Duration = Duration::from_secs(10);

/// From here on, pi finishes saving a login before it exits.
const OLDEST: [u32; 3] = [1, 5, 1];

const PLAN: &str = "You are in plan mode. Read and search files to answer or to write a plan. \
                    Do not change anything: tools that could are refused.";

pub struct Pi;

#[async_trait]
impl Harness for Pi {
    fn kind(&self) -> HarnessKind {
        HarnessKind::Pi
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities {
            interrupt: true,
            steer: true,
            approvals: true,
            questions: true,
            native_subagents: false,
            mcp: true,
            resume: true,
            fork: false,
            images: true,
            reports_cost: true,
            reports_limits: false,
        }
    }

    async fn probe(&self, program: &Path) -> HarnessStatus {
        let mut status = HarnessStatus {
            kind: HarnessKind::Pi,
            path: Some(program.display().to_string()),
            version: None,
            auth: AuthState::Unknown,
            capabilities: self.capabilities(),
            models: vec![],
            problem: None,
        };
        match capture(program, &["--version"], ANSWER).await {
            Ok(out) if out.code == Some(0) => status.version = Some(out.stdout),
            Ok(_) => status.problem = Some("`pi --version` failed.".into()),
            Err(HarnessError::NotInstalled { .. }) => status.path = None,
            Err(error) => status.problem = Some(error.to_string()),
        }
        let Some(version) = &status.version else {
            return status;
        };
        if is_too_old(version) {
            let [a, b, c] = OLDEST;
            status.problem = Some(format!(
                "pi {a}.{b}.{c} or newer is needed; run `pi update`."
            ));
            return status;
        }
        // No project folder, so no project's extensions either.
        let launch = Launch {
            program: program.into(),
            cwd: std::env::temp_dir(),
            spec: AgentSpec {
                harness: HarnessKind::Pi,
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
        // An extension that asks something at startup ends pi, so try without them too.
        let mut catalog = read_catalog(&launch, &[]).await;
        if catalog.is_none() {
            catalog = read_catalog(&launch, &["--no-extensions"]).await;
        }
        let Some((state, models)) = catalog else {
            status.problem = Some("pi did not start; run `pi` in a terminal to see why.".into());
            return status;
        };
        let known = models.as_array().map(Vec::as_slice).unwrap_or_default();
        let (usable, prohibited): (Vec<&Value>, Vec<&Value>) = known
            .iter()
            .partition(|m| prohibition(&m["provider"]).is_none());
        status.models = usable
            .iter()
            .filter_map(|model| model_info(model, &state))
            .collect();
        if usable.is_empty() {
            status.auth = AuthState::SignedOut;
            status.problem = prohibited
                .first()
                .and_then(|m| prohibition(&m["provider"]))
                .map(Into::into);
            return status;
        }
        let providers: BTreeSet<&str> = usable
            .iter()
            .filter_map(|m| m["provider"].as_str())
            .collect();
        let mut logins = vec![];
        for provider in providers {
            logins.push(match is_oauth(&launch, provider).await {
                Some(true) => format!("{provider} (signed in)"),
                Some(false) => format!("{provider} (API key)"),
                None => provider.into(),
            });
        }
        status.auth = AuthState::SignedIn {
            method: Some(logins.join(", ")),
        };
        status
    }

    async fn open(&self, mut launch: Launch) -> Result<Session, HarnessError> {
        let args = prepare(&mut launch)?;
        let process = JsonProcess::spawn(&launch, &args)?;
        let (session, io) = Session::channel();
        let mut decoder = Decoder::new(&launch.cwd);
        decoder.read = Some(crate::approval::read_file);
        let run = Run {
            using: ModelChoice {
                model: launch.spec.model.clone(),
                effort: launch.spec.effort,
            },
            launch,
            process,
            io,
            decoder,
            backlog: VecDeque::new(),
            timers: vec![],
            selection: None,
            bad_model: None,
            is_ready: false,
            requests: 0,
        };
        tokio::spawn(run.run());
        Ok(session)
    }
}

/// Write the generated files and return pi's arguments.
fn prepare(launch: &mut Launch) -> std::io::Result<Vec<String>> {
    std::fs::create_dir_all(&launch.scratch)?;
    let file = |name: &str, text: &str| -> std::io::Result<String> {
        let path = launch.scratch.join(name);
        std::fs::write(&path, text)?;
        Ok(path.to_string_lossy().into_owned())
    };
    let spec = &launch.spec;
    let mut args: Vec<String> = ["--mode", "rpc", "--extension"].map(Into::into).into();
    args.push(file("hush-pi.ts", include_str!("extension.ts"))?);

    let plan = (spec.permission == Permission::Plan).then_some(PLAN);
    let instructions: Vec<&str> = plan
        .into_iter()
        .chain(launch.instructions.as_deref())
        .collect();
    let model = spec.model.clone();
    let effort = spec.effort.map(|e| level(e).to_string());
    if !instructions.is_empty() {
        let text = instructions.join("\n\n");
        args.extend([
            "--append-system-prompt".into(),
            file("hush-instructions.md", &text)?,
        ]);
    }
    for (flag, value) in [
        ("--session", launch.resume.clone()),
        ("--model", model),
        ("--thinking", effort),
    ] {
        args.extend(value.into_iter().flat_map(|v| [flag.to_string(), v]));
    }

    let servers = launch.mcp.iter().map(|s| {
        let env: serde_json::Map<_, _> = s
            .env
            .iter()
            .map(|(k, v)| (k.clone(), v.clone().into()))
            .collect();
        json!({"name": s.name, "command": s.command, "args": s.args, "env": env, "trusted": s.trusted})
    });
    let config = json!({
        "permission": spec.permission,
        "version": env!("CARGO_PKG_VERSION"),
        "mcp": servers.collect::<Vec<_>>(),
    });
    // Not an argument, because every user of the machine can read those.
    launch
        .env
        .push(("HUSH_PI_CONFIG".into(), config.to_string()));
    Ok(args)
}

/// Why the session ends.
enum Stop {
    /// hush asked for it.
    Closed,
    /// pi's output ended.
    Died,
    Stuck(&'static str),
}

enum Wake {
    Command(Command),
    Message(Value),
}

#[derive(PartialEq)]
enum Timer {
    /// pi must have answered a request.
    Request,
    /// pi must have ended the turn.
    Interrupt,
    /// pi gives up on this dialog.
    Dialog(String),
}

struct Run {
    launch: Launch,
    process: JsonProcess,
    io: SessionIo,
    decoder: Decoder,
    /// Commands that arrived while hush waited for an answer from pi.
    backlog: VecDeque<Command>,
    timers: Vec<(Instant, Timer)>,
    /// What to use from the next turn on.
    selection: Option<ModelChoice>,
    /// What pi was started with or has taken since.
    using: ModelChoice,
    /// Why the model asked for cannot be used.
    bad_model: Option<String>,
    is_ready: bool,
    requests: u64,
}

impl Run {
    async fn run(mut self) {
        let pid = self.process.pid;
        self.emit(vec![Event::Process { pid }]).await;
        let stop = match self.serve().await {
            Ok(never) => match never {},
            Err(stop) => stop,
        };
        let error = match stop {
            Stop::Closed => {
                let events = self.decoder.finish(TurnOutcome::Interrupted);
                self.emit(events).await;
                self.end_process(GRACE).await;
                None
            }
            Stop::Died => {
                let (code, stderr) = timeout(GRACE, self.process.wait())
                    .await
                    .unwrap_or_default();
                self.process.shutdown(Duration::ZERO).await;
                Some(self.cause_of_death(code, &stderr))
            }
            Stop::Stuck(what) => {
                // It had its time already.
                self.end_process(GRACE / 2).await;
                Some(what.into())
            }
        };
        let message = error
            .clone()
            .unwrap_or_else(|| "The session was closed.".into());
        let failed = TurnOutcome::Failed { message };
        let mut events = self.decoder.finish(failed.clone());
        self.io.commands.close();
        let mut late = std::mem::take(&mut self.backlog);
        while let Ok(command) = self.io.commands.try_recv() {
            late.push_back(command);
        }
        for _ in late.iter().filter(|c| matches!(c, Command::Prompt { .. })) {
            events.extend([Event::TurnStarted, Event::TurnEnded(failed.clone())]);
        }
        events.push(Event::Closed { error });
        self.emit(events).await;
    }

    async fn end_process(&mut self, grace: Duration) {
        self.process.close_stdin();
        // pi cannot exit while its output is stuck in the pipe.
        let rest = async { while let Ok(Some(_)) = self.process.next().await {} };
        let _ = timeout(grace, rest).await;
        self.process.shutdown(Duration::from_secs(1)).await;
    }

    fn cause_of_death(&self, code: Option<i32>, stderr: &str) -> String {
        if !self.is_ready && self.decoder.is_asking() {
            return "A pi extension asked a question while pi was starting, which works only in \
                    pi's own terminal."
                .into();
        }
        let how = match code {
            Some(code) => format!("pi exited with code {code}"),
            None => "pi was killed".into(),
        };
        // Extensions write there too, so repeat only what looks like the reason.
        match stderr.lines().rev().find(|line| line.contains("Error")) {
            Some(line) => format!("{how}: {}", one_line(line, 300)),
            None => how,
        }
    }

    async fn serve(&mut self) -> Result<std::convert::Infallible, Stop> {
        let state = self.request(json!({"type": "get_state"}), STARTUP).await?;
        self.feed(&state).await;
        self.is_ready = true;
        self.check_selection().await;
        self.check_provider().await;
        loop {
            let wake = match self.backlog.pop_front() {
                Some(command) => Wake::Command(command),
                None => self.wake().await?,
            };
            match wake {
                Wake::Message(message) => self.feed(&message).await,
                Wake::Command(Command::Prompt { text, images }) => {
                    self.prompt(text, images).await?;
                }
                Wake::Command(Command::Steer { text }) if self.decoder.in_turn() => {
                    self.send(&json!({"type": "steer", "message": text})).await;
                }
                // The turn ended while the message was on its way.
                Wake::Command(Command::Steer { text }) => self.prompt(text, vec![]).await?,
                Wake::Command(Command::Interrupt) => {
                    if self.decoder.in_turn() {
                        self.decoder.interrupt();
                        self.set_timer(INTERRUPT, Timer::Interrupt);
                        self.emit(vec![]).await;
                    }
                }
                Wake::Command(Command::Answer { request, answer }) => {
                    let events = self.decoder.answer(&request, &answer);
                    self.emit(events).await;
                }
                Wake::Command(Command::SetModel { model, effort }) => {
                    self.selection = Some(ModelChoice { model, effort });
                }
                Wake::Command(Command::Close) => return Err(Stop::Closed),
            }
        }
    }

    /// Wait for the next command or message, minding the timers meanwhile.
    async fn wake(&mut self) -> Result<Wake, Stop> {
        loop {
            let next = self.timers.iter().map(|(at, _)| *at).min();
            tokio::select! {
                command = self.io.commands.recv() => {
                    return command.map(Wake::Command).ok_or(Stop::Closed);
                }
                message = self.process.next() => {
                    return message.ok().flatten().map(Wake::Message).ok_or(Stop::Died);
                }
                _ = sleep_until(next.unwrap_or_else(Instant::now)), if next.is_some() => {}
            }
            let at = self.timers.iter().position(|(at, _)| Some(*at) == next);
            match self
                .timers
                .swap_remove(at.expect("only a timer gets here"))
                .1
            {
                Timer::Request => return Err(Stop::Stuck("pi stopped answering.")),
                Timer::Interrupt => return Err(Stop::Stuck("pi did not stop when asked to.")),
                Timer::Dialog(key) => {
                    let events = self.decoder.expire(&key);
                    self.emit(events).await;
                }
            }
        }
    }

    fn set_timer(&mut self, after: Duration, timer: Timer) {
        self.timers.push((Instant::now() + after, timer));
    }

    /// Send a command and wait for its response, handling events that come first.
    async fn request(&mut self, mut message: Value, limit: Duration) -> Result<Value, Stop> {
        self.requests += 1;
        let id = format!("hush-{}", self.requests);
        message["id"] = id.clone().into();
        self.send(&message).await;
        self.set_timer(limit, Timer::Request);
        loop {
            match self.wake().await? {
                Wake::Message(message) if message["id"] == *id && message["type"] == "response" => {
                    self.timers.retain(|(_, timer)| *timer != Timer::Request);
                    return Ok(message);
                }
                Wake::Message(message) => self.feed(&message).await,
                Wake::Command(Command::Close) => return Err(Stop::Closed),
                Wake::Command(command) => self.backlog.push_back(command),
            }
        }
    }

    async fn feed(&mut self, message: &Value) {
        let events = self.decoder.decode(message);
        self.emit(events).await;
    }

    async fn notify(&mut self, level: NoticeLevel, text: String) {
        let event = self.decoder.notice(level, text);
        self.emit(vec![event]).await;
    }

    /// Pass on events, and carry out what the decoder decided along with them.
    async fn emit(&mut self, events: Vec<Event>) {
        for event in events {
            if let Event::TurnEnded(_) = event {
                self.timers.retain(|(_, timer)| *timer != Timer::Interrupt);
            }
            // Nobody listening means the command channel closes too, which ends `serve`.
            let _ = self.io.events.send(event).await;
        }
        for (key, after) in std::mem::take(&mut self.decoder.expiring) {
            self.set_timer(after, Timer::Dialog(key));
        }
        for message in std::mem::take(&mut self.decoder.outbox) {
            self.send(&message).await;
        }
    }

    async fn send(&mut self, message: &Value) {
        // A closed pipe means pi is gone, which its output reports with the reason.
        let _ = self.process.send(message).await;
    }

    async fn prompt(&mut self, text: String, images: Vec<PathBuf>) -> Result<(), Stop> {
        let events = self.decoder.start_turn();
        self.emit(events).await;
        let rejected = match self.selection.take() {
            Some(asked) => self.select(asked).await?,
            None => None,
        };
        self.check_provider().await;
        let images = images.iter().map(|path| read_image(path)).collect();
        let message = match (self.refusal().or(rejected), images) {
            (None, Ok(images)) => {
                self.decoder.prompt(&text, images);
                self.emit(vec![]).await;
                return Ok(());
            }
            (Some(reason), _) => reason,
            (None, Err(error)) => error,
        };
        let events = self.decoder.finish(TurnOutcome::Failed { message });
        self.emit(events).await;
        Ok(())
    }

    /// Why no prompt may be sent.
    fn refusal(&self) -> Option<String> {
        let permission = self.launch.spec.permission;
        let gate = json!(permission);
        let state = &self.decoder.state;
        if permission != Permission::Full && state.gate.as_deref() != gate.as_str() {
            return Some(
                "hush's extension did not load in pi, so pi would run tools without asking. Try \
                 `pi update`, or full access if that is acceptable."
                    .into(),
            );
        }
        let provider = json!(state.provider);
        prohibition(&provider)
            .map(Into::into)
            .or_else(|| self.bad_model.clone())
    }

    /// pi replaces what it does not know with something else and says so only on
    /// stderr, so compare what was asked for with what it now uses.
    async fn check_selection(&mut self) {
        let state = self.decoder.state.clone();
        let wanted = self.launch.spec.model.clone();
        if let Some(wanted) = wanted.filter(|w| w.contains('/') && state.model.as_ref() != Some(w))
        {
            self.bad_model = Some(format!("pi does not offer the model {wanted}."));
            self.using.model = state.model;
        }
        if let Some(effort) = self.using.effort
            && state.thinking.as_deref() != Some(level(effort))
        {
            self.using.effort = self.reported_effort();
            self.notify_effort(effort).await;
        }
    }

    async fn notify_effort(&mut self, effort: Effort) {
        let state = &self.decoder.state;
        let text = format!(
            "{} has no thinking level \"{}\", so pi uses \"{}\".",
            state.model.as_deref().unwrap_or("The model"),
            level(effort),
            state.thinking.as_deref().unwrap_or("off"),
        );
        self.notify(NoticeLevel::Warning, text).await;
    }

    fn reported_effort(&self) -> Option<Effort> {
        let thinking = self.decoder.state.thinking.as_deref();
        EFFORTS.into_iter().find(|e| Some(level(*e)) == thinking)
    }

    /// `None` leaves the model or effort as it is; pi has no command to go back to
    /// its default. Returns why the prompt that waits must not be sent.
    async fn select(&mut self, asked: ModelChoice) -> Result<Option<String>, Stop> {
        if let Some(model) = &asked.model {
            let (provider, id) = model.split_once('/').unwrap_or(("", model));
            let message = json!({"type": "set_model", "provider": provider, "modelId": id});
            let response = self.request(message, ANSWER).await?;
            if response["success"] != true {
                let why = format!("pi does not offer the model {model}");
                let Some(stays) = &self.decoder.state.model else {
                    self.bad_model = Some(format!("{why}."));
                    return Ok(None);
                };
                let why = format!("{why}, so it stays with {stays}.");
                self.refused(asked).await;
                return Ok(Some(why));
            }
            self.bad_model = None;
            self.using.model = asked.model.clone();
        }
        let effort = asked.effort.or(self.using.effort);
        let mut missing = None;
        // A new model can change the level, so set it again. pi accepts any word and
        // turns thinking off for those it does not know.
        if let Some(effort) = effort {
            let message = json!({"type": "get_available_thinking_levels"});
            let response = self.request(message, ANSWER).await?;
            let levels = response["data"]["levels"].as_array();
            if levels.is_some_and(|l| l.iter().any(|l| l == level(effort))) {
                let message = json!({"type": "set_thinking_level", "level": level(effort)});
                self.request(message, ANSWER).await?;
            } else {
                missing = Some(effort);
            }
        }
        let state = self.request(json!({"type": "get_state"}), ANSWER).await?;
        self.feed(&state).await;
        self.using.effort = effort;
        if let Some(effort) = missing {
            self.using.effort = self.reported_effort();
            self.notify_effort(effort).await;
        }
        if let Some(text) = super::kept("pi", &asked, &self.using) {
            self.notify(NoticeLevel::Info, text).await;
        }
        let known = missing.is_none() || self.using.effort.is_some();
        if known && self.using != asked {
            self.refused(asked).await;
        }
        Ok(None)
    }

    /// From here on the user sees what is used instead, so prompts may go there.
    async fn refused(&mut self, asked: ModelChoice) {
        self.bad_model = None;
        let using = self.using.clone();
        self.emit(vec![Event::Refused { asked, using }]).await;
    }

    /// Look up how a provider not seen before is paid for, and warn about it.
    async fn check_provider(&mut self) {
        let Some(provider) = self.decoder.state.provider.clone() else {
            return;
        };
        if !self.decoder.knows_provider(&provider) {
            let oauth = is_oauth(&self.launch, &provider).await;
            let events = self.decoder.signed_in(&provider, oauth);
            self.emit(events).await;
        }
    }
}

fn prohibition(provider: &Value) -> Option<&'static str> {
    match provider::risk(provider.as_str()?, None)? {
        Risk::Prohibited(text) => Some(text),
        Risk::Unendorsed(_) => None,
    }
}

/// Whether pi uses an account rather than an API key for `provider`. `None` if it
/// does not say, as for providers that extensions add.
async fn is_oauth(launch: &Launch, provider: &str) -> Option<bool> {
    // `--no-refresh` renews no token, so ending the command early does no harm.
    let args = [
        "auth",
        "check",
        "--json",
        "--no-refresh",
        "--provider",
        provider,
    ];
    let mut process = JsonProcess::spawn(launch, &args.map(Into::into)).ok()?;
    process.close_stdin();
    let answer = timeout(ANSWER, process.next()).await.ok()?.ok()??;
    match answer["authType"].as_str()? {
        "oauth" => Some(true),
        "api_key" => Some(false),
        _ => None,
    }
}

/// pi's state and models, from a short-lived process that saves nothing.
async fn read_catalog(launch: &Launch, extra: &[&str]) -> Option<(Value, Value)> {
    let mut args = vec!["--mode", "rpc", "--no-session", "--offline"];
    args.extend(extra);
    let args: Vec<String> = args.into_iter().map(Into::into).collect();
    let mut process = JsonProcess::spawn(launch, &args).ok()?;
    for command in ["get_state", "get_available_models"] {
        process.send(&json!({"type": command})).await.ok()?;
    }
    let deadline = Instant::now() + STARTUP;
    let (mut state, mut models) = (None, None);
    while state.is_none() || models.is_none() {
        let Ok(Ok(Some(message))) = timeout_at(deadline, process.next()).await else {
            break;
        };
        match message["command"].as_str() {
            Some("get_state") => state = Some(message["data"].clone()),
            Some("get_available_models") => models = Some(message["data"]["models"].clone()),
            _ => {}
        }
    }
    process.shutdown(GRACE).await;
    state.zip(models)
}

fn model_info(model: &Value, state: &Value) -> Option<ModelInfo> {
    let provider = model["provider"].as_str()?;
    let id = model["id"].as_str()?;
    let is_default = state["model"]["provider"] == provider && state["model"]["id"] == id;
    let levels = &model["thinkingLevelMap"];
    let offers = |effort: &Effort| match levels.get(level(*effort)) {
        Some(mapped) => !mapped.is_null(),
        None => !matches!(effort, Effort::XHigh | Effort::Max),
    };
    let efforts: Vec<Effort> = if model["reasoning"] == true {
        EFFORTS.into_iter().filter(offers).collect()
    } else {
        vec![]
    };
    let current = EFFORTS
        .into_iter()
        .find(|e| state["thinkingLevel"] == level(*e));
    Some(ModelInfo {
        id: format!("{provider}/{id}"),
        // Several providers offer the same model.
        label: format!("{} ({provider})", model["name"].as_str().unwrap_or(id)),
        default_effort: current.filter(|e| is_default && efforts.contains(e)),
        efforts,
        context_window: model["contextWindow"].as_u64(),
        is_default,
    })
}

const EFFORTS: [Effort; 7] = [
    Effort::None,
    Effort::Minimal,
    Effort::Low,
    Effort::Medium,
    Effort::High,
    Effort::XHigh,
    Effort::Max,
];

/// pi's name for an effort.
fn level(effort: Effort) -> &'static str {
    match effort {
        Effort::None => "off",
        Effort::Minimal => "minimal",
        Effort::Low => "low",
        Effort::Medium => "medium",
        Effort::High => "high",
        Effort::XHigh => "xhigh",
        Effort::Max => "max",
    }
}

fn is_too_old(version: &str) -> bool {
    let mut parts = version.split(['.', '-']).map(|part| part.parse().ok());
    let mut next = || parts.next().flatten();
    // An unfamiliar format is not a reason to refuse.
    match (next(), next(), next()) {
        (Some(a), Some(b), Some(c)) => [a, b, c] < OLDEST,
        _ => false,
    }
}

fn read_image(path: &Path) -> Result<Value, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let kind = match bytes.as_slice() {
        [0x89, b'P', b'N', b'G', ..] => "png",
        [0xff, 0xd8, ..] => "jpeg",
        [b'G', b'I', b'F', ..] => "gif",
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
        ] => "webp",
        _ => {
            let name = path.display();
            return Err(format!("{name} is not a PNG, JPEG, GIF or WebP image."));
        }
    };
    let data = BASE64_STANDARD.encode(&bytes);
    Ok(json!({"type": "image", "data": data, "mimeType": format!("image/{kind}")}))
}
