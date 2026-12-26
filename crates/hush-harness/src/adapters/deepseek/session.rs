//! The task that joins one hush session to a succession of dsh processes.

use super::{
    DEFAULT_MODEL, Known, arguments, decode::Decoder, effort, notice_items, preset, route,
    write_overlay,
};
use crate::{
    Command, Event, HarnessError, Launch, Session, SessionIo, TurnOutcome,
    process::JsonProcess,
    prompt::{one_line, with_instructions},
};
use hush_core::{agent::AgentStatus, harness::Effort, harness::Permission};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::{sync::mpsc, time::Instant};

/// Reading its plugins takes dsh about five seconds, much longer on a busy machine.
const START_TIMEOUT: Duration = Duration::from_secs(90);
/// dsh normally exits, and ends its commands, within a quarter of a second. After
/// this its process tree is killed, well inside the 10 s an interrupt may take.
const GRACE: Duration = Duration::from_secs(3);

pub fn open(mut launch: Launch, known: Known) -> Result<Session, HarnessError> {
    // dsh reports resolved paths; titles are shortened against this one.
    launch.cwd = launch.cwd.canonicalize()?;
    let overlay = write_overlay(&launch)?;
    let id = launch
        .resume
        .clone()
        .unwrap_or_else(|| format!("hush-{}", unique()));
    let (session, SessionIo { commands, events }) = Session::channel();
    let mut decoder = Decoder::new(id.clone(), launch.cwd.clone());
    decoder.read = Some(crate::approval::read_file);
    let mut driver = Driver {
        decoder,
        events,
        id,
        stored: launch.resume.is_some(),
        instructed: launch.resume.is_some(),
        overlay,
        live: None,
        queued: None,
        known,
        launch,
    };
    driver.live = Some(driver.spawn()?);
    tokio::spawn(driver.run(commands));
    Ok(session)
}

/// Random enough to name a session or a directory.
pub fn unique() -> String {
    use std::hash::{BuildHasher, Hasher};
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    let random = std::hash::RandomState::new().build_hasher().finish();
    format!("{:x}-{random:016x}", now.unwrap_or_default().as_micros())
}

struct Driver {
    launch: Launch,
    known: Known,
    overlay: PathBuf,
    events: mpsc::Sender<Event>,
    decoder: Decoder,
    /// dsh's session id. The client chooses it.
    id: String,
    /// dsh has the session, so a new process must resume it.
    stored: bool,
    /// The model has seen hush's instructions.
    instructed: bool,
    /// None between an interrupt and the next prompt.
    live: Option<Live>,
    /// A prompt dsh does not have yet.
    queued: Option<Vec<Value>>,
}

struct Live {
    process: JsonProcess,
    model: String,
    effort: Option<Effort>,
    next_id: u64,
    /// The one setup call in flight. They depend on each other, and dsh runs
    /// requests concurrently.
    pending: Option<(u64, Call)>,
    /// The latest `session/wait`, which answers when all work has settled.
    wait: Option<u64>,
    initialized: bool,
    opened: bool,
    started: Instant,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Call {
    Initialize,
    Resume,
    PlanMode,
    Prompt,
}

/// Why the task ends.
enum End {
    /// Asked to, or nobody listens any more.
    Closed,
    Failed(String),
}

impl From<std::io::Error> for End {
    fn from(error: std::io::Error) -> Self {
        Self::Failed(format!("lost contact with dsh: {error}"))
    }
}

enum Step {
    Command(Option<Command>),
    Message(std::io::Result<Option<Value>>),
    StartedLate,
}

impl Driver {
    async fn run(mut self, mut commands: mpsc::Receiver<Command>) {
        let end = match self.serve(&mut commands).await {
            Err(end) => end,
            Ok(never) => match never {},
        };
        if let Some(mut live) = self.live.take() {
            live.process.shutdown(GRACE).await;
        }
        let (status, outcome, error) = match end {
            End::Closed => (AgentStatus::Stopped, TurnOutcome::Interrupted, None),
            End::Failed(message) => {
                let outcome = TurnOutcome::Failed {
                    message: message.clone(),
                };
                (AgentStatus::Failed, outcome, Some(message))
            }
        };
        let mut last = self.decoder.stop_subagents(status);
        last.extend(self.decoder.end_turn(outcome));
        last.push(Event::Closed { error });
        let _ = self.emit(last).await;
    }

