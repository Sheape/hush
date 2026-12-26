//! Freehand, driven through `freehand -p - --json`: one process per turn, joined into
//! a session by `--resume`. See `docs/research/freehand.md`.
//!
//! Every turn is given its model and effort, so none goes on with an old choice.
//! Freehand checks the effort only for a new conversation. In a resumed one it does not
//! say that the model lacks it, so hush cannot either.

mod decode;
#[cfg(test)]
mod tests;

use crate::{
    Command, Event, Harness, HarnessError, Launch, Session, SessionIo, TurnOutcome,
    process::{JsonProcess, capture},
    prompt::{one_line, with_instructions},
};
use async_trait::async_trait;
use decode::{Decoder, Exit, Totals, notice};
use hush_core::{
    agent::AgentSpec,
    harness::{AuthState, Capabilities, Effort, HarnessKind, HarnessStatus, ModelInfo, Permission},
    transcript::NoticeLevel,
};
use serde::{Deserialize, Serialize};
use std::{
    ops::ControlFlow,
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::time::{Instant, sleep_until, timeout};

const CANNOT_PLAN: &str = "Freehand has no read-only mode: it would run commands without asking. \
                           Choose another permission or another harness.";
const CANNOT_ASK: &str = "Freehand cannot ask before it acts. It has no approvals and no sandbox, \
                          so it edits files and runs commands with your full permissions.";

pub struct Freehand {
    /// How long a process may take to exit once it was told to stop or has finished.
    stop_grace: Duration,
}

impl Default for Freehand {
    fn default() -> Self {
        Self {
            stop_grace: Duration::from_secs(10),
        }
    }
}

#[async_trait]
impl Harness for Freehand {
    fn kind(&self) -> HarnessKind {
        HarnessKind::Freehand
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities {
            interrupt: true,
            mcp: true,
            resume: true,
            reports_cost: true,
            ..Capabilities::default()
        }
    }

    async fn probe(&self, program: &Path) -> HarnessStatus {
        const QUICK: Duration = Duration::from_secs(20);
        // Listing models may renew the sign-in. Freehand's source warns that cutting
        // that short leaves a retired token behind and signs the user out.
        const RENEWAL: Duration = Duration::from_secs(120);
        let (version, status, models) = tokio::join!(
            capture(program, &["--version"], QUICK),
            capture(program, &["status"], QUICK),
            capture(program, &["models"], RENEWAL),
        );
        let (auth, mut problem) = match status {
            Ok(out) => read_status(&out.stdout),
            Err(_) => (AuthState::Unknown, None),
        };
        let version = match version {
            Ok(out) if out.code == Some(0) => {
                Some(out.stdout.trim_start_matches("freehand ").to_string())
            }
            Ok(out) => {
                problem = Some(format!("Freehand fails: {}", one_line(&out.stderr, 300)));
                None
            }
            Err(e) => {
                problem = Some(e.to_string());
                None
            }
        };
        HarnessStatus {
            kind: self.kind(),
            path: Some(program.display().to_string()),
            version,
            auth,
            capabilities: self.capabilities(),
            models: match models {
                Ok(out) if out.code == Some(0) => read_models(&out.stdout),
                _ => vec![],
            },
            problem,
        }
    }

    async fn open(&self, mut launch: Launch) -> Result<Session, HarnessError> {
        if !launch.program.is_file() {
            return Err(HarnessError::NotInstalled {
                program: launch.program.display().to_string(),
            });
        }
        std::fs::create_dir_all(&launch.scratch)?;
        let on_plan = on_plan(&launch.program);
        let (mcp, on_plan) = tokio::join!(attach_mcp(&launch), on_plan);
        let mcp = mcp?;
        launch.env.extend(mcp.env);
        let parts = [launch.instructions.as_deref(), mcp.instructions.as_deref()];
        let preamble = parts.into_iter().flatten().collect::<Vec<_>>().join("\n\n");
        let state = State::load(&launch.scratch, launch.resume.as_deref());

        let (session, io) = Session::channel();
        let driver = Driver {
            launch,
            preamble,
            on_plan,
            stop_grace: self.stop_grace,
            io,
            state,
            warned: false,
        };
        tokio::spawn(driver.run());
        Ok(session)
    }
}

/// Read `freehand status`. Its first line holds the user's email address, so nothing
/// of the text itself may leave this function.
fn read_status(text: &str) -> (AuthState, Option<String>) {
    let has = |start: &str| text.lines().any(|l| l.starts_with(start));
    let signed_in = |method: &str| AuthState::SignedIn {
        method: Some(method.into()),
    };
    if has("Signed in with ChatGPT as ") {
        if !has("Plan usage is not enabled") {
            return (signed_in("ChatGPT plan"), None);
        }
        let problem = "This ChatGPT sign-in may not use your plan. Run `freehand login` again and \
                       allow it.";
        (signed_in("ChatGPT"), Some(problem.into()))
    } else if has("API key ") {
        (signed_in("API key"), None)
    } else if has("GitHub Copilot: configured") {
        (signed_in("GitHub Copilot"), None)
    } else if has("Not signed in with ChatGPT") {
        (AuthState::SignedOut, None)
    } else {
        (AuthState::Unknown, None)
    }
}

/// Whether new sessions draw on the ChatGPT plan, as far as `freehand status` tells.
async fn on_plan(program: &Path) -> Option<bool> {
    let status = capture(program, &["status"], Duration::from_secs(10)).await;
    let text = status.ok()?.stdout;
    let plan = text.lines().any(|l| l.starts_with("Using ChatGPT plan"));
    let openai = "Provider of new sessions: openai-responses";
    (plan && text.lines().any(|l| l == openai)).then_some(true)
}

/// Lines such as `gpt-6-luna  (GPT-6-Luna)`.
fn read_models(text: &str) -> Vec<ModelInfo> {
    text.lines()
        .filter_map(|line| {
            let (id, label) = line.split_once("  ").unwrap_or((line, line));
            let id = id.trim();
            (!id.is_empty() && !id.contains(' ')).then(|| ModelInfo {
                id: id.into(),
                label: label.trim().trim_matches(['(', ')']).into(),
                // What Freehand offers for every model. Some take `none` too, but no
                // command says which.
                efforts: vec![
                    Effort::Low,
                    Effort::Medium,
                    Effort::High,
                    Effort::XHigh,
                    Effort::Max,
                ],
                default_effort: Some(Effort::High),
                context_window: None,
                is_default: false,
            })
        })
        .collect()
}

fn arguments(spec: &AgentSpec, resume: Option<&str>) -> Vec<String> {
    let mut args: Vec<String> = vec![];
    if let Some(model) = &spec.model {
        args.extend(["--model".into(), model.clone()]);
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
        args.extend(["--effort".into(), effort.into()]);
    }
    if let Some(id) = resume {
        args.extend(["--resume".into(), id.into()]);
    }
    args.extend(["-p", "-", "--json"].map(Into::into));
    args
}

#[derive(Debug, Default)]
struct Mcp {
    /// Values for the servers' variables, kept out of files and argument lists.
    env: Vec<(String, String)>,
    /// What the model needs to know to reach the servers.
    instructions: Option<String>,
}

/// Write the session's servers to a Freehand home of their own. Only `freehand mcp`
/// uses it: a turn run there would be signed out, and linking the sign-in into it
/// would break the user's own when the token rotates.
async fn attach_mcp(launch: &Launch) -> Result<Mcp, HarnessError> {
    let home = launch.scratch.join("freehand-mcp");
    if let Err(e) = std::fs::remove_dir_all(&home)
        && e.kind() != std::io::ErrorKind::NotFound
    {
        return Err(e.into());
    }
    let mut mcp = Mcp::default();
    if launch.mcp.is_empty() {
        return Ok(mcp);
    }
    std::fs::create_dir_all(&home)?;
    let program = launch.program.display().to_string();
    let home = format!("FREEHAND_HOME={}", home.display());
    for (s, server) in launch.mcp.iter().enumerate() {
        let mut args: Vec<String> = [&home, &program, "mcp", "add"].map(Into::into).into();
        for (v, (name, value)) in server.env.iter().enumerate() {
            // Freehand resolves this at each call.
            let holder = format!("HUSH_MCP_{s}_{v}");
            args.extend(["--env".into(), format!("{name}=${{{holder}}}")]);
            mcp.env.push((holder, value.clone()));
        }
        args.extend([server.name.clone(), "--".into(), server.command.clone()]);
        args.extend(server.args.iter().cloned());
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let added = capture(Path::new("/usr/bin/env"), &args, Duration::from_secs(30)).await?;
        if added.code != Some(0) {
            let why = one_line(&added.stderr, 300);
            let name = &server.name;
            return Err(HarnessError::Protocol(format!(
                "Freehand did not accept the MCP server {name}: {why}"
            )));
        }
    }
    let names: Vec<&str> = launch.mcp.iter().map(|s| s.name.as_str()).collect();
    // The full path, because the model's login shell may have another PATH.
    let run = format!("{} {} mcp", quote(&home), quote(&program));
    mcp.instructions = Some(format!(
        "MCP servers for this session: {}. List a server's tools with\n  {run} tools SERVER\n\
         show the input of one tool with\n  {run} tools SERVER TOOL\n\
         and call one with\n  {run} call SERVER TOOL '{{\"key\": 1}}'\n\
         Run each as a bash command of its own. If a call may take over two minutes, write \
         `call --timeout SECONDS` and give the bash call a `timeout_s` at least as long.",
        names.join(", ")
    ));
    Ok(mcp)
}

/// Quote for a POSIX shell where needed. In `NAME=value` only the value may be quoted.
fn quote(word: &str) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || "/._-+,:@%".contains(c);
    let (name, value) = match word.split_once('=') {
        Some((name, value)) if !name.contains('/') => (format!("{name}="), value),
        _ => (String::new(), word),
    };
    match value.chars().all(plain) {
        true => format!("{name}{value}"),
        false => format!("{name}'{}'", value.replace('\'', r"'\''")),
    }
}