    async fn serve(
        &mut self,
        commands: &mut mpsc::Receiver<Command>,
    ) -> Result<std::convert::Infallible, End> {
        self.greet().await?;
        self.emit(notice_items(&self.launch, &self.known)).await?;
        loop {
            let deadline = self.live.as_ref().map(|l| l.started + START_TIMEOUT);
            let starting = self.live.as_ref().is_some_and(|l| !l.opened);
            let step = tokio::select! {
                command = commands.recv() => Step::Command(command),
                message = next_message(&mut self.live) => Step::Message(message),
                () = tokio::time::sleep_until(deadline.unwrap_or_else(Instant::now)), if starting => {
                    Step::StartedLate
                }
            };
            match step {
                Step::Command(None | Some(Command::Close)) => return Err(End::Closed),
                Step::Command(Some(command)) => self.command(command).await?,
                Step::Message(Ok(Some(message))) => self.message(&message).await?,
                Step::Message(Ok(None)) => return Err(self.exited().await),
                Step::Message(Err(error)) => return Err(error.into()),
                Step::StartedLate => {
                    let error = HarnessError::Timeout(START_TIMEOUT);
                    return Err(End::Failed(format!("dsh did not start: {error}")));
                }
            }
        }
    }

    async fn emit(&self, events: impl IntoIterator<Item = Event>) -> Result<(), End> {
        for event in events {
            self.events.send(event).await.map_err(|_| End::Closed)?;
        }
        Ok(())
    }

    fn model(&self) -> String {
        let asked = self.launch.spec.model.as_ref();
        let model = asked.or(self.known.default_model.as_ref());
        model.map_or(DEFAULT_MODEL.into(), String::clone)
    }

    fn spawn(&self) -> Result<Live, HarnessError> {
        Ok(Live {
            process: JsonProcess::spawn(&self.launch, &arguments(&self.overlay))?,
            model: self.model(),
            effort: self.launch.spec.effort,
            next_id: 1,
            pending: None,
            wait: None,
            initialized: false,
            opened: false,
            started: Instant::now(),
        })
    }

    /// Announce the new process and shake hands with it.
    async fn greet(&mut self) -> Result<(), End> {
        let Some(live) = &mut self.live else {
            return Ok(());
        };
        let (provider, model) = route(&live.model);
        let mut params = json!({
            "cwd": self.launch.cwd,
            "provider": provider,
            "model": model,
            "approvalRequests": true,
            "capabilities": {"userQuestions": true},
        });
        if let Some(level) = live.effort {
            params["reasoningEffort"] = json!(effort(level));
        }
        let pid = live.process.pid;
        live.call(Call::Initialize, "initialize", params).await;
        self.emit([Event::Process { pid }]).await
    }

    async fn command(&mut self, command: Command) -> Result<(), End> {
        match command {
            Command::Prompt { text, images } => {
                let begun = self.decoder.prompted();
                self.emit(begun).await?;
                if let Some(live) = &mut self.live {
                    // Its answer may still be on the way, and is about the turn before.
                    live.wait = None;
                }
                match content(&text, &images) {
                    Ok(blocks) => self.queued = Some(blocks),
                    Err(message) => return self.fail_turn(message).await,
                }
                let (model, effort) = (self.model(), self.launch.spec.effort);
                let current = |l: &Live| l.model == model && l.effort == effort;
                if !self.live.as_ref().is_some_and(current) {
                    self.end_process().await?;
                    self.live = Some(self.spawn().map_err(|e| End::Failed(e.to_string()))?);
                    self.greet().await?;
                }
                self.advance().await
            }
            Command::Interrupt => self.interrupt().await,
            Command::Answer { request, answer } => {
                let Some((id, result, closed)) = self.decoder.answer(&request, &answer) else {
                    return Ok(());
                };
                if let Some(live) = &mut self.live {
                    let reply = json!({"jsonrpc": "2.0", "id": id, "result": result});
                    live.write(&reply).await;
                }
                self.emit([closed]).await
            }
            Command::SetModel { model, effort } => {
                // Fixed for a process's life; the next prompt starts another.
                self.launch.spec.model = model;
                self.launch.spec.effort = effort;
                Ok(())
            }
            Command::Steer { .. } => {
                tracing::debug!("dsh cannot steer a running turn");
                Ok(())
            }
            Command::Close => Err(End::Closed),
        }
    }

    /// The protocol's own advice for abandoning a turn is to end the process.
    async fn interrupt(&mut self) -> Result<(), End> {
        let unsent = self.queued.take().is_some();
        if self.decoder.subagents_active() || (self.decoder.in_turn() && !unsent) {
            self.end_process().await?;
        }
        let ended = self.decoder.end_turn(TurnOutcome::Interrupted);
        self.emit(ended).await
    }

    async fn end_process(&mut self) -> Result<(), End> {
        if let Some(mut live) = self.live.take() {
            // Without an answer nobody knows whether dsh saved the session. Prompting one
            // that exists fails, while resuming one that does not is made up for.
            self.stored |= matches!(live.pending, Some((_, Call::PlanMode | Call::Prompt)));
            live.process.shutdown(GRACE).await;
        }
        let stopped = self.decoder.stop_subagents(AgentStatus::Stopped);
        self.emit(stopped).await
    }

    async fn fail_turn(&mut self, message: String) -> Result<(), End> {
        self.queued = None;
        let ended = self.decoder.end_turn(TurnOutcome::Failed { message });
        self.emit(ended).await
    }

    async fn exited(&mut self) -> End {
        let Some(live) = &mut self.live else {
            return End::Closed;
        };
        let exit = tokio::time::timeout(GRACE, live.process.wait()).await;
        let (code, stderr) = exit.unwrap_or_default();
        let code = code.map_or("without an exit code".into(), |c| format!("with code {c}"));
        let tail = stderr.lines().next_back().unwrap_or_default();
        End::Failed(one_line(&format!("dsh exited {code}. {tail}"), 400))
    }

    async fn message(&mut self, message: &Value) -> Result<(), End> {
        let id = &message["id"];
        if message.get("method").is_none() {
            let error = &message["error"];
            let result = match error.is_null() {
                true => Ok(()),
                false => Err(error["message"]
                    .as_str()
                    .unwrap_or("unknown error")
                    .to_string()),
            };
            return self.response(id.as_u64(), result).await;
        }
        let events = self.decoder.decode(message);
        self.emit(events).await?;
        if !id.is_null() && !self.decoder.is_open(id) {
            // Left unanswered, a request of a kind added later would hang the turn.
            let error = json!({"code": -32601, "message": "not supported by hush"});
            let reply = json!({"jsonrpc": "2.0", "id": id, "error": error});
            if let Some(live) = &mut self.live {
                live.write(&reply).await;
            }
        }
        Ok(())
    }

    async fn response(&mut self, id: Option<u64>, result: Result<(), String>) -> Result<(), End> {
        let Some(live) = &mut self.live else {
            return Ok(());
        };
        if id.is_some() && id == live.wait {
            live.wait = None;
            // Events come before this answer, so a turn still open will never end.
            return match result {
                _ if !self.decoder.in_turn() => Ok(()),
                Ok(()) => {
                    self.fail_turn("dsh stopped without ending the turn".into())
                        .await
                }
                Err(message) => self.fail_turn(message).await,
            };
        }
        let Some((_, call)) = live.pending.take_if(|(pending, _)| Some(*pending) == id) else {
            return Ok(());
        };
        match (call, result) {
            (Call::Initialize, Ok(())) => {
                live.initialized = true;
                if !self.stored {
                    live.opened = true;
                    self.decoder.set_plan_mode(false);
                    self.ready().await?;
                }
            }
            (Call::Resume, Ok(())) => {
                live.opened = true;
                self.ready().await?;
            }
            // Interrupted before dsh had saved anything: nothing is lost by starting over.
            (Call::Resume, Err(message))
                if self.launch.resume.is_none() && message.contains("not found") =>
            {
                live.opened = true;
                self.stored = false;
                self.instructed = false;
                self.decoder.set_plan_mode(false);
            }
            (Call::Initialize | Call::Resume, Err(message)) => return Err(End::Failed(message)),
            (Call::PlanMode, Ok(())) => {
                let plan = self.launch.spec.permission == Permission::Plan;
                self.decoder.set_plan_mode(plan);
                self.saved().await?;
            }
            (Call::Prompt, Ok(())) => {
                self.instructed = true;
                live.settle(&self.id).await;
                self.saved().await?;
            }
            (Call::PlanMode | Call::Prompt, Err(message)) => {
                return self.fail_turn(message).await;
            }
        }
        self.advance().await
    }