/// What a later process must know to continue the session, kept in `launch.scratch`.
#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct State {
    session: Option<String>,
    /// Turns run so far, for unique item keys.
    turns: u64,
    totals: Option<Totals>,
    /// The instructions already in the conversation.
    preamble: String,
}

impl State {
    fn path(scratch: &Path) -> PathBuf {
        scratch.join("freehand.json")
    }

    fn load(scratch: &Path, resume: Option<&str>) -> Self {
        let saved = std::fs::read(Self::path(scratch)).ok();
        let saved: Self = saved
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        match resume == saved.session.as_deref() {
            true => saved,
            false => Self {
                session: resume.map(Into::into),
                turns: saved.turns,
                ..Self::default()
            },
        }
    }

    fn save(&self, scratch: &Path) -> std::io::Result<()> {
        let path = Self::path(scratch);
        let new = path.with_extension("tmp");
        std::fs::write(&new, serde_json::to_vec(self)?)?;
        std::fs::rename(new, path)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Stop {
    Interrupt,
    Close,
}

/// Runs a session: waits for prompts and gives each one a process.
struct Driver {
    launch: Launch,
    /// Goes in front of the first prompt, as Freehand takes no extra instructions.
    preamble: String,
    on_plan: Option<bool>,
    stop_grace: Duration,
    io: SessionIo,
    state: State,
    /// The user has been told that Freehand does not ask.
    warned: bool,
}

impl Driver {
    async fn run(mut self) {
        // No process runs between turns, so the session is ready at once.
        self.emit(Event::Ready {
            session: self.launch.resume.clone(),
            model: self.launch.spec.model.clone(),
        })
        .await;
        let mut error = None;
        while let Some(command) = self.io.commands.recv().await {
            match command {
                Command::Prompt { text, images } => {
                    if let ControlFlow::Break(e) = self.turn(&text, &images).await {
                        error = e;
                        break;
                    }
                }
                Command::SetModel { model, effort } => self.set_model(model, effort),
                Command::Close => break,
                Command::Steer { .. } | Command::Interrupt | Command::Answer { .. } => {
                    tracing::debug!("ignored a command that needs a running turn");
                }
            }
        }
        self.emit(Event::Closed { error }).await;
    }

    async fn emit(&self, event: Event) {
        // The daemon going away also closes `commands`, which ends the session.
        let _ = self.io.events.send(event).await;
    }

    fn set_model(&mut self, model: Option<String>, effort: Option<Effort>) {
        self.launch.spec.model = model;
        self.launch.spec.effort = effort;
    }

    /// Wait until the running turn has to stop. Cancel safe.
    async fn stop_requested(&mut self) -> Stop {
        loop {
            match self.io.commands.recv().await {
                Some(Command::Interrupt) => return Stop::Interrupt,
                Some(Command::Close) | None => return Stop::Close,
                Some(Command::SetModel { model, effort }) => self.set_model(model, effort),
                Some(_) => tracing::debug!("ignored a command Freehand cannot take mid-turn"),
            }
        }
    }

    /// Run one turn. Breaks when the session must close.
    async fn turn(&mut self, text: &str, images: &[PathBuf]) -> ControlFlow<Option<String>> {
        self.emit(Event::TurnStarted).await;
        match self.launch.spec.permission {
            Permission::Plan => return self.refuse(CANNOT_PLAN.into()).await,
            Permission::Ask | Permission::AcceptEdits if !self.warned => {
                self.warned = true;
                let key = "cannot-ask".into();
                self.emit(notice(key, NoticeLevel::Warning, CANNOT_ASK.into()))
                    .await;
            }
            _ => {}
        }

        let args = arguments(&self.launch.spec, self.state.session.as_deref());
        let mut process = match JsonProcess::spawn(&self.launch, &args) {
            Ok(process) => process,
            Err(e) => return self.refuse(e.to_string()).await,
        };
        self.emit(Event::Process { pid: process.pid }).await;
        self.state.turns += 1;
        let mut decoder = Decoder::new(
            self.state.turns,
            self.launch.spec.model.clone(),
            self.state.totals,
            self.on_plan,
        );

        let mut stop = None;
        // A failed write means it has exited, and the exit says why.
        let prompt = self.prompt(text, images);
        tokio::select! {
            _ = process.send_bytes(prompt.as_bytes()) => {}
            s = self.stop_requested() => stop = Some(s),
        }
        let mut deadline = None;
        if stop.is_some() {
            process.signal(libc::SIGINT);
            deadline = Some(Instant::now() + self.stop_grace);
        }
        process.close_stdin();

        let mut broken = None;
        let overdue = loop {
            let line = tokio::select! {
                line = process.next() => line,
                s = self.stop_requested(), if stop.is_none() => {
                    stop = Some(s);
                    // Only SIGINT makes Freehand end the model's command, which runs in a
                    // session of its own, and note the interruption in the transcript.
                    process.signal(libc::SIGINT);
                    deadline = Some(Instant::now() + self.stop_grace);
                    continue;
                }
                () = sleep_until(deadline.unwrap_or_else(Instant::now)), if deadline.is_some() => {
                    break true;
                }
            };
            match line {
                Ok(Some(line)) => {
                    for event in decoder.decode(&line) {
                        self.emit(event).await;
                    }
                    if let Some("session" | "model_call" | "result") = line["type"].as_str() {
                        self.remember(&decoder);
                    }
                    if decoder.finished() && deadline.is_none() {
                        deadline = Some(Instant::now() + self.stop_grace);
                    }
                }
                Ok(None) => break false,
                Err(e) => {
                    broken = Some(e.to_string());
                    break true;
                }
            }
        };
        let exited = match overdue {
            true => None,
            false => timeout(self.stop_grace, process.wait()).await.ok(),
        };
        let forced = exited.is_none();
        let (code, stderr) = match exited {
            Some(exit) => exit,
            None => {
                // Lists the processes below Freehand first, so its command goes too.
                process.shutdown(Duration::ZERO).await;
                process.wait().await
            }
        };
        let exit = Exit {
            code,
            stderr: broken.unwrap_or(stderr),
            stopped: stop.is_some(),
        };
        for event in decoder.end(exit) {
            self.emit(event).await;
        }
        match stop {
            Some(_) if forced => ControlFlow::Break(Some(
                "Freehand did not stop when asked, so hush ended it.".into(),
            )),
            Some(Stop::Close) => ControlFlow::Break(None),
            _ => ControlFlow::Continue(()),
        }
    }

    /// End a turn that has no process.
    async fn refuse(&self, message: String) -> ControlFlow<Option<String>> {
        let outcome = TurnOutcome::Failed { message };
        self.emit(Event::TurnEnded(outcome)).await;
        ControlFlow::Continue(())
    }

    fn prompt(&self, text: &str, images: &[PathBuf]) -> String {
        let mut text = text.to_string();
        // Freehand takes no attachments here, but its model can open files.
        for image in images {
            text.push_str(&format!("\n\nImage: {}", image.display()));
        }
        let news = (self.preamble != self.state.preamble).then_some(self.preamble.as_str());
        with_instructions(news, &text)
    }

    /// Keep what the next turn needs, as soon as it is known: this process or hush
    /// itself may end at any moment.
    fn remember(&mut self, decoder: &Decoder) {
        if decoder.session.is_some() {
            self.state.session = decoder.session.clone();
            self.state.totals = decoder.totals;
        }
        if decoder.delivered {
            self.state.preamble = self.preamble.clone();
        }
        if let Err(e) = self.state.save(&self.launch.scratch) {
            tracing::warn!("could not save the state of a Freehand session: {e}");
        }
    }
}