    /// dsh stores a session from its first input on. Only then is its id worth keeping.
    async fn saved(&mut self) -> Result<(), End> {
        if std::mem::replace(&mut self.stored, true) {
            return Ok(());
        }
        self.ready().await
    }

    async fn ready(&self) -> Result<(), End> {
        let model = self.live.as_ref().map(|l| l.model.clone());
        let session = self.stored.then(|| self.id.clone());
        self.emit([Event::Ready { session, model }]).await
    }

    /// Make the next call that gets a queued prompt to the model.
    async fn advance(&mut self) -> Result<(), End> {
        let Some(live) = self
            .live
            .as_mut()
            .filter(|l| l.initialized && l.pending.is_none())
        else {
            return Ok(());
        };
        if !live.opened {
            // Its own argument, because a stored session keeps its old permissions.
            let preset = preset(self.launch.spec.permission);
            let params = json!({"sessionId": self.id, "permissionMode": preset});
            live.call(Call::Resume, "session/resume", params).await;
            return Ok(());
        }
        if self.queued.is_none() {
            return Ok(());
        }
        let plan = self.launch.spec.permission == Permission::Plan;
        // A resumed session does not say which mode it is in, so it is told.
        if self.decoder.plan_mode() != Some(plan) {
            let text = if plan { "/plan" } else { "/plan off" };
            let params = json!({"sessionId": self.id, "contentBlocks": [text_block(text)]});
            live.call(Call::PlanMode, "session/query", params).await;
            return Ok(());
        }
        let mut blocks = self.queued.take().unwrap_or_default();
        if !self.instructed
            && let Some(text) = blocks[0]["text"].as_str()
        {
            // dsh's own setting would replace the persona the user may have configured.
            let text = with_instructions(self.launch.instructions.as_deref(), text);
            blocks[0] = text_block(&text);
        }
        let params = json!({"sessionId": self.id, "contentBlocks": blocks});
        // Not `session/query`: a prompt starting with a slash stays literal.
        live.call(Call::Prompt, "session/prompt", params).await;
        Ok(())
    }
}

impl Live {
    async fn write(&mut self, message: &Value) {
        // A closed pipe means dsh is gone. Its output, still to be read, ends with why.
        let _ = self.process.send(message).await;
    }

    async fn send(&mut self, method: &str, params: Value) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        let request = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        self.write(&request).await;
        id
    }

    async fn call(&mut self, call: Call, method: &str, params: Value) {
        self.pending = Some((self.send(method, params).await, call));
    }

    /// Ask to be told when all work is over. It also reports failures that end a turn
    /// without an event.
    async fn settle(&mut self, session: &str) {
        let params = json!({"sessionId": session});
        self.wait = Some(self.send("session/wait", params).await);
    }
}

async fn next_message(live: &mut Option<Live>) -> std::io::Result<Option<Value>> {
    match live {
        Some(live) => live.process.next().await,
        None => std::future::pending().await,
    }
}

fn text_block(text: &str) -> Value {
    json!({"type": "text", "text": text})
}

fn content(text: &str, images: &[PathBuf]) -> Result<Vec<Value>, String> {
    let mut blocks = vec![text_block(text)];
    for path in images {
        blocks.push(image_block(path).map_err(|e| format!("{}: {e}", path.display()))?);
    }
    Ok(blocks)
}

fn image_block(path: &Path) -> Result<Value, String> {
    let extension = path.extension().unwrap_or_default().to_string_lossy();
    let mime = match extension.to_lowercase().as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        _ => return Err("dsh accepts only PNG, JPEG, WebP and GIF images".into()),
    };
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    Ok(json!({"type": "image", "data": base64(&bytes), "mimeType": mime, "name": name}))
}

pub fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let at = |i: usize| u32::from(chunk.get(i).copied().unwrap_or(0));
        let bits = at(0) << 16 | at(1) << 8 | at(2);
        for i in 0..4 {
            let digit = ALPHABET[(bits >> (18 - 6 * i) & 63) as usize];
            out.push(if i <= chunk.len() { digit as char } else { '=' });
        }
    }
    out
}
